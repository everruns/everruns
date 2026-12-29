//! The one way to parse a server-sent event stream.
//!
//! `eventsource-stream` panics when a stream starts with a UTF-8 byte order
//! mark (RUSTSEC-2026-0733), which the event stream format allows, so whoever
//! controls a response body could crash the task that reads it. No release has
//! the fix. [`events`] removes leading marks first, and `clippy.toml` rejects
//! calling the parser directly; the exception in `deny.toml` rests on both.

use bytes::Bytes;
use eventsource_stream::{EventStream, Eventsource};
use futures::{Stream, StreamExt, future};

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// Parse the events of a response body.
///
/// ```
/// use bytes::Bytes;
/// use everruns_contracts::sse;
/// use futures::{StreamExt, stream};
///
/// # futures::executor::block_on(async {
/// let body = stream::iter([Ok::<_, String>(Bytes::from("\u{feff}data: hello\n\n"))]);
/// let event = sse::events(body).next().await.unwrap().unwrap();
/// assert_eq!(event.data, "hello");
/// # });
/// ```
pub fn events<S, B, E>(body: S) -> EventStream<impl Stream<Item = Result<Bytes, E>>>
where
    S: Stream<Item = Result<B, E>>,
    B: Into<Bytes>,
{
    // The bytes seen so far, while they could still be the start of a mark:
    // a chunk may end inside one. `None` once the content has started.
    let mut head = Some(Vec::new());
    let body = body.filter_map(move |chunk| {
        future::ready(match chunk {
            Ok(chunk) => without_leading_marks(&mut head, chunk.into()).map(Ok),
            Err(error) => Some(Err(error)),
        })
    });
    #[expect(clippy::disallowed_methods)] // The leading marks are gone.
    body.eventsource()
}

fn without_leading_marks(head: &mut Option<Vec<u8>>, chunk: Bytes) -> Option<Bytes> {
    let Some(seen) = head else {
        return Some(chunk);
    };
    seen.extend_from_slice(&chunk);
    let mut rest = seen.as_slice();
    // All of them, not one: the parser would panic on the second.
    while let Some(after) = rest.strip_prefix(BYTE_ORDER_MARK) {
        rest = after;
    }
    if BYTE_ORDER_MARK.starts_with(rest) {
        *seen = rest.to_vec();
        return None;
    }
    let content = Bytes::copy_from_slice(rest);
    *head = None;
    Some(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{executor::block_on, stream};

    fn data(chunks: &[&[u8]]) -> Vec<String> {
        let chunks: Vec<_> = chunks
            .iter()
            .map(|chunk| Ok::<_, String>(Bytes::copy_from_slice(chunk)))
            .collect();
        block_on(
            events(stream::iter(chunks))
                .map(|event| event.unwrap().data)
                .collect(),
        )
    }

    #[test]
    fn a_leading_byte_order_mark_is_dropped_wherever_chunks_split() {
        let body = "\u{feff}data: hi\n\n".as_bytes();
        assert_eq!(data(&[body]), ["hi"]);
        for at in 0..body.len() {
            assert_eq!(data(&[&body[..at], &body[at..]]), ["hi"], "split at {at}");
        }
        let bytes: Vec<&[u8]> = body.chunks(1).collect();
        assert_eq!(data(&bytes), ["hi"]);
        assert_eq!(data(&["\u{feff}\u{feff}data: hi\n\n".as_bytes()]), ["hi"]);
    }

    #[test]
    fn everything_else_passes_through() {
        assert_eq!(data(&[b"data: a\n\n", b"data: b\n\n"]), ["a", "b"]);
        // A mark after the start is content.
        assert_eq!(data(&["data: \u{feff}x\n\n".as_bytes()]), ["\u{feff}x"]);
        assert!(data(&["\u{feff}".as_bytes()]).is_empty());
        assert!(data(&[]).is_empty());
        let failed = stream::iter([Err::<Bytes, _>("reset")]);
        assert!(block_on(events(failed).next()).unwrap().is_err());
    }
}
