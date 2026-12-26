use super::encoding::{safe, Encoding};
use crate::protocol::files::edit::LIMIT as RAW_LIMIT;
use std::{
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

// Editable snapshots are bounded independently of the legacy preview limits.
pub(super) const LIMIT: usize = 256 * 1024;
const HISTORY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Default)]
pub(super) struct Snapshot {
    pub text: String,
    pub encoding: Encoding,
    pub cursor: usize,
    pub anchor: usize,
}

impl Snapshot {
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    pub fn position(&mut self, pos: usize, extend: bool) {
        self.cursor = pos;
        if !extend {
            self.anchor = pos;
        }
    }
}

/// Opaque identity owned by the safe-save adapter. Never derive it from a
/// preview title. The adapter must bind endpoint, root, file and byte version.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Baseline {
    pub source: String,
    pub version: String,
    pub byte_len: u64,
}

impl Baseline {
    fn valid(&self) -> bool {
        !self.source.trim().is_empty() && !self.version.trim().is_empty()
    }
}

#[derive(Debug)]
pub(crate) struct SaveRequest {
    pub baseline: Baseline,
    pub bytes: Vec<u8>,
    id: Arc<()>,
}

struct Original {
    baseline: Baseline,
    bytes: Vec<u8>,
    encoding: Encoding,
    text: String,
}

#[derive(Default)]
pub(super) struct Document {
    pub current: Snapshot,
    pub recovery_scope: Option<crate::client::draft::Scope>,
    original: Option<Original>,
    pub lines: Vec<usize>,
    pub newline: &'static str,
    pub editing: bool,
    pub dirty: bool,
    pub message: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    typing: Option<(Instant, usize)>,
    pending: Option<Arc<()>>,
}

impl Document {
    pub fn preview(text: String, start: usize) -> Self {
        let (text, encoding, start) = if let Some(body) = text.strip_prefix('\u{feff}') {
            (body.to_owned(), Encoding::Utf8Bom, start.saturating_sub(3))
        } else {
            (text, Encoding::Utf8, start)
        };
        let mut doc = Self {
            current: Snapshot {
                text,
                encoding,
                cursor: start,
                anchor: start,
            },
            ..Self::default()
        };
        doc.index();
        doc
    }

