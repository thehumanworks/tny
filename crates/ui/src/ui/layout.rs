//! Component recipes translate validated nodes into cell blocks. To add a
//! trusted recipe, declare and validate its attributes in the registry, add
//! a branch to Layout::node and use Block::place for composition. Test the
//! plain transcript, narrow cell bounds, focus and pointer paths. Keep terminal
//! commands, filesystem access and host effects out of component recipes.

mod series;

use super::{
    Frame, Hit, Images, Kind, Node, Placement, Role, Session, Span, Theme, control,
    frame::{Block, cells},
    key,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

impl Session {
    /// Prepare a frame and install its hit targets. Call after each event and
    /// on resize. Pass usize::MAX as height for the entire transcript.
    pub fn render(&mut self, width: usize, height: usize, theme: &Theme, images: Images) -> Frame {
        self.frame(width, height, theme, images, false)
    }

    /// Render host-only copy controls, independent of form interaction and submission.
    pub fn render_copyable(
        &mut self,
        width: usize,
        height: usize,
        theme: &Theme,
        images: Images,
    ) -> Frame {
        self.frame(width, height, theme, images, true)
    }

    fn frame(
        &mut self,
        width: usize,
        height: usize,
        theme: &Theme,
        images: Images,
        copy: bool,
    ) -> Frame {
        #[cfg(not(feature = "terminal"))]
        let _ = images;
        let width = width.min(1024);
        let mut layout = Layout {
            copy,
            session: self,
            theme,
            #[cfg(feature = "terminal")]
            media: (images, height, super::media::ART_BUDGET),
        };
        let block = if width == 0 || height == 0 {
            Block::default()
        } else {
            layout.stack(self.document.nodes(), width, theme.gap)
        };
        // Clipping drops partial placements. Retain just their document
        // coordinates for paging, without keeping any image data here.
        self.view.image_rows.clear();
        self.view.image_rows.extend(
            block
                .images
                .iter()
                .filter(|p| p.height > 0)
                .map(|p| p.y..p.y + p.height),
        );
        let mut frame = block.viewport(
            theme,
            self.view.top,
            height,
            self.focus().map(str::to_owned),
        );
        if !self.interactive() || !self.active {
            frame.hits.clear();
        }
        if self.view.width != width
            || self.view.height != height
            || self
                .view
                .capture
                .as_ref()
                .is_some_and(|old| !frame.hits.contains(old))
        {
            self.view.capture = None;
        }
        self.view.width = width;
        self.view.height = height;
        self.view.total = frame.total;
        self.view.top = frame.top;
        self.view.hits.clone_from(&frame.hits);
        frame
    }
}

struct Layout<'a> {
    copy: bool,
    session: &'a Session,
    theme: &'a Theme,
    #[cfg(feature = "terminal")]
    media: (Images, usize, usize),
}

