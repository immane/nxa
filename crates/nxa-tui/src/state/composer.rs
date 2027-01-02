use super::*;

impl AppState {
    /// Composer draft text.
    #[must_use]
    pub fn composer(&self) -> &str {
        &self.composer
    }
    /// Types one char at the caret, bounded by the command input limit. Control
    /// characters (including newline) and bidi formatting controls are
    /// rejected here. Newlines enter through [`Self::composer_newline`]
    /// or [`Self::composer_paste`].
    pub fn composer_type(&mut self, char: char) {
        self.clear_text_selection();
        if char.is_control() || is_bidi_format(char) {
            return;
        }
        if self.composer.len() < MAX_COMPOSER_BYTES {
            self.composer_limit_notified = false;
        }
        if self.composer.len() + char.len_utf8() <= MAX_COMPOSER_BYTES {
            self.composer.insert(self.composer_caret_byte, char);
            self.composer_caret += 1;
            self.composer_caret_byte += char.len_utf8();
            self.touch_caret();
            self.abandon_recall();
        } else {
            self.notify_composer_limit();
        }
    }
    pub(super) fn notify_composer_limit(&mut self) {
        if self.composer_limit_notified {
            return;
        }
        self.composer_limit_notified = true;
        self.notice("Message limit reached (64 KiB); delete text before adding more.");
    }
    /// Starts a new composer line at the caret.
    pub fn composer_newline(&mut self) {
        self.clear_text_selection();
        if self.composer.len() < MAX_COMPOSER_BYTES {
            self.composer_limit_notified = false;
            self.composer.insert(self.composer_caret_byte, '\n');
            self.composer_caret += 1;
            self.composer_caret_byte += 1;
            self.touch_caret();
            self.abandon_recall();
        } else {
            self.notify_composer_limit();
        }
    }
    /// Insert one bracketed paste atomically. Newlines are text, never keys.
    pub fn composer_paste(&mut self, text: &str) {
        let mut clean = String::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\r' => {
                    chars.next_if_eq(&'\n');
                    clean.push('\n');
                }
                '\n' => clean.push('\n'),
                '\t' => clean.push_str("    "),
                c if !c.is_control() && !is_bidi_format(c) => clean.push(c),
                _ => continue,
            }
            if self.composer.len() + clean.len() > MAX_COMPOSER_BYTES {
                self.composer_limit_notified = true;
                self.notice("Paste would exceed the 64 KiB message limit; draft preserved.");
                return;
            }
        }
        self.clear_text_selection();
        self.clear_completions();
        self.composer_limit_notified = false;
        self.composer.insert_str(self.composer_caret_byte, &clean);
        self.composer_caret += clean.chars().count();
        self.composer_caret_byte += clean.len();
        self.touch_caret();
        self.abandon_recall();
    }
    /// Deletes the composer char before the caret. Returns false when the
    /// caret is already at the start of the draft.
    pub fn composer_backspace(&mut self) -> bool {
        self.clear_text_selection();
        if self.composer_caret == 0 {
            return false;
        }
        let byte = self.composer_caret_byte;
        let prev = self.composer[..byte]
            .char_indices()
            .last()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.composer.drain(prev..byte);
        self.composer_caret -= 1;
        self.composer_caret_byte = prev;
        self.touch_caret();
        self.abandon_recall();
        true
    }
    /// Current caret as a draft character offset.
    #[must_use]
    pub fn composer_caret(&self) -> usize {
        self.composer_caret
    }
    /// Moves the caret one char left, saturating at the draft start.
    pub fn caret_left(&mut self) {
        self.clear_text_selection();
        if self.composer_caret > 0 {
            let previous_char_len = self.composer[..self.composer_caret_byte]
                .chars()
                .next_back()
                .map_or(0, char::len_utf8);
            self.composer_caret -= 1;
            self.composer_caret_byte -= previous_char_len;
        }
        self.touch_caret();
    }
    /// Moves the caret one char right, saturating at the draft end.
    pub fn caret_right(&mut self) {
        self.clear_text_selection();
        if let Some(next_char) = self.composer[self.composer_caret_byte..].chars().next() {
            self.composer_caret += 1;
            self.composer_caret_byte += next_char.len_utf8();
        }
        self.touch_caret();
    }
    /// Whether the caret renders this frame. Counter-based blink shared
    /// with nothing else, so pausing the UI cannot desync it.
    #[must_use]
    pub fn caret_visible(&self) -> bool {
        (self.caret_ticks / (self.settings.render.caret_blink_interval_ms / 50)).is_multiple_of(2)
    }
    /// Advances the caret blink clock one UI tick. Returns true when the
    /// visible phase flips and a redraw can show a different frame.
    pub fn tick_caret(&mut self) -> bool {
        let before = self.caret_visible();
        self.caret_ticks = self.caret_ticks.saturating_add(1);
        self.caret_visible() != before
    }
    /// Re-shows a hidden caret after an edit or a move, so typing never
    /// lands in a blink-off gap.
    pub(super) fn touch_caret(&mut self) {
        self.caret_ticks = 0;
    }
    /// A manual edit leaves recall mode: the draft is live again and the
    /// stash is dropped, so the next `Up` restarts from the newest entry.
    pub(super) fn abandon_recall(&mut self) {
        self.history_cursor = None;
        self.history_stash.clear();
    }
    /// Clears the composer draft, returning the stashed text. Leaving
    /// recall mode as well, so a cleared draft never resurrects recalled
    /// history on the next key.
    pub fn composer_take(&mut self) -> String {
        self.clear_text_selection();
        self.clear_completions();
        self.abandon_recall();
        self.composer_caret = 0;
        self.composer_caret_byte = 0;
        self.composer_limit_notified = false;
        self.touch_caret();
        std::mem::take(&mut self.composer)
    }
    /// Opens an editable viewport command line. It is closed only by
    /// executing the entered command or explicitly dismissing it.
    pub fn arm_colon(&mut self) {
        self.command_line = Some(String::new());
        self.command_line_notified = false;
        self.completion = None;
    }
    /// Whether the viewport command line is open.
    #[must_use]
    pub fn colon_pending(&self) -> bool {
        self.command_line.is_some()
    }
    /// Current command text without its leading colon.
    #[must_use]
    pub fn command_line(&self) -> Option<&str> {
        self.command_line.as_deref()
    }
    /// Appends safe printable text to an open command line.
    pub fn command_line_push(&mut self, char: char) {
        if char.is_control() || is_bidi_format(char) {
            return;
        }
        if self
            .command_line
            .as_ref()
            .is_some_and(|line| line.len() < MAX_PICKER_FILTER_BYTES)
        {
            self.command_line_notified = false;
        }
        let mut exceeded = false;
        if let Some(line) = &mut self.command_line {
            if line.len() + char.len_utf8() <= MAX_PICKER_FILTER_BYTES {
                line.push(char);
            } else {
                exceeded = true;
            }
        }
        if exceeded && !self.command_line_notified {
            self.command_line_notified = true;
            self.notice("Command input limit reached (1 KiB); shorten the command.");
        }
    }
    /// Replaces the command text, usually after Tab completion.
    pub fn set_command_line(&mut self, value: String) {
        self.command_line = Some(value);
        self.command_line_notified = false;
    }
    /// Deletes the final command-line character.
    pub fn command_line_backspace(&mut self) {
        if let Some(line) = &mut self.command_line {
            line.pop();
        }
    }
    /// Closes and returns the entered command text.
    pub fn take_command_line(&mut self) -> Option<String> {
        self.completion = None;
        self.command_line_notified = false;
        self.command_line.take()
    }
    /// Dismisses the command line without executing it.
    pub fn clear_colon(&mut self) {
        self.command_line = None;
        self.command_line_notified = false;
        self.completion = None;
    }
    /// Publishes a bounded candidate list and resets its selection.
    pub fn set_completions(&mut self, items: Vec<String>) {
        self.set_completion_items(
            items
                .into_iter()
                .map(|item| CompletionItem {
                    insert: item.clone(),
                    label: item,
                    info: String::new(),
                })
                .collect(),
        );
    }
    /// Publishes completion rows with display descriptions.
    pub fn set_completion_items(&mut self, items: Vec<CompletionItem>) {
        self.completion = (!items.is_empty()).then_some(CompletionList {
            items: items
                .into_iter()
                .take(self.settings.display.picker_visible_rows)
                .collect(),
            selected: 0,
        });
    }
    /// Current completion candidates, if any.
    #[must_use]
    pub fn completions(&self) -> &[CompletionItem] {
        self.completion
            .as_ref()
            .map_or(&[], |completion| completion.items.as_slice())
    }
    /// Moves the completion highlight, saturating at the list ends.
    pub fn move_completion(&mut self, delta: isize) {
        if let Some(completion) = &mut self.completion {
            completion.selected = if delta < 0 {
                completion.selected.saturating_sub(delta.unsigned_abs())
            } else {
                completion
                    .selected
                    .saturating_add(delta as usize)
                    .min(completion.items.len().saturating_sub(1))
            };
        }
    }
    /// Returns the highlighted completion candidate.
    #[must_use]
    pub fn selected_completion(&self) -> Option<&CompletionItem> {
        self.completion
            .as_ref()
            .and_then(|completion| completion.items.get(completion.selected))
    }
    /// Whether a candidate occupies the highlighted row.
    #[must_use]
    pub fn completion_is_selected(&self, index: usize) -> bool {
        self.completion
            .as_ref()
            .is_some_and(|completion| completion.selected == index)
    }
    /// First candidate to render in the bounded completion viewport.
    #[must_use]
    pub fn completion_window_start(&self, visible: usize) -> usize {
        self.completion.as_ref().map_or(0, |completion| {
            completion
                .selected
                .saturating_add(1)
                .saturating_sub(visible.max(1))
        })
    }
    /// Hides the candidate list without changing the input.
    pub fn clear_completions(&mut self) {
        self.completion = None;
    }
    /// Current `@path` token around the composer caret as character offsets
    /// and its query (without `@`).
    #[must_use]
    pub fn composer_at_token(&self) -> Option<(usize, usize, String)> {
        let chars: Vec<char> = self.composer.chars().collect();
        let caret = self.composer_caret.min(chars.len());
        let start = chars[..caret]
            .iter()
            .rposition(|char| char.is_whitespace())
            .map_or(0, |index| index + 1);
        if chars.get(start) != Some(&'@') || caret < start + 1 {
            return None;
        }
        let end = chars[caret..]
            .iter()
            .position(|char| char.is_whitespace())
            .map_or(chars.len(), |offset| caret + offset);
        let query: String = chars[start + 1..caret].iter().collect();
        Some((start, end, query))
    }
    /// Replaces the `@path` token at character offsets and places the caret
    /// after the inserted escaped relative reference.
    pub fn complete_composer_token(&mut self, start: usize, end: usize, path: &str) {
        let escaped = path.replace(' ', "\\ ");
        let insert = format!("@{escaped}");
        let mut chars: Vec<char> = self.composer.chars().collect();
        let start = start.min(chars.len());
        let end = end.min(chars.len()).max(start);
        chars.splice(start..end, insert.chars());
        let next = chars.into_iter().collect::<String>();
        if next.len() <= MAX_COMPOSER_BYTES {
            self.composer = next;
            self.composer_caret = start + insert.chars().count();
            self.composer_caret_byte = self.composer[..]
                .char_indices()
                .nth(self.composer_caret)
                .map_or(self.composer.len(), |(offset, _)| offset);
        }
        self.clear_completions();
    }
}
