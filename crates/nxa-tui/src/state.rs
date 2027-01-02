//! Presentation state only: bounded viewport, folding, approval card,
//! composer draft, and a controlled refresh gate.
//!
//! Nothing here executes tools, grants approvals, or bypasses policy.
//! Decisions leave this module as typed [`nxa_core::Command`] values via
//! [`crate::decisions`]; applying runtime events enters via
//! [`AppState::apply_event`], which rejects stale-run, duplicate,
//! out-of-order, and post-terminal updates.
//!
//! Memory is bounded at three levels: per line (`LINE_OVERHEAD` plus its
//! bytes), per entry ([`MAX_ENTRY_BYTES`], including the title and empty
//! lines), and across retained entries ([`MAX_RETAINED_BYTES`]). Older
//! entries are dropped from presentation only; accepted conversation records
//! are unaffected.

mod approval;
mod composer;
mod notifications;
mod overlay;
mod selection;
mod transcript;
mod viewport;

use transcript::*;

use std::cell::Cell;
use std::collections::VecDeque;
use std::mem::size_of;
use std::time::{Duration, Instant};

use nxa_core::{CallId, EventPayload, Limits, RunEvent, RunId, RunOutcome, TurnId, Usage};

use crate::sanitize::{is_bidi_format, sanitize, sanitize_approval};
use crate::{markdown, markdown::StyledRun};

use nxa_config::{AgentMode, MODE_BUILD};

/// Presentation entry cap, tracking the M0-test retained-context budget
/// (lock section 1: 128 retained context items). Older entries are dropped
/// from presentation only; accepted conversation records are unaffected.
pub const MAX_RETAINED_ENTRIES: usize = Limits::M0_TEST_RETAINED_CONTEXT_ITEMS;
/// Per-entry presentation cap in bytes (M0-test choice, not a product
/// default). The title, every retained line (including empty ones), and the
/// per-line bookkeeping overhead count against it. Excess is dropped with
/// the entry's truncation flag set.
pub const MAX_ENTRY_BYTES: usize = 512 * 1024;
/// Aggregate retained presentation bytes across all entries (M0-test choice,
/// not a product default). Exceeding it drops the oldest entries first,
/// counted as presentation drops.
pub const MAX_RETAINED_BYTES: usize = 4 * 1024 * 1024;
/// Maximum retained title bytes (M0-test choice). Titles come from runtime
/// identities and provider item keys, so they are sanitized, bounded, and
/// flattened to one line on every insertion.
pub const MAX_TITLE_BYTES: usize = 256;
/// Post-sanitization presentation bound per approval field (M0-test choice).
/// Core notices are limited to [`nxa_core::commands::MAX_SUMMARY_BYTES`]
/// bytes before escaping, and the sanitizer expands one byte at most 4x (a
/// 2-byte format character such as U+061C or the soft hyphen becomes an
/// 8-byte visible `\u{XXXX}` escape), so 4x that bound admits every valid
/// notice uncut. It stays finite and fail-closed: a forged field above the
/// cap is cut and can never be approved.
pub const MAX_APPROVAL_FIELD_BYTES: usize = 4 * nxa_core::commands::MAX_SUMMARY_BYTES;
/// Explicit worst-case card display budget: the three bounded fields
/// (summary, scope, optional arguments preview) retained together.
pub const MAX_APPROVAL_CARD_BYTES: usize = 3 * MAX_APPROVAL_FIELD_BYTES;
/// Composer cap tracking the command input bound.
pub const MAX_COMPOSER_BYTES: usize = nxa_core::commands::MAX_INPUT_BYTES;
/// Maximum recalled composer inputs (M0-test choice). Older submissions
/// are forgotten first; the bound keeps recall memory finite.
pub const MAX_HISTORY_ENTRIES: usize = 128;
/// Caret blink half-period in UI ticks (50ms each): visible for ten
/// ticks, hidden for ten.
pub const CARET_BLINK_TICKS: u64 = 10;
/// Maximum redraw rate: event-driven redraws are coalesced to at most one
/// frame per interval so a saturated stream cannot force full relayouts.
pub const MAX_REDRAW_INTERVAL: Duration = Duration::from_millis(33);

/// Bytes charged per retained line for the `String` bookkeeping itself, so
/// an unbounded run of empty lines still exhausts [`MAX_ENTRY_BYTES`].
const LINE_OVERHEAD: usize = size_of::<String>();
/// Prefix of every rendered body line, also reserved out of the wrap width.
const BODY_INDENT: usize = 2;
/// Rendered when an entry hit its byte bound.
const TRUNCATION_MARKER: &str = "[output truncated to presentation bound]";
/// Default compact tool output, counted in logical lines before wrapping.
pub const TOOL_PREVIEW_LINES: usize = 10;

#[derive(Debug)]
struct FileToolPresentation {
    call: CallId,
    tool: nxa_core::ToolId,
    path: String,
}

/// Conversation entry kind for grouping and rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// User-submitted input.
    User,
    /// Streamed assistant text.
    Assistant,
    /// Provider-returned reasoning, with a one-line preview for live streams.
    Reasoning,
    /// Tool previews, status, and outcomes.
    Tool,
    /// Run lifecycle and frontend notices.
    System,
}

/// Identity of a streamed text run: consecutive fragments with the same key
/// assemble into one logical line; any other entry in between breaks the
/// adjacency so interleaved items never merge.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamKey {
    /// Assistant text for one turn-local item.
    Assistant {
        turn: TurnId,
        item: String,
    },
    Reasoning {
        turn: TurnId,
    },
    /// Progress preview for one executing call.
    ToolOutput {
        call: CallId,
    },
}

