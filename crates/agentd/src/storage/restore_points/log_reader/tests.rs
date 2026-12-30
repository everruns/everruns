use super::*;
use serde::Deserialize;

struct Numbers;
impl<'de> serde::de::DeserializeSeed<'de> for Numbers {
    type Value = Vec<u64>;
    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        Vec::<u64>::deserialize(decoder)
    }
}
fn sealed(body: &[u8], format: u8, digest: String) -> Vec<u8> {
    let mut bytes = LOG_V2.to_vec();
    bytes.extend(
        serde_json::to_vec(&LogHeader {
            format,
            len: body.len() as u64,
            sha256: digest,
        })
        .unwrap(),
    );
    bytes.push(b'\n');
    bytes.extend_from_slice(body);
    bytes
}
struct Chunked<'a>(&'a [u8]);
impl Read for Chunked<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = output.len().min(self.0.len()).min(3);
        output[..count].copy_from_slice(&self.0[..count]);
        self.0 = &self.0[count..];
        Ok(count)
    }
}

#[test]
fn streaming_wal_seal_and_legacy_reader_check_exact_eof_and_transport() {
    let body = b"[1,2]";
    let current = sealed(body, 2, hex::encode(sha2::Sha256::digest(body)));
    for bytes in [body.to_vec(), current] {
        let (numbers, hash, length) = read(
            io::BufReader::new(Chunked(&bytes)),
            Numbers,
            bytes.len() as u64,
        )
        .unwrap();
        assert_eq!(numbers, [1, 2]);
        assert_eq!(hash, <[u8; 32]>::from(sha2::Sha256::digest(&bytes)));
        assert_eq!(length, bytes.len() as u64);
        for missing in [1, 2, bytes.len() / 2] {
            assert!(
                read(
                    io::Cursor::new(&bytes[..bytes.len() - missing]),
                    Numbers,
                    bytes.len() as u64
                )
                .is_err()
            );
        }
        assert!(read(io::Cursor::new(&bytes), Numbers, bytes.len() as u64 - 1).is_err());
        assert!(read(io::Cursor::new(&bytes), Numbers, bytes.len() as u64 + 1).is_err());
        let mut trailing = bytes;
        trailing.push(b'x');
        assert!(read(io::Cursor::new(&trailing), Numbers, trailing.len() as u64).is_err());
    }
}

#[test]
fn streaming_wal_returns_no_value_after_integrity_or_version_failure() {
    let body = b"[1,2]";
    for bytes in [
        sealed(body, 2, "0".repeat(64)),
        sealed(body, 3, hex::encode(sha2::Sha256::digest(body))),
        b"AGENTD-LOG-V2 {\"format\":2}\n[1,2]".to_vec(),
        b"AGENTD-LOG-V2 ".to_vec(),
    ] {
        assert!(read(io::Cursor::new(&bytes), Numbers, bytes.len() as u64).is_err());
    }
}
