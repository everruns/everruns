//! Where a pushed secret's value comes from (agentd design, "Secrets"): the
//! value itself (stored), the executor's environment (env), or a resolver
//! the executor asks at the turn (resolve). The sealed record holds the
//! value, or only where to find it.
//!
//! Decisions:
//! - The sealed record carries an authenticated source type. A stored value
//!   is always opaque, including old records that begin with the former
//!   in-band marker. External source details are sealed as JSON.
//! - Environment values are off unless the install allows them
//!   (`--env-secrets`): one model key in the environment would otherwise
//!   serve every session that names its provider.
//! - A resolver is a secret source like Vault, not a host: agentd asks it
//!   for a value (`POST {resolver}/resolve {name, ref, group}` answering
//!   `{value, expires_in}`), never for an action. Values are kept in memory
//!   until they expire and never written down. A breaker (5 misses in a
//!   row, then 10 s open) keeps a slow resolver from holding every turn.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use everruns_contracts::dataplane::SecretSource;
use everruns_core::{EgressRequest, EgressRequestKind, EgressService};
use futures::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Whether this process lets secrets come from its environment.
static ENV_ALLOWED: AtomicBool = AtomicBool::new(false);
static RESOLVER_ALLOWED: AtomicBool = AtomicBool::new(false);

/// Let secrets come from this process's environment (`--env-secrets`).
pub fn allow_env(allowed: bool) {
    ENV_ALLOWED.store(allowed, Ordering::SeqCst);
}

/// Let this process fetch values from the operator-configured resolver.
pub fn allow_resolver(allowed: bool) {
    RESOLVER_ALLOWED.store(allowed, Ordering::SeqCst);
}

/// A resolved value's key: resolver URL, reference, group.
type CacheKey = (String, String, String);

/// A secret whose value a resolver gives.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Resolve {
    /// What the resolver knows the secret by.
    #[serde(rename = "ref")]
    pub reference: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case")]
enum Source {
    Env { var: String },
    Resolve(Resolve),
}

/// What to seal and its authenticated source type.
pub fn record(body: &crate::install::SecretBody) -> Result<(Vec<u8>, SecretSource), String> {
    let source = match (&body.value, &body.env, &body.resolve) {
        (Some(value), None, None) => {
            return Ok((value.document()?.into_bytes(), SecretSource::Stored));
        }
        (None, Some(var), None) if !var.is_empty() => Source::Env { var: var.clone() },
        (None, None, Some(resolve)) if !resolve.reference.is_empty() => {
            Source::Resolve(resolve.clone())
        }
        _ => return Err("give exactly one of `value`, `env` or `resolve`".into()),
    };
    let kind = match source {
        Source::Env { .. } => SecretSource::Env,
        Source::Resolve(_) => SecretSource::Resolve,
    };
    Ok((
        serde_json::to_vec(&source).map_err(|e| e.to_string())?,
        kind,
    ))
}

/// The value of an opened secret: itself, or what its source gives.
pub async fn open(
    plain: Vec<u8>,
    kind: SecretSource,
    group: &str,
    name: &str,
) -> anyhow::Result<Vec<u8>> {
    if kind == SecretSource::Stored {
        return Ok(plain);
    }
    match (kind, serde_json::from_slice::<Source>(&plain)?) {
        (SecretSource::Env, Source::Env { var }) => {
            anyhow::ensure!(
                ENV_ALLOWED.load(Ordering::SeqCst),
                "secret {name} comes from the environment, which this install does not allow (--env-secrets)"
            );
            std::env::var(&var)
                .map(String::into_bytes)
                .map_err(|_| anyhow::anyhow!("secret {name}: {var} is not set on this executor"))
        }
        (SecretSource::Resolve, Source::Resolve(resolve)) => {
            anyhow::ensure!(
                RESOLVER_ALLOWED.load(Ordering::SeqCst),
                "secret {name} comes from a resolver, which this install does not allow (--allow-secret-resolver)"
            );
            RESOLVER.get(&resolve, group, name).await
        }
        _ => anyhow::bail!("secret {name}: sealed source type does not match its contents"),
    }
}