/// Cheap fingerprint of everything that affects a wrapped height. Direct
/// field writes to an [`Entry`] invalidate the cached height when they change
/// one of these; presentation code normally mutates through [`AppState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeightKey {
    width: usize,
    lines: usize,
    folded: bool,
    truncated: bool,
    title_len: usize,
    tail_len: usize,
    compact_prefix: Option<usize>,
}

/// Cached wrapped height for one width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeightCache {
    key: HeightKey,
    height: usize,
}

/// One conversation entry with pre-sanitized lines and optional folding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    preview_lines: usize,
    /// Grouping kind.
    pub kind: EntryKind,
    /// One-line header shown even when folded. Sanitized, one line, and
    /// bounded to [`MAX_TITLE_BYTES`] at construction.
    pub title: String,
    /// Sanitized body lines (no embedded newlines).
    pub lines: Vec<String>,
    /// Folded tool outputs retain their parameters and configured output tail;
    /// other folded entries render as their title plus a marker only.
    pub folded: bool,
    /// True when title or body text was cut to [`MAX_ENTRY_BYTES`].
    pub truncated: bool,
    /// Retained bytes: title + per-line overhead + line bytes. The bound is
    /// [`MAX_ENTRY_BYTES`].
    bytes: usize,
    /// Stream identity when the trailing line is still open for appends.
    stream: Option<StreamKey>,
    /// True while the last line accepts appended fragments.
    open_line: bool,
    /// Cached wrapped height, invalidated by the fingerprint above.
    height_cache: Cell<Option<HeightCache>>,
    /// Metadata rows preceding output; always visible in compact tool mode.
    compact_prefix: Option<usize>,
    /// Run-scoped identity prevents repeated call IDs in later runs aliasing.
    tool_call: Option<(RunId, CallId)>,
    tool_name: Option<nxa_core::ToolId>,
    /// Path/status cards have no hidden body and cannot be folded.
    path_only_tool: bool,
}

impl Entry {}

/// Iterator over at most `width`-char chunks of `text`, as borrowed slices
/// (skipped chunks cost no allocation).
pub(crate) struct Chunks<'a> {
    text: &'a str,
    width: usize,
    start: usize,
}

impl<'a> Iterator for Chunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.start >= self.text.len() {
            return None;
        }
        // Cell-based: accumulate whole characters while they fit, so a
        // wide glyph is never split across rows. A single glyph wider than
        // the width still advances one glyph, never zero.
        let mut cells = 0usize;
        let mut end = self.text.len();
        for (offset, char) in self.text[self.start..].char_indices() {
            let wide = display_width_char(char);
            if cells > 0 && cells + wide > self.width {
                end = self.start + offset;
                break;
            }
            cells += wide;
        }
        let chunk = &self.text[self.start..end];
        self.start = end;
        Some(chunk)
    }
}

pub(crate) fn chunks(text: &str, width: usize) -> Chunks<'_> {
    Chunks {
        text,
        width: width.max(1),
        start: 0,
    }
}

/// Display width of a whole line in terminal cells.
pub(crate) fn display_width(text: &str) -> usize {
    text.chars().map(display_width_char).sum()
}

/// Maps a terminal cell column onto a character index in `line`: the first
/// character whose cells cover the column, or the line end when past it.
/// Mouse columns are cells; downstream selection math stays in characters.
pub fn cell_to_char_col(line: &str, cell: usize) -> usize {
    let mut pos = 0usize;
    for (index, char) in line.chars().enumerate() {
        if pos + display_width_char(char) > cell {
            return index;
        }
        pos += display_width_char(char);
    }
    line.chars().count()
}

/// Cell-count wrapping height of one logical line: what the terminal shows
/// is what the viewport counts, including CJK-wide glyphs. (Tab expansion
/// stays position-dependent and is still a documented limitation.)
pub(crate) fn wrapped_height(line: &str, width: usize) -> usize {
    let width = width.max(1);
    if line.is_ascii() {
        return line.len().div_ceil(width).max(1);
    }
    // Wide glyphs cannot be split to fill a leftover cell. Counting actual
    // chunks keeps card height and click mapping aligned with rendering.
    chunks(line, width).count().max(1)
}

/// Live approval awaiting a decision. Decisions become
/// [`nxa_core::Command::Approve`] / [`nxa_core::Command::Deny`] via
/// [`crate::decisions`]; the card itself authorizes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApprovalCard {
    /// Grant identity bound by the runtime.
    pub approval: nxa_core::ApprovalId,
    /// Call the grant is bound to.
    pub call: nxa_core::CallId,
    /// Exact safe operation summary from the runtime notice.
    pub summary: String,
    /// Affected resource scope from the runtime notice.
    pub scope_summary: String,
    /// Monotonic expiry reading from the runtime notice.
    pub expires_at_elapsed: Duration,
}

/// Geometry of the most recently rendered approval card. The renderer records
/// it so key handling can refuse to decide from a clipped card before the
/// user inspected the full detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ApprovalGeometry {
    /// Inner card width in cells.
    pub inner_width: usize,
    /// Inner card rows the card was allowed.
    pub inner_rows: usize,
    /// Wrapped detail rows the card wanted.
    pub detail_rows: usize,
    /// True when detail rows did not fit; approval is gated on inspection.
    pub clipped: bool,
}

