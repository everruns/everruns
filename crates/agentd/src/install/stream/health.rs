//! Explicit v1 population references for oversized Health records. Ordinary
//! Health records retain their original shape; callers opt in to references.
use super::*;
use crate::store::feed_replay::{FeedItem, HealthArchiveRef};

const REFERENCE_TYPE: &str = "HealthPopulationReferenceV1";
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PopulationReference {
    pub source: String,
    pub incarnation: u64,
    pub index: u64,
    pub ordinal: u32,
    pub org_count: u64,
    pub orgs_sha256: String,
    pub part_orgs: usize,
    pub population_url: String,
}
impl PopulationReference {
    fn of(source: &str, incarnation: u64, reference: &HealthArchiveRef) -> Self {
        let row = &reference.header;
        Self {
            source: source.into(),
            incarnation,
            index: row.index,
            ordinal: row.ordinal,
            org_count: reference.org_count,
            orgs_sha256: reference.orgs_sha256.clone(),
            part_orgs: crate::dp::HEALTH_PART_ORGS,
            population_url: format!(
                "/v1/stream/health-population?source={source}&incarnation={incarnation}&index={}&ordinal={}&sha256={}&part=0",
                row.index, row.ordinal, reference.orgs_sha256
            ),
        }
    }
}

pub(super) fn project(
    item: FeedItem,
    source: &str,
    incarnation: u64,
    references: bool,
) -> Result<(FeedRecord, Option<PopulationReference>), ApiError> {
    match item {
        FeedItem::Record(record) => Ok((record, None)),
        FeedItem::Health(reference) if references => {
            let population = PopulationReference::of(source, incarnation, &reference);
            Ok((reference.header, Some(population)))
        }
        FeedItem::Health(reference) => Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Health population at {source}/{incarnation}/{}/{} exceeds the inline stream budget; retry with health=references-v1 and follow its authenticated population_url",
                reference.header.index, reference.header.ordinal
            ),
        )),
    }
}

