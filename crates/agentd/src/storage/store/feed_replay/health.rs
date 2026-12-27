//! Health populations retain one logical feed position while their bounded
//! leaves travel separately. No invented primary ordinal or truncated Health.
use super::*;
use crate::dp::{HEALTH_PART_ORGS, HealthOrgDigest, HealthPopulationDigest, OrgHealth};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::pin::Pin;
use std::task::{Context, Poll};

const INLINE_ORGS_BYTES: usize = 3 << 20;
const ORG_BYTES: usize = 8 << 10;

#[derive(Debug, Clone)]
pub enum FeedItem {
    Record(FeedRecord),
    Health(HealthArchiveRef),
}
impl FeedItem {
    pub fn header(&self) -> &FeedRecord {
        match self {
            Self::Record(row) => row,
            Self::Health(reference) => &reference.header,
        }
    }
    pub fn position(&self) -> Position {
        let row = self.header();
        (row.index, row.ordinal)
    }
    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Record(row) => crate::payload::encoded_len(row),
            Self::Health(reference) => crate::payload::encoded_len(&reference.header) + 2048,
        }
    }
}
impl PartialEq for FeedItem {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Record(a), Self::Record(b)) => a == b,
            (Self::Health(a), Self::Health(b)) => {
                a.header == b.header && a.org_count == b.org_count && a.orgs_sha256 == b.orgs_sha256
            }
            _ => false,
        }
    }
}
#[derive(Debug, Clone)]
pub struct HealthArchiveRef {
    pub header: FeedRecord,
    pub org_count: u64,
    /// Root of fixed1024-org v1 part digests, not a raw JSON hash.
    pub orgs_sha256: String,
    pub(super) archive: Archive,
    pub(super) record_number: usize,
}
impl HealthArchiveRef {
    /// Only an exact single-row archive can be sent unchanged as the previous
    /// control plane's original feed-array body. A replay reference into a
    /// multi-row archive must never resend unrelated records through this API.
    pub(crate) fn archive_meta(&self) -> anyhow::Result<&object_store::ObjectMeta> {
        let position = (self.header.index, self.header.ordinal);
        anyhow::ensure!(
            self.record_number == 0
                && self.archive.first == position
                && self.archive.last == position,
            "original Health transport requires an exact single-row archive"
        );
        Ok(&self.archive.meta)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthPopulationPart {
    pub part_index: u32,
    pub orgs: Vec<OrgHealth>,
    pub orgs_sha256: String,
    pub final_part: bool,
}

pub struct HealthPartStream {
    receiver: tokio::sync::mpsc::Receiver<anyhow::Result<HealthPopulationPart>>,
    task: tokio::task::JoinHandle<()>,
}
impl futures::Stream for HealthPartStream {
    type Item = anyhow::Result<HealthPopulationPart>;
    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver.poll_recv(context)
    }
}
impl Drop for HealthPartStream {
    fn drop(&mut self) {
        self.task.abort();
        self.receiver.close();
    }
}

impl Store {
    pub async fn stream_health_parts(&self, reference: HealthArchiveRef) -> HealthPartStream {
        let (sender, receiver) = tokio::sync::mpsc::channel(2);
        let store = self.clone();
        let task = tokio::spawn(async move {
            let result = store
                .read_feed_archive(
                    reference.archive.clone(),
                    Prefix::default(),
                    None,
                    PAGE_RECORDS,
                    None,
                    Some((reference, sender.clone())),
                )
                .await;
            if let Err(error) = result {
                let _ = sender.send(Err(error)).await;
            }
        });
        HealthPartStream { receiver, task }
    }
}

pub(super) struct Emission {
    reference: HealthArchiveRef,
    sender: tokio::sync::mpsc::Sender<anyhow::Result<HealthPopulationPart>>,
    buffer: Vec<OrgHealth>,
    index: u32,
    validated: bool,
}
impl Emission {
    pub(super) fn new(
        reference: HealthArchiveRef,
        sender: tokio::sync::mpsc::Sender<anyhow::Result<HealthPopulationPart>>,
    ) -> Self {
        Self {
            reference,
            sender,
            buffer: Vec::new(),
            index: 0,
            validated: false,
        }
    }
    pub(super) fn selects(&self, record: usize) -> bool {
        self.reference.record_number == record
    }
    fn flush(&mut self, final_part: bool) -> anyhow::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let mut digest = HealthOrgDigest::new();
        for org in &self.buffer {
            digest.push(org);
        }
        let orgs = std::mem::take(&mut self.buffer);
        self.sender
            .blocking_send(Ok(HealthPopulationPart {
                part_index: self.index,
                orgs,
                orgs_sha256: digest.finish(),
                final_part,
            }))
            .map_err(|_| anyhow::anyhow!("health population reader stopped"))?;
        self.index = self
            .index
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("too many health population parts"))?;
        Ok(())
    }
    fn push(&mut self, org: OrgHealth) -> anyhow::Result<()> {
        // Hold one full part until another row proves it is not final. The
        // final part is released only after the complete archive validates.
        if self.buffer.len() == HEALTH_PART_ORGS {
            self.flush(false)?;
        }
        self.buffer.push(org);
        Ok(())
    }
    pub(super) fn validate(
        &mut self,
        header: &FeedRecord,
        population: &Population,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            header == &self.reference.header
                && population.count == self.reference.org_count
                && population.digest == self.reference.orgs_sha256,
            "health population changed from its archived reference"
        );
        self.validated = true;
        Ok(())
    }
    pub(super) fn finish(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.validated,
            "health population archive no longer holds its referenced record"
        );
        self.flush(true)
    }
}

