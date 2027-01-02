use super::*;

impl AppState {
    /// Drops the oldest retained entries until both the entry count and the
    /// aggregate byte budgets hold.
    pub(super) fn trim_retention(&mut self) {
        while self.entries.len() > MAX_RETAINED_ENTRIES
            || (self.retained_bytes > MAX_RETAINED_BYTES && self.entries.len() > 1)
        {
            let Some(entry) = self.entries.pop_front() else {
                break;
            };
            self.retained_bytes = self.retained_bytes.saturating_sub(entry.retained_bytes());
            self.dropped_entries += 1;
            if let Some(selected) = self.selected.as_mut() {
                *selected = selected.saturating_sub(1);
            }
        }
    }
    pub(super) fn push_entry(&mut self, mut entry: Entry) {
        entry.preview_lines = self.settings.display.tool_preview_lines;
        entry.height_cache.set(None);
        self.retained_bytes += entry.retained_bytes();
        self.entries.push_back(entry);
        self.trim_retention();
        if self.scrollback == 0 {
            self.selected = None;
        }
    }
    /// Mutates the tail entry and re-accounts its retained bytes.
    pub(super) fn mutate_tail(&mut self, change: impl FnOnce(&mut Entry)) {
        let (before, after) = {
            let tail = self.entries.back_mut().expect("tail entry exists");
            let before = tail.retained_bytes();
            change(tail);
            (before, tail.retained_bytes())
        };
        self.retained_bytes = self.retained_bytes - before + after;
        self.trim_retention();
    }
    pub(super) fn ensure_stream_entry(&mut self, kind: EntryKind, title: &str, stream: StreamKey) {
        let adjacent = self.entries.back().is_some_and(|tail| {
            tail.kind == kind
                && (!tail.folded || tail.compact_prefix.is_some() || kind == EntryKind::Reasoning)
                && tail.stream.as_ref() == Some(&stream)
        });
        if !adjacent {
            let mut entry = Entry::new_stream(kind, title, stream);
            if kind == EntryKind::Tool {
                entry.compact_prefix = Some(0);
                entry.folded = true;
            }
            if kind == EntryKind::Reasoning {
                entry.folded = !self.show_reasoning;
            }
            self.push_entry(entry);
        }
    }
    /// Appends a fragment to the matching open stream entry, or starts a new
    /// entry when the previous presented entry is not the same identity.
    pub(super) fn push_stream_fragment(
        &mut self,
        kind: EntryKind,
        title: &str,
        stream: StreamKey,
        text: &str,
    ) {
        self.ensure_stream_entry(kind, title, stream);
        self.mutate_tail(|entry| entry.append_text(text));
    }
    /// Appends a finalized line, coalescing into the tail entry on
    /// kind+title match when that entry is not a stream or folded.
    #[cfg(test)]
    pub(super) fn push_line(&mut self, kind: EntryKind, title: String, line: String) {
        let title = bounded_title(&title);
        let coalesce = self.entries.back().is_some_and(|tail| {
            tail.kind == kind && tail.title == title && !tail.folded && tail.stream.is_none()
        });
        if !coalesce {
            self.push_entry(Entry::new(kind, &title));
        }
        self.mutate_tail(|entry| entry.push_line(&line));
    }
    #[cfg(test)]
    pub(super) fn push_tool(&mut self, title: String, lines: Vec<String>) {
        self.push_tool_with_fold(title, lines, false);
    }
    pub(super) fn push_tool_with_fold(&mut self, title: String, lines: Vec<String>, folded: bool) {
        let mut entry = Entry::new(EntryKind::Tool, &title);
        for line in lines {
            entry.push_line(&line);
        }
        entry.folded = folded;
        self.push_entry(entry);
    }
    pub(super) fn push_system(&mut self, line: String) {
        let mut entry = Entry::new(EntryKind::System, "system");
        entry.push_line(&line);
        self.push_entry(entry);
    }
    /// Records a user submission in the viewport (the runtime send itself
    /// goes through a [`nxa_core::Command`], never through this method).
    /// The sanitized input also joins the bounded recall history, and any
    /// in-progress recall is abandoned.
    pub fn record_submitted(&mut self, input: &str) {
        self.clear_text_selection();
        let clean = sanitize(input);
        let mut entry = Entry::new(EntryKind::User, "you");
        for line in clean.split('\n') {
            entry.push_line(line);
        }
        self.push_entry(entry);
        self.scrollback = 0;
        self.selected = None;
        self.remember_draft(&clean);
    }
    /// Make text recallable without representing it as an accepted user turn.
    pub fn remember_draft(&mut self, input: &str) {
        let clean = sanitize(input);
        if !clean.is_empty() && self.composer_history.last() != Some(&clean) {
            self.composer_history.push(clean);
            while self.composer_history.len() > MAX_HISTORY_ENTRIES {
                self.composer_history.remove(0);
            }
        }
        self.history_cursor = None;
        self.history_stash.clear();
    }
    /// Displays restored records through the normal sanitized retention path.
    /// No live events, approvals, or tool execution are restored.
    pub fn record_restored_history(&mut self, items: &[nxa_core::provider::ModelContextItem]) {
        use nxa_core::provider::ModelContextItem;

        for (index, item) in items.iter().enumerate() {
            if let Some(reasoning) = item.reasoning().filter(|text| !text.is_empty()) {
                let mut entry = Entry::new(EntryKind::Reasoning, "thinking · saved");
                for line in sanitize(reasoning).split('\n') {
                    entry.push_line(line);
                }
                entry.folded = !self.show_reasoning;
                self.push_entry(entry);
            }
            let (kind, title, text, folded) = match item {
                ModelContextItem::UserText(text) => {
                    self.record_submitted(text.as_str());
                    continue;
                }
                ModelContextItem::UserImage { text, .. } => {
                    self.record_submitted(&format!(
                        "{}\n[Image attachment]",
                        text.as_ref().map_or("", |text| text.as_str())
                    ));
                    continue;
                }
                ModelContextItem::ChildCompletion(result) => (
                    EntryKind::Tool,
                    format!(
                        "Explore {} · {}",
                        result.job().as_str(),
                        result.status().as_str()
                    ),
                    result.text().to_owned(),
                    true,
                ),
                ModelContextItem::AssistantText { text, .. } => (
                    EntryKind::Assistant,
                    "assistant · saved".to_owned(),
                    text.as_str().to_owned(),
                    false,
                ),
                ModelContextItem::ToolResult {
                    call,
                    item_key,
                    provider_ref,
                    tool,
                    outcome,
                } if is_path_only_tool(tool.name()) => {
                    // Search preceding records, not retained presentation entries.
                    // All correlation fields must agree; repeated call IDs in a
                    // later run must not borrow an older call's path.
                    let args = items[..index]
                        .iter()
                        .rev()
                        .find(|item| match item {
                            ModelContextItem::UserText(_) | ModelContextItem::UserImage { .. } => {
                                true
                            }
                            ModelContextItem::AssistantCall {
                                call: candidate, ..
                            } => candidate.call() == call,
                            ModelContextItem::AssistantDeniedCall {
                                call: candidate, ..
                            } => candidate == call,
                            _ => false,
                        })
                        .and_then(|item| match item {
                            ModelContextItem::AssistantCall {
                                call: candidate,
                                item_key: key,
                                provider_ref: reference,
                                ..
                            } if candidate.tool() == tool
                                && key == item_key
                                && reference == provider_ref =>
                            {
                                Some(candidate.args().as_str())
                            }
                            _ => None,
                        });
                    (
                        EntryKind::Tool,
                        format!(
                            "{} · saved · {:?} · {:?}",
                            tool.name(),
                            outcome.status(),
                            outcome.effect()
                        ),
                        tool_path(tool.name(), args),
                        false,
                    )
                }
                ModelContextItem::ToolResult { tool, outcome, .. } => (
                    EntryKind::Tool,
                    format!(
                        "{} · saved · {:?} · {:?}",
                        tool.name(),
                        outcome.status(),
                        outcome.effect()
                    ),
                    outcome.content().to_owned(),
                    true,
                ),
                ModelContextItem::AssistantCall { .. }
                | ModelContextItem::AssistantDeniedCall { .. }
                | ModelContextItem::AssistantReasoning { .. } => continue,
            };
            let mut entry = Entry::new(kind, &title);
            for line in sanitize(&text).split('\n') {
                entry.push_line(line);
            }
            entry.folded = folded;
            if let ModelContextItem::ToolResult { outcome, .. } = item {
                entry.truncated |= outcome.is_truncated();
            }
            if let ModelContextItem::ToolResult { tool, .. } = item
                && is_path_only_tool(tool.name())
            {
                entry.path_only_tool = true;
            }
            self.push_entry(entry);
        }
    }
    /// Recalls the previous submitted input into the composer (`Up`).
    /// Returns false when there is no history to show. Manual edits abandon
    /// the recall position (see [`AppState::composer_type`]).
    pub fn recall_prev(&mut self) -> bool {
        self.clear_text_selection();
        if self.composer_history.is_empty() {
            return false;
        }
        let cursor = match self.history_cursor {
            None => {
                self.history_stash = std::mem::take(&mut self.composer);
                self.composer_history.len() - 1
            }
            Some(index) => index.saturating_sub(1),
        };
        self.history_cursor = Some(cursor);
        self.composer = self.composer_history[cursor].clone();
        self.composer_caret = self.composer.chars().count();
        self.composer_caret_byte = self.composer.len();
        self.touch_caret();
        true
    }
    /// Recalls the next submitted input (`Down`); walking past the newest
    /// entry restores the stashed live draft. Returns false when no recall
    /// is in progress.
    pub fn recall_next(&mut self) -> bool {
        self.clear_text_selection();
        let Some(cursor) = self.history_cursor else {
            return false;
        };
        if cursor + 1 < self.composer_history.len() {
            self.history_cursor = Some(cursor + 1);
            self.composer = self.composer_history[cursor + 1].clone();
        } else {
            self.history_cursor = None;
            self.composer = std::mem::take(&mut self.history_stash);
        }
        self.composer_caret = self.composer.chars().count();
        self.composer_caret_byte = self.composer.len();
        self.touch_caret();
        true
    }
    /// Full retained transcript (titles plus sanitized body lines) for the
    /// non-terminal fallback. Bounded by [`MAX_RETAINED_BYTES`] and
    /// [`MAX_RETAINED_ENTRIES`].
    #[must_use]
    pub fn transcript(&self) -> Vec<String> {
        let mut out = Vec::new();
        for entry in &self.entries {
            out.push(format!("[{:?}] {}", entry.kind, entry.title));
            if entry.kind == EntryKind::Reasoning && entry.folded {
                continue;
            }
            out.extend(entry.lines.iter().cloned());
            if entry.truncated {
                out.push("[output truncated to presentation bound]".to_owned());
            }
        }
        out
    }
    /// Last applied per-run sequence number, if any event arrived.
    #[must_use]
    pub fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }
    /// Retained entry count (bounded by [`MAX_RETAINED_ENTRIES`]).
    #[must_use]
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
    /// Aggregate retained presentation bytes (bounded by
    /// [`MAX_RETAINED_BYTES`]).
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.retained_bytes
    }
    /// Borrows one retained entry by index (0 is the oldest).
    #[must_use]
    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }
}