/// Model variant cycle, in order: the default (shown as nothing) plus the
/// named tiers. Variants are presentation-only for now: they name the
/// composer title and ride no request field until a provider needs one.
pub const MODEL_VARIANTS: [&str; 7] = ["", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Bottom-anchored visible window over the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleView {
    /// Rendered lines, oldest first, at most `height` entries.
    pub lines: Vec<String>,
    /// Width-neutral style runs per rendered line, in lockstep with
    /// [`VisibleView::lines`]: `styles[i]` styles `lines[i]` and is empty
    /// for unstyled rows. Window slicing applies to both identically.
    pub styles: Vec<Vec<StyledRun>>,
    /// Entry kind on title rows only; body rows keep their existing styles.
    pub titles: Vec<Option<EntryKind>>,
    /// Wrapped lines above the window (presentation-truncated view).
    pub hidden_above: usize,
    /// True when older entries were dropped from retention.
    pub retention_truncated: bool,
}

/// One endpoint of a drag selection: a visible-window row plus the
/// character column inside it. Rows index the current window output,
/// never retained entries, so any scroll or content change clears the
/// selection instead of letting it drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelPoint {
    /// Window row (0 is the oldest visible line).
    pub row: usize,
    /// Character column inside the row.
    pub col: usize,
}

/// Drag-selected text: either conversation rows or a composer draft
/// range. At most one is active; a new press replaces it outright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextSelection {
    /// Conversation rows between two window points, inclusive.
    Body { anchor: SelPoint, head: SelPoint },
    /// Composer draft range as character offsets (newlines count).
    Composer { anchor: usize, head: usize },
}

/// Last rendered pointer geometry: where the body content and the
/// composer draft sit in terminal cells. Recorded by the renderer each
/// frame (mirroring [`ApprovalGeometry`); mouse handling reads it back
/// to map terminal coordinates onto window rows and draft offsets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PointerGeometry {
    /// Body area origin (terminal cells).
    pub body_x: u16,
    pub body_y: u16,
    /// Content columns per row (excludes the scrollbar column).
    pub text_width: usize,
    /// Non-content rows (hero, truncation notice) above the content.
    pub content_offset: usize,
    /// Content rows shown.
    pub content_len: usize,
    /// Composer area origin and inner geometry (inside the border).
    pub composer_x: u16,
    pub composer_y: u16,
    pub composer_inner_w: usize,
    pub composer_rows: usize,
    /// First visible draft row and horizontal cell offset.
    pub composer_scroll_y: usize,
    pub composer_scroll_x: usize,
}

/// Copy-confirmation lifetime: long enough to be seen, then the next
/// tick clears it without touching the transcript.
pub const TOAST_TTL: Duration = Duration::from_secs(2);

/// A transient header toast: copy confirmations live outside the
/// transcript so they never pollute history or scrollback.
#[derive(Debug, Clone)]
struct Toast {
    text: String,
    deadline: Instant,
}

/// Maximum command input and picker filter bytes. The filter is
/// presentation-only and never reaches the runtime.
pub const MAX_PICKER_FILTER_BYTES: usize = 1024;
/// Maximum picker rows shown at once; longer matches scroll.
pub const MAX_PICKER_VISIBLE_ROWS: usize = 10;

/// One configured model offered by the model picker: display only, the
/// runtime selection still goes through the exact configured id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// Configured model id; confirmation selects exactly this id.
    pub id: String,
    /// Provider label shown beside the id.
    pub provider: String,
}

/// One live or saved conversation offered by the session picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionChoice {
    /// Exact session identity, never a display label or numeric index.
    pub id: String,
    /// Safe display label including live status or saved title.
    pub label: String,
    /// Saved sessions must be explicitly restored before use.
    pub saved: bool,
}

/// Transient picker state for the model dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPicker {
    /// Case-insensitive substring filter over `id` and `provider`.
    filter: String,
    /// Cursor into the *filtered* choice list.
    selected: usize,
}

impl ModelPicker {
    /// True when the choice matches the current filter (empty matches all).
    fn matches(&self, choice: &ModelChoice) -> bool {
        if self.filter.is_empty() {
            return true;
        }
        let needle = self.filter.to_lowercase();
        choice.id.to_lowercase().contains(&needle)
            || choice.provider.to_lowercase().contains(&needle)
    }
}

/// Single active overlay: at most one dialog captures the keyboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    /// Searchable configured-model list opened by bare `:model`.
    ModelPicker(ModelPicker),
    /// Session list, sharing the model picker's filter and cursor behavior.
    SessionPicker(ModelPicker),
    /// Scrollable keyboard and command reference.
    Help(HelpDialog),
}

/// Transient scroll position for the help dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpDialog {
    scroll: usize,
    document: Option<(String, String)>,
    last_offset: Cell<usize>,
}

/// A command or file completion row. `insert` is kept separate from its
/// presentation so descriptions never leak into the composer or command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Text inserted when the candidate is accepted.
    pub insert: String,
    /// Primary candidate label.
    pub label: String,
    /// Short context-sensitive explanation shown beside the label.
    pub info: String,
}

/// Bounded inline completion candidates. File replacements target the
/// `@path` token around the composer caret; command candidates replace the
/// editable desktop command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionList {
    items: Vec<CompletionItem>,
    selected: usize,
}

