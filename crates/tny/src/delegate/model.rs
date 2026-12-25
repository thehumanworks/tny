// Only the transition tables come from production. The environment and
// expected outcomes live independently in tests/formal.
use super::{Action, State, patch};
use std::{fmt::Write, fs};

#[test]
fn delegation_transitions() {
    use Action::*;
    use State::*;

    let Some(path) = std::env::var_os("TNY_JOB_TLA") else {
        return;
    };
    let phases = [Queued, Running, Failed, Done, Applying, Applied, Reverting];
    let mut out = String::from("---------------- MODULE RustJob ----------------\n");
    out.push_str("Step(p, a) == CASE\n");
    let mut sep = "  ";
    for phase in phases {
        for action in [Launch, Fail, Succeed, Apply, Revert, Commit] {
            if let Ok(next) = phase.next(action) {
                let guard = format!("p = \"{phase:?}\" /\\ a = \"{action:?}\"");
                writeln!(out, "{sep} {guard} -> \"{next:?}\"").unwrap();
                sep = "[]";
            }
        }
    }
    out.push_str("[] OTHER -> \"Reject\"\n");

    let attempts = 3;
    writeln!(out, "Attempts == {attempts}").unwrap();
    out.push_str("Claim(p, n, t) == CASE\n");
    sep = "  ";
    for phase in phases {
        for attempt in 1..=attempts {
            for ticket in 1..=attempts {
                if let Ok(next) = phase.next(Claim { attempt, ticket }) {
                    let guard = format!("p = \"{phase:?}\" /\\ n = {attempt} /\\ t = {ticket}");
                    writeln!(out, "{sep} {guard} -> \"{next:?}\"").unwrap();
                    sep = "[]";
                }
            }
        }
    }
    out.push_str("[] OTHER -> \"Reject\"\n");

    out.push_str("Plan(p, d, v) == CASE\n");
    sep = "  ";
    for phase in phases {
        for (d, from, to) in [("Apply", "old", "new"), ("Revert", "new", "old")] {
            for v in ["old", "new", "other"] {
                let plan = patch::plan(&from, &to, phase.interrupted(), |x| Ok(*x == v)).unwrap();
                let guard = format!("p = \"{phase:?}\" /\\ d = \"{d}\" /\\ v = \"{v}\"");
                writeln!(out, "{sep} {guard} -> \"{plan:?}\"").unwrap();
                sep = "[]";
            }
        }
    }
    out.push_str("================================================\n");
    fs::write(path, out).unwrap();
}
