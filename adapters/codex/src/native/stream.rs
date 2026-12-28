//! One non-blocking channel per epoch. An I/O error can follow a partial
//! write. Drop the channel instead of ever buffering a retry across epochs.
use crate::{json, proto::MAX_FRAME, Value};
use std::io::{self, ErrorKind, Read, Write};

pub(super) struct Stream<S> {
    io: S,
    partial: Vec<u8>,
}

impl<S: Read + Write> Stream<S> {
    pub fn new(io: S) -> Self {
        Self {
            io,
            partial: Vec::new(),
        }
    }

    pub fn send(&mut self, message: Value) -> io::Result<()> {
        let mut bytes = json::write(&message)
            .map_err(|_| ErrorKind::InvalidData)?
            .into_bytes();
        if bytes.len() > MAX_FRAME {
            return Err(ErrorKind::InvalidData.into());
        }
        bytes.push(b'\n');
        self.io.write_all(&bytes)?;
        self.io.flush()
    }

    // One bounded read per poll. Process complete frames before the next
    // read can indicate EOF. Never parse a suffix of an oversized line.
    pub fn receive(&mut self) -> io::Result<Vec<Value>> {
        let mut buf = [0; 16384];
        let count = match self.io.read(&mut buf) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(count) => count,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let mut frames = Vec::new();
        for chunk in buf[..count].split_inclusive(|b| *b == b'\n') {
            let line = chunk.strip_suffix(b"\n");
            self.partial.extend_from_slice(line.unwrap_or(chunk));
            if self.partial.len() > MAX_FRAME {
                return Err(ErrorKind::InvalidData.into());
            }
            if line.is_some() {
                let text =
                    std::str::from_utf8(&self.partial).map_err(|_| ErrorKind::InvalidData)?;
                let value = json::parse(text).map_err(|_| ErrorKind::InvalidData)?;
                if !unambiguous(&value) {
                    return Err(ErrorKind::InvalidData.into());
                }
                frames.push(value);
                self.partial.clear();
            }
        }
        Ok(frames)
    }
}

// The legacy JSON reader keeps duplicate keys. Never route a native frame
// where the peer could interpret a different id or target.
fn unambiguous(value: &Value) -> bool {
    match value {
        Value::Obj(entries) => {
            let mut seen = std::collections::BTreeSet::new();
            entries
                .iter()
                .all(|(key, v)| seen.insert(key) && unambiguous(v))
        }
        Value::Arr(items) => items.iter().all(unambiguous),
        _ => true,
    }
}
