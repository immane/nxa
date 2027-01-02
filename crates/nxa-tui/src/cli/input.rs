use super::*;

/// Applies one mouse report. Wheel notches scroll the expanded approval
/// detail while it is open, else the conversation viewport; a left press
/// starts a drag selection (body rows or the composer draft), dragging
/// extends it, and release copies it to the clipboard. Focus is never moved
/// by the mouse. Returns true when state changed and a redraw is due.
/// Maps a terminal cell onto a body content position, if the cell sits
/// on one. Columns past the text width (scrollbar, margins) and rows over
/// hero, notice, or empty space yield `None` and never anchor. Terminal
/// columns are cells; the returned column is a character index into the
/// given window line, so CJK-wide glyphs map exactly.
pub(super) fn body_hit(
    state: &AppState,
    lines: &[String],
    column: u16,
    row: u16,
) -> Option<(usize, usize)> {
    let geo = state.pointer_geometry();
    if column < geo.body_x || row < geo.body_y {
        return None;
    }
    let cell = (column as usize).saturating_sub(geo.body_x as usize);
    if cell >= geo.text_width.max(1) {
        return None;
    }
    let rel = (row as usize).saturating_sub(geo.body_y as usize);
    let index = rel.checked_sub(geo.content_offset)?;
    if index >= geo.content_len {
        return None;
    }
    let line = lines.get(index).map(String::as_str).unwrap_or("");
    Some((index, cell_to_char_col(line, cell)))
}
/// Fresh window rows for hit mapping: the same window the renderer drew;
// heights are cached so this never re-measures history.
pub(super) fn window_lines(state: &AppState) -> Vec<String> {
    state
        .visible_lines(state.viewport_width(), state.viewport_height())
        .lines
}
/// Maps a terminal cell onto a composer draft character offset, if the
/// cell sits on a draft row. Columns clamp to the line end; rows past
/// the last draft line yield `None`.
pub(super) fn composer_hit(state: &AppState, column: u16, row: u16) -> Option<usize> {
    let geo = state.pointer_geometry();
    let rel_row = (row as usize).saturating_sub((geo.composer_y + 1) as usize);
    if rel_row >= geo.composer_rows.max(1) {
        return None;
    }
    let cell =
        (column as usize).saturating_sub((geo.composer_x + 1) as usize) + geo.composer_scroll_x;
    let mut offset = 0usize;
    for (index, line) in state.composer().lines().enumerate() {
        if index == rel_row + geo.composer_scroll_y {
            return Some(offset + cell_to_char_col(line, cell));
        }
        offset += line.chars().count() + 1;
    }
    // A trailing-newline draft has one more (empty) visual row.
    (rel_row + geo.composer_scroll_y == state.composer().lines().count()).then_some(offset)
}
/// Yank text is the exact visible selection: window rows as drawn for
/// the body, the draft substring for the composer.
pub(super) fn selection_text(state: &AppState) -> Option<String> {
    match state.text_selection() {
        Some(TextSelection::Composer { .. }) => state.composer_selection_text(),
        Some(TextSelection::Body { .. }) => {
            let viewport = (state.viewport_width(), state.viewport_height());
            let view = state.visible_lines(viewport.0, viewport.1);
            state.body_selection_text(&view.lines)
        }
        None => None,
    }
}
pub(super) fn handle_mouse(front: &mut Frontend, mouse: MouseEvent) -> bool {
    if !front.state.settings().input.mouse_capture {
        return false;
    }
    let wheel_lines = front.state.settings().input.scroll_lines;
    // The mouse never completes a `:` command: a press disarms it so a
    // later letter cannot fire behind a click.
    if matches!(mouse.kind, MouseEventKind::Down(_)) {
        front.state.clear_colon();
    }
    match mouse.kind {
        MouseEventKind::ScrollUp => {
            front.pointer_press = None;
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(-(wheel_lines as isize));
            } else {
                front.state.scroll_up(wheel_lines);
            }
            true
        }
        MouseEventKind::ScrollDown => {
            front.pointer_press = None;
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(wheel_lines as isize);
            } else {
                front.state.scroll_down(wheel_lines);
            }
            true
        }
        MouseEventKind::Down(MouseButton::Left) => {
            front.pointer_press = None;
            // A new press replaces any previous selection outright; cells
            // outside both regions only clear.
            let window = window_lines(&front.state);
            if let Some((row, col)) = body_hit(&front.state, &window, mouse.column, mouse.row) {
                front.pointer_press = front.state.tool_identity_at(row);
                front.state.begin_body_selection(row, col);
            } else if let Some(offset) = composer_hit(&front.state, mouse.column, mouse.row) {
                front.state.begin_composer_selection(offset);
            } else {
                front.state.clear_text_selection();
            }
            true
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            front.pointer_press = None;
            if front.state.text_selection().is_none() {
                return false;
            }
            let window = window_lines(&front.state);
            if let Some((row, col)) = body_hit(&front.state, &window, mouse.column, mouse.row) {
                front.state.extend_body_selection(row, col);
            } else if let Some(offset) = composer_hit(&front.state, mouse.column, mouse.row) {
                front.state.extend_composer_selection(offset);
            } else {
                return false;
            }
            true
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if let Some(identity) = front.pointer_press.take() {
                let window = window_lines(&front.state);
                if let Some((row, _)) = body_hit(&front.state, &window, mouse.column, mouse.row)
                    && front.state.tool_identity_at(row) == Some(identity)
                    && front.state.toggle_tool_at_row(row)
                {
                    return true;
                }
            }
            // Release copies at once and confirms with a header toast that
            // fades on its own; the transcript stays clean. The highlight
            // clears with the copy. An empty cover copies nothing.
            let text = match selection_text(&front.state) {
                Some(text) if !text.is_empty() => text,
                _ => return false,
            };
            if !front.state.settings().input.copy_on_select {
                return true;
            }
            let copied = (front.clipboard_writer)(&text, front.state.settings().input.clipboard);
            if !copied {
                return true;
            }
            front.state.clear_text_selection();
            front
                .state
                .set_toast(format!("copied {} chars", text.chars().count()), TOAST_TTL);
            true
        }
        _ => false,
    }
}
/// Handles at most `limit` input events, so a paste, autorepeat burst, or
/// mouse wheel flurry cannot starve event application or redraws; remaining
/// input is picked up on later ticks. Returns true when the TUI should exit.
pub(super) async fn handle_key_batch(
    front: &mut Frontend,
    backend: &BackendSession,
    mut next: impl FnMut() -> io::Result<Option<Input>>,
    limit: usize,
) -> io::Result<KeyBatch> {
    let mut handled = 0;
    for _ in 0..limit {
        let Some(input) = next()? else { break };
        match input {
            Input::Paste(text) => {
                front.paste(&text);
                handled += 1;
            }
            Input::Mouse(mouse) => {
                if front.connect.is_none() && handle_mouse(front, mouse) {
                    handled += 1;
                }
            }
            Input::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                handled += 1;
                if handle_key(front, backend, key).await {
                    return Ok(KeyBatch {
                        handled,
                        quit: true,
                    });
                }
            }
        }
    }
    Ok(KeyBatch {
        handled,
        quit: false,
    })
}
/// Handles one key event. Returns true when the TUI should exit.
pub(super) async fn handle_key(
    front: &mut Frontend,
    backend: &BackendSession,
    key: KeyEvent,
) -> bool {
    handle_key_with_runtime(front, Some(backend), key).await
}
pub(super) async fn handle_key_with_runtime(
    front: &mut Frontend,
    backend: Option<&BackendSession>,
    key: KeyEvent,
) -> bool {
    if front.connect.is_some() {
        return connect::key(front, key);
    }
    if key.kind == KeyEventKind::Press
        && key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        && key.code == crossterm::event::KeyCode::Char('s')
        && !front.state.overlay_open()
    {
        front.pending_session_cmds.push(SessionArgs::Pick);
        return false;
    }
    if !front.state.colon_pending()
        && !front.state.overlay_open()
        && let Some(quit) = handle_vim_viewport_key(front, key)
    {
        return quit;
    }
    // The viewport command line owns input until Enter executes or Esc
    // dismisses it. No command has side effects while being typed.
    if front.state.colon_pending() {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
            && key.code == crossterm::event::KeyCode::Char('c')
        {
            front.state.clear_colon();
            return false;
        }
        if key.code == crossterm::event::KeyCode::Esc && !front.state.completions().is_empty() {
            front.state.clear_completions();
            return false;
        }
        if !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            crossterm::event::KeyCode::Esc => front.state.clear_colon(),
            crossterm::event::KeyCode::Backspace => {
                front.state.command_line_backspace();
                front.refresh_command_completions();
            }
            crossterm::event::KeyCode::Char(char) => {
                front.state.command_line_push(char);
                front.refresh_command_completions();
            }
            crossterm::event::KeyCode::Up => front.state.move_completion(-1),
            crossterm::event::KeyCode::Down => front.state.move_completion(1),
            crossterm::event::KeyCode::Tab => front.accept_completion(),
            crossterm::event::KeyCode::Enter => {
                if !front.state.completions().is_empty() {
                    let command_is_complete =
                        front.state.selected_completion().is_some_and(|candidate| {
                            Some(candidate.insert.as_str()) == front.state.command_line()
                        });
                    if !command_is_complete {
                        front.accept_completion();
                        return false;
                    }
                }
                let command = front.state.take_command_line().unwrap_or_default();
                let input = format!(":{command}");
                if let Some(command) = SlashCommand::parse(&input) {
                    return handle_slash(front, command);
                }
            }
            _ => {}
        }
        return false;
    }
    if !front.state.completions().is_empty() {
        match key.code {
            crossterm::event::KeyCode::Up if front.focus == Focus::Composer => {
                front.state.move_completion(-1);
                return false;
            }
            crossterm::event::KeyCode::Down if front.focus == Focus::Composer => {
                front.state.move_completion(1);
                return false;
            }
            crossterm::event::KeyCode::Tab if front.focus == Focus::Composer => {
                front.accept_completion();
                return false;
            }
            crossterm::event::KeyCode::Enter
                if front.focus == Focus::Composer && key.modifiers.is_empty() =>
            {
                front.accept_completion();
                return false;
            }
            crossterm::event::KeyCode::Esc => {
                front.state.clear_completions();
                return false;
            }
            _ => {}
        }
    }
    // A modal dialog owns the keyboard: nothing falls through to the
    // composer, viewport, or approval shortcuts while it is open, except
    // `Ctrl+C`, which dismisses the dialog and continues into the normal
    // cancel path.
    if front.state.overlay_open() && !is_overlay_cancel(key) {
        return handle_overlay_key(front, key);
    }
    if is_overlay_cancel(key) {
        front.state.dismiss_overlay();
        front.state.clear_colon();
    }
    if front.focus == Focus::Viewport
        && front.state.pending_approval().is_some()
        && key.kind == KeyEventKind::Press
        && key.modifiers.is_empty()
        && matches!(key.code, crossterm::event::KeyCode::Char('a' | 'd'))
    {
        front.focus = Focus::ApprovalCard;
        front
            .state
            .notice("approval focused; press a or d again to decide");
        return false;
    }
    let directory_approval = front.focus == Focus::ApprovalCard
        && key.kind == KeyEventKind::Press
        && key.modifiers.is_empty()
        && key.code == crossterm::event::KeyCode::Char('s');
    let action = if directory_approval {
        Some(Action::ApproveOnce)
    } else {
        map_key(front.focus, key)
    };
    let Some(action) = action else {
        return false;
    };
    match action {
        Action::Submit | Action::Queue => {
            #[cfg(feature = "session-tasks-internal")]
            if front.state.composer().trim() == "/tasks" {
                front.state.composer_take();
                return handle_slash(front, SlashCommand::Tasks);
            }
            // The normal UI is available during container preparation, but
            // no task may be dispatched until its real backend is ready.
            let Some(backend) = backend else {
                return false;
            };
            if front.storage_busy {
                front.state.notice("session maintenance is still running; draft preserved; submit after it completes");
                return false;
            }
            if front.state.composer().trim().is_empty() {
                return false;
            }
            if let Some(run) = front.merger.active_run().cloned()
                && !front.merger.is_finalized()
            {
                if action == Action::Queue {
                    front.enqueue_prompt(&run);
                } else {
                    front.steer_prompt(backend, &run).await;
                }
                return false;
            }
            if front.state.queued_prompts != 0 {
                front
                    .state
                    .notice("Waiting prompts: :queue to inspect, :queue resume or :queue clear.");
                return false;
            }
            if front.merger.active_run().is_some_and(|run| {
                !front.merger.is_finalized() || front.checked_run.as_ref() != Some(run)
            }) {
                front.state.notice(
                    "previous run is still being reconciled; draft preserved; submit again shortly",
                );
                return false;
            }
            if front.state.composer().trim() == "/connect" {
                front.state.composer_take();
                connect::open(front);
                return false;
            }
            if front.catalog.is_some() && front.active_model.is_none() {
                connect::open(front);
                return false;
            }
            let request = front.next_request();
            let read_only = front.state.mode().read_only;
            match submit_command(
                request,
                front.session.clone(),
                front.state.composer(),
                DEMO_PROFILE,
                read_only,
            ) {
                Ok(command) => {
                    let draft = front.state.composer().to_owned();
                    if front
                        .dispatch_prompt(backend, command, front.draft_skill.clone())
                        .await
                    {
                        front.draft_skill = None;
                        let stashed = front.state.composer_take();
                        debug_assert_eq!(stashed, draft);
                    }
                }
                Err(_) => front.state.notice("submit rejected: input invalid"),
            }
        }
        Action::Newline => {
            front.state.composer_newline();
            front.cancel_file_completions();
        }
        Action::Type(char) => {
            front.state.composer_type(char);
            front.refresh_file_completions();
        }
        Action::Backspace => {
            front.state.composer_backspace();
            front.refresh_file_completions();
        }
        Action::CaretLeft => {
            front.state.caret_left();
            front.refresh_file_completions();
        }
        Action::CaretRight => {
            front.state.caret_right();
            front.refresh_file_completions();
        }
        Action::FocusSwitch => {
            front.state.clear_colon();
            let pending = front.state.pending_approval().is_some();
            front.focus = next_focus(front.focus, pending);
        }
        Action::CycleMode => {
            // Composer-only binding: the mode gates the next submit. No
            // transcript entry is added; the composer border and title
            // already report the switch where the user is looking.
            let was_read_only = front.state.mode().read_only;
            front.state.cycle_mode();
            if front.execution == ExecutionMode::Container
                && was_read_only != front.state.mode().read_only
            {
                front
                    .state
                    .notice("The next task will switch container access mode and discard container-local caches if the mode changed.");
            }
        }
        Action::ParkFocus => {
            front.state.clear_text_selection();
            front.state.clear_colon();
            // Step back one rung, never cancelling or deciding: an open
            // detail just closes (the card keeps focus so allow/deny stay
            // one keypress away), the composer returns to normal mode in
            // the viewport, and leaving approval also returns to normal
            // mode. Esc never enters composer edit mode.
            if front.state.approval_detail_open() {
                front.state.close_approval_detail();
            } else {
                front.focus = match front.focus {
                    Focus::Composer => Focus::Viewport,
                    Focus::Viewport | Focus::ApprovalCard => Focus::Viewport,
                };
            }
        }
        Action::InspectApproval => {
            if front.state.approval_detail_open() {
                front.state.close_approval_detail();
            } else {
                front.state.open_approval_detail();
            }
        }
        Action::ScrollUp => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(-1);
            } else if front.focus == Focus::Composer {
                // Previous submitted input, shown right in the composer so
                // it is always visible. Free scrolling belongs to the mouse
                // wheel and the Viewport paging keys.
                front.state.recall_prev();
            } else {
                // Previous message, selection-anchored.
                front.state.move_selection(-1);
            }
        }
        Action::ScrollDown => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(1);
            } else if front.focus == Focus::Composer {
                // Next submitted input (or back to the live draft).
                front.state.recall_next();
            } else {
                // Next message (or back to the live tail).
                front.state.move_selection(1);
            }
        }
        Action::PageUp => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_page(-1);
            } else {
                front.state.scroll_up(front.state.viewport_height());
            }
        }
        Action::PageDown => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_page(1);
            } else {
                front.state.scroll_down(front.state.viewport_height());
            }
        }
        Action::CycleModel => front.cycle_model(),
        Action::Insert => {
            front.state.clear_colon();
            front.focus = Focus::Composer;
        }
        Action::OpenLine => {
            front.state.clear_colon();
            front.focus = Focus::Composer;
            front.state.composer_newline();
        }
        Action::Colon => {
            front.state.arm_colon();
            front.refresh_command_completions();
        }
        Action::CycleVariant => {
            // Display-only: the title names the new variant at once.
            front.state.cycle_variant();
        }
        Action::ToggleReasoning => front.toggle_reasoning(),
        Action::ApproveOnce | Action::Deny => {
            let Some(backend) = backend else {
                return false;
            };
            let Some((run, notice)) = front.live_approval.clone() else {
                front.state.notice("no live approval to decide");
                return false;
            };
            if action == Action::ApproveOnce && !front.state.approval_decision_allowed() {
                front.state.notice(
                    "allow-once locked: press i to inspect the full runtime detail (deny is available)",
                );
                return false;
            }
            if directory_approval && notice.session_directory.is_none() {
                front
                    .state
                    .notice("no session directory grant is offered for this approval");
                return false;
            }
            let request = front.next_request();
            let command = if action == Action::ApproveOnce {
                if directory_approval {
                    nxa_tui::decisions::approve_session_directory_command(request, &run, &notice)
                } else {
                    approve_notice_command(request, &run, &notice)
                }
            } else {
                deny_notice_command(request, &run, &notice)
            };
            let reply = backend.handle(command).await;
            front
                .state
                .notice(&format!("decision reply: {:?}", reply.reply()));
            if matches!(
                reply.reply(),
                nxa_core::CommandReply::Rejected | nxa_core::CommandReply::Busy
            ) {
                return false;
            }
            front.state.resolve_approval();
            front.live_approval = None;
            // The card is gone: hand the keyboard back to the composer so
            // the next task can be typed without a Tab round-trip.
            front.focus = Focus::Composer;
        }
        Action::Cancel => {
            // A live selection copies first, silently: the highlight
            // clears as the only feedback, and the draft below survives
            // untouched. An empty cover (a bare click) is dropped so the
            // press falls through instead of swallowing it.
            match selection_text(&front.state) {
                Some(text) if !text.is_empty() => {
                    let copied =
                        (front.clipboard_writer)(&text, front.state.settings().input.clipboard);
                    front.state.clear_text_selection();
                    if copied {
                        front
                            .state
                            .set_toast(format!("copied {} chars", text.chars().count()), TOAST_TTL);
                    }
                    return false;
                }
                _ => front.state.clear_text_selection(),
            }
            // A non-empty draft goes next: the press clears it (and leaves
            // recall mode) instead of cancelling or quitting. The next press
            // then cancels a live run, or quits when there is nothing to
            // cancel, so quitting always takes two deliberate presses.
            if !front.state.composer().is_empty() {
                front.state.composer_take();
                return false;
            }
            if !front.state.can_cancel() {
                return true;
            }
            match front.state.active_run().cloned() {
                Some(run) => {
                    let Some(backend) = backend else {
                        return false;
                    };
                    let reply = backend
                        .handle(cancel_command(front.next_request(), &run))
                        .await;
                    front
                        .state
                        .notice(&format!("cancel reply: {:?}", reply.reply()));
                }
                None => front.state.notice("nothing cancellable"),
            }
        }
    }
    false
}
/// Routes one key event to the open modal dialog. Every key is consumed
/// by the dialog, so composer, viewport, and approval shortcuts cannot
/// fire behind it. `Esc` dismisses without applying. (`Ctrl+C` never
/// reaches here: the caller falls through to the normal cancel path so
/// cancellation stays responsive while a dialog is open.)
pub(super) fn handle_overlay_key(front: &mut Frontend, key: KeyEvent) -> bool {
    use crossterm::event::KeyCode;
    if key.kind != KeyEventKind::Press {
        return false;
    }
    if !key.modifiers.is_empty() {
        return false;
    }
    if front.state.help_open() {
        #[cfg(feature = "session-tasks-internal")]
        if front.tasks.key(&mut front.state, key.code) {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Enter => front.state.dismiss_overlay(),
            KeyCode::Up | KeyCode::Char('k') => front.state.scroll_help(-1),
            KeyCode::Down | KeyCode::Char('j') => front.state.scroll_help(1),
            KeyCode::PageUp => front.state.scroll_help(-10),
            KeyCode::PageDown => front.state.scroll_help(10),
            _ => {}
        }
        return false;
    }
    match key.code {
        KeyCode::Esc => front.state.dismiss_overlay(),
        KeyCode::Enter if front.state.session_picker_open() => {
            let matches = front.state.picker_matches();
            let choice = front
                .state
                .picker_confirm(matches.len())
                .and_then(|cursor| matches.get(cursor))
                .and_then(|index| front.state.session_choices().get(*index))
                .cloned();
            front.state.dismiss_overlay();
            if let Some(choice) = choice {
                front.pending_session_cmds.push(if choice.saved {
                    SessionArgs::Restore(choice.id)
                } else {
                    SessionArgs::Switch(choice.id)
                });
            }
        }
        KeyCode::Enter => confirm_model_picker(front),
        KeyCode::Up => move_picker(front, -1),
        KeyCode::Down => move_picker(front, 1),
        KeyCode::PageUp => {
            let rows = front.state.picker_page_rows() as isize;
            move_picker(front, -rows);
        }
        KeyCode::PageDown => {
            let rows = front.state.picker_page_rows() as isize;
            move_picker(front, rows);
        }
        KeyCode::Home => {
            let count = front.state.picker_matches().len();
            front.state.picker_move(isize::MIN, count);
        }
        KeyCode::End => {
            let count = front.state.picker_matches().len();
            front.state.picker_move(isize::MAX, count);
        }
        KeyCode::Backspace => front.state.picker_backspace(),
        KeyCode::Char(char) => front.state.picker_push(char),
        _ => {}
    }
    false
}
/// Moves the picker cursor; the match count is re-derived so navigation
/// always agrees with what rendering shows.
pub(super) fn move_picker(front: &mut Frontend, delta: isize) {
    let count = front.state.picker_matches().len();
    front.state.picker_move(delta, count);
}
/// Confirms the highlighted picker row: maps the cursor through the live
/// filtered matches onto the snapshot id, then runs the same exact-id
/// selection as `:model set <name>`. An empty match list just dismisses.
pub(super) fn confirm_model_picker(front: &mut Frontend) {
    let matches = front.state.picker_matches();
    let id = front
        .state
        .picker_confirm(matches.len())
        .and_then(|cursor| matches.get(cursor))
        .and_then(|index| front.state.model_choices().get(*index))
        .map(|choice| choice.id.clone());
    front.state.dismiss_overlay();
    if let Some(id) = id {
        front.select_model(&id);
    }
}
/// Whether the key is a `Ctrl+C` press: the one key that bypasses an open
/// dialog so cancellation never waits behind it.
pub(super) fn is_overlay_cancel(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        && matches!(key.code, crossterm::event::KeyCode::Char('c'))
}
/// Viewport-only Vim navigation. `None` leaves the key to the ordinary
/// focus map; `Some` means it was consumed.
pub(super) fn handle_vim_viewport_key(front: &mut Frontend, key: KeyEvent) -> Option<bool> {
    if front.focus != Focus::Viewport || key.kind != KeyEventKind::Press {
        front.g_pending = false;
        return None;
    }
    let height = front.state.viewport_height().max(1);
    if key
        .modifiers
        .contains(crossterm::event::KeyModifiers::CONTROL)
    {
        front.g_pending = false;
        return match key.code {
            crossterm::event::KeyCode::Char('f') => {
                front.state.scroll_down(height);
                Some(false)
            }
            crossterm::event::KeyCode::Char('b') => {
                front.state.scroll_up(height);
                Some(false)
            }
            crossterm::event::KeyCode::Char('d') => {
                front.state.scroll_down((height / 2).max(1));
                Some(false)
            }
            crossterm::event::KeyCode::Char('u') => {
                front.state.scroll_up((height / 2).max(1));
                Some(false)
            }
            _ => None,
        };
    }
    let shift_only = key.modifiers == crossterm::event::KeyModifiers::SHIFT;
    if !key.modifiers.is_empty() && !shift_only {
        front.g_pending = false;
        return None;
    }
    let code = key.code;
    if front.g_pending {
        front.g_pending = false;
        if code == crossterm::event::KeyCode::Char('g') {
            front.state.scroll_landmark(nxa_tui::ViewportLandmark::Top);
            return Some(false);
        }
    }
    match code {
        crossterm::event::KeyCode::Char('g') => {
            front.g_pending = true;
            Some(false)
        }
        crossterm::event::KeyCode::Char('G') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Bottom);
            Some(false)
        }
        crossterm::event::KeyCode::Char('H') => {
            front.state.scroll_landmark(nxa_tui::ViewportLandmark::Top);
            Some(false)
        }
        crossterm::event::KeyCode::Char('M') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Middle);
            Some(false)
        }
        crossterm::event::KeyCode::Char('L') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Bottom);
            Some(false)
        }
        _ => None,
    }
}
#[cfg(feature = "container")]
pub(super) async fn startup_read_input(front: &mut Frontend) -> io::Result<bool> {
    // Drain queued startup keys before readiness is checked so an Enter
    // pressed during preparation cannot become a submission after handoff.
    while poll(Duration::ZERO)? {
        match read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if handle_key_with_runtime(front, None, key).await {
                    return Ok(true);
                }
            }
            Event::Mouse(mouse) => {
                handle_mouse(front, mouse);
            }
            Event::Paste(text) => front.paste(&text),
            _ => {}
        }
    }
    Ok(false)
}