// The distinct outer type prevents an empty-orgs Health header from pretending
// to be a complete population. Never serialize an ordinary Health with omitted
// orgs while advancing its cursor.
impl Serialize for StreamRecord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = serde_json::to_value(&self.record).map_err(serde::ser::Error::custom)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| serde::ser::Error::custom("feed record is not an object"))?;
        fields.insert("shard".into(), self.shard.clone().into());
        fields.insert("incarnation".into(), self.incarnation.into());
        fields.insert("namespace".into(), self.namespace.clone().into());
        if let Some(events) = &self.events {
            fields.insert(
                "events".into(),
                serde_json::to_value(events).map_err(serde::ser::Error::custom)?,
            );
        }
        if let Some(population) = &self.population {
            fields.insert("type".into(), REFERENCE_TYPE.into());
            fields.remove("orgs");
            fields.insert(
                "population".into(),
                serde_json::to_value(population).map_err(serde::ser::Error::custom)?,
            );
        }
        value.serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for StreamRecord {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            shard: String,
            incarnation: u64,
            namespace: String,
            #[serde(flatten)]
            record: FeedRecord,
            #[serde(default)]
            events: Option<Vec<Value>>,
            #[serde(default)]
            population: Option<PopulationReference>,
        }
        let mut value = Value::deserialize(decoder)?;
        let reference = value["type"] == REFERENCE_TYPE;
        if reference {
            value["type"] = "Health".into();
            value["orgs"] = Value::Array(Vec::new());
        }
        let wire: Wire = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        if reference != wire.population.is_some() {
            return Err(serde::de::Error::custom(
                "Health reference tag and population descriptor disagree",
            ));
        }
        if let Some(population) = &wire.population
            && (population.source != wire.shard
                || population.incarnation != wire.incarnation
                || population.index != wire.record.index
                || population.ordinal != wire.record.ordinal)
        {
            return Err(serde::de::Error::custom(
                "Health population descriptor names another primary record",
            ));
        }
        Ok(StreamRecord {
            shard: wire.shard,
            incarnation: wire.incarnation,
            namespace: wire.namespace,
            record: wire.record,
            events: wire.events,
            population: wire.population,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PopulationQuery {
    source: String,
    incarnation: u64,
    index: u64,
    ordinal: u32,
    sha256: String,
    #[serde(default)]
    part: u32,
}
#[derive(Debug, Serialize)]
pub(super) struct PopulationPage {
    #[serde(rename = "type")]
    kind: &'static str,
    source: String,
    incarnation: u64,
    index: u64,
    ordinal: u32,
    org_count: u64,
    orgs_sha256: String,
    part_index: u32,
    part_orgs_sha256: String,
    orgs: Vec<crate::dp::OrgHealth>,
    next_part: Option<u32>,
}

pub(super) async fn population(
    State(gateway): State<Arc<Gateway>>,
    Query(query): Query<PopulationQuery>,
    store: Store,
) -> Result<Json<PopulationPage>, ApiError> {
    // Mounted only on the install router and protected by its existing API-key,
    // mTLS or admin-JWT middleware. Never accept a caller-selected store/path.
    if gateway.install().is_none() {
        return Err((StatusCode::NOT_FOUND, "no install stream".into()));
    }
    let shard = query
        .source
        .strip_prefix("shard-")
        .and_then(|id| id.parse::<u32>().ok());
    if shard.is_none_or(|id| format!("shard-{id}") != query.source)
        || query.incarnation == 0
        || query.sha256.len() != 64
        || !query.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "invalid health population identity".into(),
        ));
    }
    if trimmed(&store, &query.source, query.incarnation)
        .await
        .is_some_and(|through| query.index < through)
    {
        return Err((
            StatusCode::GONE,
            "health population reference is older than the retained archive".into(),
        ));
    }
    let after = match query.ordinal.checked_sub(1) {
        Some(ordinal) => Some((query.index, ordinal)),
        None => query.index.checked_sub(1).map(|index| (index, u32::MAX)),
    };
    let Some(item) = store
        .feed_page(&query.source, query.incarnation, after, 1)
        .await
        .map_err(unavailable)?
        .pop()
    else {
        return Err((
            StatusCode::NOT_FOUND,
            "health population archive is unavailable".into(),
        ));
    };
    let FeedItem::Health(reference) = item else {
        return Err((
            StatusCode::NOT_FOUND,
            "this record has no external health population".into(),
        ));
    };
    if reference.header.index != query.index
        || reference.header.ordinal != query.ordinal
        || reference.orgs_sha256 != query.sha256
    {
        return Err((
            StatusCode::CONFLICT,
            "health population reference does not match the archived record".into(),
        ));
    }
    let count = reference.org_count;
    let parts = count.div_ceil(crate::dp::HEALTH_PART_ORGS as u64);
    if u64::from(query.part) >= parts {
        return Err((
            StatusCode::BAD_REQUEST,
            "health population part is out of range".into(),
        ));
    }
    let root = reference.orgs_sha256.clone();
    let mut stream = store.stream_health_parts(reference).await;
    use futures::StreamExt as _;
    while let Some(part) = stream.next().await {
        let part = part.map_err(unavailable)?;
        if part.part_index < query.part {
            continue;
        }
        if part.part_index != query.part {
            return Err(unavailable("health population parts are not contiguous"));
        }
        let reply = PopulationPage {
            kind: "HealthPopulationPageV1",
            source: query.source,
            incarnation: query.incarnation,
            index: query.index,
            ordinal: query.ordinal,
            org_count: count,
            orgs_sha256: root,
            part_index: part.part_index,
            part_orgs_sha256: part.orgs_sha256,
            orgs: part.orgs,
            next_part: if part.final_part {
                None
            } else {
                part.part_index.checked_add(1)
            },
        };
        return tokio::task::spawn_blocking(move || {
            if crate::payload::encoded_len(&reply) > crate::dp::FEED_INGEST_MAX_BYTES {
                return Err(unavailable("health population page exceeds its byte limit"));
            }
            Ok(Json(reply))
        })
        .await
        .map_err(unavailable)?;
    }
    Err(unavailable(
        "health population archive ended before its requested part",
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt as _;

    #[tokio::test]
    async fn health_references_require_opt_in_and_use_one_primary_cursor() {
        let store = Store::open("memory://").unwrap();
        let original = crate::store::feed_replay::tests::health_row(25_000);
        store.put_feed("shard-0", 1, &[original]).await.unwrap();
        let sources = vec!["shard-0".into()];
        let cursor = Cursor::default();
        let error = read(&store, &sources, &cursor, &Filter::default(), 500)
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(error.1.contains("health=references-v1"));
        assert!(
            cursor.0.is_empty(),
            "default refusal advanced the caller cursor"
        );
        let (records, next) = read_mode(
            &store,
            &sources,
            &cursor,
            &Filter::default(),
            500,
            true,
            &Tails::default(),
        )
        .await
        .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(next.0["shard-0"], (1, 100, 9));
        let value = serde_json::to_value(&records[0]).unwrap();
        assert_eq!(value["type"], REFERENCE_TYPE);
        assert!(
            value.get("orgs").is_none(),
            "reference masqueraded as empty Health"
        );
        assert_eq!(value["population"]["org_count"], 25_000);
        assert_eq!(value["population"]["source"], "shard-0");
        assert_eq!(value["population"]["ordinal"], 9);
        let restored: StreamRecord = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(restored).unwrap(), value);
        assert!(
            read_mode(
                &store,
                &sources,
                &next,
                &Filter::default(),
                500,
                true,
                &Tails::default()
            )
            .await
            .unwrap()
            .0
            .is_empty()
        );
    }

    #[tokio::test]
    async fn authenticated_population_pages_preserve_identity_and_reject_bad_scope_or_digest() {
        let store = Store::open("memory://").unwrap();
        store
            .put_feed(
                "shard-0",
                1,
                &[crate::store::feed_replay::tests::health_row(25_000)],
            )
            .await
            .unwrap();
        let (records, _) = read_mode(
            &store,
            &["shard-0".into()],
            &Cursor::default(),
            &Filter::default(),
            1,
            true,
            &Tails::default(),
        )
        .await
        .unwrap();
        let descriptor = records[0].population.clone().unwrap();
        let url = descriptor.population_url.clone();
        assert!(!url.contains("token") && !url.contains("secret"));
        let gateway = Gateway::new(crate::cluster::TopologySource::File(
            std::path::PathBuf::from("/unused-population-test-topology"),
        ));
        let auth = crate::install_auth::Auth::default()
            .with_keys("test:0123456789abcdef0123456789")
            .unwrap();
        gateway.set_install(crate::install::Install::new(
            crate::install::INSTALL,
            everruns_contracts::dataplane_seal::random_key(),
            Some(store.clone()),
            auth.clone(),
        ));
        let app = routes(store)
            .with_state(gateway)
            .layer(axum::middleware::from_fn_with_state(
                auth,
                crate::install_auth::check,
            ));
        let request = |uri: &str, authorized: bool| {
            let mut request = Request::builder().uri(uri);
            if authorized {
                request = request.header("authorization", "Bearer 0123456789abcdef0123456789");
            }
            request.body(Body::empty()).unwrap()
        };
        assert_eq!(
            app.clone()
                .oneshot(request(&url, false))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = app.clone().oneshot(request(&url, true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let value: Value = serde_json::from_slice(
            &to_bytes(response.into_body(), crate::dp::FEED_INGEST_MAX_BYTES)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(value["type"], "HealthPopulationPageV1");
        assert_eq!(
            value["orgs"].as_array().unwrap().len(),
            crate::dp::HEALTH_PART_ORGS
        );
        assert_eq!(value["orgs"][0]["sessions"], 0);
        assert_eq!(value["index"], 100);
        assert_eq!(value["ordinal"], 9);
        assert_eq!(value["orgs_sha256"], descriptor.orgs_sha256);
        assert_eq!(value["next_part"], 1);
        let second = url.replace("&part=0", "&part=1");
        let response = app.clone().oneshot(request(&second, true)).await.unwrap();
        let value: Value = serde_json::from_slice(
            &to_bytes(response.into_body(), crate::dp::FEED_INGEST_MAX_BYTES)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(value["orgs"][0]["sessions"], crate::dp::HEALTH_PART_ORGS);
        let invalid = url.replace("source=shard-0", "source=shard-0%2F..%2Fother-install");
        assert_eq!(
            app.clone()
                .oneshot(request(&invalid, true))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        let wrong = url.replace(&descriptor.orgs_sha256, &"0".repeat(64));
        assert_eq!(
            app.oneshot(request(&wrong, true)).await.unwrap().status(),
            StatusCode::CONFLICT
        );
    }

    #[tokio::test]
    async fn normal_health_serialization_has_no_reference_or_changed_record_shape() {
        let store = Store::open("memory://").unwrap();
        let original = crate::store::feed_replay::tests::health_row(2);
        store
            .put_feed("shard-0", 1, std::slice::from_ref(&original))
            .await
            .unwrap();
        let (records, _) = read(
            &store,
            &["shard-0".into()],
            &Cursor::default(),
            &Filter::default(),
            1,
        )
        .await
        .unwrap();
        let value = serde_json::to_value(&records[0]).unwrap();
        assert_eq!(value["type"], "Health");
        assert_eq!(value["orgs"].as_array().unwrap().len(), 2);
        assert!(value.get("population").is_none());
        assert_eq!(records[0].record, original);
    }
}

#[cfg(test)]
mod sse_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt as _;

    // The timeout bounds polling for a terminal event. Decoding the 25k-org
    // fixture on blocking workers should not consume that polling budget.
    #[tokio::test(start_paused = true)]
    async fn an_oversized_health_after_sse_headers_sends_actionable_error_without_cursor_advance() {
        let store = Store::open("memory://").unwrap();
        let first = FeedRecord {
            index: 1,
            ordinal: 0,
            org_id: "".into(),
            at_unix_ms: 1,
            labels: Default::default(),
            record: crate::dp::Record::ConfigApplied { version: 1 },
        };
        store.put_feed("shard-0", 1, &[first]).await.unwrap();
        store
            .put_feed(
                "shard-0",
                1,
                &[crate::store::feed_replay::tests::health_row(25_000)],
            )
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let topology = directory.path().join("topology.json");
        std::fs::write(&topology, br#"{"shards":{"0":{}}}"#).unwrap();
        let gateway = Gateway::new(crate::cluster::TopologySource::File(topology));
        gateway.set_install(crate::install::Install::new(
            crate::install::INSTALL,
            everruns_contracts::dataplane_seal::random_key(),
            Some(store.clone()),
            crate::install_auth::Auth::open(),
        ));
        let app = routes(store).with_state(gateway);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v1/stream?limit=1")
                    .header("accept", "text/event-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = tokio::time::timeout(
            Duration::from_secs(10),
            to_bytes(response.into_body(), 8 << 10),
        )
        .await
        .unwrap()
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("health_population_reference_required"));
        assert!(text.contains("health=references-v1"));
        assert_eq!(
            text.lines().filter(|line| line.starts_with("id:")).count(),
            1
        );
        assert!(
            text.lines()
                .any(|line| line == "event: error" || line == "event:error")
        );
    }
}
