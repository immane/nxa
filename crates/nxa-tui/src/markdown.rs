//! Markdown rendering for assistant bodies (presentation only).
//!
//! Assistant text arrives as sanitized plain lines and is parsed here into
//! width-neutral styled rows: every [`RichLine`] carries its visible text
//! plus style runs, so wrapping and height measurement keep counting plain
//! characters exactly as before. Styles never add width and never alter the
//! stored transcript; folding, retention, and scrolling are unaffected.
//!
//! Deliberate subset, not full CommonMark:
//! - Inline: emphasis, strong, strikethrough, inline code, links (the URL is
//!   appended dimmed so no information is lost), images (alt text plus URL),
//!   task-list markers, footnote references (`[^1]`, definitions are
//!   collected and appended after the body), inline/display math (shown
//!   literally, code-styled).
//! - Blocks: headings (markers stripped, styled instead; `{#id}` attributes
//!   are consumed, never shown), fenced and indented code blocks,
//!   bulleted/ordered/nested lists, definition lists, block quotes (styled,
//!   no prefix; GFM admonitions like `[!NOTE]` keep a bold label),
//!   thematic breaks (full-width rule), hard breaks, and pipe tables with
//!   alignment, padding, and cell wrapping.
//! - Not enabled, on purpose: smart punctuation (rewrites the author's
//!   text), metadata blocks (would change `---` handling), superscript and
//!   subscript (no terminal representation; the markers stay readable
//!   literally), and wikilinks (need a URL-resolver design first).
//! - Tables are laid out, not faked: column widths derive from cell
//!   content, columns shrink widest-first under the available width, and
//!   long cells wrap with alignment preserved.
//! - Raw HTML has no terminal representation and is shown literally
//!   (code-styled) rather than dropped, so model output is never silently
//!   lost. The sanitizer has already neutralized control sequences.
//! - An unclosed fence renders as plain text: while streaming, the closing
//!   fence has not arrived yet, and a lone opener must not restyle the tail
//!   of the message. Once the fence closes the block renders as code.

mod blocks;

mod tables;
use tables::*;

use std::borrow::Cow;

use pulldown_cmark::{Alignment, BlockQuoteKind, Event, Options, Parser, Tag, TagEnd};

/// Width-neutral style bits for one styled run. Styles ride alongside the
/// visible text and must never affect wrapping or height measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MdStyle(u16);

impl MdStyle {
    /// No styling; runs with this style are never materialized.
    pub const PLAIN: Self = Self(0);
    /// `**strong**`.
    pub const BOLD: Self = Self(1 << 0);
    /// `*emphasis*`.
    pub const ITALIC: Self = Self(1 << 1);
    /// `~~struck~~`.
    pub const STRIKE: Self = Self(1 << 2);
    /// `` `code` `` and fenced/indented code blocks.
    pub const CODE: Self = Self(1 << 3);
    /// `# Heading` (markers stripped, style applied instead).
    pub const HEADING: Self = Self(1 << 4);
    /// `> quote` (styled, no prefix added).
    pub const QUOTE: Self = Self(1 << 5);
    /// `[text](url)` link text.
    pub const LINK: Self = Self(1 << 6);
    /// The appended ` <url>` or ` (image: url)` suffix.
    pub const LINK_URL: Self = Self(1 << 7);
    /// Drag-selected text. A width-neutral overlay bit: renderers union it
    /// onto existing runs and map it to reversed video.
    pub const SELECTED: Self = Self(1 << 8);

    /// True when no style bit is set.
    #[must_use]
    pub fn is_plain(self) -> bool {
        self.0 == 0
    }

    /// True when `flag` is set.
    #[must_use]
    pub fn contains(self, flag: Self) -> bool {
        self.0 & flag.0 != 0
    }

    /// Union of two styles (nested constructs combine).
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// One styled run inside a rendered line. Offsets are character (not byte)
/// offsets in line coordinates, so slicing never splits UTF-8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyledRun {
    /// First character covered by the run.
    pub start: usize,
    /// Character count covered by the run.
    pub len: usize,
    /// Style applied to the run.
    pub style: MdStyle,
}

/// One span of text sharing a single style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichSpan {
    /// Visible text (no style escapes embedded).
    pub text: String,
    /// Style for the whole span.
    pub style: MdStyle,
}

