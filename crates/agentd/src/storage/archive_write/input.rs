//! Per-attempt cursors. `File::try_clone` alone shares the seek position with
//! a cancelled encoder still unwinding on its owned blocking worker.
use std::{
    fs::File,
    io::{self, Read},
};

pub(super) struct Positioned {
    file: File,
    at: u64,
    pub(super) length: u64,
}
impl Positioned {
    pub(super) fn new(file: File) -> io::Result<Self> {
        let length = file.metadata()?.len();
        Ok(Self {
            file,
            at: 0,
            length,
        })
    }
}
impl Read for Positioned {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = usize::try_from((self.length - self.at).min(bytes.len() as u64))
            .map_err(io::Error::other)?;
        if count == 0 {
            return Ok(0);
        }
        #[cfg(unix)]
        let read = {
            use std::os::unix::fs::FileExt;
            self.file.read_at(&mut bytes[..count], self.at)?
        };
        #[cfg(windows)]
        let read = {
            use std::os::windows::fs::FileExt;
            self.file.seek_read(&mut bytes[..count], self.at)?
        };
        #[cfg(not(any(unix, windows)))]
        let read: usize = {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "positioned archive reads unavailable",
            ));
        };
        self.at += read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn attempts_have_independent_cursors_and_do_not_seek_the_frozen_input() {
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(b"frozen archive source").unwrap();
        source.seek(SeekFrom::Start(7)).unwrap();
        let mut abandoned = Positioned::new(source.try_clone().unwrap()).unwrap();
        let mut retry = Positioned::new(source.try_clone().unwrap()).unwrap();
        let mut prefix = [0; 6];
        abandoned.read_exact(&mut prefix).unwrap();
        assert_eq!(&prefix, b"frozen");
        let mut whole = Vec::new();
        retry.read_to_end(&mut whole).unwrap();
        assert_eq!(whole, b"frozen archive source");
        let mut tail = Vec::new();
        abandoned.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, b" archive source");
        assert_eq!(source.stream_position().unwrap(), 7);
    }
}
