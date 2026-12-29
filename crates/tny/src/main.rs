mod agent;
mod assets;
mod auth;
mod config;
mod control;
mod definitions;
mod delegate;
mod goals;
mod help;
mod host;
mod mcp;
mod mcp_client;
use tny_ui::input;
mod media;
mod metrics;
mod provider;
mod rex;
mod tui;
mod voice;

use agent::{Notice, Notify, Prompt};
use anyhow::{Context, Result, bail, ensure};
use config::{Args, Config};
use input::Input;
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
};
use std::{io::Read, sync::Arc};
use tny_ui::clean as safe;

fn main() -> std::process::ExitCode {
    // SAFETY: this initial umask applies to all future state and subprocesses.
    unsafe {
        libc::umask(0o077);
    }
    match start(help::parse()) {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("tny: {}", safe(&format!("{e:#}")));
            1.into()
        }
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn start(mut args: Args) -> Result<u8> {
    // Before Config: installing neither needs nor creates ~/.tny.
    if args.words.starts_with(&["mcp".into(), "install".into()]) {
        mcp::install::run(&args)?;
        return Ok(0);
    }
    ensure!(!args.dry_run, "--dry-run works only with tny mcp install");
    let client = args.words.first().is_some_and(|s| s == "mcp") && args.words.len() > 1;
    ensure!(
        client || args.mcp == Default::default(),
        "use client options with tny mcp add or login"
    );
    ensure!(!args.http || args.words == ["mcp"], "use tny mcp --http");
    if args.background {
        ensure!(
            matches!(
                args.words.first().map(String::as_str),
                Some("ask" | "delegate")
            ),
            "use --background with ask or delegate"
        );
        ensure!(
            !args.ui && !args.continue_session && args.resume.is_none() && args.attach.is_empty(),
            "background jobs require a fresh text task"
        );
    }
    if args.continue_session {
        args.resume = Some("last".into());
    }
    if args.ui {
        ensure!(
            args.words == ["ask"] && !io::stdin().is_terminal(),
            "use tny ask --ui with the prompt on stdin"
        );
        ensure!(
            args.resume.as_deref() != Some("last"),
            "use an explicit session ID with --ui"
        );
        ensure!(
            args.permission_mode.as_deref() != Some("auto"),
            "--ui denies all commands"
        );
    }
    let home = PathBuf::from(env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME required"))?);
    let cfg = Config::new(&args, home)?;
    cfg.workspace().validate()?;
    match args.words.first().map(String::as_str) {
        Some("mcp") if client => return mcp_client::cli(&cfg, &args).await,
        Some("mcp") => mcp::serve(cfg, &args).await?,
        Some("__worker") => {
            ensure!(args.words.len() == 3, "expected job and attempt");
            delegate::worker(cfg, &args.words[1], args.words[2].parse()?).await?;
        }
        Some("delegate" | "jobs") => {
            let mut words = args.words.clone();
            if args.background {
                words.push("--background".into());
            }
            let notify = cli_notify(args.json);
            let result = tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => return Ok(130),
                result = delegate::command(&cfg, &words, &notify, args.witnesses) => result?,
            };
            println!("{}", safe(&result.text));
            return Ok(u8::from(result.launch_failed));
        }
        Some("goals") => goals::cli(cfg, &args).await?,
        Some("login") => {
            ensure!(
                cfg.plan_eligible(),
                "ChatGPT requires OpenAI Responses at the official endpoint"
            );
            let mut input = Input::new()?;
            cfg.auth
                .login(
                    &mut input,
                    if args.new {
                        "--new".into()
                    } else {
                        args.words.get(1).cloned().unwrap_or_default()
                    },
                    !args.no_browser,
                    args.device,
                )
                .await?;
        }
        Some("logout") => cfg.auth.logout(args.forget).await?,
        Some("status") => {
            let status = cfg.status()?;
            ensure!(!status.starts_with("set "), "{status}");
            println!("{}", safe(&status));
        }
        Some("sessions") if args.words.get(1).is_some_and(|w| w == "remove") => {
            ensure!(args.words.len() == 3, "use tny sessions remove ID");
            control::remove(&cfg, &args.words[2])?;
            println!("removed session {}", args.words[2]);
        }
        Some("sessions") => {
            let list = control::sessions(&cfg)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string(&list.iter().map(|i| &i.id).collect::<Vec<_>>())?
                );
            } else {
                for s in list {
                    println!("{}  |  {}", s.id, safe(&s.title));
                }
            }
        }
        Some("session") => {
            let session = control::open(
                &cfg,
                Some(args.words.get(1).context("session id required")?),
            )?;
            let messages = session
                .messages()
                .iter()
                .map(|m| {
                    let mut v = json!(m);
                    v["content"] = v["text"].take();
                    v
                })
                .collect::<Vec<_>>();
            println!(
                "{}",
                json!({"session_id":session.id(),"workspace":cfg.workspace().label(),"messages":messages})
            );
        }
        Some("models") => {
            for m in provider::models(&cfg).await? {
                println!("{}  {}", safe(&m.id), safe(&m.label));
            }
        }
        Some("agent" | "harness") => {
            let action = args.words.get(1).map_or("show", String::as_str);
            match action {
                "list" => println!("{}", definitions::list(&cfg)?),
                "show" if args.words.len() == 3 => {
                    print!("{}", safe(&definitions::load(&cfg, &args.words[2])?))
                }
                "show" | "save" | "define" | "sync" | "extend" => {
                    let source = if let Some(id) = &args.resume {
                        ensure!(args.harness.is_none(), "choose --resume or an agent file");
                        Some(control::open(&cfg, Some(id))?.source().to_owned())
                    } else if action == "show" || args.harness.is_some() || args.agent.is_some() {
                        control::initial(&cfg, args.harness.as_deref())?
                    } else {
                        None
                    };
                    if action == "show" {
                        ensure!(args.words.len() <= 2, "use tny agent show [NAME]");
                        print!(
                            "{}",
                            safe(source.as_deref().unwrap_or(tny_kernel::controller::DEFAULT))
                        );
                    } else {
                        let mut words = args.words[1..].to_vec();
                        if args.project {
                            words.push("--project".into());
                        } else if args.global {
                            words.push("--global".into());
                        }
                        println!(
                            "{}",
                            safe(&definitions::edit(&cfg, &words, source.as_deref())?)
                        );
                    }
                }
                _ => bail!("use tny agent show, list, save, define, sync or extend"),
            }
        }
        Some("ask") | None if !io::stdin().is_terminal() || !args.words.is_empty() => {
            let mut text = args
                .words
                .iter()
                .skip(1)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            if text.is_empty() && !io::stdin().is_terminal() {
                io::stdin().take((4 << 20) + 1).read_to_string(&mut text)?;
            }
            ensure!(
                !text.trim().is_empty() || !args.attach.is_empty(),
                "no prompt"
            );
            if args.background {
                let source = control::initial(&cfg, args.harness.as_deref())?;
                let result = delegate::background(&cfg, source, text, args.witnesses)?;
                println!("{}", safe(&result.text));
                return Ok(u8::from(result.launch_failed));
            }
            let media = args
                .attach
                .iter()
                .map(|p| media::read(cfg.wire, p, None))
                .collect::<Result<Vec<_>>>()?;
            let mut session =
                control::open_with(&cfg, args.resume.as_deref(), args.harness.as_deref())?;
            let json = args.json;
            let mut prompt = Prompt::new(&cfg, text, media);
            let notify = if args.ui {
                prompt.surface = agent::Surface::Native;
                native_notify()
            } else {
                cli_notify(json)
            };
            let report = agent::turn(
                &cfg,
                &mut session,
                prompt,
                &agent::Inputs::default(),
                &notify,
                async {
                    let _ = tokio::signal::ctrl_c().await;
                },
            )
            .await;
            if args.ui {
                println!(
                    "{}",
                    json!({
                        "type": "done", "session_id": report.session_id,
                        "output": report.output, "error": report.error
                    })
                );
            } else if json {
                println!("{}", serde_json::to_string(&report)?);
            } else if !report.output.is_empty() {
                println!("{}", safe(&report.output));
            }
            if let Some(e) = report.error {
                if e == "interrupted" {
                    return Ok(130);
                }
                bail!("{e}");
            }
        }
        Some("voice") => voice::cli(cfg, &args).await?,
        Some("rex") => match args.words.get(1).map(String::as_str) {
            Some("install") => rex::install(&cfg.home).await?,
            None => print!("{}", rex::PLUGIN),
            _ => bail!("use tny rex [install]"),
        },
        None => tui::start(cfg, &args).await?,
        _ => bail!("use tny --help"),
    }
    Ok(0)
}

// A turn can include several inferences. Only the final report is authoritative.
fn native_notify() -> Notify {
    Arc::new(|n| match n {
        Notice::Thinking => println!("{}", json!({"type":"reset"})),
        Notice::Text(text) => println!("{}", json!({"type":"delta","text":text})),
        _ => {}
    })
}

fn cli_notify(json: bool) -> Notify {
    Arc::new(move |n| match n {
        Notice::Confirm(command, tx) => {
            let mut input = String::new();
            if io::stdin().is_terminal() {
                eprint!("Run {}? [y/N] ", safe(&command));
                let _ = io::stdin().read_line(&mut input);
            }
            let _ = tx.send(matches!(input.trim(), "y" | "yes"));
        }
        Notice::Image(image) if !json && io::stdout().is_terminal() => {
            println!("{}", image.render(72, 20));
        }
        Notice::Info(s) => eprintln!("tny: {}", safe(&s)),
        Notice::Stats(u) if !json => eprintln!(" {}", u.line()),
        _ => {}
    })
}
