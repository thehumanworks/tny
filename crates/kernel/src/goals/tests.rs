use super::*;

fn fixture(test: impl FnOnce(Ledger)) {
    let dir = std::env::temp_dir().join(format!("tny-goals-{}", journal::id().unwrap()));
    let ledger = Ledger::new(dir.clone());
    test(ledger);
    std::fs::remove_dir_all(dir).unwrap();
}

fn add(id: &str) -> Command {
    Command::Add {
        id: Some(id.into()),
        text: "check releases".into(),
        every: None,
        pins: Pins::default(),
    }
}

fn finish(owner: &mut Supervisor, text: &str) -> Goal {
    owner
        .claim()
        .unwrap()
        .unwrap()
        .finish(Ok(text.into()), None)
        .unwrap()
}

const PLAN: &str = r#"{"steps":[{"task":"check the last release"}]}"#;
const PASS: &str = r#"{"verdict":"pass","evidence":"checked"}"#;
const WORK: &str = r#"{"status":"complete","report":"checked release"}"#;

#[test]
fn exclusive_claim_recovery_and_late_completion() {
    fixture(|ledger| {
        ledger.request(add("a")).unwrap();
        {
            let mut owner = ledger.supervise().unwrap();
            assert!(ledger.supervise().is_err());
            finish(&mut owner, PLAN);
            let job = owner.claim().unwrap().unwrap();
            assert_eq!(job.goal().phase, Phase::Working);
        }
        let mut owner = ledger.supervise().unwrap();
        assert!(owner.claim().unwrap().is_none());
        let id = "a".to_owned();
        assert_eq!(ledger.request(add(&id)).unwrap()["phase"], "blocked");
        ledger
            .request(Command::Resume {
                id: id.clone(),
                guidance: "I checked the filesystem. Continue.".into(),
            })
            .unwrap();
        finish(&mut owner, PLAN);
        finish(&mut owner, WORK);
        let mut job = owner.claim().unwrap().unwrap();
        assert!(!job.cancelled().unwrap());
        assert!(!job.cancelled().unwrap());
        ledger.request(Command::Cancel { id }).unwrap();
        assert!(job.cancelled().unwrap());
        assert!(job.cancelled().unwrap());
        assert_eq!(
            job.finish(Ok(PASS.into()), None).unwrap().phase,
            Phase::Cancelled
        );
        assert!(owner.claim().unwrap().is_none());
    });
}

#[test]
fn recurring_goal_wakes_once_and_leaves_resume_guidance_behind() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("release")).unwrap();
        ledger
            .edit(|board, _| {
                board.goal("release")?.every = Some(60);
                Ok(())
            })
            .unwrap();
        finish(&mut owner, "malformed plan");
        ledger
            .request(Command::Resume {
                id: "release".into(),
                guidance: "The release was already tagged.".into(),
            })
            .unwrap();
        assert!(!finish(&mut owner, PLAN).guidance.is_empty());
        finish(&mut owner, WORK);
        let goal = finish(
            &mut owner,
            r#"{"verdict":"pass","evidence":"checked","idea":"publish notes"}"#,
        );
        assert_eq!(goal.phase, Phase::Sleeping);
        assert_eq!(goal.idea.as_deref(), Some("publish notes"));
        assert!(owner.claim().unwrap().is_none());
        ledger
            .edit(|board, now| {
                board.goal("release")?.due = now - 300;
                Ok(())
            })
            .unwrap();
        let job = owner.claim().unwrap().unwrap();
        let next = job.goal();
        assert_eq!(next.cycle, goal.cycle + 1);
        assert!(next.guidance.is_empty());
        assert!(next.idea.is_none());
        assert_eq!(next.update, goal.update);
        job.finish(Ok(PLAN.into()), None).unwrap();
        finish(&mut owner, WORK);
        let fresh = finish(
            &mut owner,
            r#"{"verdict":"pass","evidence":"checked again","idea":"update docs"}"#,
        );
        assert_eq!(fresh.idea.as_deref(), Some("update docs"));
        assert!(owner.claim().unwrap().is_none());
    });
}

