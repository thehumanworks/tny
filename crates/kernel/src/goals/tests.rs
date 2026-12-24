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
        let goal = finish(&mut owner, PASS);
        assert_eq!(goal.phase, Phase::Sleeping);
        assert!(owner.claim().unwrap().is_none());
        ledger
            .edit(|board, now| {
                board.goal("release")?.due = now - 300;
                Ok(())
            })
            .unwrap();
        let next = finish(&mut owner, PLAN);
        assert_eq!(next.cycle, goal.cycle + 1);
        assert!(next.guidance.is_empty());
        finish(&mut owner, WORK);
        finish(&mut owner, PASS);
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
        let prompt = job.prompt();
        for part in ["staging only", "version 2", "checked release"] {
            assert!(prompt.contains(part));
        }
    });
}

#[test]
fn single_drain_excludes_later_goals_and_new_cycles() {
    fixture(|ledger| {
        let mut owner = ledger.supervise().unwrap();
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
        assert!(owner.claim().unwrap().is_none());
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
    m.expire(4 + 7 * 86400);
    assert!(m.keep(&expired).is_err());
    assert_eq!(m.recall("releases"), [note("Friday")]);
}