/// Misses in a row that open the breaker, and for how long.
const BREAK_AFTER: u32 = 5;
const BREAK_FOR: Duration = Duration::from_secs(10);
/// How long one resolver call may take.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a value with no `expires_in` is kept.
const DEFAULT_KEEP: Duration = Duration::from_secs(60);
/// Bound both the number and size of resolved secrets kept by an executor.
const CACHE_MAX: usize = 256;
const RESPONSE_MAX: usize = 64 * 1024;

static RESOLVER: LazyLock<Resolver> = LazyLock::new(Resolver::default);

struct Resolver {
    egress: std::sync::Arc<dyn EgressService>,
    /// (url, ref, group) → value and when it expires.
    cache: Mutex<HashMap<CacheKey, (Vec<u8>, Instant)>>,
    /// url → misses in a row, and when the breaker opened.
    breaker: Mutex<HashMap<String, (u32, Option<Instant>)>>,
}

impl Default for Resolver {
    fn default() -> Self {
        Self {
            egress: std::sync::Arc::new(
                everruns_core::host::DirectEgressService::for_runtime_traffic_from_env(),
            ),
            cache: Mutex::default(),
            breaker: Mutex::default(),
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    value: String,
    #[serde(default)]
    expires_in: Option<u64>,
}

impl Resolver {
    async fn get(&self, resolve: &Resolve, group: &str, name: &str) -> anyhow::Result<Vec<u8>> {
        let url = std::env::var("AGENTD_RESOLVER_URL")
            .ok()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow::anyhow!("secret {name}: no resolver (AGENTD_RESOLVER_URL)"))?;
        self.get_at_url(&url, resolve, group, name).await
    }

    async fn get_at_url(
        &self,
        url: &str,
        resolve: &Resolve,
        group: &str,
        name: &str,
    ) -> anyhow::Result<Vec<u8>> {
        let key = (url.to_owned(), resolve.reference.clone(), group.to_owned());
        if let Some((value, until)) = self.cache.lock().get(&key)
            && Instant::now() < *until
        {
            return Ok(value.clone());
        }
        if let Some((_, Some(opened))) = self.breaker.lock().get(url)
            && opened.elapsed() < BREAK_FOR
        {
            anyhow::bail!("secret {name}: the resolver at {url} is failing; trying again shortly");
        }
        match self.call(url, resolve, group, name).await {
            Ok(answer) => {
                self.breaker.lock().remove(url);
                let keep = answer
                    .expires_in
                    .map_or(DEFAULT_KEEP, Duration::from_secs)
                    .min(Duration::from_secs(3600));
                let value = answer.value.into_bytes();
                let mut cache = self.cache.lock();
                let now = Instant::now();
                cache.retain(|_, (_, until)| *until > now);
                if !cache.contains_key(&key) && cache.len() >= CACHE_MAX {
                    let oldest = cache
                        .iter()
                        .min_by_key(|(_, (_, until))| *until)
                        .map(|(key, _)| key.clone());
                    if let Some(oldest) = oldest {
                        cache.remove(&oldest);
                    }
                }
                cache.insert(key, (value.clone(), now + keep));
                Ok(value)
            }
            Err(error) => {
                let mut breaker = self.breaker.lock();
                if !breaker.contains_key(url)
                    && breaker.len() >= CACHE_MAX
                    && let Some(oldest) = breaker.keys().next().cloned()
                {
                    breaker.remove(&oldest);
                }
                let entry = breaker.entry(url.to_owned()).or_insert((0, None));
                entry.0 += 1;
                if entry.0 >= BREAK_AFTER {
                    *entry = (0, Some(Instant::now()));
                }
                Err(error)
            }
        }
    }

    async fn call(
        &self,
        url: &str,
        resolve: &Resolve,
        group: &str,
        name: &str,
    ) -> anyhow::Result<Answer> {
        // THREAT[TM-API-036]: pin DNS and reject private, loopback and
        // metadata addresses before sending the resolver bearer token.
        let mut request = EgressRequest::new(
            "POST",
            format!("{}/resolve", url.trim_end_matches('/')),
            EgressRequestKind::Other("agentd_secret_resolver".into()),
        )
        .require_dns_pinning()
        .timeout_ms(RESOLVE_TIMEOUT.as_millis() as u64)
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&serde_json::json!({
            "name": name,
            "ref": resolve.reference,
            "group": group,
        }))?);
        if let Ok(token) = std::env::var("AGENTD_RESOLVER_TOKEN")
            && !token.is_empty()
        {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let mut response = self.egress.send_stream(request).await?;
        anyhow::ensure!(
            (200..300).contains(&response.status),
            "secret {name}: the resolver answered {}",
            response.status
        );
        let mut body = Vec::new();
        while let Some(chunk) = response.body.next().await {
            let chunk = chunk?;
            anyhow::ensure!(
                body.len().saturating_add(chunk.len()) <= RESPONSE_MAX,
                "secret {name}: resolver response is too large"
            );
            body.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&body)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::SecretBody;
    use everruns_core::{EgressResponse, EgressResult, EgressStreamResponse};

    struct StubEgress {
        requests: Mutex<Vec<EgressRequest>>,
        status: u16,
        body: Vec<u8>,
    }

    #[async_trait::async_trait]
    impl EgressService for StubEgress {
        async fn send(&self, _: EgressRequest) -> EgressResult<EgressResponse> {
            unreachable!("the resolver must use bounded streaming responses")
        }

        async fn send_stream(&self, request: EgressRequest) -> EgressResult<EgressStreamResponse> {
            self.requests.lock().push(request);
            Ok(EgressStreamResponse {
                status: self.status,
                headers: Default::default(),
                body: Box::pin(futures::stream::iter(vec![Ok(self.body.clone())])),
            })
        }
    }

    fn resolver_with_stub(status: u16, body: Vec<u8>) -> (Resolver, std::sync::Arc<StubEgress>) {
        let stub = std::sync::Arc::new(StubEgress {
            requests: Mutex::default(),
            status,
            body,
        });
        (
            Resolver {
                egress: stub.clone(),
                cache: Mutex::default(),
                breaker: Mutex::default(),
            },
            stub,
        )
    }

    #[tokio::test]
    async fn a_stored_value_opens_as_itself() {
        let body = SecretBody {
            value: Some("sk-1".into()),
            ..SecretBody::default()
        };
        let (plain, kind) = record(&body).unwrap();
        assert_eq!(plain, b"sk-1");
        assert_eq!(kind, SecretSource::Stored);
        assert_eq!(open(plain, kind, "g", "k").await.unwrap(), b"sk-1");
    }

    #[test]
    fn a_value_with_fields_is_sealed_as_the_document_drivers_read() {
        let sealed = |value: serde_json::Value| {
            let body: SecretBody = serde_json::from_value(serde_json::json!({ "value": value }))?;
            record(&body)
                .map(|(plain, _)| String::from_utf8(plain).unwrap())
                .map_err(serde::de::Error::custom)
        };
        let keys = serde_json::json!({ "access_key_id": "a", "secret_access_key": "b" });
        let document: Result<String, serde_json::Error> = sealed(keys.clone());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&document.unwrap()).unwrap(),
            keys
        );
        // The one field every simple driver has is the key itself.
        assert_eq!(sealed(serde_json::json!({ "api_key": "k" })).unwrap(), "k");
        assert!(sealed(serde_json::json!({})).is_err());
        assert!(sealed(serde_json::json!({ "port": 1 })).is_err());
    }

    #[tokio::test]
    async fn a_stored_value_that_looks_like_a_source_stays_opaque() {
        let plain = b"\0agentd-source\0not-json".to_vec();
        assert_eq!(
            open(plain.clone(), SecretSource::Stored, "g", "k")
                .await
                .unwrap(),
            plain
        );
    }

    #[tokio::test]
    async fn an_env_value_needs_the_install_to_allow_it() {
        let body = SecretBody {
            env: Some("AGENTD_TEST_SECRET_SOURCE".into()),
            ..SecretBody::default()
        };
        let (plain, kind) = record(&body).unwrap();
        assert_eq!(kind, SecretSource::Env);
        allow_env(false);
        let refused = open(plain.clone(), kind, "g", "k").await.unwrap_err();
        assert!(refused.to_string().contains("--env-secrets"), "{refused}");
        // SAFETY: the variable is this test's own.
        unsafe { std::env::set_var("AGENTD_TEST_SECRET_SOURCE", "from-env") };
        allow_env(true);
        assert_eq!(open(plain, kind, "g", "k").await.unwrap(), b"from-env");
        allow_env(false);
    }

    #[test]
    fn exactly_one_source() {
        let both = SecretBody {
            value: Some("a".into()),
            env: Some("B".into()),
            ..SecretBody::default()
        };
        assert!(record(&both).is_err());
        assert!(record(&SecretBody::default()).is_err());
    }

    #[test]
    fn a_secret_cannot_choose_the_resolver_url() {
        let parsed = serde_json::from_str::<Resolve>(r#"{"ref":"r","url":"http://127.0.0.1:9"}"#);
        assert!(parsed.is_err());
    }

    #[tokio::test]
    async fn source_details_must_match_the_authenticated_kind() {
        let plain = br#"{"source":"env","var":"SOME_KEY"}"#.to_vec();
        assert!(open(plain, SecretSource::Resolve, "g", "k").await.is_err());
    }

    #[tokio::test]
    async fn resolver_is_off_by_default() {
        allow_resolver(false);
        let plain = br#"{"source":"resolve","ref":"secret"}"#.to_vec();
        let error = open(plain, SecretSource::Resolve, "g", "k")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("--allow-secret-resolver"));
    }

    #[tokio::test]
    async fn resolver_token_does_not_follow_a_redirect() {
        let (resolver, stub) = resolver_with_stub(302, Vec::new());
        // SAFETY: this test owns the resolver token variable.
        unsafe { std::env::set_var("AGENTD_RESOLVER_TOKEN", "redirect-canary") };
        let resolve = Resolve {
            reference: "r".into(),
        };
        let result = resolver
            .call("https://resolver.example", &resolve, "g", "k")
            .await;
        // SAFETY: this test owns the resolver token variable.
        unsafe { std::env::remove_var("AGENTD_RESOLVER_TOKEN") };
        assert!(result.is_err());
        let requests = stub.requests.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].headers["authorization"],
            "Bearer redirect-canary"
        );
        assert!(requests[0].dns_pinning_required);
    }

    #[tokio::test]
    async fn resolver_refuses_private_and_metadata_addresses() {
        let mut resolver = Resolver::default();
        let resolve = Resolve {
            reference: "r".into(),
        };
        for url in ["http://127.0.0.1:9", "http://169.254.169.254"] {
            let error = resolver.call(url, &resolve, "g", "k").await.err().unwrap();
            assert!(error.to_string().contains("blocked"), "{url}: {error}");
        }
        resolver.egress = std::sync::Arc::new(
            everruns_core::host::DirectEgressService::new().with_dns_resolver(
                |_, port| async move {
                    Ok(vec![
                        (std::net::Ipv4Addr::new(169, 254, 169, 254), port).into(),
                    ])
                },
            ),
        );
        let error = resolver
            .call("https://resolver.example", &resolve, "g", "k")
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("blocked"), "{error}");
    }

    #[tokio::test]
    async fn resolver_cache_and_response_are_bounded() {
        let (resolver, stub) = resolver_with_stub(200, br#"{"value":"secret"}"#.to_vec());
        for index in 0..=CACHE_MAX {
            let resolve = Resolve {
                reference: format!("ref-{index}"),
            };
            assert_eq!(
                resolver
                    .get_at_url("https://resolver.example", &resolve, "g", "k")
                    .await
                    .unwrap(),
                b"secret"
            );
        }
        assert_eq!(resolver.cache.lock().len(), CACHE_MAX);
        assert_eq!(stub.requests.lock().len(), CACHE_MAX + 1);

        let (resolver, _) = resolver_with_stub(200, vec![b'x'; RESPONSE_MAX + 1]);
        let error = resolver
            .call(
                "https://resolver.example",
                &Resolve {
                    reference: "large".into(),
                },
                "g",
                "k",
            )
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("too large"), "{error}");
    }

    #[tokio::test]
    async fn a_failing_resolver_opens_the_breaker() {
        let resolve = Resolve {
            reference: "r".into(),
        };
        let resolver = Resolver::default();
        for _ in 0..BREAK_AFTER {
            let error = resolver
                .get_at_url("http://127.0.0.1:9", &resolve, "g", "k")
                .await
                .unwrap_err();
            assert!(!error.to_string().contains("failing"), "{error}");
        }
        let error = resolver
            .get_at_url("http://127.0.0.1:9", &resolve, "g", "k")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("failing"), "{error}");
    }
}
