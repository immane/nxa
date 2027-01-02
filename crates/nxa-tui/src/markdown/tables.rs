use super::*;

/// Visible cell width of one cell (CJK glyphs need two cells).
pub(super) fn cell_len(cell: &[RichSpan]) -> usize {
    cell.iter()
        .map(|span| crate::state::display_width(&span.text))
        .sum()
}
/// Splits text into at most `width`-cell slices on character boundaries,
/// mirroring the wrapping measurement so layout math agrees with rendering.
/// Wide glyphs are never split; a lone glyph wider than `width` still
/// advances one glyph.
pub(super) fn char_chunks(text: &str, width: usize) -> Vec<&str> {
    let width = width.max(1);
    let char_cells =
        |char: char| -> usize { unicode_width::UnicodeWidthChar::width(char).unwrap_or(1) };
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut used = 0usize;
    for (offset, char) in text.char_indices() {
        let wide = char_cells(char);
        if used > 0 && used + wide > width {
            chunks.push(&text[start..offset]);
            start = offset;
            used = 0;
        }
        used += wide;
    }
    if start < text.len() || text.is_empty() {
        chunks.push(&text[start..]);
    }
    chunks
}
/// Pads text to exactly `width` terminal cells per the column alignment.
pub(super) fn pad_cell(text: &str, width: usize, align: &Alignment) -> String {
    let len = crate::state::display_width(text);
    if len >= width {
        return text.to_owned();
    }
    let pad = width - len;
    match align {
        Alignment::Right => format!("{}{text}", " ".repeat(pad)),
        Alignment::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
        Alignment::Left | Alignment::None => format!("{text}{}", " ".repeat(pad)),
    }
}
/// Rebuilds spans from one wrapped chunk and its sliced runs (character
/// offsets in chunk coordinates).
pub(super) fn spans_from_chunk(chunk: &str, runs: &[StyledRun]) -> Vec<RichSpan> {
    let bytes: Vec<usize> = chunk
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(chunk.len()))
        .collect();
    let byte_at = |index: usize| bytes.get(index).copied().unwrap_or(chunk.len());
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for run in runs {
        let from = byte_at(run.start);
        let to = byte_at(run.start + run.len);
        if from > byte_at(cursor) {
            spans.push(RichSpan {
                text: chunk[byte_at(cursor)..from].to_owned(),
                style: MdStyle::PLAIN,
            });
        }
        if from < to {
            spans.push(RichSpan {
                text: chunk[from..to].to_owned(),
                style: run.style,
            });
        }
        cursor = cursor.max(run.start + run.len);
    }
    if cursor < chunk.chars().count() {
        spans.push(RichSpan {
            text: chunk[byte_at(cursor)..].to_owned(),
            style: MdStyle::PLAIN,
        });
    }
    spans
}
/// Wraps one cell into `(text, runs)` visual lines at `width` characters.
pub(super) fn wrap_cell(cell: &[RichSpan], width: usize) -> Vec<(String, Vec<StyledRun>)> {
    let line = RichLine {
        spans: cell.to_vec(),
    };
    let text = line.visible_text();
    if text.is_empty() {
        return vec![(String::new(), Vec::new())];
    }
    let runs = line.runs();
    let mut out = Vec::new();
    let mut start = 0usize;
    for chunk in char_chunks(&text, width) {
        let end = start + chunk.chars().count();
        out.push((chunk.to_owned(), slice_runs(&runs, start, end)));
        start = end;
    }
    out
}
/// Lays out a finished table at `width` cells: content-derived column
/// widths (shrunk widest-first when over budget), a boxed header with a
/// rule beneath it, and wrapped cells. Every emitted line fits `width`, so
/// downstream wrapping is the identity. Box-drawing glyphs are single-cell
/// and alignment still shows in the padding (markers have no room in the
/// box style, so the colons are dropped).
pub(super) fn layout_table(builder: &TableBuilder, width: usize) -> Vec<RichLine> {
    let width = width.max(1);
    let ncols = builder
        .head_rows
        .iter()
        .chain(&builder.body_rows)
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    if ncols == 0 {
        return Vec::new();
    }
    let mut aligns = builder.alignments.clone();
    aligns.resize(ncols, Alignment::None);
    let mut natural = vec![0usize; ncols];
    for row in builder.head_rows.iter().chain(&builder.body_rows) {
        for (index, cell) in row.iter().enumerate().take(ncols) {
            natural[index] = natural[index].max(cell_len(cell));
        }
    }
    // One two-cell border per column edge (`│ ` opener, ` │ ` gaps,
    // ` │` closer): same footprint as the pipe style it replaces.
    let avail = width.saturating_sub(3 * ncols + 1);
    let mut widths: Vec<usize> = natural.iter().map(|w| (*w).max(1)).collect();
    while widths.iter().sum::<usize>() > avail {
        match widths
            .iter()
            .enumerate()
            .filter(|(_, w)| **w > 1)
            .max_by_key(|(_, w)| **w)
        {
            Some((pos, _)) => widths[pos] -= 1,
            None => break,
        }
    }
    // Without a header section the first body row heads the table so the
    // separator still has something to underline.
    let mut head = builder.head_rows.clone();
    let mut body = builder.body_rows.clone();
    if head.is_empty() && !body.is_empty() {
        head.push(body.remove(0));
    }
    let mut out = Vec::new();
    for (row_index, row) in head.iter().chain(&body).enumerate() {
        let is_header = row_index < head.len();
        let mut cells: Vec<Vec<(String, Vec<StyledRun>)>> = Vec::with_capacity(ncols);
        for (col, width) in widths.iter().enumerate().take(ncols) {
            let cell = row.get(col).map(Vec::as_slice).unwrap_or(&[]);
            let mut wrapped = wrap_cell(cell, *width);
            if is_header {
                for (_, runs) in wrapped.iter_mut() {
                    for run in runs.iter_mut() {
                        run.style = run.style.union(MdStyle::BOLD);
                    }
                }
                if wrapped.iter().all(|(_, runs)| runs.is_empty()) {
                    // A header with no inline styles still reads as one.
                    let len = wrapped[0].0.chars().count();
                    wrapped[0].1.push(StyledRun {
                        start: 0,
                        len,
                        style: MdStyle::BOLD,
                    });
                }
            }
            cells.push(wrapped);
        }
        if is_header && row_index == 0 {
            out.push(box_rule(&widths, ("\u{256d}", "\u{252c}", "\u{256e}")));
        }
        let height = cells.iter().map(Vec::len).max().unwrap_or(1);
        for visual in 0..height {
            let mut spans = vec![RichSpan {
                text: "\u{2502} ".to_owned(),
                style: MdStyle::PLAIN,
            }];
            for (col, wrapped) in cells.iter().enumerate() {
                let (text, runs) = wrapped
                    .get(visual)
                    .map(|(text, runs)| (text.as_str(), runs.as_slice()))
                    .unwrap_or(("", &[]));
                let padded = pad_cell(text, widths[col], &aligns[col]);
                let mut cell_spans = spans_from_chunk(&padded, runs);
                if cell_spans.is_empty() {
                    cell_spans.push(RichSpan {
                        text: padded,
                        style: MdStyle::PLAIN,
                    });
                }
                spans.extend(cell_spans);
                spans.push(RichSpan {
                    text: if col + 1 == ncols {
                        " \u{2502}".to_owned()
                    } else {
                        " \u{2502} ".to_owned()
                    },
                    style: MdStyle::PLAIN,
                });
            }
            out.push(RichLine { spans });
        }
        if is_header && row_index + 1 == head.len() {
            out.push(box_rule(&widths, ("\u{251c}", "\u{253c}", "\u{2524}")));
        }
    }
    // An empty table (no rows at all) renders nothing, not a lone rule.
    if !out.is_empty() {
        out.push(box_rule(&widths, ("\u{2570}", "\u{2534}", "\u{256f}")));
    }
    out
}
/// Draws one horizontal box rule (`top`, `mid`, or `bottom` corner sets):
/// each column gets its width plus one padding cell per side.
pub(super) fn box_rule(widths: &[usize], corners: (&str, &str, &str)) -> RichLine {
    let mut text = String::from(corners.0);
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push_str(corners.1);
        }
        text.push_str(&"\u{2500}".repeat(width + 2));
    }
    text.push_str(corners.2);
    RichLine {
        spans: vec![RichSpan {
            text,
            style: MdStyle::PLAIN,
        }],
    }
}
