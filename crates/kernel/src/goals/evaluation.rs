use super::{Goal, Phase};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Evaluation {
    reviews: u64,
    recent: Vec<Sample>,
    comparison: Option<Value>,
}

#[derive(Deserialize, Serialize)]
struct Sample {
    goal: String,
    passed: bool,
    changed: bool,
    controllers: Vec<String>,
    requests: u64,
    elapsed_ms: u64,
}

impl Evaluation {
    /// One sample per review, including a rejected repair. Never mix the
    /// independent reviewer's cost or harness into the worker cohort.
    pub(super) fn record(&mut self, goal: &Goal) {
        let mut sample = Sample {
            goal: goal.id.clone(),
            passed: matches!(goal.phase, Phase::Done | Phase::Sleeping),
            changed: false,
            controllers: vec![],
            requests: 0,
            elapsed_ms: 0,
        };
        for metrics in goal
            .runs
            .iter()
            .rev()
            .skip(1)
            .take_while(|run| run.stage == Phase::Working)
            .filter_map(|run| run.metrics.as_ref())
        {
            sample.requests += u64::from(metrics.requests);
            sample.elapsed_ms += metrics.elapsed_ms;
            sample.changed |= metrics.changed;
            if !sample.controllers.contains(&metrics.controller) {
                sample.controllers.push(metrics.controller.clone());
            }
        }
        self.reviews += 1;
        self.recent.push(sample);
        if self.recent.len() > 40 {
            self.recent.remove(0);
        }
        if self.reviews.is_multiple_of(5) {
            let rate = |changed| {
                let cohort = self.recent.iter().filter(|s| s.changed == changed);
                let n = cohort.clone().count();
                (n >= 3).then(|| cohort.filter(|s| s.passed).count() as f64 / n as f64)
            };
            let stable = rate(false);
            let changed = rate(true);
            self.comparison = Some(json!({
                "at_review":self.reviews,"stable_pass_rate":stable,
                "edited_pass_rate":changed,
                "difference":changed.zip(stable).map(|(a,b)|a-b),
            }));
        }
    }
}
