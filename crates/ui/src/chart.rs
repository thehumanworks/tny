//! Terminal-independent chart geometry. Keep original indices through reduction.
use crate::document::Node;
use std::collections::BTreeSet;

#[derive(Debug, PartialEq)]
pub(crate) struct Series {
    pub ids: Vec<String>,
    pub values: Vec<f64>,
}

impl Series {
    pub fn inline(node: &Node) -> Result<Self, &'static str> {
        let values = node
            .attr("values")
            .ok_or("Supply comma-separated values.")?
            .split(',')
            .map(|s| s.trim().parse::<f64>().map_err(|_| "Use numeric samples."))
            .collect::<Result<Vec<_>, _>>()?;
        let bars = node.attr("mode") == Some("bars");
        if values.len() > if bars { 16 } else { 1024 } {
            return Err("Use at most 16 bars or 1024 trend samples.");
        }
        let ids = match node.attr("ids") {
            Some(list) => list.split(',').map(|s| s.trim().to_owned()).collect(),
            None if node.attr("id").is_some() || bars => return Err("Supply stable sample ids."),
            None => (1..=values.len()).map(|i| format!("#{i}")).collect(),
        };
        Self::new(ids, values)
    }

    pub fn new(ids: Vec<String>, values: Vec<f64>) -> Result<Self, &'static str> {
        if values.is_empty() || ids.len() != values.len() || values.iter().any(|v| !v.is_finite()) {
            return Err("Supply one finite number per sample ID.");
        }
        let mut seen = BTreeSet::new();
        for id in &ids {
            if !(1..=64).contains(&id.len())
                || !crate::document::safe_text(id)
                || id.trim() != id
                || !seen.insert(id)
            {
                return Err("Use unique single-line sample IDs of 1 to 64 bytes.");
            }
        }
        Ok(Self { ids, values })
    }

    pub fn summary(&self, range: Range, unit: &str) -> String {
        self.extrema(range, unit).join(" / ")
    }

    pub fn extrema(&self, range: Range, unit: &str) -> [String; 2] {
        let Range { low, high } = range;
        [
            format!("Min {} {unit} {}", self.values[low], self.ids[low]),
            format!("Max {} {unit} {}", self.values[high], self.ids[high]),
        ]
    }
}

/// Bar lengths on either side of the zero axis, shared by both renderers.
pub(crate) fn signed_lengths(value: f64, max: f64, width: usize) -> (usize, usize) {
    let half = width.saturating_sub(1) / 2;
    let lit = if value == 0. || half == 0 {
        0
    } else {
        ((half as f64 * (value.abs() / max)).round() as usize).max(1)
    };
    if value < 0. { (lit, 0) } else { (0, lit) }
}

#[derive(Clone, Copy)]
pub(crate) struct Range {
    pub low: usize,
    pub high: usize,
}

impl Range {
    pub fn of(values: &[f64], start: usize, end: usize) -> Self {
        let mut range = Self {
            low: start,
            high: start,
        };
        for i in start + 1..end {
            if values[i] < values[range.low] {
                range.low = i;
            }
            if values[i] > values[range.high] {
                range.high = i;
            }
        }
        range
    }
}

pub(crate) struct Trend {
    pub range: Range,
    pub columns: Vec<Range>,
    pub upper: String,
    pub lower: Option<String>,
}

impl Trend {
    /// Non-empty finite series. Each column covers a disjoint sample interval.
    pub fn new(values: &[f64], width: usize) -> Self {
        let len = values.len();
        let range = Range::of(values, 0, len);
        let count = width.min(len);
        let columns: Vec<_> = (0..count)
            .map(|i| Range::of(values, i * len / count, (i + 1) * len / count))
            .collect();
        let low = values[range.low];
        let high = values[range.high];
        // Halve before subtraction if opposite signs would overflow.
        let scale = if (high - low).is_finite() { 1. } else { 0.5 };
        let glyph = |i: usize| {
            let level = if low == high {
                3
            } else {
                let ratio = (values[i] * scale - low * scale) / (high * scale - low * scale);
                (7. * ratio).round() as usize
            };
            ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level.min(7)]
        };
        let upper = columns.iter().map(|c| glyph(c.high)).collect();
        let lower = (len > count).then(|| columns.iter().map(|c| glyph(c.low)).collect());
        Self {
            range,
            columns,
            upper,
            lower,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_peak_and_dip_survives_reduction() {
        for width in [1, 24, 32, 40, 72, 80, 120] {
            for i in 0..100 {
                let mut samples = [10.; 100];
                samples[i] = 900.;
                let dip = (i + 1) % 100;
                samples[dip] = -50.;
                let trend = Trend::new(&samples, width);
                assert_eq!((trend.range.low, trend.range.high), (dip, i));
                assert!(trend.upper.contains('█'));
                assert!(trend.lower.as_ref().unwrap_or(&trend.upper).contains('▁'));
                assert!(trend.columns.iter().any(|c| c.high == i));
                assert!(trend.columns.iter().any(|c| c.low == dip));
            }
        }
        assert_eq!(Trend::new(&[1.; 4], 2).upper, "▄▄");
        assert_eq!(Trend::new(&[-f64::MAX, 0., f64::MAX], 3).upper, "▁▅█");
    }
}
