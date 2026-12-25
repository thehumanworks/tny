use crate::config::Wire;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub requests: u32,
    pub reported_requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub uncached_input_tokens: Option<u64>,
    pub cache_hit_percent: Option<f64>,
    pub cache_miss_percent: Option<f64>,
    pub elapsed_ms: u64,
    pub model_ms: u64,
    pub ttft_ms: Option<u64>,
    pub tokens_per_second: Option<f64>,
}

pub struct Meter {
    start: Instant,
    model: Duration,
    usage: Usage,
}

fn millis(d: Duration) -> u64 {
    (d.as_millis() as u64).max(1)
}
fn round(x: f64) -> f64 {
    (x * 10.).round() / 10.
}

impl Meter {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            model: Duration::ZERO,
            usage: Usage {
                cached_input_tokens: Some(0),
                cache_write_tokens: Some(0),
                ..Usage::default()
            },
        }
    }
    pub fn requests(&self) -> usize {
        self.usage.requests as usize
    }
    pub fn first(&mut self) {
        self.usage
            .ttft_ms
            .get_or_insert_with(|| millis(self.start.elapsed()));
    }
    pub fn request(&mut self, wire: Wire, elapsed: Duration, data: &Value) {
        self.model += elapsed;
        let u = &mut self.usage;
        u.requests += 1;
        let (i, o, c) = match wire {
            Wire::Responses => (
                "input_tokens",
                "output_tokens",
                data["input_tokens_details"]["cached_tokens"].as_u64(),
            ),
            Wire::Chat => (
                "prompt_tokens",
                "completion_tokens",
                data["prompt_tokens_details"]["cached_tokens"].as_u64(),
            ),
            Wire::Messages => (
                "input_tokens",
                "output_tokens",
                data["cache_read_input_tokens"].as_u64(),
            ),
        };
        let (Some(mut input), Some(output)) = (data[i].as_u64(), data[o].as_u64()) else {
            u.cached_input_tokens = None;
            u.cache_write_tokens = None;
            u.total_tokens = None;
            return;
        };
        if wire == Wire::Messages {
            input = input
                .saturating_add(c.unwrap_or(0))
                .saturating_add(data["cache_creation_input_tokens"].as_u64().unwrap_or(0));
        }
        // A write is part of this request's input. Only a later read is a hit.
        let written = match wire {
            Wire::Responses => data["input_tokens_details"]["cache_write_tokens"].as_u64(),
            Wire::Messages => data["cache_creation_input_tokens"].as_u64(),
            Wire::Chat => None,
        };
        let available = input.checked_sub(c.unwrap_or(0));
        u.cache_write_tokens = u
            .cache_write_tokens
            .zip(written.filter(|n| available.is_some_and(|limit| *n <= limit)))
            .map(|(total, n)| total.saturating_add(n));
        u.reported_requests += 1;
        u.input_tokens = u.input_tokens.saturating_add(input);
        u.output_tokens = u.output_tokens.saturating_add(output);
        u.total_tokens = (u.requests == u.reported_requests)
            .then_some(u.input_tokens.saturating_add(u.output_tokens));
        u.cached_input_tokens = u
            .cached_input_tokens
            .zip(c.filter(|n| *n <= input))
            .map(|(a, b)| a.saturating_add(b));
    }
    pub fn finish(mut self) -> Usage {
        let u = &mut self.usage;
        u.elapsed_ms = millis(self.start.elapsed());
        if u.requests > 0 {
            u.model_ms = millis(self.model);
            if u.reported_requests == u.requests {
                u.tokens_per_second =
                    Some(round(1000. * u.output_tokens as f64 / u.model_ms as f64));
            }
            if let Some(c) = u.cached_input_tokens {
                u.uncached_input_tokens = Some(u.input_tokens - c);
                let input = u128::from(u.input_tokens);
                let scaled = 1000 * u128::from(c) + input / 2;
                if let Some(tenths) = scaled.checked_div(input) {
                    u.cache_hit_percent = Some(tenths as f64 / 10.);
                    u.cache_miss_percent = Some((1000 - tenths) as f64 / 10.);
                }
            }
        } else {
            u.cached_input_tokens = None;
            u.cache_write_tokens = None;
        }
        self.usage
    }
}

