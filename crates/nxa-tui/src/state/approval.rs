use super::*;

impl AppState {
    /// Pending approval card, if any.
    #[must_use]
    pub fn pending_approval(&self) -> Option<&PendingApprovalCard> {
        self.pending_approval.as_ref()
    }
    /// Sanitized, bounded exact-arguments preview attached to the live
    /// notice, if the runtime published one. Kept beside the card so
    /// [`PendingApprovalCard`]'s existing public fields stay
    /// source-compatible.
    #[must_use]
    pub fn approval_args_preview(&self) -> Option<&str> {
        self.approval_args_preview.as_deref()
    }
    /// Geometry recorded by the last approval-card render, if any.
    #[must_use]
    pub fn approval_geometry(&self) -> Option<ApprovalGeometry> {
        self.approval_geometry
    }
    /// Records the geometry measured by [`mod@crate::render`]. Called by the
    /// renderer; kept public so alternative frontends report the same facts.
    pub fn set_approval_geometry(&mut self, geometry: ApprovalGeometry) {
        self.approval_geometry = Some(geometry);
    }
    /// Opens the bounded expanded detail view at its first row. This is a
    /// deliberate inspection, never a grant:
    /// [`AppState::approval_decision_allowed`] stays false until the
    /// renderer has actually displayed every detail row from the start (or
    /// the whole detail fits in one expanded view).
    pub fn inspect_approval(&mut self) {
        self.open_approval_detail();
    }
    /// Opens (or keeps open) the expanded detail view, restarting at row 0.
    /// A no-op without a live card.
    pub fn open_approval_detail(&mut self) {
        if self.pending_approval.is_none() {
            return;
        }
        if !self.approval_detail_open {
            self.approval_detail_open = true;
            self.approval_detail_scroll = 0;
            self.approval_detail_seen_through = 0;
        }
    }
    /// Closes the expanded detail view; rows already seen stay recorded.
    pub fn close_approval_detail(&mut self) {
        self.approval_detail_open = false;
    }
    /// True while the expanded detail view is open.
    #[must_use]
    pub fn approval_detail_open(&self) -> bool {
        self.approval_detail_open
    }
    /// Top detail row shown by the expanded view.
    #[must_use]
    pub fn approval_detail_scroll_position(&self) -> usize {
        self.approval_detail_scroll
    }
    /// Detail viewport height measured by the last expanded render.
    #[must_use]
    pub fn approval_detail_view_rows(&self) -> usize {
        self.approval_detail_view_rows
    }
    /// Full detail row count measured by the last expanded render.
    #[must_use]
    pub fn approval_detail_total_rows(&self) -> usize {
        self.approval_detail_total_rows
    }
    /// Scrolls the expanded detail view by `delta` rows (negative is up),
    /// clamped to the range measured by the last expanded render. No-op
    /// while the view is closed.
    pub fn approval_detail_scroll(&mut self, delta: isize) {
        if !self.approval_detail_open {
            return;
        }
        let max = self
            .approval_detail_total_rows
            .saturating_sub(self.approval_detail_view_rows.max(1));
        self.approval_detail_scroll = self
            .approval_detail_scroll
            .saturating_add_signed(delta)
            .min(max);
    }
    /// Scrolls one expanded-detail page (`direction` negative is up) using
    /// the viewport height measured by the last render. No-op while closed.
    pub fn approval_detail_page(&mut self, direction: isize) {
        if !self.approval_detail_open {
            return;
        }
        let step = self.approval_detail_view_rows.max(1) as isize;
        self.approval_detail_scroll(direction.signum().saturating_mul(step));
    }
    /// True once every rendered detail row has been seen contiguously from
    /// the first row. A jump past hidden rows never satisfies this.
    #[must_use]
    pub fn approval_detail_seen_all(&self) -> bool {
        self.approval_detail_total_rows > 0
            && self.approval_detail_seen_through >= self.approval_detail_total_rows
    }
    /// Records one expanded-detail frame: the visible row range and the full
    /// row count. Called by [`mod@crate::render`] after it materialized the full
    /// (untruncated) fields. Seen coverage advances only while the view
    /// starts at or before the last seen row, so paging through the detail
    /// is deliberate and jumping over hidden rows cannot unlock the gate.
    pub fn record_approval_detail_view(
        &mut self,
        scroll: usize,
        view_rows: usize,
        total_rows: usize,
    ) {
        self.approval_detail_total_rows = total_rows;
        self.approval_detail_view_rows = view_rows.max(1);
        let max = total_rows.saturating_sub(self.approval_detail_view_rows);
        self.approval_detail_scroll = scroll.min(max);
        let start = self.approval_detail_scroll;
        let end = start
            .saturating_add(self.approval_detail_view_rows)
            .min(total_rows);
        if start <= self.approval_detail_seen_through {
            self.approval_detail_seen_through = self.approval_detail_seen_through.max(end);
        }
    }
    /// True only when the live card was measured and the complete detail was
    /// actually displayed: either the compact card fit every line, or the
    /// expanded view displayed every row contiguously from the first. A
    /// field cut at storage never unlocks. Key handling must check this
    /// before issuing an approve command; the runtime still rechecks the
    /// grant at dispatch.
    #[must_use]
    pub fn approval_decision_allowed(&self) -> bool {
        self.pending_approval.is_some()
            && !self.approval_field_truncated
            && (self
                .approval_geometry
                .is_some_and(|geometry| !geometry.clipped)
                || self.approval_detail_seen_all())
    }
    /// True when a card field was cut at the presentation bound, in which
    /// case the full detail is unavailable and approval stays locked.
    #[must_use]
    pub fn approval_detail_truncated(&self) -> bool {
        self.approval_field_truncated
    }
    /// Owning run, once a `RunStarted` event arrived.
    #[must_use]
    pub fn active_run(&self) -> Option<&RunId> {
        self.active_run.as_ref()
    }
    /// Clears the approval card after a decision command is issued. The
    /// decision itself travels as a runtime command; this only updates the
    /// card so a repeated keypress cannot re-issue it.
    pub fn resolve_approval(&mut self) {
        self.pending_approval = None;
        self.approval_args_preview = None;
        self.approval_geometry = None;
        self.approval_field_truncated = false;
        self.reset_approval_detail();
    }
    pub(super) fn reset_approval_detail(&mut self) {
        self.approval_detail_open = false;
        self.approval_detail_scroll = 0;
        self.approval_detail_seen_through = 0;
        self.approval_detail_total_rows = 0;
        self.approval_detail_view_rows = 0;
    }
}
