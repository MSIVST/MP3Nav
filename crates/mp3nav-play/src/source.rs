use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use mp3nav_core::stream::source::Source;

const STDIN_CAPTURE_CAP: usize = 32 * 1024;

/// Seekable `Source` backed by an OS file, caching length and cursor position.
pub struct FileSource {
    file: File,
    len: u64,
    pos: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self { file, len, pos: 0 })
    }

    pub fn file_len(&self) -> u64 {
        self.len
    }
}

impl Source for FileSource {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        if buf.is_empty() {
            return 0;
        }
        let mut total = 0;
        while total < buf.len() {
            match self.file.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    self.pos = self.pos.saturating_add(n as u64);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        total
    }

    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if pos > self.len {
            return false;
        }
        if pos == self.pos {
            return true;
        }
        match self.file.seek(SeekFrom::Start(pos)) {
            Ok(actual) if actual == pos => {
                self.pos = actual;
                true
            }
            _ => false,
        }
    }
}

/// Forward-only `Source` backed by standard input (`-`), capturing the leading bytes so
/// ID3v2 tags and MPEG frame info can still be probed after `Stream::open`.
pub struct StdinSource {
    stdin: io::Stdin,
    captured: Vec<u8>,
}

impl StdinSource {
    pub fn new() -> Self {
        Self {
            stdin: io::stdin(),
            captured: Vec::new(),
        }
    }

    pub fn captured(&self) -> &[u8] {
        &self.captured
    }
}

impl Source for StdinSource {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        if buf.is_empty() {
            return 0;
        }
        let mut total = 0;
        while total < buf.len() {
            match self.stdin.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => {
                    let room = STDIN_CAPTURE_CAP.saturating_sub(self.captured.len());
                    if room > 0 {
                        let take = n.min(room);
                        self.captured.extend_from_slice(&buf[total..total + take]);
                    }
                    total += n;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        total
    }

    fn len(&self) -> Option<u64> {
        None
    }

    fn seek(&mut self, _pos: u64) -> bool {
        false
    }
}

/// Unified input source for disk files and piped standard input (`-`).
pub enum InputSource {
    File(FileSource),
    Stdin(StdinSource),
}

impl InputSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        if path == Path::new("-") {
            Ok(Self::Stdin(StdinSource::new()))
        } else {
            FileSource::open(path).map(Self::File)
        }
    }

    pub fn is_stdin(&self) -> bool {
        matches!(self, Self::Stdin(_))
    }

    pub fn file_len(&self) -> Option<u64> {
        match self {
            Self::File(f) => Some(f.file_len()),
            Self::Stdin(_) => None,
        }
    }

    pub fn captured_prefix(&self) -> Option<&[u8]> {
        match self {
            Self::File(_) => None,
            Self::Stdin(s) => Some(s.captured()),
        }
    }
}

impl Source for InputSource {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        match self {
            Self::File(f) => f.read(buf),
            Self::Stdin(s) => s.read(buf),
        }
    }

    fn len(&self) -> Option<u64> {
        match self {
            Self::File(f) => f.len(),
            Self::Stdin(s) => s.len(),
        }
    }

    fn seek(&mut self, pos: u64) -> bool {
        match self {
            Self::File(f) => f.seek(pos),
            Self::Stdin(s) => s.seek(pos),
        }
    }
}
