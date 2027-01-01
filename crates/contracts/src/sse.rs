//! Reads server-sent events (`text/event-stream`) from a response body.
//!
//! [`event_stream`] turns a stream of byte chunks into a stream of events.
//! [`SseParser`] is the same parser without the async part, for a reader that
//! drives its own body.
//!
//! ```
//! use everruns_contracts::sse::event_stream;
//! use futures::StreamExt;
//!
//! # futures::executor::block_on(async {
//! let body = futures::stream::iter([
//!     Ok::<_, std::io::Error>("event: greeting\ndata: hel"),
//!     Ok("lo\n\n"),
//! ]);
//! let event = event_stream(body).next().await.unwrap().unwrap();
//! assert_eq!((event.event.as_str(), event.data.as_str()), ("greeting", "hello"));
//! # });
//! ```

// Decision: our own parser instead of `eventsource-stream`. A server controls
// every byte, and that crate panicked on some of them (RUSTSEC-2026-0733), had
// no bound on what it buffered, and copied the rest of a chunk for every line
// and rescanned a long line for every chunk, so its cost grew with the square
// of the size. It has had no release with a fix.
//
// The rules are those of the HTML specification, with one difference: text that
// is not UTF-8 is an error instead of replacement characters, because a
// replaced character inside a model's JSON would pass as its output.
//
// `everruns-sdk` keeps a copy, since it takes no `everruns-*` dependencies.

use std::fmt;
use std::pin::Pin;
use std::str::Utf8Error;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::{Buf, Bytes};
use futures::Stream;

/// The default cap on what one event may hold in memory. Generous, because
/// generated images arrive as base64 inside a single event.
pub const DEFAULT_MAX_EVENT_BYTES: usize = 128 * 1024 * 1024;

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// One server-sent event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event` field, or `message` when the server sent none.
    pub event: String,
    /// The `data` lines, joined by newlines.
    pub data: String,
    /// The last `id` the server sent, on this event or an earlier one.
    pub id: String,
    /// The reconnection delay this event asked for.
    pub retry: Option<Duration>,
}

/// Why a body is not a readable event stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SseParseError {
    /// A line is not UTF-8.
    Utf8(Utf8Error),
    /// One event grew past the size cap.
    TooLarge {
        /// The cap, in bytes.
        limit: usize,
    },
}

impl fmt::Display for SseParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utf8(error) => write!(f, "the event stream is not UTF-8: {error}"),
            Self::TooLarge { limit } => write!(f, "one event exceeded the {limit}-byte limit"),
        }
    }
}

impl std::error::Error for SseParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Utf8(error) => Some(error),
            Self::TooLarge { .. } => None,
        }
    }
}

/// Why an event stream failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SseError<E> {
    /// The body failed.
    Transport(E),
    /// The body arrived, but is not a readable event stream.
    Parse(SseParseError),
}

impl<E: fmt::Display> fmt::Display for SseError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => write!(f, "Transport error: {error}"),
            Self::Parse(error) => write!(f, "Parse error: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for SseError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::Parse(error) => Some(error),
        }
    }
}

/// Splits bytes into server-sent events.
///
/// [`push`](Self::push) a chunk, then call [`next_event`](Self::next_event)
/// until it returns `None`. Chunks may split a line, a line ending or a
/// character anywhere. After an error the parser has nothing useful to add.
#[derive(Debug)]
pub struct SseParser {
    /// Bytes not looked at yet.
    unread: Bytes,
    /// The start of a line whose end has not arrived.
    line: Vec<u8>,
    /// The last line ended with `\r`, so a `\n` that follows belongs to it.
    after_cr: bool,
    /// No line was read yet, so the next one may start with a byte order mark.
    at_start: bool,
    event: String,
    data: Option<String>,
    id: String,
    retry: Option<Duration>,
    limit: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_EVENT_BYTES)
    }
}

