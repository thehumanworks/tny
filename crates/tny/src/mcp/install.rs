//! `tny mcp install` registers this program as the MCP server "tiny" of another agent.
use crate::config::Args;
use anyhow::{Context, Result, anyhow, ensure};
use clap::Parser;
use std::{env, ffi::OsStr, os::unix::fs::MetadataExt, path::PathBuf};
use tny_ui::host::{Agent, Server};

pub fn run(args: &Args) -> Result<()> {
    let agent = args.agent.as_deref().and_then(Agent::parse);
    let agent = agent.context("use tny mcp install --agent pi|claude|codex")?;
    // Clap mixes the two sides of "--", so split the arguments as typed.
    let typed: Vec<_> = env::args_os().skip(1).collect();
    let mut parts = typed.splitn(2, |word| word == "--");
    let (mut own, mut named) = (parts.next().unwrap_or_default().iter(), Vec::new());
    while let Some(word) = own.next() {
        let word = word.to_str().unwrap_or_default();
        match word {
            "--agent" => _ = own.next(),
            "--dry-run" => {}
            _ if word.starts_with("--agent=") => {}
            _ => named.push(word),
        }
    }
    ensure!(
        named == ["mcp", "install"],
        "put options for the server after --"
    );
    let mut served = vec!["mcp"];
    for word in parts.next().unwrap_or_default() {
        served.push(word.to_str().context("expected UTF-8 options")?);
    }
    check(&served).context("tny mcp cannot serve these options (see tny mcp --help)")?;
    let exe = env::current_exe()?;
    let server = Server {
        name: "tiny",
        command: exe.to_str().context("expected a UTF-8 executable path")?,
        args: &served,
    };
    let (host, removal) = (agent.name(), agent.removal(server.name));
    if agent.installed(&server)? {
        println!("MCP server tiny is already configured for {host}");
    } else if args.dry_run {
        // The real command needs the host, so its preview does too.
        let runs = |file: PathBuf| {
            file.metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        };
        let found = env::var_os("PATH")
            .is_some_and(|path| env::split_paths(&path).any(|dir| runs(dir.join(host))));
        ensure!(found, "could not run {host}: no such program on PATH");
        let command = agent.registration_command(&server);
        let words = [command.get_program()]
            .into_iter()
            .chain(command.get_args());
        let words = words.map(OsStr::to_str).collect::<Option<Vec<_>>>();
        let command = shlex::try_join(words.context("expected UTF-8 arguments")?)?;
        println!("Would register MCP server: {command}");
        return Ok(());
    } else {
        agent.register(&server)?;
        println!("MCP server tiny configured for {host}");
        println!("Restart {host} to load the changes.");
    }
    println!("To remove it, run: {removal}");
    Ok(())
}

/// Whether `tny mcp` can start with these arguments and serve over stdio.
fn check(served: &[&str]) -> Result<()> {
    let args = Args::try_parse_from([&["tny"], served].concat()).map_err(|error| {
        let text = error.to_string();
        anyhow!(text.lines().next().unwrap_or_default().to_owned())
    })?;
    super::check(&args)?;
    ensure!(
        !(args.http || args.ui || args.dry_run || args.continue_session),
        "use options that work over stdio"
    );
    args.check()
}