impl Layout<'_> {
    fn stack(&mut self, nodes: &[Node], width: usize, gap: usize) -> Block {
        let mut block = Block::default();
        for node in nodes {
            let child = self.node(node, width);
            let y = if block.rows.is_empty() {
                0
            } else {
                block.rows.len() + gap
            };
            block.place(child, 0, y);
        }
        block
    }

    fn row(&mut self, nodes: &[Node], width: usize, gap: usize) -> Block {
        let sizes: Vec<_> = nodes
            .iter()
            .map(|node| match node.kind {
                Kind::Button => node.text.width() + 4 + 2 * self.theme.pad,
                Kind::Text => node.text.width().max(1),
                Kind::Output => self.binding(node).width().max(1),
                Kind::Check => node.text.width() + 6,
                _ => 16,
            })
            .map(|size| if self.copy { size.max(8) } else { size })
            .collect();
        let needed = sizes.iter().sum::<usize>() + gap * nodes.len().saturating_sub(1);
        if needed > width {
            return self.stack(nodes, width, gap);
        }
        let mut block = Block::default();
        let mut x = 0;
        let extra = (width - needed) / nodes.len().max(1);
        for (node, measure) in nodes.iter().zip(sizes) {
            let space = measure
                + if matches!(
                    node.kind,
                    Kind::Button | Kind::Text | Kind::Output | Kind::Check
                ) {
                    0
                } else {
                    extra
                };
            let child = self.node(node, space);
            if !child.rows.is_empty() {
                block.place(child, x, 0);
                x += space + gap;
            }
        }
        block
    }

    fn boxed(&mut self, node: &Node, width: usize) -> Block {
        let mut block = Block::default();
        let border = width >= 6;
        let inset = if border {
            1 + self.theme.pad.min((width - 4) / 2)
        } else {
            0
        };
        let inner = width - 2 * inset;
        if let Some(title) = node.attr("title") {
            block.paragraph(title, inner, Role::Ink, true);
        }
        let body = self.stack(&node.children, inner, self.theme.gap);
        block.place(body, 0, block.rows.len());
        if !border {
            return block;
        }
        let mut boxed = Block::default();
        boxed.line(Span::new(
            format!("╭{}╮", "─".repeat(width - 2)),
            Role::Border,
        ));
        for _ in &block.rows {
            boxed.line(Span::new("│", Role::Border));
        }
        boxed.place(block, inset, 1);
        for row in &mut boxed.rows[1..] {
            let pad = width.saturating_sub(cells(row) + 1);
            row.push(Span::new(format!("{}│", " ".repeat(pad)), Role::Border));
        }
        boxed.line(Span::new(
            format!("╰{}╯", "─".repeat(width - 2)),
            Role::Border,
        ));
        boxed
    }

    fn binding(&self, node: &Node) -> String {
        let field = self
            .session
            .control(&node.attrs["for"])
            .expect("validated binding");
        control::display(&field.value)
    }

    fn node(&mut self, node: &Node, width: usize) -> Block {
        let mut block = self.content(node, width);
        if self.copy
            && width >= 8
            && !block.rows.is_empty()
            && matches!(
                node.kind,
                Kind::Box
                    | Kind::Text
                    | Kind::Output
                    | Kind::Progress
                    | Kind::Series
                    | Kind::Image
                    | Kind::Input
                    | Kind::Choice
                    | Kind::Slider
                    | Kind::Check
                    | Kind::Button
            )
        {
            let text = match node.kind {
                Kind::Button => node.text.clone(),
                Kind::Input => control::display(&self.session.control(key(node)).unwrap().value),
                Kind::Image => node.attrs["alt"].clone(),
                _ => {
                    let mut lines = Vec::new();
                    self.session
                        .describe(std::slice::from_ref(node), &mut lines);
                    lines.join("\n")
                }
            };
            if !text.trim().is_empty() {
                block.copy_line(&text, width, node.kind == Kind::Box);
            }
        }
        block
    }

    fn content(&mut self, node: &Node, width: usize) -> Block {
        let mut block = Block::default();
        let gap = node
            .attr("gap")
            .map_or(self.theme.gap, |v| v.parse().expect("validated gap"));
        match node.kind {
            Kind::Stack | Kind::Form => return self.stack(&node.children, width, gap),
            Kind::When => {
                if self
                    .session
                    .control(&node.attrs["for"])
                    .is_some_and(|c| c.value == true)
                {
                    return self.stack(&node.children, width, gap);
                }
            }
            Kind::Row => return self.row(&node.children, width, gap),
            Kind::Box => return self.boxed(node, width),
            Kind::Divider => block.line(Span::new("─".repeat(width), Role::Border)),
            Kind::Markdown => {
                // Preserve links, examples and untrusted entities as literal
                // Markdown. Only heading markers outside a fence affect style.
                let mut fence = None;
                let mut table = false;
                let mut payload = Vec::new();
                let mut lines = node.text.trim_matches('\n').lines().peekable();
                while let Some(line) = lines.next() {
                    let inside = fence.is_some();
                    let trimmed = line.trim_start();
                    let ticks = trimmed
                        .chars()
                        .next()
                        .filter(|c| matches!(c, '`' | '~'))
                        .map(|c| (c, trimmed.chars().take_while(|&d| d == c).count()));
                    if let Some((mark, n)) = ticks.filter(|(_, n)| *n >= 3) {
                        match fence {
                            None => fence = Some((mark, n)),
                            Some((m, k))
                                if m == mark && n >= k && trimmed[n..].trim().is_empty() =>
                            {
                                fence = None
                            }
                            _ => {}
                        }
                    }
                    let prefix = line.bytes().take_while(|&b| b == b'#').count();
                    let heading = fence.is_none()
                        && (1..=6).contains(&prefix)
                        && line[prefix..].starts_with(' ');
                    let text = if heading { &line[prefix + 1..] } else { line };
                    if self.copy && width >= 8 {
                        let opening = !inside && fence.is_some();
                        let closing = inside && fence.is_none();
                        let starts_table = !inside
                            && line.contains('|')
                            && lines.peek().is_some_and(|rule| {
                                crate::grid::Grid::markdown(line, rule, width).is_some()
                            });
                        if opening || starts_table || table && !line.contains('|') {
                            block.finish_markdown(&mut payload, width);
                            table = starts_table;
                        }
                        if !opening && !closing {
                            payload.push(line);
                        }
                    }
                    block.paragraph(text, width, Role::Ink, heading);
                    if inside && fence.is_none() {
                        block.finish_markdown(&mut payload, width);
                    }
                }
                block.finish_markdown(&mut payload, width);
            }
            Kind::Text => {
                let tone = match node.attr("tone") {
                    Some("accent") => Role::Accent,
                    Some("muted") => Role::Muted,
                    _ => Role::Ink,
                };
                block.paragraph(&node.text, width, tone, node.attr("weight") == Some("bold"));
            }
            Kind::Output => block.paragraph(&self.binding(node), width, Role::Accent, true),
            Kind::Series => return self.series(node, width),
            Kind::Progress => {
                let p = control::number(node, "value") as usize;
                block.paragraph(
                    &format!("{}  {p}%", node.attrs["label"]),
                    width,
                    Role::Ink,
                    true,
                );
                let filled = (width * p + 50) / 100;
                block.rows.push(vec![
                    Span::new("━".repeat(filled), Role::Accent),
                    Span::new("─".repeat(width - filled), Role::Border),
                ]);
            }
            Kind::Image => return self.image(node, width),
            Kind::Input | Kind::Check | Kind::Choice | Kind::Slider | Kind::Button => {
                return self.control(node, width);
            }
            Kind::Option => unreachable!("options always belong to a choice"),
        }
        block
    }

    fn image(&mut self, node: &Node, width: usize) -> Block {
        let description = Placement::description(&node.attrs["ref"], &node.attrs["alt"]);
        #[cfg(feature = "terminal")]
        let (mut block, description) = {
            let mut placement = description;
            let (mode, height, budget) = &mut self.media;
            let body = if *height >= 8
                && let Some(asset) = self.session.assets.get(&placement.name)
            {
                super::media::art(
                    asset,
                    (width, *height / 3),
                    *mode,
                    self.theme,
                    &mut placement,
                    budget,
                )
            } else {
                Block::default()
            };
            (body, placement)
        };
        #[cfg(not(feature = "terminal"))]
        let mut block = Block::default();
        block.images.push(description);
        block.paragraph(
            &format!("Image · {}", node.attrs["alt"]),
            width,
            Role::Muted,
            false,
        );
        block
    }

    fn control(&self, node: &Node, width: usize) -> Block {
        let mut block = Block::default();
        let id = key(node);
        let field = self.session.control(id).expect("validated field");
        let focused = self.session.focus() == Some(id);
        let prefix = match (focused, width >= 4) {
            (true, true) => "› ",
            (true, false) => "›",
            (false, true) => "  ",
            (false, false) => "",
        };
        let hit = Hit {
            id: id.into(),
            kind: node.kind,
            x: 0,
            y: 0,
            width,
            option: None,
            bytes: None,
            track: false,
        };
        let label = node.attr("label").unwrap_or(&node.text);
        let mut role = if focused { Role::Focus } else { Role::Ink };
        let pad = " ".repeat(self.theme.pad);
        let head = match node.kind {
            Kind::Button => {
                if !focused
                    && node
                        .attr("variant")
                        .map_or(field.submits(), |v| v == "primary")
                {
                    role = Role::Primary;
                }
                format!("{prefix}[{pad}{label}{pad}]")
            }
            Kind::Check => format!(
                "{prefix}[{}] {label}",
                if field.value == true { "x" } else { " " }
            ),
            Kind::Input if node.attr("required").is_some() => format!("{prefix}{label} *"),
            Kind::Slider => format!("{prefix}{label}  {}", field.integer()),
            _ => format!("{prefix}{label}"),
        };
        if focused {
            block.anchor = Some(0);
        }
        block.target(
            &head,
            width,
            role,
            focused || node.kind == Kind::Button,
            &hit,
        );
        match node.kind {
            Kind::Choice => {
                for option in &node.children {
                    let selected = option.attr("value") == field.value.as_str();
                    let mark = if selected { "●" } else { " " };
                    if focused && selected {
                        block.anchor = Some(block.rows.len());
                    }
                    let target = Hit {
                        option: option.attr("value").map(str::to_owned),
                        ..hit.clone()
                    };
                    block.target(
                        &format!("  ({mark}) {}", option.text),
                        width,
                        if selected { Role::Accent } else { Role::Ink },
                        selected,
                        &target,
                    );
                }
            }
            Kind::Input => block.input(field.value.as_str().unwrap(), field.caret, focused, &hit),
            Kind::Slider => block.track(field.bounds(), field.integer(), focused, &hit),
            _ => {}
        }
        if let Some(notice) = field.notice() {
            block.paragraph(&format!("! {notice}"), width, Role::Accent, true);
        }
        if focused {
            block.focus_rows = Some(0..block.rows.len());
        }
        block
    }
}