impl SseParser {
    /// A parser that refuses an event larger than `limit` bytes.
    pub fn new(limit: usize) -> Self {
        Self {
            unread: Bytes::new(),
            line: Vec::new(),
            after_cr: false,
            at_start: true,
            event: String::new(),
            data: None,
            id: String::new(),
            retry: None,
            limit,
        }
    }

    /// Adds the next bytes of the body.
    pub fn push(&mut self, chunk: impl Into<Bytes>) {
        let chunk = chunk.into();
        self.unread = if self.unread.is_empty() {
            chunk
        } else {
            [&self.unread[..], &chunk].concat().into()
        };
    }

    /// The next complete event, or `None` until more bytes are pushed.
    pub fn next_event(&mut self) -> Result<Option<SseEvent>, SseParseError> {
        loop {
            if self.after_cr && !self.unread.is_empty() {
                self.after_cr = false;
                if self.unread[0] == b'\n' {
                    self.unread.advance(1);
                }
            }
            let end = self.unread.iter().position(|b| matches!(b, b'\n' | b'\r'));
            let part = self.unread.split_to(end.unwrap_or(self.unread.len()));
            self.check_size(part.len())?;
            if end.is_none() {
                self.line.extend_from_slice(&part);
                return Ok(None);
            }
            self.after_cr = self.unread.get_u8() == b'\r';

            let event = if self.line.is_empty() {
                self.read_line(&part)?
            } else {
                let mut line = std::mem::take(&mut self.line);
                line.extend_from_slice(&part);
                self.read_line(&line)?
            };
            if event.is_some() {
                return Ok(event);
            }
        }
    }

    /// The body ended: what is left, read as if its closing line endings had
    /// arrived. The specification discards such an event, since it may be cut
    /// short; only a protocol that detects that itself should use it.
    pub fn finish(&mut self) -> Result<Option<SseEvent>, SseParseError> {
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() {
            self.read_line(&line)?;
        }
        Ok(self.dispatch())
    }

    fn check_size(&self, more: usize) -> Result<(), SseParseError> {
        let held = self.data.as_ref().map_or(0, String::len) + self.line.len();
        if held + more > self.limit {
            return Err(SseParseError::TooLarge { limit: self.limit });
        }
        Ok(())
    }