    pub fn complete(
        bytes: Vec<u8>,
        baseline: Baseline,
        encoding: Option<Encoding>,
    ) -> Result<Self, &'static str> {
        if !baseline.valid() || baseline.byte_len != bytes.len() as u64 || bytes.len() > RAW_LIMIT {
            return Err("Incomplete file, missing version or edit limit exceeded");
        }
        let encoding = encoding.unwrap_or_else(|| Encoding::detect(&bytes));
        let text = encoding.decode(&bytes)?;
        if text.len() > LIMIT || encoding.encode(&text) != bytes {
            return Err("Cannot edit this encoding or size losslessly");
        }
        let mut doc = Self {
            current: Snapshot {
                text: text.clone(),
                encoding,
                ..Snapshot::default()
            },
            original: Some(Original {
                baseline,
                bytes,
                encoding,
                text,
            }),
            ..Self::default()
        };
        doc.index();
        Ok(doc)
    }

    fn index(&mut self) {
        self.lines.clear();
        self.lines.push(0);
        let bytes = self.current.text.as_bytes();
        self.newline = "\n";
        for (i, b) in bytes.iter().enumerate() {
            let newline = match b {
                b'\r' if bytes.get(i + 1) != Some(&b'\n') => "\r",
                b'\n' if i > 0 && bytes[i - 1] == b'\r' => "\r\n",
                b'\n' => "\n",
                _ => continue,
            };
            if self.lines.len() == 1 {
                self.newline = newline;
            }
            self.lines.push(i + 1);
        }
        self.dirty = self.original.as_ref().is_some_and(|base| {
            self.current.encoding != base.encoding || self.current.text != base.text
        });
    }

    pub fn line(&self, byte: usize) -> usize {
        self.lines
            .partition_point(|&start| start <= byte)
            .saturating_sub(1)
    }

    pub fn next_line(&self, line: usize) -> usize {
        self.lines
            .get(line + 1)
            .copied()
            .unwrap_or(self.current.text.len())
    }

    pub fn end(&self, line: usize) -> usize {
        let start = self.lines[line];
        start
            + self.current.text[start..self.next_line(line)]
                .trim_end_matches(['\r', '\n'])
                .len()
    }

    pub fn saving(&self) -> bool {
        self.pending.is_some()
    }

    pub fn writable(&self) -> bool {
        self.original.is_some() && !self.saving()
    }

    pub fn editable(&self) -> bool {
        self.writable() && self.editing
    }

    pub fn break_group(&mut self) {
        self.typing = None;
    }

    fn checkpoint(&mut self, typing: bool) {
        let merge = typing
            && self.typing.is_some_and(|(time, cursor)| {
                cursor == self.current.cursor
                    && time.elapsed() < Duration::from_secs(1)
                    && self.current.selection().is_empty()
            });
        self.redo.clear();
        self.break_group();
        if !merge {
            self.undo.push(self.current.clone());
            let mut total = 0;
            let count = self
                .undo
                .iter()
                .rev()
                .take(256)
                .take_while(|s| {
                    total += s.text.len();
                    total <= HISTORY_BYTES
                })
                .count();
            self.undo.drain(..self.undo.len() - count);
        }
    }

    pub fn replace(&mut self, range: Range<usize>, value: &str, typing: bool) -> bool {
        if !self.editable() {
            self.message = "Read only".into();
            return false;
        }
        if self.current.text.len() - range.len() + value.len() > LIMIT || !safe(value) {
            self.message = "Edit exceeds limit or contains controls".into();
            return false;
        }
        if range.is_empty() && value.is_empty() {
            return false;
        }
        self.checkpoint(typing);
        let cursor = range.start + value.len();
        self.current.text.replace_range(range, value);
        self.index();
        // Joining clusters (including CR + LF) can absorb the insertion point.
        let start = self.lines[self.line(cursor)];
        use unicode_segmentation::UnicodeSegmentation;
        let pos = self.current.text[start..]
            .grapheme_indices(true)
            .map(|(i, _)| start + i)
            .find(|&i| i >= cursor)
            .unwrap_or(self.current.text.len());
        self.current.position(pos, false);
        if typing {
            self.typing = Some((Instant::now(), pos));
        }
        true
    }

    pub fn history(&mut self, redo: bool) -> bool {
        if !self.editable() {
            return false;
        }
        self.break_group();
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(state) = from.pop() else {
            return false;
        };
        to.push(std::mem::replace(&mut self.current, state));
        self.index();
        true
    }

    pub fn encoding(&mut self, encoding: Encoding, convert: bool) -> Result<(), &'static str> {
        if !self.writable() {
            return Err("Original bytes unavailable or saving");
        }
        if convert {
            if !self.editable() {
                return Err("Enter editing first");
            }
            if encoding.encode(&self.current.text).len() > RAW_LIMIT {
                return Err("Encoded file too large");
            }
            self.checkpoint(false);
            self.current.encoding = encoding;
        } else {
            if self.dirty {
                return Err("Save or discard changes before decoding");
            }
            let base = self.original.as_mut().ok_or("Original bytes unavailable")?;
            let text = encoding.decode(&base.bytes)?;
            if text.len() > LIMIT || encoding.encode(&text) != base.bytes {
                return Err("Cannot decode losslessly within limit");
            }
            base.encoding = encoding;
            base.text.clone_from(&text);
            self.current = Snapshot {
                text,
                encoding,
                ..Snapshot::default()
            };
            self.undo.clear();
            self.redo.clear();
            self.break_group();
        }
        self.index();
        Ok(())
    }

    pub fn discard(&mut self) {
        if self.saving() {
            return;
        }
        if let Some(base) = &self.original {
            self.current = Snapshot {
                text: base.text.clone(),
                encoding: base.encoding,
                ..Snapshot::default()
            };
            self.undo.clear();
            self.redo.clear();
            self.break_group();
            self.index();
        }
    }

    pub fn save(&mut self) -> Option<SaveRequest> {
        if !self.dirty || !self.writable() {
            return None;
        }
        let bytes = self.current.encoding.encode(&self.current.text);
        if bytes.len() > RAW_LIMIT {
            self.message = "Encoded file too large".into();
            return None;
        }
        let baseline = self.original.as_ref()?.baseline.clone();
        self.break_group();
        let id = Arc::new(());
        self.pending = Some(id.clone());
        Some(SaveRequest {
            baseline,
            bytes,
            id,
        })
    }

    // Freeze edits until a definitive receipt. An ambiguous result stays
    // pending while the adapter queries the outcome, never retry it here.
    pub fn finish(&mut self, request: &SaveRequest, result: Result<Baseline, String>) -> bool {
        if !self
            .pending
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, &request.id))
        {
            return false;
        }
        let Some(base) = &mut self.original else {
            return false;
        };
        self.pending = None;
        match result {
            Ok(next)
                if next.valid()
                    && next.source == base.baseline.source
                    && next.byte_len == request.bytes.len() as u64
                    && base.baseline == request.baseline
                    && request.bytes == self.current.encoding.encode(&self.current.text) =>
            {
                base.baseline = next;
                base.bytes.clone_from(&request.bytes);
                base.encoding = self.current.encoding;
                base.text.clone_from(&self.current.text);
                self.dirty = false;
                self.message = "Saved".into();
                true
            }
            Ok(_) => {
                self.message = "Invalid save receipt".into();
                false
            }
            Err(error) => {
                self.message = format!("Save failed: {error}");
                false
            }
        }
    }
}

