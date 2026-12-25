mod agent;
mod assets;
mod auth;
mod config;
mod control;
mod goals;
mod host;
use tny_ui::input;
mod media;
mod metrics;
mod provider;
mod rex;
mod tui;
mod voice;

use agent::{Notice, Notify, Prompt};
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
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

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> std::process::ExitCode {
    // SAFETY: this initial umask applies to all future state and subprocesses.
    unsafe {
        libc::umask(0o077);
    }
    match start(Args::parse()).await {
        Ok(code) => code.into(),
        Err(e) => {
            eprintln!("tny: {}", safe(&format!("{e:#}")));
            1.into()
        }
    }
}
async fn start(args: Args) -> Result<u8> {
    let home = PathBuf::from(env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("HOME required"))?);
    let cfg = Config::new(&args, home)?;
    cfg.workspace().validate()?;
    match args.words.first().map(String::as_str) {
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
            if action == "list" {
                println!("{}", control::agents(&cfg)?);
            } else {
                let source = if let Some(id) = &args.resume {
                    ensure!(args.harness.is_none(), "choose --resume or an agent file");
                    control::open(&cfg, Some(id))?.source().to_owned()
                } else {
                    control::initial(&cfg, args.harness.as_deref())?
                        .unwrap_or_else(|| tny_kernel::controller::DEFAULT.into())
                };
                match (action, args.words.len()) {
                    ("show", 1 | 2) => print!("{}", safe(&source)),
                    ("save", 3) => {
                        ensure!(
                            args.resume.is_some() || args.harness.is_some() || args.agent.is_some(),
                            "specify --resume ID or --agent NAME|FILE"
                        );
                        let name = &args.words[2];
                        control::save(&cfg, name, &source)?;
                        println!("Saved agent: {name}");
                    }
                    _ => bail!("use tny agent show, list or save NAME"),
                }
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
            let media = args
                .attach
                .iter()
                .map(|p| media::read(p))
                .collect::<Result<Vec<_>>>()?;
            let mut session =
                control::open_with(&cfg, args.resume.as_deref(), args.harness.as_deref())?;
            let json = args.json;
            let notify: Notify = Arc::new(move |n| match n {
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
            });
            let report = agent::turn(
                &cfg,
                &mut session,
                Prompt::new(&cfg, text, media),
                &agent::Inputs::default(),
                &notify,
                async {
                    let _ = tokio::signal::ctrl_c().await;
                },
            )
            .await;
            if json {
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
