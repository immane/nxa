use super::*;

impl BodyParser {
    /// True while a table cell is collecting inline content.
    pub(super) fn cell_open(&self) -> bool {
        matches!(&self.table, Some(builder) if builder.cell_open)
    }
    /// OR of every active style frame (nested constructs combine).
    pub(super) fn combined(&self) -> MdStyle {
        self.styles
            .iter()
            .fold(MdStyle::PLAIN, |acc, style| acc.union(*style))
    }
    /// Finishes the current line when it holds text; empty lines are only
    /// emitted on demand (blank code rows, hard breaks).
    pub(super) fn end_line(&mut self) {
        self.flush_prefix();
        if self.current.spans.iter().any(|span| !span.text.is_empty()) {
            let finished = std::mem::take(&mut self.current);
            self.lines.push(finished);
        }
    }
    /// Finishes the current line even when it is empty.
    pub(super) fn end_line_force(&mut self) {
        self.flush_prefix();
        let finished = std::mem::take(&mut self.current);
        self.lines.push(finished);
    }
    /// Enters one block container (depth-gated gaps apply inside never).
    pub(super) fn enter_block(&mut self) {
        self.gap_maybe();
        self.block_depth += 1;
    }
    /// Leaves one block container; a return to the top level arms the gap
    /// for whatever block comes next.
    pub(super) fn exit_block(&mut self) {
        self.block_depth = self.block_depth.saturating_sub(1);
        if self.block_depth == 0 {
            self.need_gap = true;
        }
    }
    /// Routes one event, diverting footnote-definition content into a
    /// nested parser so definitions accept any block structure.
    pub(super) fn feed(&mut self, event: Event, layout_width: usize) {
        if let Some((name, mut sub)) = self.divert.take() {
            if matches!(event, Event::End(TagEnd::FootnoteDefinition)) {
                let (deflines, nested) = sub.finish_inner();
                self.footnotes.push((name, deflines));
                self.footnotes.extend(nested);
            } else {
                sub.feed(event, layout_width);
                self.divert = Some((name, sub));
            }
            return;
        }
        self.handle(event, layout_width);
    }
    /// Finishes the body: flushes the last line, then appends collected
    /// footnote definitions (`[^name]: ...` with aligned continuations).
    pub(super) fn finish(mut self) -> Vec<RichLine> {
        self.end_line();
        let footnotes = std::mem::take(&mut self.footnotes);
        for (name, deflines) in footnotes {
            let prefix = format!("[^{name}]: ");
            let mut first = deflines.into_iter();
            match first.next() {
                Some(line) => {
                    let mut head = RichLine {
                        spans: vec![RichSpan {
                            text: prefix.clone(),
                            style: MdStyle::PLAIN,
                        }],
                    };
                    head.spans.extend(line.spans);
                    self.push_line(head);
                    let indent = " ".repeat(prefix.chars().count());
                    for line in first {
                        let mut cont = RichLine {
                            spans: vec![RichSpan {
                                text: indent.clone(),
                                style: MdStyle::PLAIN,
                            }],
                        };
                        cont.spans.extend(line.spans);
                        self.push_line(cont);
                    }
                }
                None => self.push_line(RichLine {
                    spans: vec![RichSpan {
                        text: prefix.trim_end().to_owned(),
                        style: MdStyle::PLAIN,
                    }],
                }),
            }
        }
        self.lines
    }
    /// Drains a nested footnote-definition parser into its lines plus any
    /// definitions nested inside it.
    pub(super) fn finish_inner(mut self) -> (Vec<RichLine>, Vec<(String, Vec<RichLine>)>) {
        self.end_line();
        (self.lines, self.footnotes)
    }
    /// Emits the pending list-item prefix (bullet/number plus nesting
    /// indent) before the first text of the item.
    pub(super) fn flush_prefix(&mut self) {
        let Some(prefix) = self.pending_prefix.take() else {
            return;
        };
        if let Some(last) = self.current.spans.last_mut()
            && last.style.is_plain()
        {
            last.text.insert_str(0, &prefix);
        } else {
            self.current.spans.insert(
                0,
                RichSpan {
                    text: prefix,
                    style: MdStyle::PLAIN,
                },
            );
        }
    }
    /// Starts one blank separator row before a new top-level block, unless
    /// this is the first block. Consumes the pending flag either way, so a
    /// lone opener never accrues air it cannot spend.
    pub(super) fn gap_maybe(&mut self) {
        if self.block_depth == 0 && self.need_gap && !self.lines.is_empty() {
            self.push_line(RichLine::default());
        }
        if self.block_depth == 0 {
            self.need_gap = false;
        }
    }
    /// Handles one event against the current parser state.
    pub(super) fn handle(&mut self, event: Event, layout_width: usize) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    // Table cells carry inline content only: paragraph
                    // boundaries inside a cell are ignored, never rows.
                    if !self.cell_open() {
                        self.end_line();
                        self.enter_block();
                    }
                }
                Tag::Heading { .. } => {
                    self.end_line();
                    self.enter_block();
                    self.styles.push(MdStyle::HEADING.union(MdStyle::BOLD));
                }
                Tag::BlockQuote(kind) => {
                    self.end_line();
                    self.enter_block();
                    // GFM admonitions (`> [!NOTE] ...`) keep their marker as
                    // a bold label; plain quotes stay style-only.
                    if let Some(kind) = kind {
                        let label = match kind {
                            BlockQuoteKind::Note => "[!NOTE]",
                            BlockQuoteKind::Tip => "[!TIP]",
                            BlockQuoteKind::Important => "[!IMPORTANT]",
                            BlockQuoteKind::Warning => "[!WARNING]",
                            BlockQuoteKind::Caution => "[!CAUTION]",
                        };
                        self.push_line(RichLine {
                            spans: vec![RichSpan {
                                text: label.to_owned(),
                                style: MdStyle::BOLD,
                            }],
                        });
                    }
                    self.styles.push(MdStyle::QUOTE);
                }
                Tag::CodeBlock(_) => {
                    self.end_line();
                    self.enter_block();
                    self.in_code_block = true;
                }
                Tag::List(first) => {
                    self.end_line();
                    self.enter_block();
                    let depth = self.lists.len();
                    self.lists.push(ListContext {
                        ordered: first.is_some(),
                        next: first.unwrap_or(1),
                        depth,
                    });
                }
                Tag::Item => {
                    self.end_line();
                    self.enter_block();
                    let prefix = match self.lists.last_mut() {
                        Some(list) if list.ordered => {
                            let number = list.next;
                            list.next += 1;
                            format!("{}{number}. ", "  ".repeat(list.depth))
                        }
                        Some(list) => format!("{}• ", "  ".repeat(list.depth)),
                        None => "• ".to_owned(),
                    };
                    self.pending_prefix = Some(prefix);
                }
                Tag::Emphasis => self.styles.push(MdStyle::ITALIC),
                Tag::Strong => self.styles.push(MdStyle::BOLD),
                Tag::Strikethrough => self.styles.push(MdStyle::STRIKE),
                Tag::Table(alignments) => {
                    self.end_line();
                    self.enter_block();
                    self.table = Some(TableBuilder::new(alignments));
                }
                Tag::TableHead => {
                    self.enter_block();
                    if let Some(builder) = self.table.as_mut() {
                        builder.in_head = true;
                    }
                }
                Tag::TableRow => {
                    self.enter_block();
                    if let Some(builder) = self.table.as_mut() {
                        builder.close_cell();
                        builder.current_row = Vec::new();
                    }
                }
                Tag::TableCell => {
                    self.enter_block();
                    if let Some(builder) = self.table.as_mut() {
                        builder.close_cell();
                        builder.current_cell = Vec::new();
                        builder.cell_open = true;
                    }
                }
                Tag::FootnoteDefinition(name) => {
                    // No depth change: the matching End never reaches
                    // `handle` (the feeder intercepts it), and nesting
                    // lives in the diverted sub-parser.
                    self.end_line();
                    self.gap_maybe();
                    self.divert = Some((name.into_string(), Box::new(BodyParser::new())));
                }
                Tag::DefinitionList => {
                    self.end_line();
                    self.enter_block();
                }
                Tag::DefinitionListTitle => {
                    self.end_line();
                    self.enter_block();
                }
                Tag::DefinitionListDefinition => {
                    self.end_line();
                    self.enter_block();
                    self.pending_prefix = Some("  ".to_owned());
                }
                Tag::Link { dest_url, .. } => {
                    self.styles.push(MdStyle::LINK);
                    self.link_dests.push(dest_url.into_string());
                }
                Tag::Image { dest_url, .. } => {
                    self.styles.push(MdStyle::LINK);
                    self.image_alt_seen = true;
                    self.link_dests.push(format!("image: {}", dest_url));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if !self.cell_open() {
                        self.end_line();
                        self.exit_block();
                    }
                }
                TagEnd::Heading(..)
                | TagEnd::BlockQuote(..)
                | TagEnd::CodeBlock
                | TagEnd::Item
                | TagEnd::List(_)
                | TagEnd::DefinitionList
                | TagEnd::DefinitionListTitle
                | TagEnd::DefinitionListDefinition => {
                    self.end_line();
                    self.exit_block();
                    match tag {
                        TagEnd::Heading(..) | TagEnd::BlockQuote(..) => {
                            self.styles.pop();
                        }
                        TagEnd::CodeBlock => self.in_code_block = false,
                        TagEnd::List(_) => {
                            self.lists.pop();
                        }
                        _ => {}
                    }
                }
                TagEnd::Table => {
                    if let Some(builder) = self.table.take() {
                        for line in layout_table(&builder, layout_width) {
                            self.push_line(line);
                        }
                    }
                    self.exit_block();
                }
                TagEnd::TableHead => {
                    if let Some(builder) = self.table.as_mut() {
                        // The header holds bare cells (no row wrapper), so
                        // the row closes here, still flagged as header.
                        builder.close_row();
                        builder.in_head = false;
                    }
                    self.exit_block();
                }
                TagEnd::TableRow => {
                    if let Some(builder) = self.table.as_mut() {
                        builder.close_row();
                    }
                    self.exit_block();
                }
                TagEnd::TableCell => {
                    if let Some(builder) = self.table.as_mut() {
                        builder.close_cell();
                    }
                    self.exit_block();
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    self.styles.pop();
                }
                TagEnd::Link => {
                    self.styles.pop();
                    if let Some(dest) = self.link_dests.pop() {
                        // Direct push (never merged): merging into a matching
                        // outer span would restyle the link text itself.
                        self.flush_prefix();
                        self.push_span(RichSpan {
                            text: format!(" <{dest}>"),
                            style: MdStyle::LINK_URL,
                        });
                    }
                }
                TagEnd::Image => {
                    self.styles.pop();
                    if self.image_alt_seen {
                        self.image_alt_seen = false;
                        self.flush_prefix();
                        self.push_span(RichSpan {
                            text: "image".to_owned(),
                            style: MdStyle::LINK,
                        });
                    }
                    if let Some(dest) = self.link_dests.pop() {
                        self.flush_prefix();
                        self.push_span(RichSpan {
                            text: format!(" ({dest})"),
                            style: MdStyle::LINK_URL,
                        });
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if self.in_code_block {
                    let mut segments = text.split('\n').peekable();
                    while let Some(segment) = segments.next() {
                        if !segment.is_empty() {
                            let style = self.combined().union(MdStyle::CODE);
                            let merged = match self.last_span_mut() {
                                Some(last) if last.style == style => {
                                    last.text.push_str(segment);
                                    true
                                }
                                _ => false,
                            };
                            if !merged {
                                self.push_span(RichSpan {
                                    text: segment.to_owned(),
                                    style,
                                });
                            }
                        }
                        if segments.peek().is_some() {
                            self.end_line_force();
                        }
                    }
                } else {
                    self.flush_prefix();
                    self.push_text(&text);
                }
            }
            Event::Code(code) => {
                self.flush_prefix();
                let style = self.combined().union(MdStyle::CODE);
                let merged = match self.last_span_mut() {
                    Some(last) if last.style == style => {
                        last.text.push_str(&code);
                        true
                    }
                    _ => false,
                };
                if !merged {
                    self.push_span(RichSpan {
                        text: code.into_string(),
                        style,
                    });
                }
            }
            Event::SoftBreak => {
                if self.cell_open() {
                    // Inside a table cell a source row stays a space: cells
                    // never split the row layout.
                    self.push_text(" ");
                } else {
                    // Deliberate deviation from HTML rendering (where a soft
                    // break is a space): a source row stays a row, so streamed
                    // plain-text lines never merge into one wrapped line.
                    self.end_line();
                }
            }
            Event::HardBreak => {
                if self.cell_open() {
                    self.push_text(" ");
                } else {
                    self.end_line_force();
                }
            }
            Event::Rule => {
                self.end_line();
                self.gap_maybe();
                self.need_gap = true;
                let width = layout_width.max(1);
                self.push_line(RichLine {
                    spans: vec![RichSpan {
                        text: "─".repeat(width),
                        style: MdStyle::PLAIN,
                    }],
                });
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                match self.pending_prefix.take() {
                    Some(prefix) => {
                        self.pending_prefix = Some(format!("{prefix}{marker}"));
                    }
                    None => self.push_text(marker),
                }
            }
            Event::FootnoteReference(name) => {
                self.flush_prefix();
                self.push_span(RichSpan {
                    text: format!("[^{name}]"),
                    style: MdStyle::LINK,
                });
            }
            Event::InlineMath(math) => {
                self.flush_prefix();
                let style = self.combined().union(MdStyle::CODE);
                self.push_span(RichSpan {
                    text: format!("${math}$"),
                    style,
                });
            }
            Event::DisplayMath(math) => {
                // Display math stands alone; multiline content keeps one
                // row per source line, all code-styled.
                self.end_line();
                self.gap_maybe();
                self.need_gap = true;
                let style = self.combined().union(MdStyle::CODE);
                if math.contains('\n') {
                    self.push_line(RichLine {
                        spans: vec![RichSpan {
                            text: "$$".to_owned(),
                            style,
                        }],
                    });
                    for segment in math.split('\n') {
                        if !segment.is_empty() {
                            self.push_line(RichLine {
                                spans: vec![RichSpan {
                                    text: segment.to_owned(),
                                    style,
                                }],
                            });
                        }
                    }
                    self.push_line(RichLine {
                        spans: vec![RichSpan {
                            text: "$$".to_owned(),
                            style,
                        }],
                    });
                } else {
                    self.push_line(RichLine {
                        spans: vec![RichSpan {
                            text: format!("$${math}$$"),
                            style,
                        }],
                    });
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                // Raw HTML has no terminal representation: show it literally
                // (code-styled) instead of dropping model output.
                self.flush_prefix();
                for (index, segment) in html.split('\n').enumerate() {
                    if index > 0 {
                        if self.cell_open() {
                            self.push_text(" ");
                        } else {
                            self.end_line_force();
                        }
                    }
                    if !segment.is_empty() {
                        let style = self.combined().union(MdStyle::CODE);
                        let merged = match self.last_span_mut() {
                            Some(last) if last.style == style => {
                                last.text.push_str(segment);
                                true
                            }
                            _ => false,
                        };
                        if !merged {
                            self.push_span(RichSpan {
                                text: segment.to_owned(),
                                style,
                            });
                        }
                    }
                }
            }
        }
    }
    /// Last span of the active sink: the open table cell, else the
    /// current line.
    pub(super) fn last_span_mut(&mut self) -> Option<&mut RichSpan> {
        match &mut self.table {
            Some(builder) if builder.cell_open => builder.current_cell.last_mut(),
            _ => self.current.spans.last_mut(),
        }
    }
    pub(super) fn new() -> Self {
        Self {
            lines: Vec::new(),
            current: RichLine::default(),
            styles: Vec::new(),
            lists: Vec::new(),
            pending_prefix: None,
            in_code_block: false,
            image_alt_seen: false,
            link_dests: Vec::new(),
            table: None,
            footnotes: Vec::new(),
            divert: None,
            block_depth: 0,
            need_gap: false,
        }
    }
    pub(super) fn push_line(&mut self, line: RichLine) {
        self.lines.push(line);
    }
    /// Pushes one span into the active sink.
    pub(super) fn push_span(&mut self, span: RichSpan) {
        match &mut self.table {
            Some(builder) if builder.cell_open => builder.current_cell.push(span),
            _ => self.current.spans.push(span),
        }
    }
    /// Pushes text with the combined style, merging into the previous span
    /// when the style matches so runs stay compact. Inside a table cell
    /// newlines become spaces: a cell is one logical unit and never splits
    /// the row layout.
    pub(super) fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.image_alt_seen {
            self.image_alt_seen = false;
        }
        let style = self.combined();
        if self.cell_open() {
            let text = text.replace('\n', " ");
            if let Some(last) = self.last_span_mut()
                && last.style == style
            {
                last.text.push_str(&text);
                return;
            }
            self.push_span(RichSpan { text, style });
            return;
        }
        if let Some(last) = self.last_span_mut()
            && last.style == style
        {
            last.text.push_str(text);
            return;
        }
        self.push_span(RichSpan {
            text: text.to_owned(),
            style,
        });
    }
}
