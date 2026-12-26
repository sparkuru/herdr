//! Integration boundary for the owning shell. Only route input here while
//! focused (or captured), consuming press, repeat and release as a unit.
use super::*;

/// The adapter owns all side effects. Close is the only permission to drop
/// the view, including when replacing it on navigation or context changes.
#[must_use]
pub(crate) enum Intent {
    Handled,
    Close,
    Copy { text: String, cut: bool },
    Paste,
    Save(SaveRequest),
}

impl FilePreview {
    /// Only for a complete byte response from a negotiated safe-save source.
    /// Selection identity and capability checks belong to the caller. Never
    /// promote text previews, historical content or diffs through this path.
    pub(crate) fn complete(
        title: String,
        bytes: Vec<u8>,
        baseline: Baseline,
        encoding: Option<Encoding>,
    ) -> Result<Self, &'static str> {
        if title.starts_with("[truncated] ") {
            return Err("Truncated preview cannot be edited");
        }
        let doc = Document::complete(bytes, baseline, encoding)?;
        Ok(Self {
            standalone: false,
            body: Body::Text(Box::new(Reader::new(&title, doc))),
            title,
            cached: None,
        })
    }

    pub(crate) fn dirty(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.doc.dirty || r.doc.saving())
    }

    pub(crate) fn captured(&self) -> bool {
        matches!(&self.body, Body::Text(r) if r.drag.is_some())
    }

    pub(crate) fn is_text(&self) -> bool {
        matches!(self.body, Body::Text(_))
    }

    pub(super) fn reader_mut(&mut self) -> Option<&mut Reader> {
        self.cached = None;
        match &mut self.body {
            Body::Text(r) => Some(r),
            _ => None,
        }
    }

    pub(crate) fn cancel_capture(&mut self) {
        if let Some(r) = self.reader_mut() {
            r.drag = None;
            r.click = None;
            r.hover = None;
            r.doc.break_group();
        }
    }

    pub(crate) fn request_close(&mut self) -> Intent {
        self.reader_mut().map_or(Intent::Close, Reader::close)
    }

    /// One-based logical line and grapheme column, independent of wrapping.
    pub(crate) fn locate(&mut self, line: usize, column: usize) {
        if let Some(r) = self.reader_mut() {
            r.goto(line, column);
        }
    }

    pub(crate) fn key(&mut self, key: &crate::input::TerminalKey) -> Intent {
        self.reader_mut().map_or(Intent::Handled, |r| r.key(key))
    }

    /// Pass absolute terminal coordinates and the actual pane_surface.
    pub(crate) fn mouse(&mut self, area: Rect, event: MouseEvent, speed: usize) -> Intent {
        self.reader_mut()
            .map_or(Intent::Handled, |r| r.mouse(area, event, speed))
    }

    /// Also accepts bracketed paste. Deliver to the originating focused view.
    pub(crate) fn paste(&mut self, value: &str) {
        if let Some(r) = self.reader_mut() {
            r.paste(value);
        }
    }

    /// Synchronous callback before routing the next input. Never delete a cut
    /// selection until the clipboard write succeeds.
    pub(crate) fn copied(&mut self, text: &str, cut: bool, ok: bool) {
        if let Some(r) = self.reader_mut() {
            let range = r.doc.current.selection();
            if !ok {
                r.doc.message = "Copy failed".into();
            } else if cut && r.doc.editable() && &r.doc.current.text[range] == text {
                r.insert("", false);
                r.doc.message = "Cut".into();
            } else {
                r.doc.message = "Copied".into();
            }
        }
    }

    /// Supply only a definitive failure or a freshly verified version.
    pub(crate) fn saved(
        &mut self,
        request: &SaveRequest,
        result: Result<Baseline, String>,
    ) -> Intent {
        if let Some(r) = self.reader_mut() {
            if r.doc.finish(request, result) && r.close_after_save {
                return Intent::Close;
            }
            if !r.doc.saving() {
                r.close_after_save = false;
            }
        }
        Intent::Handled
    }
}