#[test]
fn concurrent_submit_and_idempotent_retry() {
    fixture(|ledger| {
        std::thread::scope(|scope| {
            for i in 0..8 {
                let ledger = &ledger;
                scope.spawn(move || {
                    ledger.request(add(&i.to_string())).unwrap();
                    ledger.request(add("shared")).unwrap();
                });
            }
        });
        assert_eq!(ledger.read().unwrap().goals.len(), 9);
        assert_eq!(ledger.request(Command::List).unwrap()["revision"], 16);
        for invalid in [
            r#"{"v":1,"command":{"op":"add","id":"shared","text":"changed"}}"#,
            r#"{"v":1,"command":{"op":"add","text":"ok","phase":"done"}}"#,
            r#"{"v":1,"command":{"op":"add","text":"ok","every":0}}"#,
            r#"{"v":1,"command":{"op":"pass","id":"shared"}}"#,
        ] {
            assert!(ledger.exchange(invalid.as_bytes())["error"].is_string());
        }
    });
}

#[test]
fn review_requires_evidence_and_bounds_repairs() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("a")).unwrap();
        finish(&mut owner, PLAN);
        for attempt in 0..=2 {
            finish(&mut owner, WORK);
            let g = finish(
                &mut owner,
                r#"{"verdict":"repair","evidence":"tests failed"}"#,
            );
            assert_eq!(
                g.phase,
                if attempt < 2 {
                    Phase::Ready
                } else {
                    Phase::Blocked
                }
            );
        }
        assert!(owner.claim().unwrap().is_none());
        ledger.request(add("b")).unwrap();
        finish(&mut owner, PLAN);
        finish(&mut owner, WORK);
        assert_eq!(
            finish(&mut owner, r#"{"verdict":"pass","evidence":" "}"#).phase,
            Phase::Blocked
        );
        ledger.request(add("c")).unwrap();
        finish(&mut owner, PLAN);
        finish(&mut owner, WORK);
        assert_eq!(finish(&mut owner, PASS).phase, Phase::Done);
        assert!(ledger.request(Command::Cancel { id: "c".into() }).is_err());
        assert_eq!(ledger.request(Command::Eval).unwrap()["reviews"], 4);
        ledger.request(add("d")).unwrap();
        finish(&mut owner, PLAN);
        finish(&mut owner, WORK);
        let approved = finish(
            &mut owner,
            r#"{"verdict":"pass","evidence":"passed","memory":{"key":"bad key","text":"skip"}} "#,
        );
        assert_eq!(approved.phase, Phase::Done);
        assert!(approved.update.contains("Skipped"));
        let eval = ledger.request(Command::Eval).unwrap();
        assert_eq!(eval["comparison"]["at_review"], 5);
        assert!(eval["comparison"]["difference"].is_null());
    });
}

#[test]
fn blocked_worker_stops_dependents_and_preserves_previous_answers() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("a")).unwrap();
        let plan = r#"{"steps":[{"task":"verify"},{"task":"ask"},{"task":"deliver"}]}"#;
        for answer in ["staging only", "version 2"] {
            finish(&mut owner, plan);
            finish(&mut owner, WORK);
            let g = finish(
                &mut owner,
                r#"{"status":"blocked","question":"Which release?"}"#,
            );
            assert_eq!(g.phase, Phase::Blocked);
            assert_eq!(g.completed, 1);
            assert!(owner.claim().unwrap().is_none());
            ledger
                .request(Command::Resume {
                    id: "a".into(),
                    guidance: answer.into(),
                })
                .unwrap();
        }
        let job = owner.claim().unwrap().unwrap();
        assert_eq!(job.goal().guidance, "staging only\nversion 2");
        let prompt = job.prompt();
        for part in ["staging only", "version 2", "checked release"] {
            assert!(prompt.contains(part));
        }
    });
}

#[test]
fn open_and_interrupted_goals_hold_their_sessions() {
    fixture(|ledger| {
        let held = |session: &str| ledger.holder(session).unwrap().map(|(id, _)| id);
        ledger.request(add("a")).unwrap();
        ledger
            .edit(|board, _| {
                board.goal("a")?.every = Some(60);
                Ok(())
            })
            .unwrap();
        let mut owner = ledger.supervise().unwrap();
        let planner = finish(&mut owner, PLAN).runs[0].session.clone();
        assert_eq!(held(&planner).as_deref(), Some("a"));
        assert_eq!(held("other"), None);
        // A passed cycle of a routine needs none of its sessions.
        finish(&mut owner, WORK);
        let asleep = finish(&mut owner, PASS);
        assert_eq!(asleep.phase, Phase::Sleeping);
        assert!(asleep.runs.iter().all(|r| held(&r.session).is_none()));
        ledger
            .edit(|board, _| {
                board.goal("a")?.due = 0;
                Ok(())
            })
            .unwrap();
        // Cancelled mid-turn, the run is held until the turn settles.
        let job = owner.claim().unwrap().unwrap();
        let running = job.session().to_owned();
        ledger.request(Command::Cancel { id: "a".into() }).unwrap();
        assert_eq!(held(&running).as_deref(), Some("a"));
        // An unknown outcome holds it until the goal is cancelled again.
        job.unresolved(None).unwrap();
        assert_eq!(held(&running).as_deref(), Some("a"));
        ledger.request(Command::Cancel { id: "a".into() }).unwrap();
        assert_eq!(held(&running), None);
    });
}

