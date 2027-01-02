//! Immediate-mode renderer: header, bounded viewport, approval card,
//! fixed composer, footer.
//!
//! Rendering is event-driven through [`crate::RefreshGate`] (the caller
//! redraws only when the gate is ready), and only the visible window from
//! [`AppState::visible_lines`] is laid out — history outside the window is
//! counted, never reprocessed.
//!
//! The approval card wraps its full detail to the inner width and grows up
//! to the space the layout can spare. When even that cannot show every line,
//! the card clips explicitly, hides the decision affordances, and records
//! [`crate::state::ApprovalGeometry`]. The `[i]` key opens a bounded
//! scrollable expanded view of the full detail; the renderer reports which
//! rows it actually displayed, and [`AppState::approval_decision_allowed`]
//! stays false until the whole detail was visible (or scrolled through from
//! the first row). The footer and card titles name the key.

mod styles;
use styles::*;
mod layout;
use layout::*;
mod transcript;
use transcript::*;
mod composer;
use composer::*;
mod overlay;
use overlay::*;
mod approval;
use approval::*;
mod help;
use help::*;

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    StatefulWidget, Widget,
};

use crate::keys::Focus;
use crate::markdown::{MdStyle, StyledRun};
use crate::sanitize::sanitize;
use crate::state::{
    AppState, ApprovalGeometry, EntryKind, PendingApprovalCard, PointerGeometry, chunks,
    display_width, wrapped_height,
};
use crate::theme::color;
use nxa_config::ThemeSettings;

/// The scaled nxa terminal preview. The first six cells of each row are the
/// chevron; the rest is the wordmark. These rows are copied verbatim from
/// the preview, so keep them stable.
const LOGO: &[&str] = &[
    "██        ████████     ██      ██   ████████",
    "  ██      ██      ██     ██  ██           ██",
    "    ██    ██      ██       ██       ████████",
    "  ██      ██      ██     ██  ██     ██    ██",
    "██        ██      ██   ██      ██   ████████",
];

/// Truecolor green from the terminal preview.
const LOGO_GREEN: Color = Color::Rgb(57, 255, 136);

/// Cells reserved for the leading chevron in each banner row.
const LOGO_LEAD_CELLS: usize = 6;

/// Banner width in cells.
const LOGO_WIDTH: u16 = 44;

/// Banner rows plus the leading blank, breathing room, and the subtitle.
const EMPTY_ROWS: usize = 8;

/// Small-terminal hero height: wordmark plus subtitle.
const WORDMARK_ROWS: usize = 2;

/// Empty-state subtitle under the banner or wordmark.
const EMPTY_SUBTITLE: &str = "nxa dev · fast to start · small by design";

/// Product version tags shown in the header and footer, replacing the
/// retired M0-TEST branding. Baked in at compile time from the crate
/// version (`concat!` needs literals, so one const per shape).
const HEADER_TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"), " ");
const FOOTER_TAG: &str = concat!("v", env!("CARGO_PKG_VERSION"));

/// Small-terminal wordmark used when the banner does not fit.
const WORDMARK: &str = "nxa";

/// Minimum usable frame; smaller frames get a one-line notice instead of a
/// clipped layout.
const MIN_WIDTH: u16 = 20;
/// Reserved lines: header (1) + footer (1) + composer chrome (2).
const CHROME_LINES: u16 = 4;
/// Composer body lines, clamped so history keeps the frame.
#[cfg(test)]
const MAX_COMPOSER_BODY: u16 = 5;
/// Smallest approval card: both borders plus one detail row.
const APPROVAL_MIN_ROWS: u16 = 3;
/// Shown in place of the decision row when the card detail does not fit.
const APPROVAL_LOCK: &str = "[!] detail clipped: press [i] to inspect before deciding";

/// Frame regions plus the viewport geometry handed back to presentation
/// state for selection math.
struct Regions {
    header: Rect,
    body: Rect,
    approval: Option<Rect>,
    composer: Rect,
    footer: Rect,
}

