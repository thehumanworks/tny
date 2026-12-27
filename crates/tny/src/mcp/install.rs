//! `tny mcp install` registers this program as the MCP server "tiny" of another agent.
use crate::config::Args;
use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::Parser;
use std::{env, ffi::OsStr};
use tny_ui::host::{Agent, Refusal, Server};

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
    let parsed = Args::try_parse_from([&["tny"], &served[..]].concat());
    if !parsed.is_ok_and(|a| {
        super::check(&a).is_ok() && !(a.http || a.ui || a.dry_run || a.continue_session)
    }) {
        bail!("tny mcp cannot serve these options over stdio. See tny mcp --help");
    }
    let exe = env::current_exe()?;
    let server = Server {
        name: "tiny",
        command: exe.to_str().context("expected a UTF-8 executable path")?,
        args: &served,
    };
    let (host, removal) = (agent.name(), agent.removal(server.name));
    let installed = agent.installed(&server).map_err(|error| {
        let file = agent.settings().unwrap_or_default();
        let file = file.display();
        let advice = match error.downcast_ref() {
            Some(Refusal::Taken(_)) => format!("To remove it, run: {removal}"),
            Some(Refusal::Disabled(_)) => {
                format!("See {host} mcp list. To remove it, run: {removal}")
            }
            Some(Refusal::CodexList(said)) => format!("Settings: {file}\n{}", said.trim()),
            None => format!("Settings: {file}"),
        };
        anyhow!("{error:#}\n{advice}")
    })?;
    if installed {
        println!("MCP server tiny is already configured for {host}");
    } else if args.dry_run {
        // The real command needs the host, so its preview does too.
        let found = env::var_os("PATH")
            .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(host).is_file()));
        ensure!(found, "could not run {host}: it is not on PATH");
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