/// The full frontend presentation model.
#[derive(Debug)]
pub struct AppState {
    settings: nxa_config::TuiSettings,
    picker_page_rows: Cell<usize>,
    entries: VecDeque<Entry>,
    /// Run-local classification survives transcript eviction. Both count and
    /// path bytes are bounded; overflow hides unidentified output fail-closed.
    file_tools: Vec<FileToolPresentation>,
    file_tools_overflowed: bool,
    show_reasoning: bool,
    /// Sum of retained per-entry bytes, bounded by [`MAX_RETAINED_BYTES`].
    retained_bytes: usize,
    /// Presentation-only drops; accepted records are unaffected.
    pub dropped_entries: usize,
    composer: String,
    /// Caret blink clock, advanced once per 50ms UI tick. The configured
    /// interval determines the visible and hidden half-periods.
    /// Counter-based (never wall-clock), so renders stay deterministic.
    caret_ticks: u64,
    /// Caret as a draft character offset (`0` is before the first char).
    /// Always clamped to the draft by every edit path.
    composer_caret: usize,
    /// UTF-8 byte offset corresponding to `composer_caret`.
    composer_caret_byte: usize,
    /// Whether a full-composer notice is already visible for the current draft.
    composer_limit_notified: bool,
    /// Whether a full-command-line notice is already visible.
    command_line_notified: bool,
    /// Whether a full-picker-filter notice is already visible.
    picker_limit_notified: bool,
    /// Submitted inputs for composer recall, oldest first, bounded by
    /// [`MAX_HISTORY_ENTRIES`]. `Up` walks older, `Down` walks newer.
    composer_history: Vec<String>,
    /// Recalled history index (`None` means the live draft is shown).
    history_cursor: Option<usize>,
    /// Live draft stashed when recall starts; restored when `Down` walks
    /// past the newest entry.
    history_stash: String,
    /// Entry index selected in the viewport (None follows the live tail).
    selected: Option<usize>,
    /// Drag-selected text, if any. Window-anchored and transient:
    /// cleared by scrolling, content changes, edits, and `Esc`, so a
    /// rendered highlight can never outlive the rows it was made from.
    text_selection: Option<TextSelection>,
    /// Wrapped lines hidden below the viewport bottom.
    scrollback: usize,
    pending_approval: Option<PendingApprovalCard>,
    toast: Option<Toast>,
    /// Exact-arguments preview from the runtime notice. Kept outside
    /// [`PendingApprovalCard`] so the existing public fields stay
    /// source-compatible; exposed via [`AppState::approval_args_preview`].
    approval_args_preview: Option<String>,
    approval_geometry: Option<ApprovalGeometry>,
    approval_field_truncated: bool,
    /// Expanded detail view open (opened deliberately, never a grant).
    approval_detail_open: bool,
    /// Top detail row currently scrolled to.
    approval_detail_scroll: usize,
    /// Exclusive upper bound of detail rows seen contiguously from row 0.
    /// Approval unlocks only when this reaches the last rendered row.
    approval_detail_seen_through: usize,
    /// Full detail row count reported by the last expanded render.
    approval_detail_total_rows: usize,
    /// Detail viewport height reported by the last expanded render.
    approval_detail_view_rows: usize,
    streaming: bool,
    active_run: Option<RunId>,
    /// Stale-run updates rejected, per the lock's two-sided rule.
    pub stale_rejected: u64,
    /// Duplicate, out-of-order (non-increasing sequence), or post-terminal
    /// same-run events rejected without mutating state.
    pub seq_rejected: u64,
    last_seq: Option<u64>,
    status: String,
    tool_spinner_frame: usize,
    finished: Option<RunOutcome>,
    /// Last rendered pointer geometry for mouse mapping.
    pointer_geometry: PointerGeometry,
    /// Last viewport geometry, for selection visibility math.
    viewport: (usize, usize),
    /// Project directory shown in the header (the filesystem scope tools
    /// are jailed to). `None` renders no segment, so tests and headless
    /// transcripts that never set it are unaffected.
    project_dir: Option<String>,
    /// Conversation session label shown in the header (`s1`, `s2`, ...).
    /// `None` renders no segment, so frames that never select a session are
    /// unaffected.
    session_label: Option<String>,
    /// Waiting prompts, excluding steering already sent to the live run.
    pub queued_prompts: usize,
    /// Running session commands, only for negotiated live task views.
    #[cfg(feature = "session-tasks-internal")]
    pub running_tasks: Option<usize>,
    /// Model selected in the composer, shown in its title. `None` renders
    /// the bare title, so frames that never select a model are unaffected.
    active_model: Option<String>,
    /// Index into [`MODEL_VARIANTS`] of the active model variant.
    variant_index: usize,
    /// Provider of the selected model, shown beside it when known.
    active_provider: Option<String>,
    /// Agent modes available to the composer, in cycle order: the built-in
    /// `plan` and `build` first, then custom modes from configuration.
    /// `Tab` in the composer cycles this list; the active mode names the
    /// composer border and gates the next submit's tool policy.
    modes: Vec<AgentMode>,
    /// Index into [`AppState::modes`] of the active mode.
    mode_index: usize,
    /// Latest usage counters observed on the live run. Cleared by the next
    /// `RunStarted` so a new run never wears the previous run's numbers.
    last_usage: Option<Usage>,
    /// Last task request's estimated input tokens and known context window.
    context_estimate: Option<(Option<u64>, Option<u32>)>,
    /// Configured-model snapshot offered while the model picker is open.
    /// Populated from configuration when the picker opens; confirmation
    /// still validates against live configuration, so a stale snapshot
    /// can never select an unknown id.
    model_choices: Vec<ModelChoice>,
    session_choices: Vec<SessionChoice>,
    /// Active modal dialog, if any. While set, keyboard input routes to
    /// the overlay first and never falls through to composer, viewport,
    /// or approval shortcuts.
    overlay: Option<Overlay>,
    /// Viewport command line; `Some("")` means `:` was pressed and is
    /// waiting for command text. Commands execute only on Enter.
    command_line: Option<String>,
    completion: Option<CompletionList>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    /// Starts a new conversation view (no history is loaded or replayed).
    #[must_use]
    pub fn new() -> Self {
        Self {
            settings: nxa_config::TuiSettings::default(),
            picker_page_rows: Cell::new(MAX_PICKER_VISIBLE_ROWS),
            entries: VecDeque::new(),
            file_tools: Vec::new(),
            file_tools_overflowed: false,
            show_reasoning: false,
            retained_bytes: 0,
            dropped_entries: 0,
            composer: String::new(),
            caret_ticks: 0,
            composer_caret: 0,
            composer_caret_byte: 0,
            composer_limit_notified: false,
            command_line_notified: false,
            picker_limit_notified: false,
            composer_history: Vec::new(),
            history_cursor: None,
            history_stash: String::new(),
            selected: None,
            text_selection: None,
            scrollback: 0,
            pending_approval: None,
            toast: None,
            approval_args_preview: None,
            approval_geometry: None,
            approval_field_truncated: false,
            approval_detail_open: false,
            approval_detail_scroll: 0,
            approval_detail_seen_through: 0,
            approval_detail_total_rows: 0,
            approval_detail_view_rows: 0,
            streaming: false,
            active_run: None,
            stale_rejected: 0,
            seq_rejected: 0,
            last_seq: None,
            status: "idle".to_owned(),
            tool_spinner_frame: 0,
            finished: None,
            viewport: (80, 20),
            pointer_geometry: PointerGeometry::default(),
            project_dir: None,
            session_label: None,
            queued_prompts: 0,
            #[cfg(feature = "session-tasks-internal")]
            running_tasks: None,
            active_model: None,
            variant_index: 0,
            active_provider: None,
            modes: vec![AgentMode::plan(), AgentMode::build()],
            mode_index: 1,
            last_usage: None,
            context_estimate: None,
            model_choices: Vec::new(),
            session_choices: Vec::new(),
            overlay: None,
            command_line: None,
            completion: None,
        }
    }