impl Entry {
    pub(super) fn append_open(&mut self, text: &str) {
        self.height_cache.set(None);
        if self.compact_prefix.is_some() {
            let Some(mut line) = self.lines.pop() else {
                self.push_new_line(text);
                return;
            };
            self.bytes -= LINE_OVERHEAD + line.len();
            line.push_str(text);
            self.push_new_line(&line);
            return;
        }
        let Some(last) = self.lines.last_mut() else {
            self.push_new_line(text);
            return;
        };
        let remaining = MAX_ENTRY_BYTES.saturating_sub(self.bytes);
        if remaining == 0 {
            self.truncated = true;
            return;
        }
        if text.len() <= remaining {
            last.push_str(text);
            self.bytes += text.len();
        } else {
            let prefix = safe_prefix(text, remaining);
            last.push_str(prefix);
            self.bytes += prefix.len();
            self.truncated = true;
        }
    }
    /// Appends a streamed fragment, preserving real newlines: completed
    /// segments become lines, the trailing segment stays open for the next
    /// fragment, and a trailing newline closes the current line without
    /// materializing a stray empty one.
    pub(super) fn append_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut segments = text.split('\n').peekable();
        while let Some(segment) = segments.next() {
            let more = segments.peek().is_some();
            if !more && segment.is_empty() {
                // Trailing newline: close the current line; the next
                // fragment starts a fresh one.
                self.open_line = false;
                break;
            }
            if self.open_line {
                self.append_open(segment);
            } else {
                self.push_new_line(segment);
            }
            self.open_line = !more;
        }
    }
    pub(super) fn compute_height(&self, width: usize) -> usize {
        // Every entry ends with one blank separator row so messages never
        // run together; see `render_range`, which must emit the same count.
        // Assistant bodies render as Markdown: the parsed logical lines (not
        // the raw stored lines) are what both height and rendering measure.
        if self.folded && self.compact_prefix.is_none() {
            return self.title_height(width) + 1;
        }
        let body_width = body_width(width);
        let mut height = wrapped_height(&self.display_title(), width);
        if self.kind == EntryKind::Assistant {
            for rich in markdown::render_body(&self.lines, body_width) {
                height += wrapped_height(&rich.visible_text(), body_width);
            }
        } else {
            for line in self.visible_body() {
                height += wrapped_height(line, body_width);
            }
        }
        if self.truncated {
            height += wrapped_height(TRUNCATION_MARKER, body_width);
        }
        height + 1
    }
    pub(super) fn display_title(&self) -> String {
        match self.compact_prefix {
            Some(prefix) if self.folded => {
                let hidden = self.lines.len().saturating_sub(prefix + self.preview_lines);
                format!(
                    "{}  [▸ preview · {hidden} earlier lines · click to expand]",
                    self.title
                )
            }
            Some(_) => format!("{}  [▾ expanded · click to collapse]", self.title),
            None => self.title.clone(),
        }
    }
    pub(super) fn folded_title(&self, width: usize) -> String {
        if self.kind == EntryKind::Reasoning && self.stream.is_some() {
            let prefix = "▸ thinking · ";
            let mut remaining = width.saturating_sub(display_width(prefix));
            if remaining == 0 {
                return chunks(prefix, width).next().unwrap_or_default().to_owned();
            }
            let line = self
                .lines
                .iter()
                .rev()
                .map(|s| s.trim_end())
                .find(|s| !s.is_empty())
                .unwrap_or("");
            let mut start = line.len();
            for (index, ch) in line.char_indices().rev() {
                let Some(rest) = remaining.checked_sub(display_width_char(ch)) else {
                    break;
                };
                remaining = rest;
                start = index;
            }
            return format!("{prefix}{}", &line[start..]);
        }
        folded_text(&self.title, self.lines.len())
    }
    /// Marks streamed output truncation without adding a line.
    pub(super) fn mark_truncated(&mut self) {
        self.truncated = true;
    }
    pub(super) fn new(kind: EntryKind, title: &str) -> Self {
        let title = bounded_title(title);
        let bytes = title.len();
        Self {
            preview_lines: TOOL_PREVIEW_LINES,
            kind,
            title,
            lines: Vec::new(),
            folded: false,
            truncated: false,
            bytes,
            stream: None,
            open_line: false,
            height_cache: Cell::new(None),
            compact_prefix: None,
            tool_call: None,
            tool_name: None,
            path_only_tool: false,
        }
    }
    pub(super) fn new_stream(kind: EntryKind, title: &str, stream: StreamKey) -> Self {
        let mut entry = Self::new(kind, title);
        entry.stream = Some(stream);
        entry
    }
    /// Appends one finalized line, charging overhead and bytes and keeping a
    /// UTF-8-safe prefix when the bound is reached.
    pub(super) fn push_line(&mut self, line: &str) {
        self.push_new_line(line);
        self.open_line = false;
    }
    pub(super) fn push_new_line(&mut self, text: &str) {
        self.height_cache.set(None);
        if let Some(prefix) = self.compact_prefix {
            // Preserve metadata and the newest output within the existing
            // byte budget, rather than freezing a prefix of long output.
            while self.lines.len() > prefix
                && MAX_ENTRY_BYTES.saturating_sub(self.bytes) < LINE_OVERHEAD + text.len()
            {
                let removed = self.lines.remove(prefix);
                self.bytes -= LINE_OVERHEAD + removed.len();
                self.truncated = true;
            }
        }
        let remaining = MAX_ENTRY_BYTES.saturating_sub(self.bytes);
        if remaining < LINE_OVERHEAD {
            self.truncated = true;
            return;
        }
        let capacity = remaining - LINE_OVERHEAD;
        if text.len() <= capacity {
            self.bytes += LINE_OVERHEAD + text.len();
            self.lines.push(text.to_owned());
        } else {
            let retained = if self.compact_prefix.is_some() {
                safe_suffix(text, capacity)
            } else {
                safe_prefix(text, capacity)
            };
            self.bytes += LINE_OVERHEAD + retained.len();
            self.lines.push(retained.to_owned());
            self.truncated = true;
        }
    }
    /// Renders at most `take` wrapped lines of this entry into `out`,
    /// skipping the first `skip` lines. Skipped lines are never allocated, so
    /// an oversized entry intersecting the window materializes only the
    /// visible slice. Line counts match [`Entry::wrapped_len`] exactly,
    /// including the trailing blank separator row.
    ///
    /// `runs_out` receives one style-run list per emitted line, in lockstep
    /// with `out`: styles are width-neutral metadata and never change which
    /// lines are emitted.
    pub(super) fn render_range(
        &self,
        width: usize,
        skip: usize,
        take: usize,
        out: &mut Vec<String>,
        runs_out: &mut Vec<Vec<StyledRun>>,
    ) {
        if take == 0 {
            return;
        }
        let width = width.max(1);
        let limit = out.len().saturating_add(take);
        let out_base = out.len();
        let runs_base = runs_out.len();
        let mut index = 0usize;
        // Single choke point for emission: text goes through `emit_line`
        // (skip/take semantics in one place) and the style runs follow the
        // same decision, shifted past the body indent so both vecs agree.
        let mut emit = |text: &str, body: bool, row_runs: Vec<StyledRun>| -> bool {
            let before = out.len();
            let stop = emit_line(out, &mut index, skip, limit, text, body);
            if out.len() > before {
                let mut shifted = row_runs;
                if body {
                    for run in &mut shifted {
                        run.start += BODY_INDENT;
                    }
                }
                runs_out.push(shifted);
            }
            stop
        };
        if self.folded && self.compact_prefix.is_none() {
            let marker = self.folded_title(width);
            for chunk in chunks(&marker, width) {
                if emit(chunk, false, Vec::new()) {
                    return;
                }
            }
            emit("", false, Vec::new());
            return;
        }
        let title = self.display_title();
        for chunk in chunks(&title, width) {
            if emit(chunk, false, Vec::new()) {
                return;
            }
        }
        if title.is_empty() && emit("", false, Vec::new()) {
            return;
        }
        let body_width = body_width(width);
        if self.kind == EntryKind::Assistant {
            for rich in markdown::render_body(&self.lines, body_width) {
                let text = rich.visible_text();
                if text.is_empty() {
                    // A blank logical line (blank code row, hard break) is
                    // one row, mirroring `wrapped_height("") == 1`.
                    if emit("", true, Vec::new()) {
                        return;
                    }
                    continue;
                }
                let line_runs = rich.runs();
                let mut start = 0usize;
                for chunk in chunks(&text, body_width) {
                    let end = start + chunk.chars().count();
                    if emit(chunk, true, markdown::slice_runs(&line_runs, start, end)) {
                        return;
                    }
                    start = end;
                }
            }
        } else {
            for line in self.visible_body() {
                if line.is_empty() {
                    if emit("", true, Vec::new()) {
                        return;
                    }
                } else {
                    for chunk in chunks(line, body_width) {
                        if emit(chunk, true, Vec::new()) {
                            return;
                        }
                    }
                }
            }
        }
        if self.truncated {
            for chunk in chunks(TRUNCATION_MARKER, body_width) {
                if emit(chunk, true, Vec::new()) {
                    return;
                }
            }
        }
        emit("", false, Vec::new());
        debug_assert_eq!(
            runs_out.len().saturating_sub(runs_base),
            out.len().saturating_sub(out_base),
            "every emitted line carries exactly one run list"
        );
    }
    /// Retained bytes, for bound enforcement and tests.
    pub(super) fn retained_bytes(&self) -> usize {
        self.bytes
    }
    pub(super) fn title_height(&self, width: usize) -> usize {
        if self.folded && self.compact_prefix.is_none() {
            wrapped_height(&self.folded_title(width), width)
        } else {
            wrapped_height(&self.display_title(), width)
        }
    }
    pub(super) fn visible_body(&self) -> impl Iterator<Item = &String> {
        let prefix = self.compact_prefix.unwrap_or(0).min(self.lines.len());
        let start = if self.folded && self.compact_prefix.is_some() {
            prefix.max(self.lines.len().saturating_sub(self.preview_lines))
        } else {
            prefix
        };
        self.lines[..prefix]
            .iter()
            .chain(self.lines[start..].iter())
    }
    /// Wrapped line count at `width` (folded entries render one marker line).
    /// The cached result is reused while the cheap fingerprint is unchanged.
    pub(super) fn wrapped_len(&self, width: usize) -> usize {
        let width = width.max(1);
        let key = HeightKey {
            width,
            lines: self.lines.len(),
            folded: self.folded,
            truncated: self.truncated,
            title_len: self.title.len(),
            tail_len: self.lines.last().map_or(0, String::len),
            compact_prefix: self.compact_prefix,
        };
        if let Some(cache) = self.height_cache.get()
            && cache.key == key
        {
            return cache.height;
        }
        let height = self.compute_height(width);
        self.height_cache.set(Some(HeightCache { key, height }));
        height
    }
}