pub(super) type Output = Rc<RefCell<Emission>>;
pub(super) struct DecodedRow {
    pub record: FeedRecord,
    pub population: Option<Population>,
}
pub(super) struct Population {
    pub count: u64,
    pub digest: String,
    pub inline: Option<Vec<OrgHealth>>,
    valid: bool,
}
pub(super) struct RowSeed {
    pub context: Rc<RefCell<RowContext>>,
    pub remaining: Rc<Cell<usize>>,
    pub output: Option<Output>,
}
impl<'de> DeserializeSeed<'de> for RowSeed {
    type Value = DecodedRow;
    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<DecodedRow, D::Error> {
        decoder.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for RowSeed {
    type Value = DecodedRow;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a feed record object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<DecodedRow, A::Error> {
        let mut fields = serde_json::Map::new();
        let mut population = None;
        let mut tentative = None;
        while let Some(key) = object.next_key::<String>()? {
            if fields.contains_key(&key) {
                return Err(serde::de::Error::custom("duplicate feed record field"));
            }
            if key == "orgs"
                && self
                    .context
                    .borrow()
                    .kind
                    .as_deref()
                    .is_none_or(|kind| kind == "Health")
            {
                let known_health = self.context.borrow().kind.as_deref() == Some("Health");
                let budget = self.remaining.get();
                let parsed = object.next_value_seed(PopulationSeed {
                    remaining: self.remaining.clone(),
                    output: self.output.clone(),
                    keep_raw: !known_health,
                })?;
                self.remaining.set(budget);
                population = Some(parsed.population);
                tentative = parsed.raw;
                fields.insert(key, serde_json::Value::Array(Vec::new()));
                continue;
            }
            let value = object.next_value::<serde_json::Value>()?;
            match key.as_str() {
                "index" => self.context.borrow_mut().index = value.as_u64(),
                "ordinal" => self.context.borrow_mut().ordinal = value.as_u64(),
                "type" => {
                    self.context.borrow_mut().kind = value
                        .as_str()
                        .filter(|kind| {
                            kind.len() <= 64
                                && kind
                                    .bytes()
                                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                        })
                        .map(str::to_owned)
                }
                _ => {}
            }
            fields.insert(key, value);
        }
        if self.context.borrow().kind.as_deref() != Some("Health") && population.is_some() {
            let raw = tentative.ok_or_else(|| {
                serde::de::Error::custom("non-Health record exceeds its inline population limit")
            })?;
            fields.insert("orgs".into(), serde_json::Value::Array(raw));
            population = None;
        }
        if self.context.borrow().kind.as_deref() == Some("Health")
            && population
                .as_ref()
                .is_some_and(|population| !population.valid)
        {
            return Err(serde::de::Error::custom(
                "invalid or oversized Health population entry",
            ));
        }
        let record: FeedRecord = serde_json::from_value(serde_json::Value::Object(fields))
            .map_err(serde::de::Error::custom)?;
        Ok(DecodedRow { record, population })
    }
}

struct PopulationSeed {
    remaining: Rc<Cell<usize>>,
    output: Option<Output>,
    keep_raw: bool,
}
struct ParsedPopulation {
    population: Population,
    raw: Option<Vec<serde_json::Value>>,
}
impl<'de> DeserializeSeed<'de> for PopulationSeed {
    type Value = ParsedPopulation;
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        decoder: D,
    ) -> Result<ParsedPopulation, D::Error> {
        decoder.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for PopulationSeed {
    type Value = ParsedPopulation;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a health org population array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<ParsedPopulation, A::Error> {
        let mut digest = HealthPopulationDigest::new();
        let mut count = 0u64;
        let mut bytes = 2usize;
        let mut inline = self.output.is_none().then(Vec::new);
        let mut raw = self.keep_raw.then(Vec::new);
        let mut raw_bytes = 2usize;
        let mut valid = true;
        loop {
            // The record-header budget excludes this streamed array. Each
            // individual leaf still has a hard encoded parse budget.
            self.remaining.set(if self.keep_raw {
                RECORD_BYTES
            } else {
                ORG_BYTES
            });
            let Some(value) = rows.next_element::<serde_json::Value>()? else {
                break;
            };
            let org = serde_json::from_value::<OrgHealth>(value.clone());
            count = count
                .checked_add(1)
                .ok_or_else(|| serde::de::Error::custom("health population count overflow"))?;
            match org {
                Ok(org) if crate::payload::encoded_len(&org) <= ORG_BYTES => {
                    let size = crate::payload::encoded_len(&org) + usize::from(count > 1);
                    digest.push(&org);
                    if let Some(output) = &self.output {
                        output
                            .borrow_mut()
                            .push(org.clone())
                            .map_err(serde::de::Error::custom)?;
                    }
                    bytes = bytes.saturating_add(size);
                    if bytes > INLINE_ORGS_BYTES {
                        inline = None;
                    }
                    if let Some(inline) = &mut inline {
                        inline.push(org);
                    }
                }
                _ if self.keep_raw && self.output.is_none() => {
                    valid = false;
                    inline = None;
                }
                _ => {
                    return Err(serde::de::Error::custom(
                        "invalid or oversized Health population entry",
                    ));
                }
            }
            raw_bytes = raw_bytes
                .saturating_add(crate::payload::encoded_len(&value) + usize::from(count > 1));
            if raw_bytes > RECORD_BYTES {
                raw = None;
            }
            if let Some(raw) = &mut raw {
                raw.push(value);
            }
        }
        Ok(ParsedPopulation {
            population: Population {
                count,
                digest: digest.finish(),
                inline,
                valid,
            },
            raw,
        })
    }
}
