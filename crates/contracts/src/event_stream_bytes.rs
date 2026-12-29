//! Bytes of a server-sent event stream, made safe for the parser.
//!
//! Decision: `eventsource-stream` 0.2.3 panics on a stream that starts with a
//! UTF-8 byte order mark (RUSTSEC-2026-0733), which the event stream format
//! allows and a server controls. No release has the fix, so every stream goes
//! through [`skip_byte_order_mark`] before `eventsource()`. That is what the
//! exception in `deny.toml` rests on; drop both once a fixed release exists.

use bytes::Bytes;
use futures::{Stream, StreamExt, future, stream};

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// `body` without a leading UTF-8 byte order mark, also when chunks split it.
pub fn skip_byte_order_mark<B: Into<Bytes>, E>(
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
    use eventsource_stream::Eventsource;

    async fn events(chunks: &[&'static [u8]]) -> Vec<String> {
        let body = stream::iter(chunks.to_vec())
            .map(|chunk| Ok::<_, std::io::Error>(Bytes::from_static(chunk)));
        skip_byte_order_mark(body)
            .eventsource()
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
}
