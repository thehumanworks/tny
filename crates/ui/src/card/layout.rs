use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Track {
    first: usize,
    last: usize,
    minus: usize,
    plus: usize,
}

impl Track {
    fn value(self, s: &Slider, value: i32, x: usize, drag: bool) -> Option<i32> {
        if self.first <= self.last && (drag || (self.first..=self.last).contains(&x)) {
            let col = x.clamp(self.first, self.last) - self.first;
            let fraction = col as f64 / (self.last - self.first).max(1) as f64;
            let offset = fraction * (f64::from(s.max) - f64::from(s.min));
            Some((f64::from(s.min) + offset).round() as i32)
        } else if x.abs_diff(self.minus) <= 1 {
            Some(value.saturating_sub(1).max(s.min))
        } else if x.abs_diff(self.plus) <= 1 {
            Some(value.saturating_add(1).min(s.max))
        } else {
            None
        }
    }
}

/// Zero-based coordinates, measured at the point the row is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub row: usize,
    index: usize,
    target: Target,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Button,
    Slider(Track),
    Page {
        middle: usize,
        back: usize,
        next: usize,
    },
}

impl Hit {
    pub fn draggable(self, x: usize) -> bool {
        matches!(self.target, Target::Slider(t) if (t.first..=t.last).contains(&x))
    }
}

#[derive(Default)]
pub struct Layout {
    pub rows: Vec<String>,
    pub hits: Vec<Hit>,
}

pub(crate) fn bar(p: f64, width: usize) -> String {
    let lit = (p.clamp(0., 1.) * width as f64).round() as usize;
    let lit = lit.max(usize::from(p > 0. && width > 0));
    format!(
        "{MINT}{}{FAINT}{}{CLEAR}",
        "━".repeat(lit),
        "─".repeat(width - lit)
    )
}

fn spark(seq: &[Measure], width: usize) -> String {
    let low = seq.iter().map(|n| n.0).fold(f64::INFINITY, f64::min);
    let high = seq.iter().map(|n| n.0).fold(f64::NEG_INFINITY, f64::max);
    let n = seq.len().min(width);
    (0..n)
        .map(|i| {
            let j = i * (seq.len() - 1) / (n - 1).max(1);
            let level = if low == high {
                3
            } else {
                (7. * ((seq[j].0 - low) / (high - low))).round() as usize
            };
            ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level.min(7)]
        })
        .collect()
}

