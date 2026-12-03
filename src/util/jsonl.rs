//! Files of one JSON value per line, appended by many writers and read without a lock.
//!
//! Every append is one `write` on an `O_APPEND` descriptor, so a reader sees whole lines; a
//! line still being written has no newline yet and is reported as a [`BadLine`], never guessed
//! at. A file is read whole, up to a bound its owner states.

use std::fs::File;
use std::io::{self, Read};

use serde::de::DeserializeOwned;

/// A line that holds no value. `line` counts from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line}: {reason}")]
pub struct BadLine {
    pub line: usize,
    pub reason: String,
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