impl Document {
    fn recovery_key(&self) -> Option<crate::client::draft::Scope> {
        let base = self.original.as_ref()?;
        let mut key = crate::protocol::files::edit::digest(&base.bytes).to_vec();
        key.extend_from_slice(base.baseline.version.as_bytes());
        Some(crate::protocol::files::edit::digest(&key))
    }

    pub(super) fn preserve(&self, root: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
        let invalid = std::io::ErrorKind::InvalidData;
        let encoding = Encoding::ALL
            .iter()
            .position(|e| *e == self.current.encoding)
            .ok_or(invalid)?;
        crate::client::draft::write(
            root,
            self.recovery_scope.ok_or(invalid)?,
            self.recovery_key().ok_or(invalid)?,
            encoding as u8,
            &self.current.text,
        )
    }

    pub(super) fn recover(&mut self, root: &std::path::Path) -> Result<(), &'static str> {
        if self.dirty || self.saving() {
            return Err("Save or discard current changes first");
        }
        let unavailable = "Reopen a complete versioned file";
        let (encoding, text) = crate::client::draft::recover(
            root,
            self.recovery_scope.ok_or(unavailable)?,
            self.recovery_key().ok_or(unavailable)?,
            LIMIT,
        )?;
        let encoding = *Encoding::ALL
            .get(usize::from(encoding))
            .ok_or(unavailable)?;
        if !safe(&text) {
            return Err("Invalid draft text");
        }
        self.checkpoint(false);
        self.current = Snapshot {
            text,
            encoding,
            ..Snapshot::default()
        };
        self.index();
        self.editing = true;
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use std::fs;

    fn opened(version: &str, bytes: &[u8], scope: u8) -> Document {
        let baseline = Baseline {
            source: "fresh authorization".into(),
            version: version.into(),
            byte_len: bytes.len() as u64,
        };
        let mut doc = Document::complete(bytes.to_vec(), baseline, None).unwrap();
        doc.recovery_scope = Some([scope; 32]);
        doc
    }

    #[test]
    fn document_draft_requires_fresh_matching_baseline_and_explicit_save() {
        let state = std::env::temp_dir().join(format!(
            "herdr-draft-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&state).unwrap();
        let root = state.join("drafts");
        let bytes = Encoding::LeBom.encode("old\r\n");
        let mut original = opened("v1", &bytes, 1);
        original.editing = true;
        assert!(original.replace(0..3, "新👩‍💻", false));
        let path = original.preserve(&root).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "新👩‍💻\r\n");
        assert!(original.recover(&root).is_err());
        for mut other in [
            opened("v2", &bytes, 1),
            opened("v1", b"other", 1),
            opened("v1", &bytes, 2),
        ] {
            let before = other.current.text.clone();
            assert!(other.recover(&root).is_err());
            assert_eq!(other.current.text, before);
            assert!(!other.dirty);
        }
        let mut fresh = opened("v1", &bytes, 1);
        fresh.recover(&root).unwrap();
        assert!(fresh.dirty && !fresh.saving());
        let request = fresh.save().unwrap();
        assert_eq!(request.baseline.source, "fresh authorization");
        assert_eq!(request.bytes, Encoding::LeBom.encode("新👩‍💻\r\n"));
        fs::write(&path, "tampered").unwrap();
        assert!(opened("v1", &bytes, 1).recover(&root).is_err());
        fs::remove_dir_all(&state).unwrap();
    }
}