/// One logical (pre-wrap) line: visible text plus its style runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RichLine {
    /// Spans in order; concatenation is the visible text.
    pub spans: Vec<RichSpan>,
}

impl RichLine {
    /// Visible text of the line (styles contribute no characters).
    #[must_use]
    pub fn visible_text(&self) -> String {
        let len: usize = self.spans.iter().map(|span| span.text.len()).sum();
        let mut out = String::with_capacity(len);
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }

    /// Visible character count (the only width that matters).
    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.spans
            .iter()
            .map(|span| span.text.chars().count())
            .sum()
    }

    /// Style runs in line coordinates, skipping unstyled gaps. Runs are
    /// non-overlapping and ordered.
    #[must_use]
    pub fn runs(&self) -> Vec<StyledRun> {
        let mut runs = Vec::new();
        let mut start = 0usize;
        for span in &self.spans {
            let len = span.text.chars().count();
            if !span.style.is_plain() && len > 0 {
                runs.push(StyledRun {
                    start,
                    len,
                    style: span.style,
                });
            }
            start += len;
        }
        runs
    }
}

/// Clips style runs to the character window `[start, end)` of one logical
/// line and rebases them to window coordinates, for slicing one wrapped
/// chunk out of a longer line. Runs outside the window are dropped.
#[must_use]
pub fn slice_runs(runs: &[StyledRun], start: usize, end: usize) -> Vec<StyledRun> {
    runs.iter()
        .filter_map(|run| {
            let from = run.start.max(start);
            let to = (run.start + run.len).min(end);
            if from < to {
                Some(StyledRun {
                    start: from - start,
                    len: to - from,
                    style: run.style,
                })
            } else {
                None
            }
        })
        .collect()
}

/// Nesting context for one open list.
struct ListContext {
    ordered: bool,
    next: u64,
    depth: usize,
}

/// One table under construction: alignments from the opening tag, finished
/// rows split into header and body, and the cell currently collecting
/// inline content.
struct TableBuilder {
    alignments: Vec<Alignment>,
    head_rows: Vec<Vec<Vec<RichSpan>>>,
    body_rows: Vec<Vec<Vec<RichSpan>>>,
    in_head: bool,
    current_row: Vec<Vec<RichSpan>>,
    current_cell: Vec<RichSpan>,
    cell_open: bool,
}

impl TableBuilder {
    fn new(alignments: Vec<Alignment>) -> Self {
        Self {
            alignments,
            head_rows: Vec::new(),
            body_rows: Vec::new(),
            in_head: false,
            current_row: Vec::new(),
            current_cell: Vec::new(),
            cell_open: false,
        }
    }

    /// Closes the open cell, if any, into the current row.
    fn close_cell(&mut self) {
        if self.cell_open {
            self.cell_open = false;
            self.current_row
                .push(std::mem::take(&mut self.current_cell));
        }
    }

    /// Closes the current row into the header or body section.
    fn close_row(&mut self) {
        self.close_cell();
        if self.current_row.iter().any(|cell| !cell.is_empty()) || !self.current_row.is_empty() {
            let row = std::mem::take(&mut self.current_row);
            if self.in_head {
                self.head_rows.push(row);
            } else {
                self.body_rows.push(row);
            }
        }
    }
}

/// Converts pulldown-cmark events into logical lines.
struct BodyParser {
    lines: Vec<RichLine>,
    current: RichLine,
    styles: Vec<MdStyle>,
    lists: Vec<ListContext>,
    /// Bullet/number prefix waiting for the first text of a list item.
    pending_prefix: Option<String>,
    /// Inside a fenced/indented code block.
    in_code_block: bool,
    /// Inside an image; tracks whether any alt text arrived.
    image_alt_seen: bool,
    /// Link destinations for open `[text](url)` constructs.
    link_dests: Vec<String>,
    /// Table under construction, while table events are open. Inline
    /// content routes into the open cell instead of the current line.
    table: Option<TableBuilder>,
    /// Finished footnote definitions in document order, appended after
    /// the body by [`BodyParser::finish`].
    footnotes: Vec<(String, Vec<RichLine>)>,
    /// Footnote definition currently collecting: its name plus a nested
    /// parser that accepts any block content (including tables).
    divert: Option<(String, Box<BodyParser>)>,
    /// Nesting depth of block containers (quotes, lists, items, tables,
    /// code, definitions). Only depth-0 boundaries separate top-level
    /// blocks, so nested content stays tight.
    block_depth: usize,
    /// A finished top-level block wants air before the next one starts.
    need_gap: bool,
}

