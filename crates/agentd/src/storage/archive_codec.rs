//! Reader-first archive transport. The sealed local snapshot stays unchanged.
//! A zstd frame encloses its exact bytes, with a declared decoded length and
//! frame checksum. Existing snapshot seal/protocol validation remains required.
use std::io::{self, BufRead, Read, Write};

const PREFIX: &[u8] = b"AGENTD-ARCHIVE-";
const MAGIC: &[u8] = b"AGENTD-ARCHIVE-ZSTD-V1\n";
const BUFFER: usize = 64 << 10;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid archive transport")
}

fn copy_bounded<R: Read, W: Write>(mut input: R, output: &mut W, limit: u64) -> io::Result<u64> {
    let mut buf = [0; BUFFER];
    let mut count = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            return Ok(count);
        }
        count = count.checked_add(n as u64).ok_or_else(invalid)?;
        if count > limit {
            return Err(invalid());
        }
        output.write_all(&buf[..n])?;
    }
}

type Input<R> = std::io::Chain<std::io::Cursor<Vec<u8>>, R>;
enum Transport<R: BufRead> {
    Plain(Input<R>),
    Zstd(zstd::stream::read::Decoder<'static, Input<R>>),
}

/// A bounded transport reader. EOF is success only after the frame checksum,
/// declared decoded length and underlying EOF have all been verified.
pub(crate) struct Reader<R: BufRead> {
    inner: Transport<R>,
    expected: Option<u64>,
    limit: u64,
    count: u64,
    complete: bool,
}
impl<R: BufRead> Reader<R> {
    pub(crate) fn new(mut input: R, max_decoded: u64) -> io::Result<Self> {
        let mut prefix = Vec::with_capacity(MAGIC.len());
        for _ in 0..MAGIC.len() {
            let mut byte = [0];
            if input.read(&mut byte)? == 0 {
                break;
            }
            prefix.push(byte[0]);
        }
        let (inner, expected, limit) = if !prefix.starts_with(PREFIX) {
            (
                Transport::Plain(std::io::Cursor::new(prefix).chain(input)),
                None,
                max_decoded,
            )
        } else {
            if prefix != MAGIC {
                return Err(invalid());
            }
            let mut len = [0; 8];
            input.read_exact(&mut len)?;
            let expected = u64::from_le_bytes(len);
            if expected > max_decoded {
                return Err(invalid());
            }
            let mut frame_header = vec![0; 5];
            input.read_exact(&mut frame_header)?;
            if frame_header[..4] != [0x28, 0xb5, 0x2f, 0xfd] || frame_header[4] & 4 == 0 {
                return Err(invalid());
            }
            let mut decoder = zstd::stream::read::Decoder::with_buffer(
                std::io::Cursor::new(frame_header).chain(input),
            )?
            .single_frame();
            decoder.window_log_max(23)?;
            (Transport::Zstd(decoder), Some(expected), expected)
        };
        Ok(Self {
            inner,
            expected,
            limit,
            count: 0,
            complete: false,
        })
    }
    fn next(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Transport::Plain(input) => input.read(bytes),
            Transport::Zstd(input) => input.read(bytes),
        }
    }
    fn finish(&mut self) -> io::Result<()> {
        if self.expected.is_some_and(|expected| expected != self.count) {
            return Err(invalid());
        }
        if let Transport::Zstd(input) = &mut self.inner
            && !input.get_mut().fill_buf()?.is_empty()
        {
            return Err(invalid());
        }
        self.complete = true;
        Ok(())
    }
}
impl<R: BufRead> Read for Reader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() || self.complete {
            return Ok(0);
        }
        let available = self.limit - self.count;
        if available == 0 {
            if self.next(&mut [0])? != 0 {
                return Err(invalid());
            }
            self.finish()?;
            return Ok(0);
        }
        let take = bytes
            .len()
            .min(usize::try_from(available).unwrap_or(usize::MAX));
        let count = self.next(&mut bytes[..take])?;
        self.count += count as u64;
        if count == 0 {
            self.finish()?;
        }
        Ok(count)
    }
}

/// Compatibility byte API. Real state recovery deserializes from Reader instead.
pub(crate) fn decode<R: BufRead, W: Write>(
    input: R,
    output: &mut W,
    max_decoded: u64,
) -> io::Result<u64> {
    copy_bounded(Reader::new(input, max_decoded)?, output, max_decoded)
}

