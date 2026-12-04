//! Files of one JSON value per line, appended by many writers and read without a lock.
//!
//! Every append is one `write` on an `O_APPEND` descriptor, so a reader sees whole lines; a
//! line still being written has no newline yet and is reported as a [`BadLine`], never guessed
//! at. A file is read whole, up to a bound its owner states.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::util::fs::{FILE_MODE, NonRegular, OpenRegularError, ensure_private_dir, open_regular};

/// A line that holds no value. `line` counts from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {reason}")]
pub struct BadLine {
    pub line: usize,
    pub reason: String,
}

/// A store as read from its file, which keeps the lines that held nothing usable.
pub trait Store {
    fn bad_lines(&self) -> &[BadLine];
}

/// The values of the good lines in file order, and every line that held none. Blank lines are
/// neither.
pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> (Vec<T>, Vec<BadLine>) {
    let mut values = Vec::new();
    let mut bad_lines = Vec::new();
    for (index, line) in (1_usize..).zip(bytes.split_inclusive(|byte| *byte == b'\n')) {
        let Some(body) = line.strip_suffix(b"\n") else {
            bad_lines.push(BadLine {
                line: index,
                reason: "no terminating newline: a write in progress, or a torn one".to_owned(),
            });
            continue;
        };
        if body.is_empty() {
            continue;
        }
        match serde_json::from_slice::<T>(body) {
            Ok(value) => values.push(value),
            Err(error) => bad_lines.push(BadLine {
                line: index,
                reason: error.to_string(),
            }),
        }
    }
    (values, bad_lines)
}

/// Why a file was not read whole.
#[derive(Debug, thiserror::Error)]
pub enum BoundedError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("the file is over {max} bytes")]
    TooLarge { max: u64 },
}

/// The rest of `file`, refused when it is over `max` bytes.
pub fn read_bounded(file: &mut File, max: u64) -> Result<Vec<u8>, BoundedError> {
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > max) {
        return Err(BoundedError::TooLarge { max });
    }
    Ok(bytes)
}

/// Why a file of lines was not read or appended to.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("cannot read {}: {source}", path.display())]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{} is not a regular file: it is {kind}", path.display())]
    NotRegular { path: PathBuf, kind: NonRegular },
    #[error("{} is over {max} bytes; it was not read", path.display())]
    TooLarge { path: PathBuf, max: u64 },
    #[error("cannot lock {}: {source}", path.display())]
    Lock { path: PathBuf, source: io::Error },
    #[error("cannot write {}: {source}", path.display())]
    Unwritable { path: PathBuf, source: io::Error },
    #[error("cannot encode a line of {}: {source}", path.display())]
    Encode {
        path: PathBuf,
        source: serde_json::Error,
    },
}

/// The values in the file at `path`, read whole up to `max` bytes, and every line that held
/// none. A missing file holds none: nothing was written yet.
pub fn read_file<T: DeserializeOwned>(
    path: &Path,
    max: u64,
) -> Result<(Vec<T>, Vec<BadLine>), FileError> {
    let mut file = match open_regular(OpenOptions::new().read(true), path) {
        Ok(file) => file,
        Err(OpenRegularError::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(error) => return Err(open_error(path, error)),
    };
    let bytes = read_bounded(&mut file, max).map_err(|error| match error {
        BoundedError::Io(source) => FileError::Unreadable {
            path: path.to_path_buf(),
            source,
        },
        BoundedError::TooLarge { max } => FileError::TooLarge {
            path: path.to_path_buf(),
            max,
        },
    })?;
    Ok(parse(&bytes))
}

/// Appends `value` as one line to the file at `path`, in one write under an exclusive `flock`,
/// creating the file and its directory, private, when missing.
pub fn append<T: Serialize>(path: &Path, value: &T) -> Result<(), FileError> {
    let unwritable = |source| FileError::Unwritable {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir).map_err(unwritable)?;
    }
    let mut line = serde_json::to_vec(value).map_err(|source| FileError::Encode {
        path: path.to_path_buf(),
        source,
    })?;
    line.push(b'\n');
    let mut file = open_regular(
        OpenOptions::new().append(true).create(true).mode(FILE_MODE),
        path,
    )
    .map_err(|error| open_error(path, error))?;
    flock(&file, FlockOperation::LockExclusive).map_err(|errno| FileError::Lock {
        path: path.to_path_buf(),
        source: errno.into(),
    })?;
    file.write_all(&line).map_err(unwritable)
}

fn open_error(path: &Path, error: OpenRegularError) -> FileError {
    match error {
        OpenRegularError::Io(source) => FileError::Unreadable {
            path: path.to_path_buf(),
            source,
        },
        OpenRegularError::NotRegular(kind) => FileError::NotRegular {
            path: path.to_path_buf(),
            kind,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutation: keep a line with no newline (red), or count lines from 0 (red: line 2).
    #[test]
    fn a_torn_or_unparseable_line_is_named_and_the_rest_are_read() {
        let (values, bad) = parse::<u32>(b"1\n\nx\n3\n4");
        assert_eq!(values, [1, 3]);
        let lines: Vec<usize> = bad.iter().map(|bad| bad.line).collect();
        assert_eq!(lines, [3, 5]);
        assert!(bad[1].reason.contains("no terminating newline"), "{bad:?}");
    }
}