impl BodyParser {}

/// Escapes a lone opening fence so an unclosed code block parses as plain
/// text. Only the unmatched opener is escaped; closed blocks pass through
/// untouched. Handles both backtick and tilde fences.
fn escape_unclosed_fence(source: &str) -> Cow<'_, str> {
    /// Splits a fence marker line: up to three leading spaces, then a run
    /// of at least three backticks or tildes. Returns the marker char, the
    /// run length, and the remainder of the line.
    fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
        let trimmed = line.strip_prefix("   ").unwrap_or(line);
        let trimmed = trimmed.strip_prefix("  ").unwrap_or(trimmed);
        let trimmed = trimmed.strip_prefix(' ').unwrap_or(trimmed);
        let mut chars = trimmed.chars();
        let marker = chars.next()?;
        if marker != '`' && marker != '~' {
            return None;
        }
        let mut len = 1usize;
        let mut rest_start = marker.len_utf8();
        for char in chars {
            if char == marker {
                len += 1;
                rest_start += char.len_utf8();
            } else {
                break;
            }
        }
        if len < 3 {
            return None;
        }
        Some((marker, len, &trimmed[rest_start..]))
    }

    let mut open: Option<(char, usize, usize)> = None;
    for (index, line) in source.lines().enumerate() {
        let Some((marker, len, rest)) = fence_marker(line) else {
            continue;
        };
        match open {
            Some((open_marker, open_len, _)) if marker == open_marker && len >= open_len => {
                if rest.trim().is_empty() {
                    open = None;
                }
                // Otherwise the marker line is literal block content.
            }
            Some(_) => {
                // A different marker inside a block is literal content.
            }
            None => {
                // A backtick fence info string must not contain backticks.
                if marker == '`' && rest.contains('`') {
                    continue;
                }
                open = Some((marker, len, index));
            }
        }
    }
    let Some((_, _, opener)) = open else {
        return Cow::Borrowed(source);
    };
    let mut escaped = String::with_capacity(source.len() + 3);
    for (index, line) in source.lines().enumerate() {
        if index > 0 {
            escaped.push('\n');
        }
        if index == opener
            && let Some((marker, _, _)) = fence_marker(line)
        {
            let run: String = std::iter::repeat_n(marker, 3).collect();
            let escaped_run: String = run
                .chars()
                .map(|char| format!("\\{char}"))
                .collect::<Vec<_>>()
                .concat();
            escaped.push_str(&line.replacen(&run, &escaped_run, 1));
            continue;
        }
        escaped.push_str(line);
    }
    // Preserve a trailing newline: `lines` drops the final terminator and a
    // code block at end-of-input must not gain or lose its last empty row.
    if source.ends_with('\n') {
        escaped.push('\n');
    }
    Cow::Owned(escaped)
}

/// Parses assistant body lines into logical styled lines. `rule_width`
/// sizes the thematic-break rule and lays out tables so each fills exactly
/// its rows; those are the only width-dependent parts of the output.
#[must_use]
pub fn render_body(lines: &[String], rule_width: usize) -> Vec<RichLine> {
    if lines.iter().all(|line| line.is_empty()) {
        return Vec::new();
    }
    let source = lines.join("\n");
    if source.trim().is_empty() {
        return Vec::new();
    }
    let source = escape_unclosed_fence(&source);
    // Tables, footnotes, math, definition lists, heading attributes, and
    // GFM admonitions ride the same parser: no new dependency, only new
    // event arms below. Deliberately off: smart punctuation (rewrites the
    // author's text), metadata blocks (would change `---` handling),
    // superscript/subscript (no terminal form; markers stay literal), and
    // wikilinks (need a URL-resolver design first).
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_GFM;
    let mut parser = BodyParser::new();
    for event in Parser::new_ext(&source, options) {
        parser.feed(event, rule_width);
    }
    parser.finish()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod extended_tests;
