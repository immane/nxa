use super::*;

impl AppState {
    /// Total wrapped height of all retained entries at `width`, using cached
    /// per-entry heights so a redraw never re-measures unchanged entries.
    #[must_use]
    pub fn total_height(&self, width: usize) -> usize {
        let width = width.max(1);
        self.entries
            .iter()
            .map(|entry| entry.wrapped_len(width))
            .sum()
    }
    /// True when the frame must reserve a row for the truncation/scrollback
    /// indicator: dropped entries exist or the window hides lines above it.
    #[must_use]
    pub fn truncation_indicator(&self, width: usize, height: usize) -> bool {
        self.dropped_entries > 0
            || self.total_height(width) > height.max(1).saturating_add(self.scrollback)
    }
    /// Bottom-anchored visible window. Only entries intersecting the window
    /// are measured (cached) and only the visible slice of each is
    /// materialized; older entries are counted, never rendered.
    #[must_use]
    pub fn visible_lines(&self, width: usize, height: usize) -> VisibleView {
        let width = width.max(1);
        let height = height.max(1);
        let total = self.total_height(width);
        let need = height.saturating_add(self.scrollback);
        // First wrapped line index of the window; everything before it is
        // hidden above the viewport.
        let window_start = total.saturating_sub(need);
        let mut hidden_above = window_start;
        let mut lines: Vec<String> = Vec::with_capacity(height.min(need));
        let mut styles: Vec<Vec<StyledRun>> = Vec::with_capacity(height.min(need));
        let mut titles = Vec::with_capacity(height.min(need));
        let mut cursor = 0usize;
        for entry in &self.entries {
            if lines.len() >= need {
                break;
            }
            let entry_height = entry.wrapped_len(width);
            let entry_start = cursor;
            cursor += entry_height;
            if cursor <= window_start {
                continue;
            }
            let skip = window_start.saturating_sub(entry_start);
            let take = need - lines.len();
            let before = lines.len();
            entry.render_range(width, skip, take, &mut lines, &mut styles);
            let header_rows = entry.title_height(width);
            titles.extend(
                (skip..skip + lines.len() - before)
                    .map(|row| (row < header_rows).then_some(entry.kind)),
            );
        }
        // Drop the below-the-fold scrollback, then cap to the body height.
        // Both vecs stay in lockstep: every slice applies to the pair.
        if self.scrollback >= lines.len() {
            lines.clear();
            styles.clear();
            titles.clear();
        } else {
            lines.truncate(lines.len() - self.scrollback);
            styles.truncate(lines.len());
            titles.truncate(lines.len());
        }
        if lines.len() > height {
            let excess = lines.len() - height;
            lines.drain(..excess);
            styles.drain(..excess);
            titles.drain(..excess);
            hidden_above += excess;
        }
        debug_assert_eq!(
            lines.len(),
            styles.len(),
            "styles ride alongside lines through every window slice"
        );
        VisibleView {
            lines,
            styles,
            titles,
            hidden_above,
            retention_truncated: self.dropped_entries > 0,
        }
    }
    /// Moves the viewport selection; the live tail re-follows on new output.
    pub fn move_selection(&mut self, delta: isize) {
        self.clear_text_selection();
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() - 1;
        let next = match self.selected {
            Some(index) => (index as isize + delta).clamp(0, last as isize) as usize,
            None => {
                if delta < 0 {
                    last.saturating_sub(delta.unsigned_abs() - 1)
                } else {
                    last
                }
            }
        };
        self.selected = Some(next);
        self.ensure_visible();
    }
    /// Keeps the selected entry inside the viewport window. Without a
    /// selection the user's scroll position is preserved (only clamped), so
    /// PageUp survives every subsequent frame's viewport recalculation.
    pub(super) fn ensure_visible(&mut self) {
        let (width, height) = (self.viewport.0.max(1), self.viewport.1.max(1));
        let total = self.total_height(width);
        let max_scroll = total.saturating_sub(height.min(total));
        let Some(selected) = self.selected else {
            self.scrollback = self.scrollback.min(max_scroll);
            return;
        };
        if total <= height {
            self.scrollback = 0;
            return;
        }
        let mut start = 0;
        let mut selected_range = (0, 0);
        for (index, entry) in self.entries.iter().enumerate() {
            let len = entry.wrapped_len(width);
            if index == selected {
                selected_range = (start, start + len);
            }
            start += len;
        }
        let (sel_start, sel_end) = selected_range;
        if sel_end.saturating_sub(sel_start) > height {
            // An expanded card cannot fit at once. Keep a window already
            // inside it; otherwise pin its header. Following its bottom on
            // the next redraw would make the collapse affordance disappear.
            let window_start = total.saturating_sub(self.scrollback + height);
            if window_start < sel_start || window_start + height > sel_end {
                self.scrollback = total.saturating_sub(sel_start + height);
            }
            self.scrollback = self.scrollback.min(max_scroll);
            return;
        }
        let bottom_hidden = total.saturating_sub(sel_end);
        if bottom_hidden < self.scrollback {
            // Selection moved down past the window: follow it.
            self.scrollback = bottom_hidden;
        } else if sel_start < total.saturating_sub(self.scrollback.saturating_add(height)) {
            // Selection moved up past the window: pin its top.
            self.scrollback = total.saturating_sub(sel_start.saturating_add(height));
        }
        self.scrollback = self.scrollback.min(max_scroll);
    }
    /// Toggles folding for entry `index` (0 is the oldest). Returns false
    /// for out-of-range indices and path/status-only tool cards.
    pub fn toggle_fold(&mut self, index: usize) -> bool {
        match self.entries.get_mut(index) {
            Some(entry) if entry.path_only_tool => false,
            Some(entry) => {
                entry.folded = !entry.folded;
                self.clear_text_selection();
                true
            }
            None => false,
        }
    }
    /// Maps a visible row to a tool header, including wrapped header rows.
    /// Uses the same heights/window as rendering; body and separator rows do
    /// not toggle, so output remains available for drag selection.
    #[must_use]
    pub fn tool_header_at(&self, row: usize) -> Option<usize> {
        let (width, height) = self.viewport;
        let position = self
            .total_height(width)
            .saturating_sub(height.max(1) + self.scrollback)
            + row;
        let mut start = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            if matches!(entry.kind, EntryKind::Tool | EntryKind::Reasoning)
                && !entry.path_only_tool
                && (start..start + entry.title_height(width)).contains(&position)
            {
                return Some(index);
            }
            start += entry.wrapped_len(width);
        }
        None
    }
    /// Visible tool card under a pointer, excluding blank separator rows.
    #[must_use]
    pub fn tool_entry_at(&self, row: usize) -> Option<usize> {
        if row >= self.viewport.1 {
            return None;
        }
        let (width, height) = self.viewport;
        let position = self
            .total_height(width)
            .saturating_sub(height + self.scrollback)
            + row;
        let mut start = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            let len = entry.wrapped_len(width);
            let clickable_len = if entry.kind == EntryKind::Reasoning {
                entry.title_height(width)
            } else {
                len.saturating_sub(1)
            };
            if matches!(entry.kind, EntryKind::Tool | EntryKind::Reasoning)
                && !entry.path_only_tool
                && (start..start + clickable_len).contains(&position)
            {
                return Some(index);
            }
            start += len;
        }
        None
    }
    /// Monotonic retained-entry identity, stable when new events or retention
    /// drops arrive between a pointer press and release.
    #[must_use]
    pub fn tool_identity_at(&self, row: usize) -> Option<usize> {
        self.tool_entry_at(row)
            .map(|index| self.dropped_entries + index)
    }
    /// Inspection only: pin the clicked card in view without changing input
    /// focus, dispatching a command, or granting an approval.
    pub fn toggle_tool_at_row(&mut self, row: usize) -> bool {
        let Some(index) = self.tool_entry_at(row) else {
            return false;
        };
        self.toggle_fold(index);
        self.selected = Some(index);
        let (width, height) = self.viewport;
        let start: usize = self
            .entries
            .iter()
            .take(index)
            .map(|entry| entry.wrapped_len(width))
            .sum();
        self.scrollback = self.total_height(width).saturating_sub(start + height);
        self.ensure_visible();
        true
    }
    /// Folds all foldable entries; path/status-only cards remain visible.
    pub fn fold_all(&mut self) {
        self.clear_text_selection();
        for entry in &mut self.entries {
            entry.folded = !entry.path_only_tool;
        }
    }
    /// Unfolds every retained entry.
    pub fn unfold_all(&mut self) {
        self.clear_text_selection();
        for entry in &mut self.entries {
            entry.folded = false;
        }
    }
    /// Scrolls the viewport up by `lines` wrapped lines, clamped to the
    /// available history.
    pub fn scroll_up(&mut self, lines: usize) {
        self.clear_text_selection();
        let (width, height) = (self.viewport.0.max(1), self.viewport.1.max(1));
        let total = self.total_height(width);
        let max = total.saturating_sub(height.min(total));
        self.scrollback = self.scrollback.saturating_add(lines).min(max);
    }
    /// Scrolls the viewport down by `lines` wrapped lines.
    pub fn scroll_down(&mut self, lines: usize) {
        self.clear_text_selection();
        self.scrollback = self.scrollback.saturating_sub(lines);
        if self.scrollback == 0 {
            self.selected = None;
        }
    }
    /// Jumps to the oldest, middle, or newest visible viewport position.
    pub fn scroll_landmark(&mut self, landmark: ViewportLandmark) {
        let (width, height) = (self.viewport.0.max(1), self.viewport.1.max(1));
        let max = self.total_height(width).saturating_sub(height);
        self.clear_text_selection();
        self.scrollback = match landmark {
            ViewportLandmark::Top => max,
            ViewportLandmark::Middle => max / 2,
            ViewportLandmark::Bottom => 0,
        };
        self.selected = None;
    }
    /// Caches the last viewport geometry for selection math. Preserves an
    /// existing scroll position when nothing is selected.
    pub fn set_viewport(&mut self, width: usize, height: usize) {
        let header_pinned = self.selected.is_some_and(|index| {
            let start: usize = self
                .entries
                .iter()
                .take(index)
                .map(|entry| entry.wrapped_len(self.viewport.0))
                .sum();
            self.total_height(self.viewport.0)
                .saturating_sub(self.scrollback + self.viewport.1)
                == start
        });
        self.viewport = (width.max(1), height.max(1));
        let (width, height) = self.viewport;
        let total = self.total_height(width);
        let max_scroll = total.saturating_sub(height.min(total));
        if header_pinned && let Some(index) = self.selected {
            let start: usize = self
                .entries
                .iter()
                .take(index)
                .map(|entry| entry.wrapped_len(width))
                .sum();
            self.scrollback = total.saturating_sub(start + height);
        }
        self.scrollback = self.scrollback.min(max_scroll);
        self.ensure_visible();
    }
    /// Selected entry index, if any.
    #[must_use]
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }
    #[must_use]
    pub fn scrollback(&self) -> usize {
        self.scrollback
    }
    /// Last viewport body height in wrapped lines, for page scrolling.
    #[must_use]
    pub fn viewport_height(&self) -> usize {
        self.viewport.1
    }
    /// Last viewport body width in columns, for selection math.
    #[must_use]
    pub fn viewport_width(&self) -> usize {
        self.viewport.0
    }
    /// Records the pointer geometry the renderer just laid out.
    pub fn set_pointer_geometry(&mut self, geometry: PointerGeometry) {
        self.pointer_geometry = geometry;
    }
    /// Returns the last recorded pointer geometry.
    #[must_use]
    pub fn pointer_geometry(&self) -> PointerGeometry {
        self.pointer_geometry
    }
}
