use super::observation::format_event;
use super::*;

impl Retention {
    pub(super) fn new() -> Self {
        Self {
            mandatory: Vec::new(),
            mandatory_bytes: 0,
            presentation: VecDeque::new(),
            presentation_bytes: 0,
            over_limit: false,
            truncated: false,
        }
    }
    pub(super) fn retain(&mut self, event: RunEvent) {
        if self.over_limit {
            return;
        }
        let record = RetainedLine {
            seq: event.seq(),
            line: format_event(&event),
        };
        if is_mandatory(event.payload()) {
            self.retain_mandatory(record);
        } else {
            self.retain_presentation(record);
        }
    }
    pub(super) fn retain_mandatory(&mut self, record: RetainedLine) {
        if self.mandatory.len() >= MAX_MANDATORY_EVENTS
            || self.mandatory_bytes.saturating_add(record.line.len()) > MAX_MANDATORY_BYTES
        {
            // Mandatory records are never silently dropped; the caller turns
            // this explicit limit into an operation error.
            self.over_limit = true;
            return;
        }
        self.mandatory_bytes += record.line.len();
        self.mandatory.push(record);
        self.evict_presentation_to_fit();
    }
    pub(super) fn retain_presentation(&mut self, record: RetainedLine) {
        let budget = MAX_REPORT_BYTES.saturating_sub(self.mandatory_bytes);
        if self.presentation.len() >= MAX_REPORT_EVENTS
            || self.presentation_bytes.saturating_add(record.line.len()) > budget
        {
            self.truncated = true;
            return;
        }
        self.presentation_bytes += record.line.len();
        self.presentation.push_back(record);
    }
    /// Evicts the oldest presentation records until the combined encoded
    /// size fits the report budget. Mandatory records are never evicted.
    pub(super) fn evict_presentation_to_fit(&mut self) {
        while self.presentation_bytes.saturating_add(self.mandatory_bytes) > MAX_REPORT_BYTES {
            let Some(oldest) = self.presentation.pop_front() else {
                break;
            };
            self.presentation_bytes = self.presentation_bytes.saturating_sub(oldest.line.len());
            self.truncated = true;
        }
    }
}