    /// Installs validated presentation preferences and invalidates wrapped heights.
    pub fn set_settings(
        &mut self,
        settings: nxa_config::TuiSettings,
    ) -> Result<(), nxa_config::ConfigError> {
        settings.validate()?;
        for entry in &mut self.entries {
            entry.preview_lines = settings.display.tool_preview_lines;
            entry.height_cache.set(None);
        }
        self.picker_page_rows
            .set(settings.display.picker_visible_rows);
        self.settings = settings;
        self.caret_ticks = 0;
        Ok(())
    }

    /// Active presentation preferences.
    pub fn settings(&self) -> &nxa_config::TuiSettings {
        &self.settings
    }

    pub fn set_reasoning_visible(&mut self, show: bool) -> bool {
        if self.show_reasoning == show {
            return false;
        }
        self.show_reasoning = show;
        for entry in &mut self.entries {
            if entry.kind == EntryKind::Reasoning {
                entry.folded = !show;
                entry.height_cache.set(None);
            }
        }
        self.clear_text_selection();
        true
    }

    pub fn reasoning_visible(&self) -> bool {
        self.show_reasoning
    }

    /// Picker page size measured by the last frame, clamped to available space.
    pub fn picker_page_rows(&self) -> usize {
        self.picker_page_rows.get()
    }

    pub(crate) fn record_picker_page_rows(&self, rows: usize) {
        self.picker_page_rows.set(rows.max(1));
    }

    /// Records the project directory for the header. Accepts the
    /// canonicalized working directory; presentation abbreviates it.
    pub fn set_project_dir(&mut self, dir: impl Into<String>) {
        self.project_dir = Some(dir.into());
    }

    /// Clears the header workspace when the backend reports no tools root.
    pub fn clear_project_dir(&mut self) {
        self.project_dir = None;
    }

    /// Returns the project directory, if one was recorded.
    #[must_use]
    pub fn project_dir(&self) -> Option<&str> {
        self.project_dir.as_deref()
    }

    /// Records the conversation session label for the header. Short,
    /// frontend-assigned labels (`s1`, `s2`) name the slot; the runtime
    /// session identity stays the authority for commands and events.
    pub fn set_session_label(&mut self, label: impl Into<String>) {
        self.session_label = Some(label.into());
    }

    /// Returns the session label, if one was recorded.
    #[must_use]
    pub fn session_label(&self) -> Option<&str> {
        self.session_label.as_deref()
    }

    /// Shows a selected model (and its provider, when known) in the
    /// composer title. `None` clears the display back to the bare title.
    pub fn set_active_model(&mut self, model: Option<String>, provider: Option<String>) {
        self.active_model = model;
        self.active_provider = provider;
    }

    /// Returns the displayed model, if one was selected.
    #[must_use]
    pub fn active_model(&self) -> Option<&str> {
        self.active_model.as_deref()
    }

    /// Returns the displayed provider, if one is known.
    #[must_use]
    pub fn active_provider(&self) -> Option<&str> {
        self.active_provider.as_deref()
    }

    /// Returns the active model variant id: empty for the default, which
    /// the composer title hides.
    #[must_use]
    pub fn variant(&self) -> &str {
        MODEL_VARIANTS
            .get(self.variant_index)
            .copied()
            .unwrap_or(MODEL_VARIANTS[0])
    }

    /// Advances to the next model variant, wrapping around to the default.
    /// Returns the newly active variant id.
    pub fn cycle_variant(&mut self) -> String {
        if !MODEL_VARIANTS.is_empty() {
            self.variant_index = (self.variant_index + 1) % MODEL_VARIANTS.len();
        }
        self.variant().to_owned()
    }

    /// Installs the composer mode list (built-ins plus configuration
    /// customs) and selects `default_id`, falling back to `build` and then
    /// to the first mode so an unconfigured or dangling default can never
    /// leave the composer modeless.
    pub fn set_modes(&mut self, modes: Vec<AgentMode>, default_id: Option<&str>) {
        self.modes = modes;
        if self.modes.is_empty() {
            self.modes = vec![AgentMode::plan(), AgentMode::build()];
        }
        self.mode_index = default_id
            .and_then(|id| self.modes.iter().position(|mode| mode.id == id))
            .or_else(|| self.modes.iter().position(|mode| mode.id == MODE_BUILD))
            .unwrap_or(0);
    }

    /// Returns the active composer mode.
    #[must_use]
    pub fn mode(&self) -> &AgentMode {
        self.modes.get(self.mode_index).unwrap_or(&self.modes[0])
    }

