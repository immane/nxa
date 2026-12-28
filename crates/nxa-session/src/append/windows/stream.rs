//! Independent cursors and stamps over a pinned private NTFS stream.

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;

use nxa_core::AgentError;
use nxa_windows::ntfs::{FileStamp, PrivateStream};

#[cfg(test)]
pub(super) type ReadTrace = Arc<std::sync::Mutex<Vec<(u64, usize)>>>;

#[derive(Clone)]
pub(in crate::append) struct DataFile {
    stream: Arc<PrivateStream>,
    pos: u64,
    #[cfg(test)]
    pub(super) trace: Option<ReadTrace>,
}

impl DataFile {
    pub(in crate::append) fn new(stream: PrivateStream) -> Self {
        Self {
            stream: Arc::new(stream),
            pos: 0,
            #[cfg(test)]
            trace: None,
        }
    }

    pub(in crate::append) fn try_clone(&self) -> io::Result<Self> {
        Ok(self.clone())
    }
}

impl Read for DataFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read_at(buf, self.pos)?;
        #[cfg(test)]
        if let Some(trace) = &self.trace {
            trace.lock().unwrap().push((self.pos, read));
        }
        let next = self
            .pos
            .checked_add(read as u64)
            .ok_or_else(invalid_position)?;
        self.pos = next;
        Ok(read)
    }
}

impl Seek for DataFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let next = match position {
            SeekFrom::Start(position) => checked_position(position)?,
            SeekFrom::Current(offset) => shift(self.pos, offset)?,
            SeekFrom::End(offset) => shift(self.stream.stamp()?.size(), offset)?,
        };
        self.pos = next;
        Ok(next)
    }
}

pub(in crate::append) fn reader(file: &DataFile, pos: u64) -> BufReader<DataFile> {
    BufReader::new(DataFile {
        pos,
        ..file.clone()
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(in crate::append) struct Stamp(FileStamp);

impl Stamp {
    pub(in crate::append) fn from_raw(stamp: FileStamp) -> Self {
        Self(stamp)
    }

    pub(in crate::append) fn version_material(&self) -> [u8; 48] {
        self.0.version_material()
    }

    pub(in crate::append) fn len(&self) -> u64 {
        self.0.size()
    }

    pub(in crate::append) fn raw(&self) -> FileStamp {
        self.0
    }
}

pub(in crate::append) fn private(file: &DataFile) -> Result<Stamp, AgentError> {
    file.stream
        .stamp()
        .map(Stamp)
        .map_err(crate::append::io_error)
}

pub(in crate::append) fn same_file(a: &Stamp, b: &Stamp) -> bool {
    a == b
}

// PrivateStream handles signed Windows file offsets; reject any position that
// cannot round-trip through read_at instead of wrapping or truncating.
fn checked_position(position: u64) -> io::Result<u64> {
    if position > i64::MAX as u64 {
        return Err(invalid_position());
    }
    Ok(position)
}

fn shift(base: u64, offset: i64) -> io::Result<u64> {
    let shifted = if offset < 0 {
        base.checked_sub(offset.unsigned_abs())
    } else {
        base.checked_add(offset as u64)
    };
    checked_position(shifted.ok_or_else(invalid_position)?)
}

fn invalid_position() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "private NTFS stream cursor is out of range",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;
    use std::io::{BufRead, Write};
    use std::path::PathBuf;

    use nxa_windows::ntfs::PrivateDirectory;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> io::Result<Self> {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos();
            for attempt in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-session-stream-{}-{unique}-{attempt}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
            }
            Err(io::ErrorKind::AlreadyExists.into())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("session stream fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn independent_cursors_and_seek_positions_match_buffered_readers() -> io::Result<()> {
        let temp = TempDir::new()?;
        let dir = PrivateDirectory::open_or_create(&temp.0, OsStr::new("private"))?;
        let bytes = b"alpha\nbeta\ngamma\n";
        let name = OsStr::new("events.jsonl");
        let mut stage = dir.stage_new()?;
        stage.write_all(bytes)?;
        stage.publish_new(name)?;

        let mut file = DataFile::new(dir.open_stream(name)?);
        let stamp = private(&file).expect("verified file stamp");
        assert_eq!(stamp.len(), bytes.len() as u64);
        let again = private(&file).expect("unchanged file stamp");
        assert_eq!(stamp, again);
        assert!(same_file(&stamp, &again));

        let mut view = reader(&file, 6);
        assert_eq!(view.stream_position()?, 6);
        let mut line = String::new();
        view.read_line(&mut line)?;
        assert_eq!(line, "beta\n");
        assert_eq!(view.stream_position()?, 11);
        assert_eq!(file.stream_position()?, 0);

        let mut first = [0; 5];
        file.read_exact(&mut first)?;
        assert_eq!(&first, b"alpha");
        assert_eq!(file.stream_position()?, 5);

        let mut peer = file.try_clone()?;
        assert_eq!(peer.stream_position()?, 5);
        let mut next = [0];
        peer.read_exact(&mut next)?;
        assert_eq!(next, *b"\n");
        assert_eq!(peer.stream_position()?, 6);
        assert_eq!(file.stream_position()?, 5);

        file.read_exact(&mut next)?;
        assert_eq!(next, *b"\n");
        assert_eq!(file.stream_position()?, 6);

        view.seek(SeekFrom::Start(11))?;
        let mut rest = String::new();
        view.read_to_string(&mut rest)?;
        assert_eq!(rest, "gamma\n");
        assert_eq!(view.stream_position()?, bytes.len() as u64);

        assert_eq!(file.seek(SeekFrom::End(-1))?, bytes.len() as u64 - 1);
        file.read_exact(&mut next)?;
        assert_eq!(next, *b"\n");
        assert_eq!(file.seek(SeekFrom::Current(-(bytes.len() as i64)))?, 0);
        assert_eq!(file.seek(SeekFrom::End(0))?, bytes.len() as u64);
        assert_eq!(
            file.seek(SeekFrom::Start(bytes.len() as u64))?,
            bytes.len() as u64
        );

        for from in [
            SeekFrom::Start(i64::MAX as u64 + 1),
            SeekFrom::Start(u64::MAX),
            SeekFrom::Current(i64::MAX),
            SeekFrom::Current(i64::MIN),
            SeekFrom::Current(-(bytes.len() as i64) - 1),
            SeekFrom::End(i64::MAX),
            SeekFrom::End(-(bytes.len() as i64) - 1),
        ] {
            let error = file.seek(from).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{from:?}");
            assert_eq!(file.stream_position()?, bytes.len() as u64);
        }
        Ok(())
    }
}