#[test]
fn a_waiting_goal_holds_every_session_since_its_last_pass() {
    fixture(|ledger| {
        ledger.request(add("a")).unwrap();
        let mut owner = ledger.supervise().unwrap();
        finish(&mut owner, PLAN);
        let goal = finish(&mut owner, r#"{"status":"blocked","question":"Which?"}"#);
        assert_eq!((goal.phase, goal.runs.len()), (Phase::Blocked, 2));
        let holders = || {
            let held = |r: &Run| ledger.holder(&r.session).unwrap().map(|(_, phase)| phase);
            goal.runs.iter().map(held).collect::<Vec<_>>()
        };
        assert_eq!(holders(), [Some(Phase::Blocked); 2]);
        ledger
            .request(Command::Resume {
                id: "a".into(),
                guidance: "The last one.".into(),
            })
            .unwrap();
        assert_eq!(holders(), [Some(Phase::Queued); 2]);
        ledger.request(Command::Cancel { id: "a".into() }).unwrap();
        assert_eq!(holders(), [None; 2]);
    });
}

#[test]
fn single_drain_excludes_later_goals_and_new_cycles() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("blocked")).unwrap();
        finish(&mut owner, "no plan");
        ledger.request(add("a")).unwrap();
        ledger
            .edit(|board, _| {
                board.goal("a")?.every = Some(60);
                Ok(())
            })
            .unwrap();
        owner.drain_due().unwrap();
        ledger.request(add("b")).unwrap();
        finish(&mut owner, PLAN);
        finish(&mut owner, WORK);
        finish(&mut owner, PASS);
        ledger
            .edit(|board, _| {
                board.goal("a")?.due = 0;
                Ok(())
            })
            .unwrap();
        ledger
            .request(Command::Resume {
                id: "blocked".into(),
                guidance: "Go on.".into(),
            })
            .unwrap();
        assert!(owner.claim().unwrap().is_none());
    });
}

#[test]
fn an_idle_supervisor_wakes_when_a_goal_falls_due() {
    let mut idle = false;
    for _ in 0..5 {
        fixture(|ledger| {
            let mut owner = ledger.supervise().unwrap();
            ledger.request(add("a")).unwrap();
            let due = ledger
                .edit(|board, now| {
                    board.goal("a")?.due = now + 2;
                    Ok(now + 2)
                })
                .unwrap();
            idle = owner.claim().unwrap().is_none();
            if !idle {
                // Saving stalled until the goal was due, so set up again.
                assert!(now().unwrap() >= due);
                return;
            }
            // Nothing else edits the ledger while the due time goes by. Due
            // times are wall clock seconds, so only waiting can pass one.
            std::thread::sleep(std::time::Duration::from_secs(3));
            assert!(owner.claim().unwrap().is_some());
        });
        if idle {
            return;
        }
    }
    panic!("saving stalled past the due time in all five setups");
}

#[test]
fn a_goal_keeps_its_last_32_runs_and_accepts_long_reports() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("a")).unwrap();
        for _ in 0..33 {
            finish(&mut owner, "no plan");
            ledger
                .request(Command::Resume {
                    id: "a".into(),
                    guidance: "Again.".into(),
                })
                .unwrap();
        }
        finish(&mut owner, PLAN);
        let report = json!({"status":"complete","report":"x".repeat(30_000)});
        let goal = finish(&mut owner, &report.to_string());
        assert_eq!((goal.phase, goal.runs.len()), (Phase::Checking, 32));
    });
}