impl Block {
    fn finish_markdown(&mut self, lines: &mut Vec<&str>, width: usize) {
        if !lines.is_empty() {
            let text = lines.join("\n");
            if !text.trim().is_empty() {
                self.copy_line(text.trim_matches('\n'), width, false);
            }
            lines.clear();
        }
    }

    fn copy_line(&mut self, text: &str, width: usize, boxed: bool) {
        let label = crate::CopyButton::LABEL;
        let column = width - label.len() - 1;
        // Use the trailing margin when possible so a short label doesn't
        // force another control or the submit button out of the viewport.
        if !boxed && let Some(row) = self.rows.last_mut() {
            let used = cells(row);
            if used < column {
                row.push(Span::new(" ".repeat(column - used), Role::Ink));
                row.push(Span::new(label, Role::Accent));
                self.copies.push(crate::CopyButton {
                    row: self.rows.len() - 1,
                    column,
                    text: text.into(),
                });
                return;
            }
        }
        if boxed {
            self.rows.pop();
        }
        self.copies.push(crate::CopyButton {
            row: self.rows.len(),
            column,
            text: text.into(),
        });
        self.rows.push(vec![
            Span::new(format!("╰{}", "─".repeat(column - 1)), Role::Border),
            Span::new(label, Role::Accent),
            Span::new("╯", Role::Border),
        ]);
    }

