use super::single;
use base64::{Engine, engine::general_purpose::STANDARD as B64};

pub const QUERY: &str = "\x1b]7501;?\x1b\\";
pub const PLUGIN: &str = include_str!("tny.lua");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Working,
    Permission,
    Auth,
    Question,
    Done,
    Error,
    Clear,
}

pub fn status(id: Option<&str>, state: State, title: &str, message: &str) -> String {
    use State::*;
    let state = match state {
        Idle => "idle",
        Working => "working",
        Permission => "blocked:kind=permission",
        Auth => "blocked:kind=auth",
        Question => "blocked:kind=question",
        Done => "done",
        Error => "error",
        Clear => "clear",
    };
    let mut body = format!("state={state}:app=tny");
    if let Some(id) = id {
        if id.len() > 32
            || id.is_empty()
            || !id
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || b"_-".contains(&x))
        {
            return String::new();
        }
        body.push_str(":id=");
        body.push_str(id);
    }
    for (k, s, n) in [("title", title, 192), ("msg", message, 2048)] {
        if !s.is_empty() {
            let text = single(s);
            body.push_str(&format!(
                ":{k}={}",
                B64.encode(&text[..text.floor_char_boundary(n)])
            ));
        }
    }
    format!("\x1b]7501;{body}\x1b\\")
}

pub fn resume_body(pid: u32, time: u64, argv: &[String], cwd: &str) -> String {
    let head = format!("pid={pid}:time={time}");
    if !argv.is_empty()
        && argv[0] == "tny"
        && cwd.starts_with('/')
        && !argv
            .iter()
            .map(String::as_str)
            .chain([cwd])
            .any(|s| s.chars().any(char::is_control))
    {
        let args = argv
            .iter()
            .map(|s| B64.encode(s))
            .collect::<Vec<_>>()
            .join(",");
        let body = format!("{head}:argv={args}:cwd={}", B64.encode(cwd));
        if body.len() < 3900 {
            return body;
        }
    }
    format!("{head}:clear=1")
}

#[test]
fn report_bounds_and_encoding() {
    assert!(status(Some("bad:name"), State::Idle, "", "").is_empty());
    let r = status(
        Some("job1"),
        State::Permission,
        &"🪴".repeat(1000),
        &"🐳".repeat(1000),
    );
    assert!(r.contains("state=blocked:kind=permission:app=tny:id=job1:") && r.len() < 4096);
    assert_eq!(
        resume_body(1, 9, &["tny".into(), "bad\nname".into()], "/tmp"),
        "pid=1:time=9:clear=1"
    );
}
