use super::navigation::{advance, interpolate, reveal, step};
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Track {
    identity: Revision,
    first: usize,
    last: usize,
    minus: usize,
    plus: usize,
}

impl Track {
    fn value(self, s: &Slider, value: i32, x: usize, drag: bool) -> Option<i32> {
        if self.first <= self.last && (drag || (self.first..=self.last).contains(&x)) {
            let col = x.clamp(self.first, self.last) - self.first;
            // Tracks are bounded by the 4096-column layout.
            let span = (self.last - self.first).max(1);
            Some(interpolate(s.min, s.max, col as u16, span as u16))
        } else if x.abs_diff(self.minus) <= 1 {
            Some(step(value, s.min, s.max, false))
        } else if x.abs_diff(self.plus) <= 1 {
            Some(step(value, s.min, s.max, true))
        } else {
            None
        }
    }
}

/// Zero-based coordinates, measured at the point the row is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub row: usize,
    revision: Revision,
    index: usize,
    target: Target,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Button,
    Slider(Track),
    Page {
        start: usize,
        middle: usize,
        back: usize,
        next: usize,
    },
}

impl Hit {
    #[cfg(feature = "terminal")]
    pub(crate) fn same_track(self, other: Self) -> bool {
        self.row == other.row
            && self.index == other.index
            && matches!((self.target, other.target), (Target::Slider(a), Target::Slider(b))
                if (a.identity, a.first, a.last) == (b.identity, b.first, b.last))
    }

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

fn metrics(card: &Card, width: usize, line: &mut impl FnMut(String) -> usize) {
    let tiles: Vec<_> = card
        .metrics
        .iter()
        .map(|(key, cell)| {
            let label = single(key);
            let value = single(&cell.label(card.units.get(key)));
            let need = label.width().max(value.width()).max(6);
            (label, value, need)
        })
        .collect();
    let mut rest = tiles.as_slice();
    while !rest.is_empty() {
        // A long metric can share a row with short ones. Reserve the actual cell
        // widths first, then distribute the spare space, favoring equal columns.
        let mut count = 1;
        let mut used = rest[0].2;
        while count < rest.len().min(4) && used + 2 + rest[count].2 <= width {
            used += 2 + rest[count].2;
            count += 1;
        }
        let (group, tail) = rest.split_at(count);
        rest = tail;
        if count == 1 {
            for row in wrap(&group[0].0, width) {
                line(format!("{SOFT}{row}"));
            }
            for row in wrap(&group[0].1, width) {
                line(format!("{INK}{BOLD}{row}"));
            }
            continue;
        }
        let divider = used + count - 1 <= width;
        let gap = if divider {
            format!(" {FAINT}│ ")
        } else {
            "  ".into()
        };
        let mut spare = width - used - usize::from(divider) * (count - 1);
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let target = (width - (count - 1) * cells(&gap)) / count;
        for (i, (key, value, need)) in group.iter().enumerate() {
            let extra = target.saturating_sub(*need).min(spare);
            let w = if i + 1 == count {
                *need + spare
            } else {
                *need + extra
            };
            spare -= extra;
            keys.push(format!("{SOFT}{}", pad(key, w)));
            values.push(format!("{INK}{}", pad(value, w)));
        }
        line(keys.join(&gap));
        line(format!("{BOLD}{}", values.join(&gap)));
    }
}

fn bars(card: &Card, width: usize, line: &mut impl FnMut(String) -> usize) {
    let max = card
        .bars
        .iter()
        .map(|(_, n)| n.0.abs())
        .fold(0f64, f64::max);
    let signed = card.bars.iter().any(|(_, n)| n.0 < 0.);
    let digits = card
        .bars
        .iter()
        .map(|(_, n)| n.0.to_string().len())
        .max()
        .unwrap_or(0);
    let label = card
        .bars
        .iter()
        .map(|(name, _)| single(name).width())
        .max()
        .unwrap_or(0);
    let stacked = label + digits + 2 + if signed { 7 } else { 3 } > width;
    let w = if stacked {
        width
    } else {
        width - label - digits - 2
    };
    for (name, Measure(n)) in &card.bars {
        let p = if max == 0. { 0. } else { n.abs() / max };
        let chart = if signed {
            let half = (w - 1) / 2;
            let lit = if *n == 0. {
                0
            } else {
                ((half as f64 * p).round() as usize).max(1)
            };
            let left = if *n < 0. { lit } else { 0 };
            let right = lit - left;
            format!(
                "{FAINT}{}{ROSE}{}{FAINT}│{MINT}{}{FAINT}{}{CLEAR}",
                "─".repeat(half - left),
                "━".repeat(left),
                "━".repeat(right),
                "─".repeat(w - half - 1 - right)
            )
        } else {
            bar(p, w)
        };
        if stacked {
            for row in wrap(&format!("{}  {n}", single(name)), width) {
                line(format!("{INK}{row}"));
            }
            line(chart);
        } else {
            line(format!(
                "{SOFT}{} {chart} {INK}{n:>digits$}",
                pad(name, label)
            ));
        }
    }
}

fn content(c: &Card, inner: usize, line: &mut impl FnMut(String) -> usize) {
    metrics(c, inner, line);
    if let (Some(first), Some(last)) = (c.trend.first(), c.trend.last()) {
        let range = format!("  {} → {}", first.0, last.0);
        let w = inner.saturating_sub(range.width());
        if w >= c.trend.len().min(8) && c.trend.len() > 1 {
            line(format!("{LILAC}{}{SOFT}{range}", spark(&c.trend, w)));
        } else {
            line(format!("{LILAC}{}", spark(&c.trend, inner)));
        }
    }
    if let Some(Measure(p)) = c.progress {
        let label = format!("{p}%");
        if label.len() + 2 > inner {
            line(bar(p / 100., inner));
            for s in wrap(&label, inner) {
                line(format!("{MINT}{s}"));
            }
        } else {
            line(format!(
                "{} {MINT}{label}",
                bar(p / 100., inner - 1 - label.len())
            ));
        }
    }
    bars(c, inner, line);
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
    for (label, state) in &c.steps {
        let (mark, color) = match state {
            Stage::Done => ("✓", MINT),
            Stage::Active => ("▶", c.accent.color()),
            Stage::Blocked => ("!", ROSE),
            Stage::Pending => ("·", SOFT),
        };
        for (i, part) in wrap(&single(label), inner - 3).iter().enumerate() {
            let prefix = if i == 0 { mark } else { "│" };
            line(format!("{color} {prefix} {part}"));
        }
    }
    if !c.text.is_empty() {
        for row in markdown(&c.text, inner) {
            line(row);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Chat,
    Controls,
    Panel,
}

fn render_card(
    c: &Card,
    width: usize,
    values: &Values,
    index: &mut usize,
    focus: Option<usize>,
    surface: Surface,
    revision: Revision,
) -> Layout {
    let inner = width.saturating_sub(4).max(8);
    let accent = c.accent.color();
    let title = single(&c.title);
    let badge = single(&c.badge);
    let wrap_title = title.width() > inner - 1;
    let header = if wrap_title { "" } else { &title };
    let space = inner - header.width() - 1;
    let fits = !badge.is_empty() && badge.width() + 3 <= space;
    let end = if fits {
        format!(
            "{} {PANEL}{accent} {badge} {CLEAR}{FAINT}",
            "─".repeat(space - badge.width() - 3)
        )
    } else {
        "─".repeat(space)
    };
    let mut rows = vec![format!(
        "{FAINT}╭─ {accent}{BOLD}{header}{CLEAR} {FAINT}{end}╮{CLEAR}"
    )];
    let mut line = |s: String| {
        let space = " ".repeat(inner.saturating_sub(cells(&s)));
        rows.push(format!("{FAINT}│ {CLEAR}{s}{CLEAR}{space} {FAINT}│{CLEAR}"));
        rows.len() - 1
    };
    if wrap_title {
        for part in wrap(&title, inner) {
            line(format!("{accent}{BOLD}{part}"));
        }
    }
    if !badge.is_empty() && !fits {
        for part in wrap(&badge, inner) {
            line(format!("{PANEL}{accent}{part}"));
        }
    }
    if surface != Surface::Controls {
        content(c, inner, &mut line);
    }
    let mut hits = Vec::new();
    if let Some(s) = &c.slider {
        let v = values.slider.unwrap_or(s.value);
        let ratio = (f64::from(v) - f64::from(s.min)) / (f64::from(s.max) - f64::from(s.min));
        let digits = s.min.to_string().len().max(s.max.to_string().len());
        let full = digits + 6 + single(&s.name).width();
        let stacked = full + 9 > inner;
        let mut name = single(&s.name);
        if full > inner {
            for part in wrap(&name, inner) {
                line(format!("{SOFT}{part}"));
            }
            name.clear();
        }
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
                revision,
                target: Target::Slider(Track {
                    identity: s.track,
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
            revision,
            target: Target::Slider(Track {
                identity: s.track,
                first: 2 + start,
                last: inner + 1,
                minus,
                plus,
            }),
        });
        *index += 1;
    }
    let checks = c
        .checks
        .iter()
        .map(|item| (&item.label, values.checked(item), "☐", "☑", None));
    let choices = c.choices.iter().map(|pair| {
        let detail = (surface == Surface::Panel && pair.label != pair.value).then_some(&pair.value);
        (
            &pair.label,
            values.choice.as_ref() == Some(&pair.key),
            "○",
            "●",
            detail,
        )
    });
    for (label, chosen, empty, filled, detail) in checks.chain(choices) {
        let focused = Some(*index) == focus;
        let bg = if focused { FOCUS } else { PANEL };
        let fg = if chosen { MINT } else { accent };
        let emphasis = if focused { BOLD } else { "" };
        let marker = if chosen { filled } else { empty };
        let mut body = wrap(&single(label), inner - 3);
        let count = body.len();
        if let Some(detail) = detail {
            body.extend(wrap(&single(detail), inner - 3));
        }
        // Keep every continuation and padding row tappable, including on phones.
        if matches!(c.density, Density::Roomy) && body.len() == 1 {
            body.push(String::new());
        }
        for (i, part) in body.iter().enumerate() {
            let marker = if i == 0 { marker } else { " " };
            let caret = if i == 0 && focused { "›" } else { " " };
            let fg = if i >= count { SOFT } else { fg };
            let row = line(format!(
                "{bg}{fg}{emphasis}{marker} {}{caret}",
                pad(part.trim_end(), inner - 3)
            ));
            hits.push(Hit {
                row,
                index: *index,
                revision,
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
            Action::Close => {
                self.blur();
                return None;
            }
            Action::Next | Action::Previous => {
                self.selected = advance(self.selected, n, action == Action::Next)
            }
            Action::First => self.selected = 0,
            Action::Last => self.selected = n - 1,
            _ if self.focus_lost() => return None,
            _ => {
                if self.focus == Focus::Initial {
                    self.focus = Focus::Remembered;
                }
                return self.change(action, None);
            }
        }
        if self.focus != Focus::Active {
            self.focus = Focus::Remembered;
        }
        None
    }

    pub fn touch(&mut self, hit: Hit, column: usize, dragging: bool) -> Option<String> {
        if hit.revision != self.revision {
            return None;
        }
        if let Target::Page {
            middle, back, next, ..
        } = hit.target
        {
            self.blur();
            self.page = if column < middle { back } else { next };
            return None;
        }
        if hit.index >= self.controls() {
            return None;
        }
        let changed = self.change(Action::Accept, Some((hit, column, dragging)))?;
        self.selected = hit.index;
        Some(changed)
    }

    fn change(&mut self, action: Action, pointer: Option<(Hit, usize, bool)>) -> Option<String> {
        let mut index = pointer.map_or(self.selected, |(h, _, _)| h.index);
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
                let mut v = values.slider.unwrap_or(s.value);
                match action {
                    Action::Left | Action::Right => {
                        v = step(v, s.min, s.max, action == Action::Right)
                    }
                    Action::Accept => {
                        if let Some((hit, x, drag)) = pointer {
                            let Target::Slider(t) = hit.target else {
                                return None;
                            };
                            v = t.value(s, v, x, drag)?;
                        }
                    }
                    _ => {}
                }
                values.slider = Some(v);
            } else if matches!(action, Action::Accept | Action::Toggle) {
                if pointer.is_some_and(|(h, _, _)| h.target != Target::Button) {
                    return None;
                }
                index -= usize::from(c.slider.is_some());
                if let Some(item) = c.checks.get(index) {
                    let v = values.checks.entry(item.key.clone()).or_insert(item.value);
                    *v = !*v;
                } else {
                    let pair = &c.choices[index - c.checks.len()];
                    values.choice = if (action == Action::Toggle || pointer.is_some())
                        && values.choice.as_ref() == Some(&pair.key)
                    {
                        None
                    } else {
                        Some(pair.key.clone())
                    };
                }
            }
            if matches!(action, Action::Accept | Action::Toggle) {
                values.commit(c);
                if action == Action::Accept {
                    self.focus = Focus::Remembered;
                }
                return Some(self.reply());
            }
            break;
        }
        None
    }

    #[cfg(feature = "terminal")]
    pub(crate) fn keep_page(&mut self, layout: &Layout) {
        if let Some(Hit {
            target: Target::Page { start, .. },
            ..
        }) = layout.hits.last()
        {
            self.page = *start;
        }
    }

    /// Let a host fall through to its own history at the edge of a card.
    pub fn page(&mut self, hits: &[Hit], forward: bool) -> bool {
        let Some(Hit {
            target: Target::Page {
                start, back, next, ..
            },
            revision,
            ..
        }) = hits.last()
        else {
            return false;
        };
        if *revision != self.revision {
            return false;
        }
        let page = if forward { *next } else { *back };
        if page == *start {
            return false;
        }
        self.blur();
        self.page = page;
        true
    }

    pub fn render(&self, width: usize) -> Vec<String> {
        self.layout(width, usize::MAX).rows
    }

    pub fn viewport(&self, width: usize, height: usize) -> Vec<String> {
        self.layout(width, height).rows
    }

    pub fn layout(&self, width: usize, height: usize) -> Layout {
        self.chat(width, height, 0)
    }

    /// A paged chat viewport plus up to `following` extra rows reserved
    /// for the newest prose after a card. Earlier rows stay pageable.
    pub fn chat(&self, width: usize, height: usize, following: usize) -> Layout {
        self.arrange(
            width,
            height,
            if self.focused() {
                Surface::Controls
            } else {
                Surface::Chat
            },
            following,
        )
    }

    /// Keep information visible while moving between controls in a standalone viewer.
    pub fn panel(&self, width: usize, height: usize) -> Layout {
        self.arrange(width, height, Surface::Panel, 0)
    }

    fn arrange(&self, width: usize, height: usize, surface: Surface, following: usize) -> Layout {
        let controls_only = surface == Surface::Controls;
        let width = width.clamp(12, 4096);
        let mut view = Layout::default();
        let mut latest = Vec::new();
        let mut blocks = self.blocks.as_slice();
        if following > 0
            && let Some((Block::Prose(text), rest)) = blocks.split_last()
        {
            blocks = rest;
            latest = markdown(text, width);
        }
        let prior = latest.len().saturating_sub(following);
        if height == 0 {
            view.rows.extend(latest.into_iter().skip(prior));
            return view;
        }
        let mut index = 0;
        let defaults = Values::default();
        let focus = self.focused().then_some(self.selected);
        for block in blocks {
            match block {
                Block::Prose(s) if !controls_only => view.rows.extend(markdown(s, width)),
                #[cfg(feature = "terminal")]
                Block::Preview(doc) if !controls_only => {
                    view.rows.extend(driver::preview(doc, width))
                }
                Block::Card(c) => {
                    if controls_only && !(index..index + c.controls()).contains(&self.selected) {
                        index += c.controls();
                        continue;
                    }
                    let mut part = render_card(
                        c,
                        width,
                        self.values.get(&c.id).unwrap_or(&defaults),
                        &mut index,
                        focus,
                        surface,
                        self.revision,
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
        if controls_only {
            latest.drain(..prior);
        } else {
            view.rows.extend(latest.drain(..prior));
        }
        if view.rows.len() > height {
            let total = view.rows.len();
            let paging = height >= 3 && !controls_only;
            let height = height - usize::from(paging);
            let start = if paging && focus.is_none() {
                self.page
            } else {
                let cursor = view
                    .hits
                    .iter()
                    .find(|hit| hit.index == self.selected)
                    .map_or(0, |hit| hit.row);
                reveal(cursor, height, total)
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
                    revision: self.revision,
                    target: Target::Page {
                        start,
                        middle: width / 2,
                        back: start.saturating_sub(height),
                        next: (start + height).min(total - height),
                    },
                });
            }
        }
        view.rows.extend(latest);
        view
    }
}