    fn paragraph(&mut self, text: &str, width: usize, role: Role, bold: bool) {
        for line in crate::wrap(text, width) {
            if line.width() <= width {
                self.line(Span::new(line, role).bold(bold));
            } else {
                // A single-cell pane cannot display a two-cell cluster.
                for g in line.graphemes(true) {
                    self.line(Span::new(if g.width() > width { "…" } else { g }, role).bold(bold));
                }
            }
        }
    }

    fn target(&mut self, text: &str, width: usize, role: Role, bold: bool, hit: &Hit) {
        let start = self.rows.len();
        self.paragraph(text, width, role, bold);
        for y in start..self.rows.len() {
            let width = cells(&self.rows[y]);
            if width > 0 {
                self.hits.push(Hit {
                    y,
                    width,
                    ..hit.clone()
                });
            }
        }
    }

    fn track(&mut self, (lo, hi): (i32, i32), value: i32, focused: bool, hit: &Hit) {
        let (mut left, mut right) = (format!("{lo} "), format!(" {hi}"));
        if hit.width < left.len() + right.len() + 4 {
            left.clear();
            right.clear();
        }
        let width = hit.width - left.len() - right.len();
        let den = i64::from(hi) - i64::from(lo);
        let offset =
            (((i64::from(value) - i64::from(lo)) * (width - 1) as i64 + den / 2) / den) as usize;
        let y = self.rows.len();
        if focused {
            self.anchor = Some(y);
        }
        self.hits.push(Hit {
            x: left.len(),
            width,
            y,
            track: true,
            ..hit.clone()
        });
        self.rows.push(vec![
            Span::new(left, Role::Muted),
            Span::new(format!("{}●", "━".repeat(offset)), Role::Accent),
            Span::new("─".repeat(width - offset - 1), Role::Border),
            Span::new(right, Role::Muted),
        ]);
    }

    fn input(&mut self, text: &str, caret: usize, focused: bool, hit: &Hit) {
        // Give the value priority over the decorative inset. A two-cell
        // grapheme should only need a placeholder in a one-cell pane.
        let prefix = if hit.width >= 6 { "  │ " } else { "" };
        let x = prefix.width();
        let width = hit.width - x;
        let mut line = String::new();
        let mut col = 0;
        let mut start = 0;
        // Reserve one trailing cell for a caret at the end of a full line.
        for (i, g) in text
            .grapheme_indices(true)
            .chain(std::iter::once((text.len(), " ")))
        {
            let shown = if g.width() > width { "…" } else { g };
            if col + shown.width() > width {
                self.input_line(prefix, line, start..i, hit);
                start = i;
                col = 0;
                line = String::new();
            }
            if focused && i == caret {
                self.cursor = Some((x + col, self.rows.len()));
            }
            line.push_str(shown);
            col += shown.width();
        }
        self.input_line(prefix, line, start..text.len(), hit);
    }

    fn input_line(&mut self, prefix: &str, line: String, bytes: std::ops::Range<usize>, hit: &Hit) {
        let x = prefix.width();
        self.hits.push(Hit {
            x,
            y: self.rows.len(),
            width: hit.width - x,
            bytes: Some(bytes),
            ..hit.clone()
        });
        self.rows.push(vec![
            Span::new(prefix, Role::Border),
            Span::new(line, Role::Ink),
        ]);
    }
}