/// One frame's approval card: bounded, already wrapped detail lines plus the
/// geometry the decision gate needs. `expanded` selects the scrollable full
/// detail view over the compact summary card.
struct ApprovalLayout {
    lines: Vec<String>,
    rows: u16,
    inner_width: usize,
    detail_rows: usize,
    view_rows: usize,
    scroll: usize,
    clipped: bool,
    expanded: bool,
}

impl ApprovalLayout {
    fn geometry(&self) -> ApprovalGeometry {
        ApprovalGeometry {
            inner_width: self.inner_width,
            inner_rows: self.view_rows,
            detail_rows: self.detail_rows,
            clipped: self.clipped,
        }
    }
}

/// Renders one full frame: fixed composer, bounded viewport, approval card
/// on demand, compact header/footer. Pure presentation: reads [`AppState`],
/// writes cells, executes nothing.
pub fn render(state: &mut AppState, area: Rect, buf: &mut Buffer, focus: Focus) {
    let base = Style::default()
        .fg(color(&state.settings().theme.foreground))
        .bg(color(&state.settings().theme.background));
    buf.set_style(area, base);
    if area.width < MIN_WIDTH || area.height < CHROME_LINES + 4 {
        let note = Paragraph::new("terminal too small for nxa-tui (M0 test build)");
        note.render(area, buf);
        return;
    }
    let composer_body = state
        .composer()
        .split('\n')
        .count()
        .max(1)
        .min(state.settings().display.composer_max_rows as usize)
        .min(area.height.saturating_sub(CHROME_LINES + 1) as usize) as u16;
    let approval = match state.pending_approval().cloned() {
        Some(card) => {
            let run = state.active_run().map(|run| run.as_str().to_owned());
            let args = state.approval_args_preview().map(str::to_owned);
            Some(approval_layout(
                &card,
                run.as_deref(),
                args.as_deref(),
                area,
                composer_body,
                state.approval_detail_open(),
                state.approval_detail_scroll_position(),
            ))
        }
        None => None,
    };
    if let Some(layout) = &approval {
        // The renderer owns measurement: key handling reads this back before
        // it may issue an approve command. The expanded view additionally
        // reports which rows it actually displayed, so the gate can require
        // deliberate, contiguous inspection of the full detail.
        state.set_approval_geometry(layout.geometry());
        if layout.expanded {
            state.record_approval_detail_view(layout.scroll, layout.view_rows, layout.detail_rows);
        }
    }
    let approval_rows = approval.as_ref().map_or(0, |layout| layout.rows);
    let regions = split(area, composer_body, approval_rows);
    render_header(state, regions.header, buf, focus);
    render_body(state, regions.body, buf);
    if let (Some(layout), Some(card_area)) = (approval.as_ref(), regions.approval) {
        render_approval_with_theme(layout, card_area, buf, &state.settings().theme, focus);
    }
    let (composer_scroll_y, composer_scroll_x) = composer_scroll(state, regions.composer);
    render_composer(state, regions.composer, buf, focus);
    // Composer pointer geometry: origin plus the inner draft grid the
    // draft rows map onto (one row per draft line inside the border,
    // capped like the composer area itself).
    state.set_pointer_geometry(PointerGeometry {
        composer_x: regions.composer.x,
        composer_y: regions.composer.y,
        composer_inner_w: regions.composer.width.saturating_sub(2) as usize,
        composer_rows: state
            .composer()
            .split('\n')
            .count()
            .max(1)
            .min(composer_body as usize),
        composer_scroll_y,
        composer_scroll_x,
        ..state.pointer_geometry()
    });
    render_footer(state, regions.footer, buf, focus);
    render_completions(state, area, regions.composer, buf);
    render_overlay(state, area, buf);
}

#[cfg(test)]
mod cov_render_private;
#[cfg(test)]
mod tests;