// Writer rollout is deliberately unavailable until real state/PITR and mixed
// reader recovery qualification passes. Tests exercise the candidate encoder.
#[cfg(test)]
pub(crate) fn encode<R: Read, W: Write>(
    mut input: R,
    output: &mut W,
    decoded_len: u64,
) -> io::Result<()> {
    output.write_all(MAGIC)?;
    output.write_all(&decoded_len.to_le_bytes())?;
    let mut encoder = zstd::stream::write::Encoder::new(output, 3)?;
    encoder.include_checksum(true)?;
    encoder.set_pledged_src_size(Some(decoded_len))?;
    let count = copy_bounded(&mut input, &mut encoder, decoded_len)?;
    if count != decoded_len {
        return Err(invalid());
    }
    encoder.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};
    #[test]
    fn legacy_and_compressed_transport_preserve_exact_sealed_bytes() {
        let bytes = b"{\"legacy_metadata\":true}\n{\"sessions\":{},\"protocol\":6}";
        let mut packed = Vec::new();
        encode(&bytes[..], &mut packed, bytes.len() as u64).unwrap();
        for input in [&bytes[..], &packed[..]] {
            let mut out = Vec::new();
            assert_eq!(
                decode(
                    BufReader::with_capacity(1, Cursor::new(input)),
                    &mut out,
                    4096
                )
                .unwrap(),
                bytes.len() as u64
            );
            assert_eq!(out, bytes);
        }
    }
    #[test]
    fn corrupt_truncated_trailing_unknown_and_oversize_are_rejected() {
        let bytes = vec![b'x'; 200_000];
        let mut packed = Vec::new();
        encode(&bytes[..], &mut packed, bytes.len() as u64).unwrap();
        let mut corrupt = packed.clone();
        let end = corrupt.len() - 1;
        corrupt[end] ^= 1;
        let mut trailing = packed.clone();
        trailing.extend_from_slice(b"extra");
        let mut unknown = packed.clone();
        unknown[MAGIC.len() - 2] = b'2';
        for bad in [
            &corrupt[..],
            &packed[..packed.len() - 1],
            &trailing[..],
            &unknown[..],
        ] {
            assert!(decode(Cursor::new(bad), &mut Vec::new(), 1_000_000).is_err());
        }
        let mut checksum_free = MAGIC.to_vec();
        checksum_free.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        let mut raw = zstd::stream::write::Encoder::new(&mut checksum_free, 3).unwrap();
        raw.write_all(&bytes).unwrap();
        raw.finish().unwrap();
        assert!(decode(Cursor::new(checksum_free), &mut Vec::new(), 1_000_000).is_err());
        let mut concatenated = packed.clone();
        concatenated.extend_from_slice(&packed[MAGIC.len() + 8..]);
        assert!(decode(Cursor::new(concatenated), &mut Vec::new(), 1_000_000).is_err());
        let mut out = Vec::new();
        assert!(decode(Cursor::new(packed), &mut out, 100).is_err());
        assert!(out.is_empty());
    }
    #[tokio::test]
    async fn object_stream_failure_keeps_its_store_error_identity() {
        use futures::TryStreamExt;
        let plain = vec![b'x'; 200_000];
        let mut packed = Vec::new();
        encode(&plain[..], &mut packed, plain.len() as u64).unwrap();
        // Fail during the frame, before its checksum. The caller must be
        // able to retry transport faults without retrying corrupt content.
        packed.truncate(packed.len() - 4);
        let stream = futures::stream::iter(vec![
            Ok(bytes::Bytes::from(packed)),
            Err(object_store::Error::Generic {
                store: "synthetic transport failure",
                source: Box::new(io::Error::other("fixed")),
            }),
        ])
        .map_err(io::Error::other);
        let bridge = tokio_util::io::SyncIoBridge::new(tokio_util::io::StreamReader::new(stream));
        let error = tokio::task::spawn_blocking(move || {
            decode(BufReader::new(bridge), &mut Vec::new(), 1_000_000).unwrap_err()
        })
        .await
        .unwrap();
        assert!(
            error
                .get_ref()
                .is_some_and(|e| e.is::<object_store::Error>())
        );
    }

    #[test]
    fn input_and_output_failure_never_report_success() {
        struct FailedRead;
        impl Read for FailedRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("fixed input failure"))
            }
        }
        assert!(decode(BufReader::new(FailedRead), &mut Vec::new(), 1024).is_err());
        struct Failed;
        impl Write for Failed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("fixed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(decode(Cursor::new(b"legacy"), &mut Failed, 1024).is_err());
        assert!(encode(&b"short"[..], &mut Vec::new(), 99).is_err());
        assert!(encode(&b"long"[..], &mut Vec::new(), 2).is_err());
    }
}
