use super::*;

impl AppState {
    /// True while a modal dialog captures the keyboard.
    #[must_use]
    pub fn overlay_open(&self) -> bool {
        self.overlay.is_some()
    }
    /// Opens the model picker over a snapshot of configured choices.
    /// The snapshot is display-only; confirming validates the id against
    /// live configuration, so staleness can never invent a selection.
    pub fn open_model_picker(&mut self, choices: Vec<ModelChoice>) {
        self.model_choices = choices;
        self.command_line = None;
        self.command_line_notified = false;
        self.picker_limit_notified = false;
        self.clear_completions();
        self.overlay = Some(Overlay::ModelPicker(ModelPicker {
            filter: String::new(),
            selected: 0,
        }));
    }
    /// Opens a bounded snapshot of live and saved sessions without loading history.
    pub fn open_session_picker(&mut self, choices: Vec<SessionChoice>) {
        self.session_choices = choices
            .into_iter()
            .take(nxa_core::commands::MAX_LIST_LIMIT + 16)
            .collect();
        self.clear_colon();
        self.picker_limit_notified = false;
        self.overlay = Some(Overlay::SessionPicker(ModelPicker {
            filter: String::new(),
            selected: 0,
        }));
    }
    /// Whether the session picker owns keyboard input.
    #[must_use]
    pub fn session_picker_open(&self) -> bool {
        matches!(&self.overlay, Some(Overlay::SessionPicker(_)))
    }
    /// Session metadata snapshot; contains no conversation content.
    #[must_use]
    pub fn session_choices(&self) -> &[SessionChoice] {
        &self.session_choices
    }
    /// Opens the unified help dialog without adding a transcript entry.
    pub fn open_help(&mut self) {
        self.command_line = None;
        self.command_line_notified = false;
        self.clear_completions();
        self.overlay = Some(Overlay::Help(HelpDialog {
            scroll: 0,
            document: None,
            last_offset: Cell::new(64),
        }));
    }
    /// Shows local reference text in a transient, scrollable overlay.
    pub fn open_local_document(&mut self, title: &str, text: &str) {
        self.open_help();
        if let Some(Overlay::Help(dialog)) = &mut self.overlay {
            dialog.document = Some((sanitize(title), sanitize(text)));
        }
    }
    /// Title and body of the open local reference dialog, if any.
    #[must_use]
    pub fn local_document(&self) -> Option<(&str, &str)> {
        match &self.overlay {
            Some(Overlay::Help(dialog)) => dialog
                .document
                .as_ref()
                .map(|(title, body)| (title.as_str(), body.as_str())),
            _ => None,
        }
    }
    pub(crate) fn set_local_document_scroll_limit(&self, limit: usize) {
        if let Some(Overlay::Help(dialog)) = &self.overlay
            && dialog.document.is_some()
        {
            dialog.last_offset.set(limit);
        }
    }
    /// Whether the help dialog owns keyboard focus.
    #[must_use]
    pub fn help_open(&self) -> bool {
        matches!(self.overlay.as_ref(), Some(Overlay::Help(_)))
    }
    /// Current help content scroll offset.
    #[must_use]
    pub fn help_scroll(&self) -> usize {
        match &self.overlay {
            Some(Overlay::Help(help)) => help.scroll,
            _ => 0,
        }
    }
    /// Scrolls the help content while keeping the offset bounded.
    pub fn scroll_help(&mut self, lines: isize) {
        if let Some(Overlay::Help(help)) = &mut self.overlay {
            help.scroll = if lines < 0 {
                help.scroll.saturating_sub(lines.unsigned_abs())
            } else {
                help.scroll.saturating_add(lines as usize)
            }
            .min(help.last_offset.get());
        }
    }
    /// Closes any open dialog without applying it.
    pub fn dismiss_overlay(&mut self) {
        self.overlay = None;
        self.picker_limit_notified = false;
    }
    /// Current picker filter text (empty when no picker is open).
    #[must_use]
    pub fn picker_filter(&self) -> &str {
        match &self.overlay {
            Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker)) => &picker.filter,
            Some(Overlay::Help(_)) => "",
            None => "",
        }
    }
    /// Cursor into the current filtered choice list (0 when closed).
    #[must_use]
    pub fn picker_selected(&self) -> usize {
        match &self.overlay {
            Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker)) => picker.selected,
            Some(Overlay::Help(_)) => 0,
            None => 0,
        }
    }
    /// Indices of [`Self::model_choices`] matching the picker filter, in
    /// configuration order. Shared by rendering and confirmation so both
    /// always agree on what the cursor points at.
    #[must_use]
    pub fn picker_matches(&self) -> Vec<usize> {
        let picker = match &self.overlay {
            Some(Overlay::ModelPicker(picker)) => picker,
            Some(Overlay::SessionPicker(picker)) => {
                let needle = picker.filter.to_lowercase();
                return self
                    .session_choices
                    .iter()
                    .enumerate()
                    .filter(|(_, choice)| {
                        choice.id.to_lowercase().contains(&needle)
                            || choice.label.to_lowercase().contains(&needle)
                    })
                    .map(|(index, _)| index)
                    .collect();
            }
            Some(Overlay::Help(_)) => return Vec::new(),
            None => return Vec::new(),
        };
        self.model_choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| picker.matches(choice))
            .map(|(index, _)| index)
            .collect()
    }
    /// Appends one char to the picker filter, resetting the cursor to the
    /// first match. Control and bidi characters are rejected like composer
    /// input, since the filter renders unsanitized.
    pub fn picker_push(&mut self, char: char) {
        if char.is_control() || is_bidi_format(char) {
            return;
        }
        if self.picker_filter().len() < MAX_PICKER_FILTER_BYTES {
            self.picker_limit_notified = false;
        }
        let mut exceeded = false;
        if let Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker)) =
            &mut self.overlay
        {
            if picker.filter.len() + char.len_utf8() <= MAX_PICKER_FILTER_BYTES {
                picker.filter.push(char);
                picker.selected = 0;
            } else {
                exceeded = true;
            }
        }
        if exceeded && !self.picker_limit_notified {
            self.picker_limit_notified = true;
            self.notice("Search filter limit reached (1 KiB); shorten the filter.");
        }
    }
    /// Deletes the last picker filter char, resetting the cursor.
    pub fn picker_backspace(&mut self) {
        if let Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker)) =
            &mut self.overlay
        {
            picker.filter.pop();
            picker.selected = 0;
        }
    }
    /// Moves the picker cursor over `count` visible matches, saturating at
    /// both ends so navigation never wraps onto an unintended row.
    pub fn picker_move(&mut self, delta: isize, count: usize) {
        if let Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker)) =
            &mut self.overlay
        {
            let max = count.saturating_sub(1);
            let next = (picker.selected as isize + delta).clamp(0, max as isize);
            picker.selected = next as usize;
        }
    }
    /// Confirms the cursor over `count` visible matches, returning the
    /// cursor when it names a real row. Callers map through
    /// [`Self::picker_matches`]; `None` means nothing to confirm.
    #[must_use]
    pub fn picker_confirm(&self, count: usize) -> Option<usize> {
        match &self.overlay {
            Some(Overlay::ModelPicker(picker) | Overlay::SessionPicker(picker))
                if picker.selected < count =>
            {
                Some(picker.selected)
            }
            _ => None,
        }
    }
    /// Configured-model snapshot shown while the picker is open.
    #[must_use]
    pub fn model_choices(&self) -> &[ModelChoice] {
        &self.model_choices
    }
    /// True while output streams or an approval awaits a decision.
    #[must_use]
    pub fn can_cancel(&self) -> bool {
        self.streaming || self.pending_approval.is_some()
    }
    /// True once the terminal run outcome arrived.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.finished.is_some()
    }
}