pub(super) fn is_path_only_tool(name: &str) -> bool {
    matches!(name, "host_read" | "host_list")
}
/// Only the structured path is displayable, never arbitrary argument fields
/// or result text. Live previews carry a tool-name prefix; saved args do not.
pub(super) fn tool_path(name: &str, args: Option<&str>) -> String {
    let path = args
        .and_then(|args| {
            let json = args
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix(' '))
                .unwrap_or(args);
            serde_json::from_str::<serde_json::Value>(json).ok()
        })
        .and_then(|value| value.get("path")?.as_str().map(str::to_owned))
        .filter(|path| !path.is_empty());
    let Some(path) = path else {
        return "path: [unavailable]".to_owned();
    };
    let clean = sanitize_approval(&path)
        .replace('\n', "\\n")
        .replace('\t', "\\t");
    let suffix = if clean.len() > MAX_TITLE_BYTES {
        " [path truncated]"
    } else {
        ""
    };
    format!("path: {}{suffix}", safe_prefix(&clean, MAX_TITLE_BYTES))
}
pub(super) fn safe_suffix(text: &str, capacity: usize) -> &str {
    let mut start = text.len().saturating_sub(capacity);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
/// Appends one wrapped line, honoring the skip offset and take budget.
/// Returns true when the budget is filled and rendering can stop.
pub(super) fn emit_line(
    out: &mut Vec<String>,
    index: &mut usize,
    skip: usize,
    limit: usize,
    text: &str,
    body: bool,
) -> bool {
    if out.len() >= limit {
        return true;
    }
    if *index >= skip {
        if body {
            let mut line = String::with_capacity(text.len() + BODY_INDENT);
            line.push_str("  ");
            line.push_str(text);
            out.push(line);
        } else {
            out.push(text.to_owned());
        }
    }
    *index += 1;
    out.len() >= limit
}
/// Display width of one character in terminal cells. Unprintable widths
/// fall back to 1, matching the historical count for tabs (whose true
/// advance is position-dependent and stays a documented limitation).
pub(super) fn display_width_char(char: char) -> usize {
    unicode_width::UnicodeWidthChar::width(char).unwrap_or(1)
}
/// Wrap width available to an indented body line.
pub(super) fn body_width(width: usize) -> usize {
    width.saturating_sub(BODY_INDENT).max(1)
}
/// Folded marker text; its own height is measured (a long title may wrap).
pub(super) fn folded_text(title: &str, hidden_lines: usize) -> String {
    format!("{title}  [folded, {hidden_lines} lines]")
}
/// Returns the longest prefix of `text` that is at most `max_bytes` long and
/// ends on a UTF-8 character boundary.
pub(super) fn safe_prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
/// Sanitizes a title, flattens it to one line, and bounds it to
/// [`MAX_TITLE_BYTES`] on a safe prefix. Applied on every insertion.
pub(super) fn bounded_title(raw: &str) -> String {
    let clean = sanitize(raw);
    let flattened = clean.replace('\n', " ");
    safe_prefix(&flattened, MAX_TITLE_BYTES).to_owned()
}
/// Sanitizes and bounds one approval-card field, flattening newlines.
pub(super) fn bounded_text(raw: &str, max_bytes: usize) -> (String, bool) {
    let clean = sanitize_approval(raw);
    let flattened = clean.replace('\n', " ");
    if flattened.len() <= max_bytes {
        (flattened, false)
    } else {
        (safe_prefix(&flattened, max_bytes).to_owned(), true)
    }
}
/// [`bounded_text`] for an optional field.
pub(super) fn bounded_optional_text(raw: Option<&str>, max_bytes: usize) -> (Option<String>, bool) {
    match raw {
        Some(text) => {
            let (bounded, cut) = bounded_text(text, max_bytes);
            (Some(bounded), cut)
        }
        None => (None, false),
    }
}
/// Rendered lines for one entry (used by tests to prove that wrapped heights
/// and rendering agree).
#[cfg(test)]
pub(super) fn render_entry_lines(entry: &Entry, width: usize) -> Vec<String> {
    render_entry_rows(entry, width).0
}
/// Rendered lines plus their style runs for one entry.
#[cfg(test)]
pub(super) fn render_entry_rows(entry: &Entry, width: usize) -> (Vec<String>, Vec<Vec<StyledRun>>) {
    let mut out = Vec::new();
    let mut runs = Vec::new();
    entry.render_range(width, 0, usize::MAX, &mut out, &mut runs);
    (out, runs)
}