    /// Advances the composer to the next mode, wrapping around. Returns the
    /// newly active mode id for notices and tests.
    pub fn cycle_mode(&mut self) -> String {
        if !self.modes.is_empty() {
            self.mode_index = (self.mode_index + 1) % self.modes.len();
        }
        self.mode().id.clone()
    }

    /// Returns the latest usage counters observed on the live run.
    #[must_use]
    pub fn last_usage(&self) -> Option<Usage> {
        self.last_usage
    }

    /// Last task request's estimated input and its context window, when known.
    #[must_use]
    pub fn context_estimate(&self) -> Option<(Option<u64>, Option<u32>)> {
        self.context_estimate
    }

    /// Applies one runtime event to presentation state. Returns false without
    /// mutating state for stale-run updates, duplicate or out-of-order
    /// sequence numbers on the live run, and any event after that run's
    /// terminal outcome (the lifecycle cannot reopen). Rejected events are
    /// counted in [`AppState::stale_rejected`] or [`AppState::seq_rejected`].
    pub fn apply_event(&mut self, event: &RunEvent) -> bool {
        if self.active_run.as_ref() == Some(event.run()) {
            if self.finished.is_some() {
                // Terminal already recorded: no late, replayed, or duplicate
                // event may reopen or extend this run.
                self.seq_rejected += 1;
                return false;
            }
            if matches!(event.payload(), EventPayload::RunStarted { .. }) {
                // Exactly one RunStarted per run: a second one, even with a
                // higher sequence, is a duplicate lifecycle event and must
                // not reopen or re-announce the run.
                self.seq_rejected += 1;
                return false;
            }
            if self.last_seq.is_some_and(|last| event.seq() <= last) {
                self.seq_rejected += 1;
                return false;
            }
        } else {
            let adopts = matches!(event.payload(), EventPayload::RunStarted { .. })
                && (self.active_run.is_none() || self.finished.is_some());
            if !adopts {
                self.stale_rejected += 1;
                return false;
            }
            // A finished run is replaced by the next accepted RunStarted; a
            // live run is never displaced.
            self.active_run = Some(event.run().clone());
            self.last_seq = None;
            self.finished = None;
            self.resolve_approval();
        }
        self.last_seq = Some(event.seq());
        // Accepted content can move rows under a live highlight, so a
        // drag selection never survives a new event.
        self.clear_text_selection();
        match event.payload() {
            EventPayload::RunStarted { .. } => {
                self.file_tools.clear();
                self.file_tools_overflowed = false;
                self.streaming = true;
                self.finished = None;
                self.last_usage = None;
                self.context_estimate = None;
                self.status = "running".to_owned();
                self.push_system(format!("run {} started", event.run().as_str()));
            }
            EventPayload::UserSteered { text, .. } => self.record_submitted(text),
            EventPayload::ChildDelivered(result) => {
                self.push_system(format!(
                    "Explore {} · {}",
                    result.job().as_str(),
                    result.status().as_str()
                ));
            }
            EventPayload::AssistantTextDelta(fragment) => {
                self.streaming = true;
                let clean = sanitize(&fragment.text);
                if !clean.is_empty() {
                    let key = StreamKey::Assistant {
                        turn: fragment.turn.clone(),
                        item: fragment.item_key.clone(),
                    };
                    self.push_stream_fragment(EntryKind::Assistant, "assistant", key, &clean);
                }
            }
            EventPayload::AssistantReasoningDelta(fragment) => {
                let clean = sanitize(&fragment.text);
                if !clean.is_empty() {
                    self.push_stream_fragment(
                        EntryKind::Reasoning,
                        "thinking",
                        StreamKey::Reasoning {
                            turn: fragment.turn.clone(),
                        },
                        &clean,
                    );
                }
            }
            EventPayload::ContextReduced { removed_items, .. } => {
                self.push_system(format!(
                    "context reduced: replaced or omitted {removed_items} earlier items; re-check earlier facts before relying on them"
                ));
            }
            EventPayload::ModelRequestStarted {
                purpose: nxa_core::ModelRequestPurpose::Task,
                estimated_input_tokens,
                context_window_tokens,
                ..
            } => {
                self.context_estimate = Some((*estimated_input_tokens, *context_window_tokens));
            }
            EventPayload::ModelRequestStarted { .. } => {}
            EventPayload::ModelRequestFinished { .. } => {}
            EventPayload::ModelResponseDiscarded {
                turn,
                output_limit,
                retry,
            } => {
                let notice = if let Some(cause) = output_limit {
                    use nxa_core::OutputLimitNotice::*;
                    let reason = match cause {
                        Reasoning => {
                            "model hit the output limit during reasoning, before answering"
                        }
                        Text => "model hit the output limit mid-answer",
                        Tool => "model hit the output limit while proposing a tool call",
                        OversizedEdit => "proposed edit exceeded the tool argument byte limit",
                        Empty => "model hit the output limit without returning content",
                    };
                    let plan = match (retry, cause) {
                        (true, Reasoning) => "retry planned with lower reasoning effort",
                        (true, _) => "retry planned with a smaller step",
                        (false, _) => "no retry",
                    };
                    format!("{reason}; response discarded, no proposed actions ran; {plan}")
                } else {
                    format!(
                        "model response {} was discarded as incomplete after a provider stream or protocol failure; its partial text and proposed actions were not accepted{}",
                        turn.as_str(),
                        if *retry { "; retry planned" } else { "" }
                    )
                };
                self.push_system(notice);
            }
            EventPayload::ModelRequestRetrying {
                attempt,
                max_attempts,
                delay_seconds,
                category,
                ..
            } => {
                self.status = format!(
                    "provider retry {attempt}/{max_attempts} ({}): retrying in {delay_seconds}s",
                    category.as_str()
                );
            }
            EventPayload::ToolCallPreview { item_key } => {
                self.push_tool_with_fold(
                    format!("preview {item_key}"),
                    vec!["proposed call (not executable, never authorizes)".to_owned()],
                    true,
                );
            }
            EventPayload::ApprovalRequired(notice) => {
                let (summary, summary_cut) =
                    bounded_text(&notice.summary, MAX_APPROVAL_FIELD_BYTES);
                let (scope, scope_cut) =
                    bounded_text(&notice.scope_summary, MAX_APPROVAL_FIELD_BYTES);
                let (args, args_cut) =
                    bounded_optional_text(notice.args_preview.as_deref(), MAX_APPROVAL_FIELD_BYTES);
                let (args, args_cut) = if let Some(directory) = &notice.session_directory {
                    let (directory, directory_cut) =
                        bounded_text(directory, MAX_APPROVAL_FIELD_BYTES);
                    let display = format!(
                        "{}\n[s] allow directory for this session (read/write + descendants): {}",
                        args.as_deref().unwrap_or(""),
                        directory
                    );
                    let (display, display_cut) = bounded_text(&display, MAX_APPROVAL_FIELD_BYTES);
                    (Some(display), args_cut || directory_cut || display_cut)
                } else {
                    (args, args_cut)
                };
                self.pending_approval = Some(PendingApprovalCard {
                    approval: notice.approval.clone(),
                    call: notice.call.clone(),
                    summary: summary.clone(),
                    scope_summary: scope,
                    expires_at_elapsed: notice.expires_at_elapsed,
                });
                self.approval_args_preview = args;
                self.approval_geometry = None;
                self.approval_field_truncated = summary_cut || scope_cut || args_cut;
                self.reset_approval_detail();
                let mut entry = Entry::new(
                    EntryKind::Tool,
                    &format!("approval requested for {}", notice.call.as_str()),
                );
                entry.tool_call = Some((event.run().clone(), notice.call.clone()));
                entry.push_line(&summary);
                if let Some(preview) = &self.approval_args_preview {
                    for line in preview.lines() {
                        entry.push_line(line);
                    }
                }
                entry.folded = true;
                self.push_entry(entry);
                self.status = "awaiting approval".to_owned();
            }
            EventPayload::ToolStarted(info) => {
                self.streaming = true;
                self.tool_spinner_frame = 0;
                self.status = "executing tool".to_owned();
                let mut entry = Entry::new(
                    EntryKind::Tool,
                    &format!("{} · {} · running", info.tool.name(), info.call.as_str()),
                );
                entry.tool_call = Some((event.run().clone(), info.call.clone()));
                entry.tool_name = Some(info.tool.clone());
                if is_path_only_tool(info.tool.name()) {
                    let path = tool_path(info.tool.name(), info.args_preview.as_deref());
                    entry.push_line(&path);
                    entry.path_only_tool = true;
                    if self.file_tools.len() < MAX_RETAINED_ENTRIES {
                        self.file_tools.push(FileToolPresentation {
                            call: info.call.clone(),
                            tool: info.tool.clone(),
                            path,
                        });
                    } else {
                        self.file_tools_overflowed = true;
                    }
                } else {
                    let preview = info
                        .args_preview
                        .as_deref()
                        .unwrap_or("[parameters unavailable for safe display]");
                    for line in sanitize_approval(preview).lines() {
                        entry.push_line(line);
                    }
                }
                entry.folded = !entry.path_only_tool;
                self.push_entry(entry);
            }
            EventPayload::ToolOutput(progress) => {
                let name =
                    self.entries
                        .iter()
                        .rev()
                        .find(|entry| {
                            entry.tool_call.as_ref().is_some_and(|(run, call)| {
                                run == event.run() && call == &progress.call
                            })
                        })
                        .and_then(|entry| entry.tool_name.as_ref())
                        .map(|tool| tool.name());
                if self
                    .file_tools
                    .iter()
                    .any(|tool| tool.call == progress.call)
                    || name.is_some_and(is_path_only_tool)
                    || (name.is_none() && self.file_tools_overflowed)
                {
                    return true;
                }
                let clean = sanitize(&progress.preview);
                let title = name.map_or_else(
                    || format!("tool {} output", progress.call.as_str()),
                    |name| format!("{name} · {} · output", progress.call.as_str()),
                );
                let key = StreamKey::ToolOutput {
                    call: progress.call.clone(),
                };
                if clean.is_empty() {
                    if progress.truncated {
                        self.ensure_stream_entry(EntryKind::Tool, &title, key);
                        self.mutate_tail(Entry::mark_truncated);
                    }
                } else {
                    self.push_stream_fragment(EntryKind::Tool, &title, key, &clean);
                    if progress.truncated {
                        self.mutate_tail(Entry::mark_truncated);
                    }
                }
            }
            EventPayload::ToolFinished(info) => {
                let truncated = if info.outcome.is_truncated() {
                    " · truncated"
                } else {
                    ""
                };
                let source = self.entries.iter().rev().find(|entry| {
                    entry
                        .tool_call
                        .as_ref()
                        .is_some_and(|(run, call)| run == event.run() && call == &info.call)
                });
                let file_tool = self
                    .file_tools
                    .iter()
                    .rev()
                    .find(|tool| tool.call == info.call);
                let tool = file_tool
                    .map(|tool| &tool.tool)
                    .or_else(|| source.and_then(|entry| entry.tool_name.as_ref()));
                let path_only = tool.is_some_and(|tool| is_path_only_tool(tool.name()))
                    || (tool.is_none() && self.file_tools_overflowed);
                let name = tool.map_or_else(
                    || format!("tool {}", info.call.as_str()),
                    |tool| format!("{} · {}", tool.name(), info.call.as_str()),
                );
                let entry = if path_only {
                    let mut entry = Entry::new(
                        EntryKind::Tool,
                        &format!("{name} · {:?}{truncated}", info.outcome.status()),
                    );
                    let path = file_tool
                        .map(|tool| tool.path.as_str())
                        .or_else(|| {
                            source
                                .filter(|entry| {
                                    entry
                                        .tool_name
                                        .as_ref()
                                        .is_some_and(|tool| is_path_only_tool(tool.name()))
                                })
                                .and_then(|entry| entry.lines.first().map(String::as_str))
                        })
                        .unwrap_or("path: [unavailable]");
                    entry.push_line(path);
                    entry.push_line(&format!(
                        "{:?} · {:?}",
                        info.outcome.effect(),
                        info.outcome.evidence()
                    ));
                    entry.path_only_tool = true;
                    entry
                } else {
                    let output = sanitize(info.outcome.content());
                    let output_lines: Vec<String> = output.lines().map(str::to_owned).collect();
                    let mut lines = source.map(|entry| entry.lines.clone()).unwrap_or_default();
                    let title = format!(
                        "{name} · {:?} · {} lines / {} chars{truncated}",
                        info.outcome.status(),
                        output_lines.len(),
                        output.chars().count(),
                    );
                    lines.push(format!(
                        "{:?} · {:?} · {} lines · {} chars",
                        info.outcome.effect(),
                        info.outcome.evidence(),
                        output_lines.len(),
                        output.chars().count(),
                    ));
                    let mut entry = Entry::new(EntryKind::Tool, &title);
                    for line in lines {
                        entry.push_line(&line);
                    }
                    entry.compact_prefix = Some(entry.lines.len());
                    for line in output_lines {
                        entry.push_line(&line);
                    }
                    entry.folded = true;
                    entry
                };
                self.push_entry(entry);
                if self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|card| card.call == info.call)
                {
                    self.resolve_approval();
                }
                self.status = "running".to_owned();
            }
            EventPayload::UsageUpdated(usage) => {
                self.last_usage = Some(*usage);
                self.status = "running".to_owned();
            }
            EventPayload::RunFinished(finished) => {
                self.streaming = false;
                self.finished = Some(finished.outcome());
                self.resolve_approval();
                self.status = format!("finished: {:?}", finished.outcome());
                // Surface the typed failure on the transcript: without it a
                // failed run shows only its outcome and the next debug step
                // is a guessing game. The message is static by construction
                // (the core marker net rejects anything else), so displaying
                // it echoes no values; sanitize anyway for terminal safety.
                let detail = finished.error().map_or_else(String::new, |error| {
                    format!(
                        " error={:?} {}",
                        error.category(),
                        sanitize(error.message())
                    )
                });
                if finished.session_size_warning {
                    self.push_system(
                        "Session history reached 256 MiB. Saving continues.".to_owned(),
                    );
                }
                let persistence = match finished.persistence() {
                    nxa_core::PersistenceState::Ephemeral => "memory-only history",
                    nxa_core::PersistenceState::Saved => "source history saved",
                    nxa_core::PersistenceState::SaveFailed => "source history save failed",
                };
                self.push_system(format!(
                    "run {} finished: {:?} ({persistence}){detail}",
                    event.run().as_str(),
                    finished.outcome()
                ));
            }
        }
        true
    }
}

