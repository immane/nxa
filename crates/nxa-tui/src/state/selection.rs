use super::*;

impl AppState {
    /// Starts a body selection at one window point, replacing any
    /// previous selection outright.
    pub fn begin_body_selection(&mut self, row: usize, col: usize) {
        self.text_selection = Some(TextSelection::Body {
            anchor: SelPoint { row, col },
            head: SelPoint { row, col },
        });
    }
    /// Extends the live body selection to a new head point. A no-op
    /// unless a body selection is in progress.
    pub fn extend_body_selection(&mut self, row: usize, col: usize) {
        if let Some(TextSelection::Body { head, .. }) = self.text_selection.as_mut() {
            *head = SelPoint { row, col };
        }
    }
    /// Starts a composer selection at one draft character offset. A click
    /// also parks the caret there, so typing after a click inserts where
    /// the user pointed instead of where the caret happened to be.
    pub fn begin_composer_selection(&mut self, offset: usize) {
        self.text_selection = Some(TextSelection::Composer {
            anchor: offset,
            head: offset,
        });
        self.composer_caret = offset.min(self.composer.chars().count());
        self.composer_caret_byte = self
            .composer
            .char_indices()
            .nth(self.composer_caret)
            .map_or(self.composer.len(), |(byte, _)| byte);
        self.touch_caret();
    }
    /// Extends the live composer selection. A no-op unless a composer
    /// selection is in progress.
    pub fn extend_composer_selection(&mut self, offset: usize) {
        if let Some(TextSelection::Composer { head, .. }) = self.text_selection.as_mut() {
            *head = offset;
        }
    }
    /// Clears any drag selection. Called wherever rows or the draft can
    /// move: scrolling, folding, edits, submits, and new events.
    pub fn clear_text_selection(&mut self) {
        self.text_selection = None;
    }
    /// Borrows the live drag selection, if any.
    #[must_use]
    pub fn text_selection(&self) -> Option<TextSelection> {
        self.text_selection
    }
    /// Normalized body selection as `(row, start, len)` per covered
    /// window row, columns clamped to each line. Covered blank rows
    /// keep a zero-length entry so yanked text preserves line breaks.
    /// `None` when no body selection is live. The caller supplies the
    /// same window rows the highlight was drawn from.
    #[must_use]
    pub fn selection_body_rows(&self, lines: &[String]) -> Option<Vec<(usize, usize, usize)>> {
        let (anchor, head) = match self.text_selection {
            Some(TextSelection::Body { anchor, head }) => (anchor, head),
            _ => return None,
        };
        let (first, last) = if (anchor.row, anchor.col) <= (head.row, head.col) {
            (anchor, head)
        } else {
            (head, anchor)
        };
        if lines.is_empty() || first.row >= lines.len() {
            return None;
        }
        let mut rows = Vec::new();
        let last_row = last.row.min(lines.len() - 1);
        for (row, line) in lines.iter().enumerate().take(last_row + 1).skip(first.row) {
            let len = line.chars().count();
            let (start, end) = if first.row == last.row {
                (first.col.min(len), last.col.min(len))
            } else if row == first.row {
                (first.col.min(len), len)
            } else if row == last.row {
                (0, last.col.min(len))
            } else {
                (0, len)
            };
            let (start, end) = (start.min(end), start.max(end));
            rows.push((row, start, end - start));
        }
        Some(rows)
    }
    /// Selected body text for the given window rows, joined as shown.
    /// `None` when no body selection is live or no row is covered; an
    /// all-blank cover yields an empty string, which callers treat as
    /// nothing to copy.
    #[must_use]
    pub fn body_selection_text(&self, lines: &[String]) -> Option<String> {
        let rows = self.selection_body_rows(lines)?;
        if rows.is_empty() {
            return None;
        }
        let mut out = String::new();
        for (index, (row, start, len)) in rows.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            let text = lines.get(*row).map(String::as_str).unwrap_or("");
            out.extend(text.chars().skip(*start).take(*len));
        }
        Some(out)
    }
    /// Normalized composer selection as `(start, len)` draft character
    /// offsets, clamped to the draft. Empty and non-composer selections
    /// yield `None`.
    #[must_use]
    pub fn composer_selection_range(&self) -> Option<(usize, usize)> {
        let (anchor, head) = match self.text_selection {
            Some(TextSelection::Composer { anchor, head }) => (anchor, head),
            _ => return None,
        };
        let len = self.composer.chars().count();
        let (start, end) = (anchor.min(head).min(len), anchor.max(head).min(len));
        (start < end).then_some((start, end - start))
    }
    /// Selected composer text for the normalized range.
    #[must_use]
    pub fn composer_selection_text(&self) -> Option<String> {
        let (start, len) = self.composer_selection_range()?;
        Some(self.composer.chars().skip(start).take(len).collect())
    }
}
