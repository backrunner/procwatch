use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const CHUNK: usize = 8192;
const FOLLOW_LIMIT: usize = 64 * 1024;

/// Read backwards only as far as the requested lines require.
pub async fn tail_file(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let Some(mut file) = open_optional(&path)? else {
            return Ok(Vec::new());
        };
        tail(&mut file, lines)
    })
    .await
    .map_err(io::Error::other)?
}

fn tail(file: &mut std::fs::File, lines: usize) -> io::Result<Vec<String>> {
    tail_from(file, lines, file.metadata()?.len())
}

/// Holds the file identity and cursor, including across rename-based rotation.
/// Partial lines wait for a newline; lines over 64 KiB are emitted in UTF-8-safe
/// fragments so a writer without newlines cannot grow the buffer indefinitely.
#[derive(Default, Debug)]
pub struct LogFollower {
    file: Option<std::fs::File>,
    identity: Option<same_file::Handle>,
    offset: u64,
    anchor: Vec<u8>,
    pending: Vec<u8>,
}

impl LogFollower {
    /// Take the initial tail and follow cursor from the same open file/snapshot.
    pub async fn with_tail(path: &Path, lines: usize) -> io::Result<(Self, Vec<String>)> {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut state = Self::default();
            let Some(mut file) = open_optional(&path)? else {
                return Ok((state, Vec::new()));
            };
            // The tail is bounded to this length, so concurrent appends are followed later.
            let end = file.metadata()?.len();
            let values = tail_from(&mut file, lines, end)?;
            state.identity = Some(same_file::Handle::from_file(file.try_clone()?)?);
            state.offset = end;
            state.anchor = read_anchor(&mut file, end)?;
            state.file = Some(file);
            Ok((state, values))
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn read_lines(&mut self, path: &Path) -> io::Result<Vec<String>> {
        let path = path.to_path_buf();
        let mut state = std::mem::take(self);
        let (state, result) = tokio::task::spawn_blocking(move || {
            let result = state.read(&path);
            (state, result)
        })
        .await
        .map_err(io::Error::other)?;
        *self = state;
        result
    }

    fn read(&mut self, path: &Path) -> io::Result<Vec<String>> {
        let current = open_optional(path)?;
        let identity = current
            .as_ref()
            .map(|f| same_file::Handle::from_file(f.try_clone()?))
            .transpose()?;
        let rotated = current.is_some() && self.identity != identity;
        let mut lines = Vec::new();
        if rotated {
            // Drain the old handle first; a busy writer cannot cause an unbounded allocation.
            self.read_chunk(&mut lines)?;
            if self
                .file
                .as_ref()
                .is_some_and(|f| f.metadata().is_ok_and(|m| m.len() > self.offset))
            {
                return Ok(lines);
            }
            if !self.pending.is_empty() {
                lines
                    .push(String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned());
            }
            self.file = current;
            self.identity = identity;
            self.offset = 0;
            self.anchor.clear();
        }
        self.read_chunk(&mut lines)?;
        Ok(lines)
    }

    fn read_chunk(&mut self, lines: &mut Vec<String>) -> io::Result<()> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        let length = file.metadata()?.len();
        if length < self.offset || read_anchor(file, self.offset)? != self.anchor {
            self.offset = 0;
            self.pending.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; FOLLOW_LIMIT];
        let count = file.read(&mut bytes)?;
        self.offset += count as u64;
        self.anchor = read_anchor(file, self.offset)?;
        self.pending.extend_from_slice(&bytes[..count]);
        let mut start = 0;
        for (index, &byte) in self.pending.iter().enumerate() {
            if byte == b'\n' {
                let end = if index > start && self.pending[index - 1] == b'\r' {
                    index - 1
                } else {
                    index
                };
                lines.push(String::from_utf8_lossy(&self.pending[start..end]).into_owned());
                start = index + 1;
            }
        }
        self.pending.drain(..start);
        if self.pending.len() >= FOLLOW_LIMIT {
            let end = match std::str::from_utf8(&self.pending) {
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                _ => self.pending.len(),
            };
            lines.push(String::from_utf8_lossy(&self.pending[..end]).into_owned());
            self.pending.drain(..end);
        }
        Ok(())
    }
}

fn read_anchor(file: &mut std::fs::File, offset: u64) -> io::Result<Vec<u8>> {
    let count = offset.min(64);
    file.seek(SeekFrom::Start(offset - count))?;
    let mut bytes = vec![0; count as usize];
    let read = file.read(&mut bytes)?;
    bytes.truncate(read);
    Ok(bytes)
}

fn open_optional(path: &Path) -> io::Result<Option<std::fs::File>> {
    match std::fs::File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn tail_from(file: &mut std::fs::File, lines: usize, mut position: u64) -> io::Result<Vec<String>> {
    if lines == 0 {
        return Ok(Vec::new());
    }
    let mut chunks = Vec::new();
    let mut newlines = 0;
    while position > 0 && newlines <= lines {
        let count = position.min(CHUNK as u64) as usize;
        position -= count as u64;
        file.seek(SeekFrom::Start(position))?;
        let mut chunk = vec![0; count];
        file.read_exact(&mut chunk)?;
        newlines += chunk.iter().filter(|&&b| b == b'\n').count();
        chunks.push(chunk);
    }
    let bytes: Vec<_> = chunks.into_iter().rev().flatten().collect();
    let text = String::from_utf8_lossy(&bytes);
    let mut result: Vec<_> = text.lines().rev().take(lines).map(str::to_owned).collect();
    result.reverse();
    Ok(result)
}

#[cfg(test)]
mod tests;
