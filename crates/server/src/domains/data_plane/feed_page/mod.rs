//! Large event pages are spooled, then decoded one row at a time. A single
//! oversized canonical event is part of the existing contract, not a 4 MiB
//! memory promise; concurrency, deadlines and disk admission bound the work.
use everruns_contracts::dataplane::{
    SESSION_EVENTS_MAX_BYTES, SESSION_EVENTS_MAX_ROWS, SessionEventPage, SessionEventRow,
};
use serde::Deserializer;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

static READS: LazyLock<Arc<tokio::sync::Semaphore>> =
    LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(2)));
const DEADLINE: Duration = Duration::from_secs(10);

pub(super) async fn read(response: reqwest::Response) -> anyhow::Result<Value> {
    read_with_slots(response, READS.clone()).await
}

async fn read_with_slots(
    response: reqwest::Response,
    slots: Arc<tokio::sync::Semaphore>,
) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    tokio::time::timeout_at(deadline, read_inner(response, slots))
        .await
        .map_err(|_| anyhow::anyhow!("feed event page exceeded its spool/decode deadline"))?
}

async fn read_inner(
    response: reqwest::Response,
    slots: Arc<tokio::sync::Semaphore>,
) -> anyhow::Result<Value> {
    let slot = slots.acquire_owned().await?;
    let body_length = response.content_length();
    let declared_length = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .map(|value| value.to_str()?.parse::<u64>().map_err(anyhow::Error::from))
        .transpose()?;
    anyhow::ensure!(
        declared_length.is_none_or(|declared| body_length.is_none_or(|body| declared == body)),
        "feed page content length mismatch"
    );
    let length = body_length.or(declared_length);
    let max_row = response
        .headers()
        .get("x-everruns-feed-max-row-bytes")
        .map(|value| value.to_str()?.parse::<u64>().map_err(anyhow::Error::from))
        .transpose()?;
    let (temporary, slot) = tokio::task::spawn_blocking(move || {
        let slot = slot;
        let file = match std::env::var_os("CP_FEED_SPOOL_DIR") {
            Some(dir) => tempfile::tempfile_in(dir)?,
            None => tempfile::tempfile()?,
        };
        if let Some(length) = length {
            reserve(&file, length)?;
        }
        Ok::<_, io::Error>((file, slot))
    })
    .await??;
    let mut file = tokio::fs::File::from_std(temporary);
    copy_body(response, &mut file, length).await?;
    let mut file = file.into_std().await;
    // The blocking task owns its slot and unlinked tempfile even after the
    // async attempt times out or is cancelled. Neither work nor files escape
    // the two-read bound, and every exit drops the temporary inode.
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        file.seek(SeekFrom::Start(0))?;
        let page = decode(file, max_row)?;
        Ok(serde_json::to_value(page)?)
    })
    .await?
}

async fn copy_body(
    mut response: reqwest::Response,
    file: &mut (impl tokio::io::AsyncWrite + Unpin),
    length: Option<u64>,
) -> anyhow::Result<()> {
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await? {
        received = received
            .checked_add(u64::try_from(chunk.len())?)
            .ok_or_else(|| anyhow::anyhow!("feed response length overflow"))?;
        anyhow::ensure!(
            length.is_none_or(|length| received <= length),
            "feed page exceeded its declared content length"
        );
        file.write_all(&chunk).await?;
    }
    anyhow::ensure!(
        length.is_none_or(|length| received == length),
        "feed page content length mismatch"
    );
    file.flush().await?;
    Ok(())
}

/// Reserve declared response bytes before reading the network body. ENOSPC is
/// retryable resource pressure, not a protocol event-size ceiling. The inode is
/// unlinked and is removed on every error/cancellation path.
fn reserve(file: &std::fs::File, length: u64) -> io::Result<()> {
    #[cfg(not(target_os = "linux"))]
    let _ = (file, length);
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let length = i64::try_from(length).map_err(io::Error::other)?;
        if length > 0 {
            // SAFETY: the borrowed file owns this descriptor throughout this
            // synchronous call; offset/length are valid nonnegative off_t.
            let result = unsafe { libc::posix_fallocate(file.as_raw_fd(), 0, length) };
            if result != 0 && !matches!(result, libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL) {
                return Err(io::Error::from_raw_os_error(result));
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Count(u64);
impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len() as u64);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn size(row: &SessionEventRow) -> Result<u64, serde_json::Error> {
    let mut size = Count::default();
    serde_json::to_writer(&mut size, row)?;
    Ok(size.0)
}

struct Rows {
    max_row: Option<u64>,
}
impl<'de> DeserializeSeed<'de> for Rows {
    type Value = Vec<SessionEventRow>;
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_seq(self)
    }
}
struct RefuseExtra;
impl<'de> DeserializeSeed<'de> for RefuseExtra {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, _: D) -> Result<(), D::Error> {
        Err(de::Error::custom(
            "feed event page exceeds its row/byte shape",
        ))
    }
}
impl<'de> Visitor<'de> for Rows {
    type Value = Vec<SessionEventRow>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a row/byte-bounded event page")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut rows = Vec::new();
        let mut bytes = 0u64;
        loop {
            // An oversized first event can only travel alone. Refuse another
            // value before allocating/decoding that second payload.
            if rows.len() == SESSION_EVENTS_MAX_ROWS || bytes > SESSION_EVENTS_MAX_BYTES as u64 {
                let _ = seq.next_element_seed(RefuseExtra)?;
                break;
            }
            let Some(row) = seq.next_element::<SessionEventRow>()? else {
                break;
            };
            let size = size(&row).map_err(de::Error::custom)?;
            if self.max_row.is_some_and(|maximum| size > maximum) {
                return Err(de::Error::custom(
                    "feed event exceeds its immutable manifest size bound",
                ));
            }
            if !rows.is_empty() && size > (SESSION_EVENTS_MAX_BYTES as u64).saturating_sub(bytes) {
                return Err(de::Error::custom("feed event page exceeds its byte shape"));
            }
            bytes = bytes.saturating_add(size);
            rows.push(row);
        }
        Ok(rows)
    }
}
struct Page {
    max_row: Option<u64>,
}
impl<'de> DeserializeSeed<'de> for Page {
    type Value = SessionEventPage;
    fn deserialize<D: Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
        de.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Page {
    type Value = SessionEventPage;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("an event page or legacy row array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        let events = Rows {
            max_row: self.max_row,
        }
        .visit_seq(seq)?;
        let more = !events.is_empty();
        Ok(SessionEventPage { events, more })
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut events = None;
        let mut more = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "events" => {
                    if events.is_some() {
                        return Err(de::Error::duplicate_field("events"));
                    }
                    events = Some(map.next_value_seed(Rows {
                        max_row: self.max_row,
                    })?);
                }
                "more" => {
                    if more.is_some() {
                        return Err(de::Error::duplicate_field("more"));
                    }
                    more = Some(map.next_value::<bool>()?);
                }
                _ => {
                    map.next_value::<de::IgnoredAny>()?;
                }
            }
        }
        Ok(SessionEventPage {
            events: events.ok_or_else(|| de::Error::missing_field("events"))?,
            more: more.unwrap_or(false),
        })
    }
}
fn decode(reader: impl Read, max_row: Option<u64>) -> anyhow::Result<SessionEventPage> {
    let mut decoder = serde_json::Deserializer::from_reader(std::io::BufReader::new(reader));
    let page = Page { max_row }.deserialize(&mut decoder)?;
    decoder.end()?;
    Ok(page)
}

#[cfg(test)]
mod tests_file;
