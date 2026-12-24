use super::{Block, Hit, Kind, Layout, Node, Role, Span, control::Control};
use crate::chart::{Range, Series, Trend};
use unicode_width::UnicodeWidthStr;

impl Layout<'_> {
    pub(super) fn series(&self, node: &Node, width: usize) -> Block {
        let mut block = Block::default();
        let field = node.attr("id").and_then(|id| self.session.control(id));
        let Some(data) = field
            .and_then(|f| f.series.clone())
            .or_else(|| self.session.document.series(node))
        else {
            block.paragraph(
                &format!("{} - missing local samples", node.attrs["label"]),
                width,
                Role::Muted,
                false,
            );
            return block;
        };
        let unit = &node.attrs["unit"];
        let focused = field.is_some_and(|f| self.session.focus() == Some(f.id()));
        let role = if focused { Role::Focus } else { Role::Ink };
        block.paragraph(
            &format!("{} ({unit})", node.attrs["label"]),
            width,
            role,
            true,
        );
        let range = if node.attr("mode") == Some("bars") {
            block.series_bars(&data, field, width);
            Range::of(&data.values, 0, data.values.len())
        } else {
            block.series_trend(&data, field, width, unit, role)
        };
        let summary = data.summary(range, unit);
        if summary.width() > width {
            for line in data.extrema(range, unit) {
                block.paragraph(&line, width, Role::Ink, false);
            }
        } else {
            block.paragraph(&summary, width, Role::Ink, false);
        }
        if let Some(field) = field {
            if focused {
                block.anchor = Some(block.rows.len());
            }
            let detail = field
                .sample_summary()
                .unwrap_or_else(|| "Select a sample".into());
            block.paragraph(&detail, width, role, true);
            block.paragraph("← → inspect · Space max/min", width, Role::Muted, false);
            if let Some(notice) = field.notice() {
                block.paragraph(notice, width, Role::Accent, true);
            }
            if focused {
                block.focus_rows = Some(0..block.rows.len());
            }
        }
        block
    }
}

impl Block {
    fn sample_hit(&mut self, id: &str, sample: &str, x: usize, y: usize, width: usize) {
        self.hits.push(Hit {
            id: id.to_owned(),
            kind: Kind::Series,
            x,
            y,
            width,
            option: Some(sample.to_owned()),
            bytes: None,
            track: false,
        });
    }

    fn series_bars(&mut self, data: &Series, field: Option<&Control>, width: usize) {
        let values = &data.values;
        let max = values.iter().map(|v| v.abs()).fold(0., f64::max);
        for (index, value) in values.iter().enumerate() {
            let start = self.rows.len();
            self.paragraph(
                &format!("{}  {value}", data.ids[index]),
                width,
                Role::Ink,
                false,
            );
            let (left, right) = crate::chart::signed_lengths(*value, max, width);
            let middle = (width - 1) / 2;
            self.rows.push(vec![
                Span::new("─".repeat(middle - left), Role::Border),
                Span::new("━".repeat(left), Role::Accent),
                Span::new("│", Role::Ink),
                Span::new("━".repeat(right), Role::Accent),
                Span::new("─".repeat(width - middle - 1 - right), Role::Border),
            ]);
            if let Some(f) = field {
                for y in start..self.rows.len() {
                    self.sample_hit(f.id(), &data.ids[index], 0, y, width);
                }
            }
        }
    }

    fn series_trend(
        &mut self,
        data: &Series,
        field: Option<&Control>,
        width: usize,
        unit: &str,
        role: Role,
    ) -> Range {
        let trend = Trend::new(&data.values, width);
        let y = self.rows.len();
        self.line(Span::new(trend.upper, Role::Accent));
        if let Some(lower) = trend.lower {
            self.line(Span::new(lower, Role::Muted));
        }
        if let Some(f) = field {
            for (x, column) in trend.columns.iter().enumerate() {
                self.sample_hit(f.id(), &data.ids[column.high], x, y, 1);
                if self.rows.len() > y + 1 {
                    self.sample_hit(f.id(), &data.ids[column.low], x, y + 1, 1);
                }
            }

            if let Some(index) = f.sample_index() {
                self.sample_window(f, index, width, unit, role);
            }
        }
        trend.range
    }

    fn sample_window(&mut self, f: &Control, index: usize, width: usize, unit: &str, role: Role) {
        let data = f.series.as_ref().expect("selected sample");
        let values = &data.values;
        let count = width.min(values.len());
        // Invert the same half-open partition used by Trend.
        let x = ((index + 1) * count - 1) / values.len();
        self.line(Span::new(format!("{}▲", " ".repeat(x)), Role::Focus));
        let start = x * values.len() / count;
        let end = (x + 1) * values.len() / count;
        if end - start > 1 {
            self.paragraph(
                &format!("Samples {}–{}", start + 1, end),
                width,
                Role::Muted,
                false,
            );
            let first = index
                .saturating_sub(2)
                .min(end.saturating_sub(5))
                .max(start);
            for (i, value) in values
                .iter()
                .enumerate()
                .take(end.min(first + 5))
                .skip(first)
            {
                let row = self.rows.len();
                let selected = i == index;
                let marker = if selected { "›" } else { " " };
                let text = format!("{marker} {}  {} {unit}", data.ids[i], value);
                self.paragraph(
                    &text,
                    width,
                    if selected { role } else { Role::Ink },
                    selected,
                );
                for y in row..self.rows.len() {
                    self.sample_hit(f.id(), &data.ids[i], 0, y, width);
                }
            }
        }
    }
}