    /// Applies one line without its ending. An empty line completes an event.
    fn read_line(&mut self, mut line: &[u8]) -> Result<Option<SseEvent>, SseParseError> {
        if std::mem::take(&mut self.at_start) {
            line = line.strip_prefix(BYTE_ORDER_MARK).unwrap_or(line);
        }
        if line.is_empty() {
            return Ok(self.dispatch());
        }
        let line = std::str::from_utf8(line).map_err(SseParseError::Utf8)?;
        // A comment starts with the colon, so its field name is empty.
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            "event" => value.clone_into(&mut self.event),
            "id" if !value.contains('\0') => value.clone_into(&mut self.id),
            "retry" if value.bytes().all(|b| b.is_ascii_digit()) => {
                if let Ok(millis) = value.parse() {
                    self.retry = Some(Duration::from_millis(millis));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    /// The event read so far. One without a `data` line is not an event.
    fn dispatch(&mut self) -> Option<SseEvent> {
        let mut event = std::mem::take(&mut self.event);
        let retry = self.retry.take();
        let data = self.data.take()?;
        if event.is_empty() {
            event.push_str("message");
        }
        Some(SseEvent {
            event,
            data,
            id: self.id.clone(),
            retry,
        })
    }
}

/// The events of a server-sent event stream, with the default size cap.
///
/// The stream ends after its first error. An event the body leaves unfinished
/// is dropped, as the specification asks.
pub fn event_stream<S>(body: S) -> SseEvents<S> {
    SseEvents {
        body,
        parser: SseParser::default(),
        done: false,
    }
}

/// The stream [`event_stream`] returns.
#[derive(Debug)]
pub struct SseEvents<S> {
    body: S,
    parser: SseParser,
    done: bool,
}

impl<S, B, E> Stream for SseEvents<S>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: Into<Bytes>,
{
    type Item = Result<SseEvent, SseError<E>>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }
        let end = loop {
            match this.parser.next_event() {
                Ok(Some(event)) => return Poll::Ready(Some(Ok(event))),
                Ok(None) => {}
                Err(error) => break Some(SseError::Parse(error)),
            }
            match std::task::ready!(Pin::new(&mut this.body).poll_next(cx)) {
                Some(Ok(chunk)) => this.parser.push(chunk),
                Some(Err(error)) => break Some(SseError::Transport(error)),
                // Garbage without a line ending is still reported.
                None => break this.parser.finish().err().map(SseError::Parse),
            }
        };
        this.done = true;
        Poll::Ready(end.map(Err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc;
    use futures::{FutureExt, StreamExt, stream};

    type Item = Result<SseEvent, SseError<&'static str>>;

    async fn items(chunks: Vec<Result<Vec<u8>, &'static str>>) -> Vec<Item> {
        event_stream(stream::iter(chunks)).collect().await
    }

    /// The events of `body`, which must not depend on how it is split.
    async fn events(body: impl AsRef<[u8]>) -> Vec<SseEvent> {
        let body = body.as_ref();
        let whole = items(vec![Ok(body.to_vec())]).await;
        for split in 0..=body.len() {
            let (start, rest) = body.split_at(split);
            let halves = items(vec![Ok(start.to_vec()), Ok(vec![]), Ok(rest.to_vec())]).await;
            assert_eq!(halves, whole, "split at {split}");
        }
        let bytes = items(body.iter().map(|b| Ok(vec![*b])).collect()).await;
        assert_eq!(bytes, whole, "byte by byte");
        whole.into_iter().map(Result::unwrap).collect()
    }

    async fn data(body: impl AsRef<[u8]>) -> Vec<String> {
        events(body).await.into_iter().map(|e| e.data).collect()
    }

    fn event(event: &str, data: &str, id: &str) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
            id: id.into(),
            retry: None,
        }
    }

    #[tokio::test]
    async fn the_examples_of_the_specification() {
        assert_eq!(
            data("data: This is the first message.\n\ndata: This is the second message, it\ndata: has two lines.\n\n").await,
            ["This is the first message.", "This is the second message, it\nhas two lines."]
        );
        assert_eq!(
            events("event: add\ndata: 73857293\n\nevent: remove\ndata: 2153\n\n").await,
            [event("add", "73857293", ""), event("remove", "2153", "")]
        );
        assert_eq!(
            data("data: YHOO\ndata: +2\ndata: 10\n\n").await,
            ["YHOO\n+2\n10"]
        );
        assert_eq!(
            events(": test stream\n\ndata: first event\nid: 1\n\ndata:second event\nid\n\ndata:  third event\n\n").await,
            [
                event("message", "first event", "1"),
                event("message", "second event", ""),
                event("message", " third event", ""),
            ]
        );
        assert_eq!(data("data\n\ndata\ndata\n\ndata:").await, ["", "\n"]);
        assert_eq!(data("data:test\n\ndata: test\n\n").await, ["test", "test"]);
    }

    #[tokio::test]
    async fn every_line_ending_works_wherever_chunks_split_it() {
        for end in ["\n", "\r\n", "\r"] {
            let body = format!("data: a{end}data: b{end}{end}data: c{end}{end}");
            assert_eq!(data(body).await, ["a\nb", "c"], "{end:?}");
        }
        assert_eq!(
            data("data: a\r\n\ndata: b\r\rdata: c\n\r\n").await,
            ["a", "b", "c"]
        );
    }

    #[tokio::test]
    async fn an_event_is_ready_as_soon_as_its_line_ends() {
        let mut parser = SseParser::default();
        for body in ["data: a\n\n", "data: a\r\r", "\ndata: a\r\n\r"] {
            parser.push(body);
            assert_eq!(parser.next_event().unwrap().unwrap().data, "a", "{body:?}");
            assert_eq!(parser.next_event(), Ok(None));
        }
    }

    #[tokio::test]
    async fn an_id_lasts_until_the_next_one_and_other_fields_do_not() {
        let body = "id: 7\nevent: x\nretry: 250\ndata: a\n\ndata: b\n\nid: 8\0\ndata: c\n\n";
        let events = events(body).await;
        assert_eq!(events[0].retry, Some(Duration::from_millis(250)));
        assert_eq!(
            events[1..],
            [event("message", "b", "7"), event("message", "c", "7")]
        );
        assert_eq!(events[0].event, "x");
    }

    #[tokio::test]
    async fn fields_it_does_not_know_and_events_without_data_are_skipped() {
        assert_eq!(
            events("event: ping\n\nid: 3\n\nfoo: bar\nData: no\n data: no\nretry: +5\nretry:\ndata: a:b\n\n").await,
            [event("message", "a:b", "3")]
        );
    }

    #[tokio::test]
    async fn one_leading_byte_order_mark_is_skipped() {
        const MARK: &str = "\u{feff}";
        assert_eq!(
            data(format!("{MARK}data: a\n\ndata: b\n\n")).await,
            ["a", "b"]
        );
        // The second mark belongs to the field name.
        assert_eq!(
            data(format!("{MARK}{MARK}data: a\n\ndata: b\n\n")).await,
            ["b"]
        );
        assert_eq!(data(format!("data: a\n\n{MARK}data: b\n\n")).await, ["a"]);
        assert_eq!(
            data(format!("data: {MARK}a\n\n")).await,
            [format!("{MARK}a")]
        );
        assert_eq!(data(format!("{MARK}\ndata: a\n\n")).await, ["a"]);
    }

    #[tokio::test]
    async fn characters_split_across_chunks_stay_whole() {
        assert_eq!(data("data: їжак 🦔\n\n").await, ["їжак 🦔"]);
    }

    #[tokio::test]
    async fn text_that_is_not_utf8_is_an_error_and_the_last_item() {
        for body in [
            b"data: a\n\ndata: \xFF\n\ndata: b\n\n".as_slice(),
            b"data: a\n\n\xFF\xFE",
            // Cut inside a character.
            b"data: a\n\ndata: \xF0\x9F",
        ] {
            let items = items(vec![Ok(body.to_vec())]).await;
            assert_eq!(items.len(), 2, "{body:?}");
            assert_eq!(items[0].as_ref().unwrap().data, "a");
            assert!(matches!(
                items[1],
                Err(SseError::Parse(SseParseError::Utf8(_)))
            ));
        }
    }

    #[tokio::test]
    async fn an_unfinished_event_is_dropped_unless_asked_for() {
        assert_eq!(data("data: a\n\ndata: cut").await, ["a"]);
        assert_eq!(data("data: a\n\ndata: cut\n").await, ["a"]);
        for body in ["data: tail", "data: tail\r", "data: tail\n"] {
            let mut parser = SseParser::default();
            parser.push(body);
            assert_eq!(parser.next_event(), Ok(None));
            assert_eq!(parser.finish().unwrap().unwrap().data, "tail");
            assert_eq!(parser.finish(), Ok(None));
        }
    }

    #[tokio::test]
    async fn a_transport_error_comes_after_the_events_before_it_and_ends_the_stream() {
        let items = items(vec![
            Ok(b"data: a\n\ndata: b\n\nda".to_vec()),
            Err("reset"),
            Ok(b"ta: c\n\n".to_vec()),
        ])
        .await;
        assert_eq!(
            items,
            [
                Ok(event("message", "a", "")),
                Ok(event("message", "b", "")),
                Err(SseError::Transport("reset")),
            ]
        );
    }

    #[test]
    fn an_event_cannot_grow_past_the_limit() {
        let too_large = Some(SseParseError::TooLarge { limit: 16 });
        // One line in one chunk, one line over many, and many lines.
        let chunks: [&[&str]; 3] = [
            &["data: 0123456789abcdef\n\n"],
            &["data: 01234567", "89", "abcdef"],
            &[
                "data: 0123\n",
                "data: 4567\n",
                "data: 89ab\n",
                "data: cdef\n",
            ],
        ];
        for chunks in chunks {
            let mut parser = SseParser::new(16);
            let error = chunks.iter().find_map(|chunk| {
                parser.push(*chunk);
                parser.next_event().err()
            });
            assert_eq!(error, too_large, "{chunks:?}");
        }
        // The limit is for one event, not for the stream.
        let mut parser = SseParser::new(16);
        for _ in 0..100 {
            parser.push("data: 01234567\n\n");
            assert!(parser.next_event().unwrap().is_some());
        }
    }

    /// Cases of the browsers' own suite, web-platform-tests `eventsource/format-*`.
    #[tokio::test]
    async fn the_browser_conformance_cases() {
        let long = "x".repeat(2048);
        let comments =
            format!("data:1\r:\0\n:\r\ndata:2\n:{long}\rdata:3\n:data:fail\r:{long}\ndata:4\n\n");
        let cases: [(&str, &[&str]); 12] = [
            (
                "\u{feff}data:1\n\n\u{feff}data:2\n\ndata:3\n\n",
                &["1", "3"],
            ),
            (
                "\u{feff}\u{feff}data:1\n\ndata:2\n\ndata:3\n\n",
                &["2", "3"],
            ),
            (&comments, &["1\n2\n3\n4"]),
            ("retry:1000\ndata:test1\n\nid:test\ndata:test2", &["test1"]),
            ("data:\n\ndata\ndata\n\ndata:test\n\n", &["", "\n", "test"]),
            (
                "data:\0\ndata:  2\rData:1\ndata\0:2\ndata:1\r\0data:4\nda-ta:3\rdata_5\ndata:3\rdata:\r\n data:32\ndata:4\n\n",
                &["\0\n 2\n1\n3\n\n4"],
            ),
            ("data:\ttest\rdata: \ndata:test\n\n", &["\ttest\n\ntest"]),
            ("data:test\r\ndata\ndata:test\r\n\r\n", &["test\n\ntest"]),
            ("data:\0\n\n\n\n", &["\0"]),
            (
                "data:test\n data\ndata\nfoobar:xxx\njustsometext\n:thisisacommentyay\ndata:test\n\n",
                &["test\n\ntest"],
            ),
            ("data:ok…\n\n", &["ok…"]),
            ("event\n\n\r\r\n:\n\n", &[]),
        ];
        for (body, expected) in cases {
            assert_eq!(data(body).await, expected, "{body:?}");
        }
        let names = events("event:test\ndata:x\n\ndata:x\n\nevent: \ndata:x\n\n").await;
        let names: Vec<_> = names.into_iter().map(|e| e.event).collect();
        assert_eq!(names, ["test", "message", "message"]);
    }

    /// A model's first words must not wait for its next ones.
    #[tokio::test]
    async fn an_event_is_delivered_while_the_body_is_still_open() {
        let (body, chunks) = mpsc::unbounded::<Result<&'static str, &'static str>>();
        let mut events = event_stream(chunks);
        body.unbounded_send(Ok("data: a\n\ndata: b")).unwrap();
        assert_eq!(events.next().await.unwrap().unwrap().data, "a");
        assert!(events.next().now_or_never().is_none(), "b is not complete");

        // A chunk that arrives later wakes the reader.
        let reader = tokio::spawn(async move { (events.next().await, events.next().await) });
        tokio::task::yield_now().await;
        body.unbounded_send(Ok("\n\n")).unwrap();
        drop(body);
        let (event, end) = reader.await.unwrap();
        assert_eq!(event.unwrap().unwrap().data, "b");
        assert!(end.is_none());
    }

    #[tokio::test]
    async fn a_body_is_not_read_again_after_it_ended_or_failed() {
        for last in [None, Some(Err("reset")), Some(Ok("\u{0}data\n"))] {
            let mut reads = 0;
            let fails = last.is_some_and(|last| last.is_err());
            let body = stream::poll_fn(|_| {
                reads += 1;
                assert!(reads <= 2, "read after the end");
                Poll::Ready(if reads == 1 { last } else { None })
            });
            let mut events = event_stream(body);
            assert_eq!(events.next().await.is_some(), fails);
            for _ in 0..3 {
                assert!(events.next().await.is_none());
            }
        }
    }

    /// An image arrives as one line of many megabytes in small chunks. Work that
    /// grows with the square of its size would take minutes here, not a moment.
    #[test]
    fn a_large_event_costs_no_more_than_its_size() {
        const SIZE: usize = 8 * 1024 * 1024;
        let started = std::time::Instant::now();
        let mut parser = SseParser::default();
        parser.push("data: ");
        let chunk = Bytes::from(vec![b'x'; 64]);
        for _ in 0..SIZE / chunk.len() {
            parser.push(chunk.clone());
            assert_eq!(parser.next_event(), Ok(None));
        }
        parser.push("\n\n");
        assert_eq!(parser.next_event().unwrap().unwrap().data.len(), SIZE);

        // The same for many small events in one chunk.
        parser.push("data: x\n\n".repeat(200_000));
        for _ in 0..200_000 {
            assert!(parser.next_event().unwrap().is_some());
        }
        let took = started.elapsed();
        assert!(took.as_secs() < 20, "took {took:?}");
    }

    #[test]
    fn an_event_may_be_exactly_as_large_as_the_limit() {
        // The line counts with its field name while it is being read.
        let mut parser = SseParser::new(10);
        parser.push("data: 0123\n\n");
        assert_eq!(parser.next_event().unwrap().unwrap().data, "0123");
        parser.push("data: 01234\n\n");
        assert_eq!(
            parser.next_event(),
            Err(SseParseError::TooLarge { limit: 10 })
        );
        assert_eq!(DEFAULT_MAX_EVENT_BYTES, 134_217_728);
    }

    #[test]
    fn errors_say_what_went_wrong_and_keep_their_cause() {
        use std::error::Error;
        let mut parser = SseParser::default();
        parser.push(&b"data: \xFF\n"[..]);
        let utf8 = parser.next_event().unwrap_err();
        assert!(utf8.source().is_some_and(|cause| cause.is::<Utf8Error>()));
        let parse = SseError::<std::io::Error>::Parse(utf8);
        assert!(
            parse
                .to_string()
                .starts_with("Parse error: the event stream is not UTF-8: ")
        );
        assert!(
            parse
                .source()
                .is_some_and(|cause| cause.is::<SseParseError>())
        );

        let large = SseParseError::TooLarge { limit: 5 };
        assert_eq!(large.to_string(), "one event exceeded the 5-byte limit");
        assert!(large.source().is_none());

        let transport = SseError::Transport(std::io::Error::other("reset"));
        assert_eq!(transport.to_string(), "Transport error: reset");
        assert!(
            transport
                .source()
                .is_some_and(|cause| cause.is::<std::io::Error>())
        );
    }

    /// Any bytes at all: no panic, and the same result however they arrive.
    #[tokio::test]
    async fn arbitrary_bytes_never_panic_and_never_depend_on_chunks() {
        const PIECES: [&[u8]; 14] = [
            b"\n",
            b"\r",
            b"\r\n",
            b":",
            b" ",
            b"data",
            b"data: x",
            b"id: 1",
            b"event: e",
            b"retry: 9",
            b"\0",
            b"\xEF\xBB\xBF",
            b"\xF0\x9F",
            b"\xEF",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % below
        };
        for _ in 0..5_000 {
            let body: Vec<u8> = (0..random(24))
                .flat_map(|_| PIECES[random(PIECES.len())])
                .copied()
                .collect();
            let whole = items(vec![Ok(body.clone())]).await;
            let mut chunks = Vec::new();
            let mut rest = body.as_slice();
            while !rest.is_empty() {
                let (chunk, tail) = rest.split_at(1 + random(rest.len()));
                chunks.push(Ok(chunk.to_vec()));
                rest = tail;
            }
            assert_eq!(items(chunks).await, whole, "{body:?}");
        }
    }
}