impl Usage {
    pub fn line(&self) -> String {
        let speed = self
            .tokens_per_second
            .map_or("n/a".into(), |x| x.to_string());
        let first = self.ttft_ms.map_or("n/a".into(), |x| format!("{x}ms"));
        let tokens = if self.reported_requests == 0 {
            "tokens n/a".into()
        } else {
            format!(
                "{} in {} out{}",
                self.input_tokens,
                self.output_tokens,
                if self.reported_requests < self.requests {
                    " (partial)"
                } else {
                    ""
                }
            )
        };
        // Preserve the distinction between exact and rounded endpoints.
        let mut cache = match (self.cache_hit_percent, self.cache_miss_percent) {
            (Some(0.), Some(_)) if self.cached_input_tokens.is_some_and(|n| n > 0) => {
                "<0.1% hit >99.9% miss".into()
            }
            (Some(_), Some(0.)) if self.uncached_input_tokens.is_some_and(|n| n > 0) => {
                ">99.9% hit <0.1% miss".into()
            }
            (Some(h), Some(m)) => format!("{h}% hit {m}% miss"),
            _ => "n/a".into(),
        };
        if let Some(written) = self.cache_write_tokens {
            cache.push_str(&format!(" · {written} written"));
        }
        format!(
            "{speed} tok/s · first {first} · total {:.2}s · {tokens} · cache {cache}",
            self.elapsed_ms as f64 / 1000.
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_endpoints_and_invalid_reports() {
        for (input, reads, writes, misses, label) in [
            (3000, 0, 3000, Some(3000), "0% hit 100% miss · 3000 written"),
            (3000, 1, 0, Some(2999), "<0.1% hit >99.9% miss · 0 written"),
            (3000, 2999, 0, Some(1), ">99.9% hit <0.1% miss · 0 written"),
            (3000, 3000, 0, Some(0), "100% hit 0% miss · 0 written"),
            (0, 0, 0, Some(0), "n/a · 0 written"),
            (2, 3, 0, None, "n/a"),
            (5, 2, 4, Some(3), "40% hit 60% miss"),
        ] {
            let mut meter = Meter::new();
            let report = json!({
                "input_tokens": input, "output_tokens": 1,
                "input_tokens_details": {"cached_tokens": reads, "cache_write_tokens": writes}
            });
            meter.request(Wire::Responses, Duration::ZERO, &report);
            let usage = meter.finish();
            assert_eq!(usage.uncached_input_tokens, misses);
            assert_eq!(usage.line().split_once("cache ").unwrap().1, label);
        }
    }

    #[test]
    fn writes_require_complete_reports_and_never_count_as_reads() {
        let mut m = Meter::new();
        let mut report = json!({
            "input_tokens": 2000, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 1800}
        });
        m.request(Wire::Responses, Duration::ZERO, &report);
        report["input_tokens_details"] = json!({"cached_tokens": 1800});
        m.request(Wire::Responses, Duration::ZERO, &report);
        let usage = m.finish();
        assert_eq!(usage.cache_hit_percent, Some(45.0));
        assert_eq!(usage.uncached_input_tokens, Some(2200));
        assert_eq!(usage.cache_write_tokens, None);
        assert!(!usage.line().contains("written"));
        assert_eq!(Meter::new().finish().cache_write_tokens, None);
    }

    #[test]
    fn weighted_cache_and_partial_reporting() {
        let mut m = Meter::new();
        m.request(Wire::Chat,Duration::from_millis(200),&json!({"prompt_tokens":20,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":10}}));
        m.request(Wire::Messages,Duration::from_millis(300),&json!({"input_tokens":5,"output_tokens":3,"cache_read_input_tokens":70,"cache_creation_input_tokens":5}));
        let u = m.finish();
        assert_eq!(u.cache_hit_percent, Some(80.));
        assert_eq!(u.tokens_per_second, Some(10.));
        let mut m = Meter::new();
        m.request(Wire::Responses, Duration::from_secs(1), &Value::Null);
        let u = m.finish();
        assert_eq!((u.tokens_per_second, u.cached_input_tokens), (None, None));
    }
}