#[test]
fn a_review_samples_what_the_workers_used() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
        ledger.request(add("a")).unwrap();
        finish(
            &mut owner,
            r#"{"steps":[{"task":"1"},{"task":"2"},{"task":"3"}]}"#,
        );
        let mut run = |text: &str, controller: &str, changed| {
            let metrics = Metrics {
                model: "m".into(),
                effort: None,
                controller: controller.into(),
                changed,
                elapsed_ms: 10,
                requests: 2,
                tokens: None,
                cache_hit_percent: None,
            };
            let job = owner.claim().unwrap().unwrap();
            job.finish(Ok(text.into()), Some(metrics)).unwrap()
        };
        run(WORK, "a", false);
        run(WORK, "b", true);
        run(WORK, "a", false);
        let mut goal = run(PASS, "reviewer", false);
        assert_eq!(
            ledger.request(Command::Eval).unwrap()["recent"][0],
            json!({"goal":"a","passed":true,"changed":true,"controllers":["a","b"],
                "requests":6,"elapsed_ms":30})
        );
        // Every fifth review compares pass rates, over the last 40 samples.
        let mut eval = evaluation::Evaluation::default();
        let first = [(false, true), (false, true), (false, false), (true, true)];
        for (i, (changed, passed)) in first.into_iter().chain([(true, true); 37]).enumerate() {
            goal.phase = if passed { Phase::Done } else { Phase::Blocked };
            for metrics in goal.runs.iter_mut().filter_map(|r| r.metrics.as_mut()) {
                metrics.changed = changed;
            }
            eval.record(&goal);
            if i == 4 {
                assert_eq!(
                    json!(eval)["comparison"],
                    json!({"at_review":5,"stable_pass_rate":2.0 / 3.0,
                        "edited_pass_rate":null,"difference":null})
                );
            }
        }
        assert_eq!(json!(eval)["recent"].as_array().unwrap().len(), 40);
    });
}

#[test]
fn recall_requires_approval_freshness_and_relevance() {
    let mut m = Memory::default();
    let note = |text| serde_json::from_value(json!({"key":"releases","text":text})).unwrap();
    let first = |m: &Memory| json!(m)["pending"][0]["id"].as_str().unwrap().to_owned();
    m.propose(note("Monday"), "a", 1).unwrap();
    assert!(m.recall("releases").is_empty());
    m.keep(&first(&m)).unwrap();
    assert_eq!(m.recall("RELEASES"), [note("Monday")]);
    assert!(m.recall("vacations").is_empty());
    m.propose(note("Tuesday"), "b", 2).unwrap();
    let stale = first(&m);
    m.propose(note("Friday"), "c", 3).unwrap();
    assert!(m.keep(&stale).is_err());
    m.keep(&first(&m)).unwrap();
    assert_eq!(m.recall("releases"), [note("Friday")]);
    m.propose(note("Sunday"), "d", 4).unwrap();
    let expired = first(&m);
    m.expire(4 + 6 * 86400);
    assert_eq!(first(&m), expired);
    m.expire(4 + 7 * 86400);
    assert!(m.keep(&expired).is_err());
    assert_eq!(m.recall("releases"), [note("Friday")]);
    for i in 0..33 {
        let other = json!({"key":format!("k{i}"),"text":"t"});
        m.propose(serde_json::from_value(other).unwrap(), "e", 5)
            .unwrap();
    }
    assert_eq!(json!(m)["pending"].as_array().unwrap().len(), 32);
}

#[test]
fn drain_observations() -> Result<()> {
    // Enumerate the ledger as seen under the edit lock. A fourth runnable
    // goal arrived after drain_due and must wait for the next invocation.
    let drain = HashSet::from(["1".to_owned(), "2".to_owned(), "3".to_owned()]);
    let mut module = String::from("---- MODULE RustDrain ----\nClaim(ready) == CASE\n");
    for mask in 0..8 {
        let mut board = Board::default();
        for id in 1..=3 {
            board.apply(add(&id.to_string()), 0)?;
        }
        assert_eq!(board.candidate(Some(&drain)).unwrap().id, "1");
        board.apply(add("4"), 0)?;
        let mut ready = Vec::new();
        for id in 1..=3 {
            if mask & (1 << (id - 1)) == 0 {
                board.apply(Command::Cancel { id: id.to_string() }, 0)?;
            } else {
                ready.push(id.to_string());
            }
        }
        let claimed = board.claim_due(Some(&drain), 0)?;
        let observed = claimed.as_ref().map(|(g, _)| &g.id);
        assert_eq!(observed, ready.first());
        let sep = if mask == 0 { "  " } else { "[]" };
        module.push_str(&format!(
            "{sep} ready = {{{}}} -> {}\n",
            ready.join(","),
            observed.map_or("0", String::as_str)
        ));
    }
    if let Some(path) = std::env::var_os("TNY_DRAIN_TLA") {
        std::fs::write(path, module + "====\n")?;
    }
    Ok(())
}