fn render_card(
    c: &Card,
    width: usize,
    values: &Values,
    index: &mut usize,
    focus: Option<usize>,
) -> Layout {
    let inner = width.saturating_sub(4).max(8);
    let title = clip(&c.title, inner - 1);
    let mut rows = vec![format!(
        "{FAINT}╭─ {SKY}{BOLD}{title}{CLEAR} {FAINT}{}╮{CLEAR}",
        "─".repeat(inner - title.width() - 1)
    )];
    let mut line = |s: String| {
        let space = " ".repeat(inner.saturating_sub(cells(&s)));
        rows.push(format!("{FAINT}│ {CLEAR}{s}{CLEAR}{space} {FAINT}│{CLEAR}"));
        rows.len() - 1
    };
    if focus.is_none() {
        if !c.metrics.is_empty() {
            let columns = (inner / 15).clamp(1, c.metrics.len());
            let w = inner / columns;
            for group in c.metrics.chunks(columns) {
                line(format!(
                    "{SOFT}{}",
                    group.iter().map(|(s, _)| pad(s, w)).collect::<String>()
                ));
                line(format!(
                    "{BOLD}{INK}{}",
                    group
                        .iter()
                        .map(|(name, v)| pad(&v.label(c.units.get(name)), w))
                        .collect::<String>()
                ));
            }
        }
        if !c.trend.is_empty() {
            line(format!("{LILAC}{}", spark(&c.trend, inner)));
        }
        if let Some(Measure(n)) = c.progress {
            let p = n.clamp(0., 100.);
            line(format!("{} {MINT}{p:>3.0}%", bar(p / 100., inner - 5)));
        }
        let max = c
            .bars
            .iter()
            .map(|(_, Measure(n))| n.abs())
            .fold(0f64, f64::max);
        let value_width = c
            .bars
            .iter()
            .map(|(_, Measure(n))| n.to_string().len())
            .max()
            .unwrap_or(0)
            .min((inner / 3).min(12));
        let w = c
            .bars
            .iter()
            .map(|(name, _)| name.width())
            .max()
            .unwrap_or(0)
            .min((inner / 3).min(18));
        for (name, Measure(n)) in &c.bars {
            let label = pad(name, w);
            let num = clip(&n.to_string(), value_width);
            line(format!(
                "{SOFT}{label} {} {INK}{num:>value_width$}",
                bar(
                    if max > 0. { n.abs() / max } else { 0. },
                    inner - w - value_width - 2
                )
            ));
        }
        if !c.table.is_empty() {
            let table = c
                .table
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|s| inline::Text::parse(&s.label(None)))
                        .collect()
                })
                .collect();
            for row in grid::Grid::card(table, inner) {
                line(row);
            }
        }
        if !c.text.is_empty() {
            for row in markdown(&c.text, inner) {
                line(row);
            }
        }
    }
    let mut hits = Vec::new();
    if let Some(s) = &c.slider {
        let v = values.slider.unwrap_or(s.value);
        let ratio = (f64::from(v) - f64::from(s.min)) / (f64::from(s.max) - f64::from(s.min));
        let digits = s.min.to_string().len().max(s.max.to_string().len());
        let full = digits + 6 + single(&s.name).width();
        let stacked = full + 9 > inner;
        let name = clip(&s.name, inner.saturating_sub(digits + 6));
        let color = if Some(*index) == focus { FOCUS } else { PANEL };
        let value = clip(&v.to_string(), inner - 4);
        let label = if name.is_empty() {
            format!("‹ {value} ›")
        } else {
            format!("{name}  ‹ {value} ›")
        };
        let minus = 2 + label.width() - value.width() - 4;
        let plus = 2 + label.width() - 1;
        let start = if stacked { 0 } else { full + 1 };
        let n = inner - start;
        let pos = (ratio * (n - 1) as f64).round() as usize;
        let track = format!(
            "{MINT}{}●{FAINT}{}{CLEAR}",
            "━".repeat(pos),
            "─".repeat(n - 1 - pos)
        );
        let label = format!("{color}{AMBER}{label}{CLEAR}");
        let row = if stacked {
            let row = line(label);
            hits.push(Hit {
                row,
                index: *index,
                target: Target::Slider(Track {
                    first: inner + 2,
                    last: inner + 1,
                    minus,
                    plus,
                }),
            });
            line(track)
        } else {
            let pad = " ".repeat(start - cells(&label));
            line(format!("{label}{pad}{track}"))
        };
        hits.push(Hit {
            row,
            index: *index,
            target: Target::Slider(Track {
                first: 2 + start,
                last: inner + 1,
                minus,
                plus,
            }),
        });
        *index += 1;
    }
    let checks = c.checks.iter().map(|(label, initial)| {
        (
            label,
            *values.checks.get(label).unwrap_or(initial),
            "☐",
            "☑",
        )
    });
    let choices = c
        .choices
        .iter()
        .map(|pair| (&pair.0, values.choice.as_ref() == Some(pair), "○", "●"));
    for (label, chosen, empty, filled) in checks.chain(choices) {
        let focused = Some(*index) == focus;
        let bg = if chosen || focused { FOCUS } else { PANEL };
        let fg = if chosen || focused { MINT } else { SKY };
        let marker = if chosen {
            filled
        } else if focused {
            "›"
        } else {
            empty
        };
        for (i, part) in wrap(&single(label), inner - 3).iter().enumerate() {
            let marker = if i == 0 { marker } else { " " };
            let row = line(format!(
                "{bg}{fg}{marker} {} ",
                pad(part.trim_end(), inner - 3)
            ));
            hits.push(Hit {
                row,
                index: *index,
                target: Target::Button,
            });
        }
        *index += 1;
    }
    rows.push(format!("{FAINT}╰{}╯{CLEAR}", "─".repeat(inner + 2)));
    Layout { rows, hits }
}

impl Canvas {
    pub fn action(&mut self, action: Action) -> Option<String> {
        let n = self.controls();
        if n == 0 {
            return None;
        }
        match action {
            Action::Close => self.focused = false,
            Action::Next => self.selected = (self.selected + 1) % n,
            Action::Previous => self.selected = (self.selected + n - 1) % n,
            _ => return self.change(action, None),
        }
        None
    }

    pub fn touch(&mut self, hit: Hit, column: usize, dragging: bool) -> Option<String> {
        if let Target::Page { middle, back, next } = hit.target {
            self.page = if column < middle { back } else { next };
            return None;
        }
        if hit.index >= self.controls() {
            return None;
        }
        self.selected = hit.index;
        self.change(Action::Accept, Some((hit, column, dragging)))
    }

