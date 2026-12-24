mod bridge;
mod cli;
mod display;
mod elicitation;
mod explore;
mod install;
#[cfg(unix)]
mod mcp;
#[cfg(unix)]
mod terminal;
#[cfg(unix)]
mod transport;
#[cfg(unix)]
mod viewer;

use anyhow::{Result, bail};
use cli::HELP;
use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};
#[cfg(unix)]
use tny_ui::tool;

const LIMIT: usize = 4 << 20;

// Readers such as head and grep -q can finish before a whole frame is written.
fn output(text: &str) -> io::Result<()> {
    match writeln!(io::stdout().lock(), "{text}") {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

#[cfg(unix)]
fn blocking<T>(task: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(task)
}

fn run(args: &[String]) -> Result<ExitCode> {
    let command = args.first().map(String::as_str);
    match (command, args.len()) {
        (Some("install"), _) => install::run(&args[1..])?,
        (Some("components"), 1) => output(&tny_ui::document::registry().to_string())?,
        (Some("fences"), 2) => cli::fences(&args[1])?,
        (Some("compile"), _) => output(&serde_json::to_string(
            &cli::Source::one(&args[1..])?.compile()?,
        )?)?,
        (Some("check"), _) => {
            if !cli::check(&args[1..])? {
                return Ok(ExitCode::FAILURE);
            }
        }
        #[cfg(unix)]
        (Some("mcp"), _) => blocking(mcp::serve(&args[1..]))?,
        #[cfg(unix)]
        (Some("listen"), 2) => blocking(viewer::listen(transport::socket(&args[1])?))?,
        #[cfg(unix)]
        (Some("demo"), 1) => blocking(viewer::view(tool::Document::parse(serde_json::from_str(
            include_str!("demo.json"),
        )?)?))?,
        #[cfg(not(unix))]
        (Some("view" | "demo" | "listen" | "mcp"), _) => {
            bail!("this terminal driver needs Unix; use render or bridge on this host")
        }
        #[cfg(unix)]
        (Some("view"), _) => display::run(&args[1..], true)?,
        (Some("render"), _) => display::run(&args[1..], false)?,
        (Some("explore"), _) => explore::run(&args[1..])?,
        (Some("bridge"), 2..) if args[1] == "--stdio" => {
            bridge::run(display::Assets::arguments(&args[2..])?)?
        }
        (Some("schema"), 1) => output(&serde_json::to_string_pretty(&cli::definition(
            false, true,
        ))?)?,
        (None, _) | (Some("-h" | "--help"), _) => output(HELP)?,
        (Some("--version"), 1) => output(concat!("tny-ui ", env!("CARGO_PKG_VERSION")))?,
        _ => bail!("{HELP}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args = env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("expected UTF-8 arguments"))
        })
        .collect::<Result<Vec<_>>>();
    match args.and_then(|args| run(&args)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("tny-ui: {}", tny_ui::clean(&format!("{e:#}")));
            ExitCode::FAILURE
        }
    }
}