/// Named positions in the conversation viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportLandmark {
    /// Oldest retained content.
    Top,
    /// Middle of the scrollable history.
    Middle,
    /// Live tail.
    Bottom,
}

/// Event-driven redraw gate with a maximum rate: stream deltas call
/// [`RefreshGate::request`], and [`RefreshGate::ready`] stays false until
/// the frame budget elapsed, so saturated output coalesces instead of
/// forcing a full-history relayout per delta. Bounded terminal input batches
/// use [`RefreshGate::request_input`] to avoid delaying local feedback, and
/// newly applied terminal outcomes use [`RefreshGate::request_terminal`].
#[derive(Debug)]
pub struct RefreshGate {
    min_interval: Duration,
    last_draw: Option<Instant>,
    pending: bool,
    immediate: bool,
}

impl RefreshGate {
    /// Coalesces ordinary redraws to `min_interval`; input/terminal requests
    /// may bypass that interval without changing the following frame budget.
    #[must_use]
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_draw: None,
            pending: false,
            immediate: false,
        }
    }

    /// Builds the M0-test gate ([`MAX_REDRAW_INTERVAL`] between frames).
    #[must_use]
    pub fn m0_test() -> Self {
        Self::new(MAX_REDRAW_INTERVAL)
    }

    /// Marks presentation state dirty after an event or keypress.
    pub fn request(&mut self) {
        self.pending = true;
    }

    /// Presents a processed input batch without waiting for streaming redraws.
    /// Callers must bound input processing separately from event ingestion.
    pub fn request_input(&mut self) {
        self.pending = true;
        self.immediate = true;
    }

    /// Presents a newly applied terminal outcome without delaying completion
    /// or cancellation feedback behind the preceding input/stream frame.
    pub fn request_terminal(&mut self) {
        self.pending = true;
        self.immediate = true;
    }

    /// True for a requested input/terminal frame, or an ordinary frame within budget.
    pub fn ready(&mut self, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        self.immediate
            || !matches!(self.last_draw, Some(last) if now.duration_since(last) < self.min_interval)
    }

    /// Records a completed redraw.
    pub fn mark_drawn(&mut self, now: Instant) {
        self.last_draw = Some(now);
        self.pending = false;
        self.immediate = false;
    }
}

/// Coverage for the private helpers no external caller can reach on its own:
/// the bounded-text cut flags, geometry recording, detail-view row tracking,
/// and the approval gate's internal flags. All of it is deterministic and
/// clock-free; nothing here changes production behavior.
#[cfg(test)]
mod cov_state_private;
#[cfg(test)]
mod tests;