    fn change(&mut self, action: Action, pointer: Option<(Hit, usize, bool)>) -> Option<String> {
        let mut index = self.selected;
        for b in &self.blocks {
            let Block::Card(c) = b else {
                continue;
            };
            if index >= c.controls() {
                index -= c.controls();
                continue;
            }
            let values = self.values.entry(c.id.clone()).or_default();
            if index == 0
                && let Some(s) = &c.slider
            {
                let v = values.slider.get_or_insert(s.value);
                match action {
                    Action::Left => *v = v.saturating_sub(1).max(s.min),
                    Action::Right => *v = v.saturating_add(1).min(s.max),
                    Action::Accept => {
                        if let Some((hit, x, drag)) = pointer {
                            let Target::Slider(t) = hit.target else {
                                return None;
                            };
                            *v = t.value(s, *v, x, drag)?;
                        }
                    }
                    _ => {}
                }
            } else if matches!(action, Action::Accept) {
                if pointer.is_some_and(|(h, _, _)| h.target != Target::Button) {
                    return None;
                }
                index -= usize::from(c.slider.is_some());
                if let Some((label, initial)) = c.checks.get(index) {
                    let v = values.checks.entry(label.clone()).or_insert(*initial);
                    *v = !*v;
                } else {
                    let pair = &c.choices[index - c.checks.len()];
                    values.choice = if pointer.is_some() && values.choice.as_ref() == Some(pair) {
                        None
                    } else {
                        Some(pair.clone())
                    };
                }
            }
            if matches!(action, Action::Accept) {
                self.focused = false;
                values.drafted = true;
                return Some(self.reply());
            }
            break;
        }
        None
    }

    pub fn render(&self, width: usize) -> Vec<String> {
        self.layout(width, usize::MAX).rows
    }

    pub fn viewport(&self, width: usize, height: usize) -> Vec<String> {
        self.layout(width, height).rows
    }

    pub fn layout(&self, width: usize, height: usize) -> Layout {
        let width = width.clamp(12, 4096);
        let mut view = Layout::default();
        let mut index = 0;
        let defaults = Values::default();
        let focus = self.focused().then_some(self.selected);
        for block in &self.blocks {
            match block {
                Block::Prose(s) if focus.is_none() => view.rows.extend(markdown(s, width)),
                Block::Card(c) => {
                    if focus.is_some() && !(index..index + c.controls()).contains(&self.selected) {
                        index += c.controls();
                        continue;
                    }
                    let mut part = render_card(
                        c,
                        width,
                        self.values.get(&c.id).unwrap_or(&defaults),
                        &mut index,
                        focus,
                    );
                    for target in &mut part.hits {
                        target.row += view.rows.len();
                    }
                    view.rows.extend(part.rows);
                    view.hits.extend(part.hits);
                }
                _ => {}
            }
        }
        if view.rows.len() > height {
            let total = view.rows.len();
            let paging = height >= 3 && focus.is_none();
            let height = height - usize::from(paging);
            let start = if paging {
                self.page
            } else {
                let cursor = view
                    .hits
                    .iter()
                    .find(|hit| hit.index == self.selected)
                    .map_or(0, |hit| hit.row);
                cursor.saturating_sub(height / 2)
            }
            .min(total - height);
            view.rows.drain(..start);
            view.rows.truncate(height);
            view.hits.retain_mut(|hit| {
                if !(start..start + height).contains(&hit.row) {
                    return false;
                }
                hit.row -= start;
                true
            });
            if paging {
                let prev = if start == 0 {
                    ""
                } else if width < 25 {
                    "‹"
                } else {
                    "‹ Back"
                };
                let next = if start + height == total {
                    ""
                } else if width < 25 {
                    "›"
                } else {
                    "More ›"
                };
                let count = clip(
                    &format!("{}–{}/{}", start + 1, start + height, total),
                    width - prev.width() - next.width() - 2,
                );
                let left = (width - count.width()) / 2;
                let right = width - count.width() - left;
                view.rows.push(format!(
                    "{PANEL}{SKY}{prev:<left$}{SOFT}{count}{SKY}{next:>right$}{CLEAR}"
                ));
                view.hits.push(Hit {
                    row: height,
                    index: 0,
                    target: Target::Page {
                        middle: width / 2,
                        back: start.saturating_sub(height),
                        next: (start + height).min(total - height),
                    },
                });
            }
        }
        view
    }
}
