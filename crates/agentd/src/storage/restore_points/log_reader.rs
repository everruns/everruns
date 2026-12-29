//! Streaming legacy/current WAL verification. No result escapes before JSON
//! EOF, the existing body seal and exact transport length have all passed.
use super::{LOG_V2, LogHeader};
use serde::de::DeserializeSeed;
use sha2::Digest;
use std::io::{self, BufRead, Read};

struct Hashed<R> {
    input: R,
    hash: sha2::Sha256,
    bytes: u64,
    left: u64,
}
impl<R> Hashed<R> {
    fn new(input: R, left: u64) -> Self {
        Self {
            input,
            hash: sha2::Sha256::new(),
            bytes: 0,
            left,
        }
    }
}
impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let cap = usize::try_from(self.left.saturating_add(1)).unwrap_or(usize::MAX);
        let length = bytes.len().min(cap);
        let count = self.input.read(&mut bytes[..length])?;
        self.left = self
            .left
            .checked_sub(count as u64)
            .ok_or_else(|| io::Error::other("retained WAL byte budget exceeded"))?;
        self.bytes += count as u64;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
}

pub(crate) fn read<'de, T>(
    input: impl BufRead,
    seed: impl DeserializeSeed<'de, Value = T>,
    expected: u64,
) -> anyhow::Result<(T, [u8; 32], u64)> {
    let mut input = io::BufReader::with_capacity(64 << 10, Hashed::new(input, expected));
    let legacy = input.fill_buf()?.first() == Some(&b'[');
    let result = if legacy {
        let mut decoder = serde_json::Deserializer::from_reader(&mut input);
        let result = seed
            .deserialize(&mut decoder)
            .map_err(|_| anyhow::anyhow!("invalid retained WAL schema or capture"))?;
        decoder
            .end()
            .map_err(|_| anyhow::anyhow!("retained WAL trailing data"))?;
        result
    } else {
        let mut header = Vec::new();
        input
            .by_ref()
            .take(64 << 10)
            .read_until(b'\n', &mut header)?;
        anyhow::ensure!(
            header.last() == Some(&b'\n') && header.starts_with(LOG_V2),
            "unsupported retained WAL header"
        );
        let header: LogHeader = serde_json::from_slice(&header[LOG_V2.len()..])
            .map_err(|_| anyhow::anyhow!("invalid retained WAL header"))?;
        anyhow::ensure!(header.format == 2, "unsupported retained WAL version");
        let mut body = io::BufReader::with_capacity(64 << 10, Hashed::new(&mut input, expected));
        let result = {
            let mut decoder = serde_json::Deserializer::from_reader(&mut body);
            let result = seed
                .deserialize(&mut decoder)
                .map_err(|_| anyhow::anyhow!("invalid retained WAL schema or capture"))?;
            decoder
                .end()
                .map_err(|_| anyhow::anyhow!("retained WAL trailing data"))?;
            result
        };
        let body = body.into_inner();
        anyhow::ensure!(
            body.bytes == header.len && hex::encode(body.hash.finalize()) == header.sha256,
            "retained WAL body failed length or SHA-256 verification"
        );
        result
    };
    let input = input.into_inner();
    anyhow::ensure!(input.bytes == expected, "retained WAL transport truncated");
    Ok((result, input.hash.finalize().into(), input.bytes))
}

#[cfg(test)]
mod tests;
