// AWS default credential chain (feature `default-credentials`).
//
// Decisions:
// - Opt-in only. Server and worker paths build Bedrock from org-scoped stored
//   keys (`BedrockAuth::from_config`) and must never fall back to ambient AWS
//   credentials; `from_driver_config` and the credential schema are unchanged.
//   Standalone hosts (a serve app on Amazon Bedrock AgentCore Runtime, an ECS
//   task, an EC2 box with an instance profile) opt in to run on the role the
//   platform already gives them.
// - aws-config builds the chain asynchronously, but provider assembly here is
//   sync. `CachedChain` defers `DefaultCredentialsChain::build()` to the
//   first credential request (always inside the async request path) and
//   keeps it in a `OnceCell`, so the constructor stays sync and does no I/O.
//   It caches the credentials and refreshes them five minutes before expiry.
// - Region: explicit, else `AWS_REGION`, else `AWS_DEFAULT_REGION`, else
//   us-east-1, matching the static-key path's default. Region is not a secret,
//   so reading it here does not cross the provider credential contract.

use std::time::{Duration, SystemTime};

use aws_config::default_provider::credentials::DefaultCredentialsChain;
use aws_credential_types::Credentials;
use aws_credential_types::provider::ProvideCredentials;
use everruns_contracts::error::{AgentLoopError, Result};
use tokio::sync::{Mutex, OnceCell};

use crate::bedrock::credential::DEFAULT_REGION;

/// Refresh temporary credentials this long before they expire.
const REFRESH_MARGIN: Duration = Duration::from_secs(300);

/// The AWS default credential chain, built on first use and cached until its
/// credentials are close to expiry. The chain itself does not cache: without
/// this every request would query IMDS, SSO or the container endpoint.
#[derive(Debug)]
pub(crate) struct CachedChain {
    region: String,
    chain: OnceCell<DefaultCredentialsChain>,
    cached: Mutex<Option<Credentials>>,
}

impl CachedChain {
    pub(crate) fn new(region: String) -> Self {
        Self {
            region,
            chain: OnceCell::new(),
            cached: Mutex::new(None),
        }
    }

    pub(crate) async fn credentials(&self) -> Result<Credentials> {
        let mut cached = self.cached.lock().await;
        if let Some(credentials) = cached.as_ref()
            && credentials
                .expiry()
                .is_none_or(|expiry| expiry > SystemTime::now() + REFRESH_MARGIN)
        {
            return Ok(credentials.clone());
        }
        let chain = self
            .chain
            .get_or_init(|| {
                DefaultCredentialsChain::builder()
                    .region(aws_config::Region::new(self.region.clone()))
                    .build()
            })
            .await;
        let credentials = chain.provide_credentials().await.map_err(|error| {
            AgentLoopError::llm(format!(
                "Bedrock could not load AWS credentials from the default chain: {}",
                aws_smithy_types::error::display::DisplayErrorContext(&error)
            ))
        })?;
        *cached = Some(credentials.clone());
        Ok(credentials)
    }
}

pub(crate) fn resolve_region<F>(explicit: Option<String>, lookup: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let non_empty = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
    non_empty(explicit)
        .or_else(|| non_empty(lookup("AWS_REGION")))
        .or_else(|| non_empty(lookup("AWS_DEFAULT_REGION")))
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// Build a Bedrock runtime client whose credentials come from the AWS default
/// chain. No I/O happens until the first request.
#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn explicit_region_wins_over_the_environment() {
        let region = resolve_region(
            Some("eu-central-1".into()),
            lookup(&[("AWS_REGION", "us-west-2")]),
        );
        assert_eq!(region, "eu-central-1");
    }

    #[test]
    fn environment_region_order_is_aws_region_then_default_region() {
        let both = lookup(&[
            ("AWS_REGION", "us-west-2"),
            ("AWS_DEFAULT_REGION", "eu-west-1"),
        ]);
        assert_eq!(resolve_region(None, both), "us-west-2");
        let fallback = lookup(&[("AWS_DEFAULT_REGION", "eu-west-1")]);
        assert_eq!(resolve_region(None, fallback), "eu-west-1");
    }

    #[test]
    fn empty_values_fall_through_to_us_east_1() {
        let empty = lookup(&[("AWS_REGION", ""), ("AWS_DEFAULT_REGION", " ")]);
        assert_eq!(resolve_region(Some(String::new()), empty), "us-east-1");
        assert_eq!(resolve_region(None, lookup(&[])), "us-east-1");
    }
}
