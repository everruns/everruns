//! Builds server-sent event parsers that accept any bytes a server sends.

// Decision: this is the one place that builds a parser. `eventsource-stream`
// 0.2.3 panics when the first text it reads starts with a UTF-8 byte order mark
// (RUSTSEC-2026-0733), and a server controls that text. No release has the fix,
// so `event_stream` feeds the parser a comment line of its own first. The parser
// looks for a mark only in its first text, so nothing a server sends reaches the
// code that panics. The one mark the format allows is removed here instead.
//
// The exception in `deny.toml` rests on this. `clippy.toml` rejects any other
// constructor call, and `scripts/test-nonworkspace-advisories.sh` checks who
// depends on the parser. Drop all of it once a fixed release exists.

use bytes::Bytes;
use eventsource_stream::{EventStream, Eventsource};
use futures::{Stream, StreamExt, future, stream};

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// The events of a server-sent event stream.
#[allow(clippy::disallowed_methods)] // The comment line goes in first.
pub fn event_stream<B: Into<Bytes>, E>(
    body: impl Stream<Item = Result<B, E>>,
) -> EventStream<impl Stream<Item = Result<Bytes, E>>> {
    stream::iter([Ok(Bytes::from_static(b":\n"))])
        .chain(skip_byte_order_mark(body))
        .eventsource()
}

/// `body` without a leading UTF-8 byte order mark, also when chunks split it.
fn skip_byte_order_mark<B: Into<Bytes>, E>(
    body: impl Stream<Item = Result<B, E>>,
) -> impl Stream<Item = Result<Bytes, E>> {
    // The first bytes, until they tell whether they are a mark.
    let mut start = Some(Vec::new());
    body.map(Some)
        .chain(stream::iter([None]))
        .filter_map(move |chunk| {
            future::ready(match (chunk, start.take()) {
                (Some(Ok(bytes)), Some(mut held)) => {
                    held.extend_from_slice(&bytes.into());
                    if held.len() < BYTE_ORDER_MARK.len() && BYTE_ORDER_MARK.starts_with(&held) {
                        start = Some(held);
                        None
                    } else {
                        let mut bytes = Bytes::from(held);
                        if bytes.starts_with(BYTE_ORDER_MARK) {
                            bytes = bytes.slice(BYTE_ORDER_MARK.len()..);
                        }
                        Some(Ok(bytes))
                    }
                }
                (Some(Err(error)), held) => {
                    start = held;
                    Some(Err(error))
                }
                (chunk, None) => chunk.map(|chunk| chunk.map(Into::into)),
                (None, Some(held)) => (!held.is_empty()).then(|| Ok(held.into())),
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn events(chunks: &[&'static [u8]]) -> Vec<String> {
        let body = stream::iter(chunks.to_vec())
            .map(|chunk| Ok::<_, std::io::Error>(Bytes::from_static(chunk)));
        event_stream(body)
            .map(|event| event.unwrap().data)
            .collect()
            .await
    }

    #[tokio::test]
    async fn a_leading_byte_order_mark_is_skipped_wherever_chunks_split_it() {
        for chunks in [
            &[b"data: a\n\ndata: b\n\n".as_slice()] as &[&[u8]],
            &[b"\xEF\xBB\xBFdata: a\n\ndata: b\n\n"],
            &[b"\xEF\xBB\xBF", b"data: a\n\ndata: b\n\n"],
            &[b"\xEF", b"", b"\xBB", b"\xBFdata: a\n\n", b"data: b\n\n"],
            &[b"", b"da", b"ta: a\n\ndata: b\n\n"],
        ] {
            assert_eq!(events(chunks).await, ["a", "b"], "{chunks:?}");
        }
    }

    #[tokio::test]
    async fn only_the_start_of_the_stream_is_changed() {
        assert_eq!(
            events(&[b"data: a\n\n", b"data: \xEF\xBB\xBFb\n\n"]).await,
            ["a", "\u{feff}b"]
        );
    }

    /// Only the first mark belongs to the format. The parser itself panics on
    /// the second, so this covers what the advisory is about.
    #[tokio::test]
    async fn repeated_byte_order_marks_never_reach_the_code_that_panics() {
        const MARKS: &[u8] = b"\xEF\xBB\xBF\xEF\xBB\xBF\xEF\xBB\xBFdata: a\n\ndata: b\n\n";
        for (marks, expected) in [(1, vec!["a", "b"]), (2, vec!["b"]), (3, vec!["b"])] {
            let body = &MARKS[(3 - marks) * 3..];
            for split in 0..=body.len() {
                let (start, rest) = body.split_at(split);
                assert_eq!(events(&[start, rest]).await, expected, "{marks} at {split}");
            }
        }
    }
}
