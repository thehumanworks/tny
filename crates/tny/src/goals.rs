use crate::{
    config::{Args, Config},
    control,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tny_kernel::{
    controller,
    goals::{Command, Ledger},
};
use tny_ui::{clean, clip, single};
use tokio::sync::watch;

mod api;
pub mod runner;

pub fn ledger(cfg: &Config) -> Result<Ledger> {
    ensure!(!cfg.ephemeral, "goals disabled in ephemeral mode");
    Ok(Ledger::new(control::workspace_dir(cfg)))
}

pub fn require_auto(cfg: &Config) -> Result<()> {
    ensure!(
        !cfg.confirm,
        "unattended goals require auto permission mode"
    );
    Ok(())
}

pub fn command(cfg: &Config, words: &[&str]) -> Result<Command> {
    use Command::*;
    let add = |parts: &[&str], every| -> Result<Command> {
        require_auto(cfg)?;
        Ok(Add {
            id: None,
            text: parts.join(" "),
            every,
            pins: cfg.pins.clone(),
        })
    };
    Ok(match words {
        [] | ["list"] => List,
        ["add", rest @ ..] => return add(rest, None),
        ["every", seconds, rest @ ..] => return add(rest, Some(seconds.parse()?)),
        ["show", id] => Show { id: id.to_string() },
        ["cancel", id] => Cancel { id: id.to_string() },
        ["resume", id, rest @ ..] => {
            require_auto(cfg)?;
            Resume {
                id: id.to_string(),
                guidance: rest.join(" "),
            }
        }
        ["memory"] => Memory,
        ["keep", id] => Keep { id: id.to_string() },
        ["forget", id] => Forget { id: id.to_string() },
        ["eval"] => Eval,
        _ => bail!(
            "use add TEXT, every SECONDS TEXT, list, show ID, cancel ID, resume ID GUIDANCE, memory, keep ID, forget ID or eval"
        ),
    })
}

pub fn summary(goal: &Value) -> String {
    let id = goal["id"].as_str().unwrap_or_default();
    let phase = goal["phase"].as_str().unwrap_or_default();
    let count = goal["steps"]
        .as_u64()
        .unwrap_or_else(|| goal["plan"].as_array().map_or(0, |a| a.len() as u64));
    let progress = if count > 0 {
        format!(" {}/{count}", goal["completed"])
    } else {
        String::new()
    };
    let text = clip(goal["text"].as_str().unwrap_or_default(), 70);
    let mut line = format!("{id}  {phase}{progress}  {text}");
    if matches!(phase, "done" | "blocked" | "sleeping") {
        for name in ["update", "idea"] {
            if let Some(value) = goal[name].as_str().filter(|s| !s.is_empty()) {
                line.push_str(&format!("\n  {name}  {}", single(value)));
            }
        }
    }
    line
}

pub fn display(result: &Value, detail: bool) -> Result<String> {
    if let Some(list) = result["goals"].as_array() {
        if list.is_empty() {
            return Ok("No goals in this workspace".into());
        }
        let mut lines = list.iter().map(summary).collect::<Vec<_>>();
        if let Some(id) = result["reconcile"].as_str() {
            lines.insert(0, recovery_notice(id));
        }
        return Ok(lines.join("\n"));
    }
    if result["phase"].is_string() {
        let mut output = summary(result);
        if detail {
            let completed = result["completed"].as_u64().unwrap_or_default() as usize;
            for (i, step) in result["plan"].as_array().into_iter().flatten().enumerate() {
                let mark = if i < completed { "x" } else { " " };
                let task = single(step["task"].as_str().unwrap_or_default());
                output.push_str(&format!("\n  [{mark}] {task}"));
            }
            for run in result["runs"].as_array().into_iter().flatten() {
                let stage = run["stage"].as_str().unwrap_or_default();
                let id = run["session"].as_str().unwrap_or_default();
                let model = run["metrics"]["model"].as_str().unwrap_or_default();
                let effort = run["metrics"]["effort"].as_str().unwrap_or_default();
                output.push_str(&format!("\n  {stage:<10} {id}  {model} {effort}"));
                if stage == "working"
                    && let Some(text) = run["report"].as_str()
                {
                    output.push_str(&format!("\n    {}", clip(text, 200)));
                }
            }
        }
        return Ok(clean(&output));
    }
    Ok(clean(&serde_json::to_string_pretty(result)?))
}

pub fn recovery_notice(id: &str) -> String {
    format!(
        "Workspace paused. Inspect any surviving commands for {id}, then resume or cancel that goal."
    )
}

pub async fn cli(cfg: Config, args: &Args) -> Result<()> {
    let ledger = ledger(&cfg)?;
    let words = args
        .words
        .iter()
        .skip(1)
        .map(String::as_str)
        .collect::<Vec<_>>();
    match words.as_slice() {
        ["api"] => {
            api::exchange(
                ledger,
                !cfg.confirm,
                tokio::io::stdin(),
                tokio::io::stdout(),
            )
            .await
        }
        ["run"] | ["serve"] | ["serve", _] => {
            require_auto(&cfg)?;
            let continuous = words[0] == "serve";
            let harness = if args.agent.is_some() || args.harness.is_some() {
                control::initial(&cfg, args.harness.as_deref())?
            } else {
                None
            };
            if let Some(source) = &harness {
                controller::validate(source)?;
            }
            let owner = ledger.supervise()?;
            if let Some(id) = owner.interrupted()? {
                eprintln!("{}", recovery_notice(&id));
            }
            let socket = words
                .get(1)
                .map(|path| api::Endpoint::bind(path))
                .transpose()?;
            let (stop, rx) = watch::channel(false);
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let run = runner::drive(owner, cfg, harness, rx, continuous, |goal| {
                let result = serde_json::json!(goal);
                if args.json {
                    println!("{result}");
                } else {
                    println!("{}", summary(&result));
                }
            });
            tokio::pin!(run);
            let shutdown = tokio::select! {
                result = &mut run => return result,
                result = api::listen(socket, ledger) => result,
                _ = tokio::signal::ctrl_c() => Ok(()),
                _ = terminate.recv() => Ok(()),
            };
            stop.send(true).context("goal supervisor stopped")?;
            run.await?;
            shutdown
        }
        _ => {
            let cmd = command(&cfg, &words)?;
            let detail = matches!(cmd, Command::Show { .. });
            let result = ledger.request(cmd)?;
            if args.json {
                println!("{result}");
            } else {
                println!("{}", display(&result, detail)?);
                if result["phase"] == "queued" {
                    eprintln!(
                        "Use tny goals serve for continuous execution or tny goals run to drain the queue."
                    );
                }
            }
            Ok(())
        }
    }
}
