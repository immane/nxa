use super::*;

impl AppState {
    /// Records a frontend notice (replies, errors) as a system entry.
    pub fn notice(&mut self, line: &str) {
        let clean = sanitize(line);
        let mut entry = Entry::new(EntryKind::System, "system");
        for part in clean.split('\n') {
            entry.push_line(part);
        }
        self.push_entry(entry);
    }
    /// Lines hidden below the viewport bottom.
    /// Shows a header toast for `ttl`. Replaces any live toast.
    pub fn set_toast(&mut self, text: impl Into<String>, ttl: Duration) {
        self.toast = Some(Toast {
            text: text.into(),
            deadline: Instant::now() + ttl,
        });
    }
    /// Borrows the live toast text, if one is showing. Expired toasts
    /// read as absent without needing a mutation.
    #[must_use]
    pub fn toast(&self) -> Option<&str> {
        self.toast.as_ref().and_then(|toast| {
            if Instant::now() < toast.deadline {
                Some(toast.text.as_str())
            } else {
                None
            }
        })
    }
    /// Clears a just-expired toast, reporting whether a redraw is due.
    /// The tick calls this so the confirmation vanishes on its own.
    pub fn poll_toast_expired(&mut self) -> bool {
        let expired = matches!(&self.toast, Some(toast) if Instant::now() >= toast.deadline);
        if expired {
            self.toast = None;
        }
        expired
    }
    /// Current status line text.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.status
    }
    /// Advances the footer spinner while the model or a tool is running.
    /// Returns true when a redraw can show a different frame.
    pub fn tick_tool_animation(&mut self) -> bool {
        if !matches!(self.status.as_str(), "running" | "executing tool") {
            return false;
        }
        self.tool_spinner_frame = (self.tool_spinner_frame + 1) % 10;
        true
    }
    /// Current footer spinner frame, in the range `0..10`.
    #[must_use]
    pub fn tool_spinner_frame(&self) -> usize {
        self.tool_spinner_frame
    }
}
