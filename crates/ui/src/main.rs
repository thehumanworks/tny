mod mcp;
mod viewer;

use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
};
use tny_ui::{
    input,
    tool::{self, Document},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

const LIMIT: usize = 4 << 20;
const HELP: &str = "tny-ui mcp [NAME]     Serve tiny_ui over stdio, optionally paired with a viewer
tny-ui listen NAME    Show calls in this terminal and collect user input
tny-ui view FILE      Interact with one JSON document and print the result
tny-ui demo           Explore a sample dashboard
tny-ui render         Render JSON from stdin (plain when redirected)
tny-ui schema         Print the tool definition";

fn socket(name: &str) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    ensure!(
        (1..=32).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "use a short name with letters, numbers, - or _"
    );
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = env::temp_dir().join(format!("tny-ui-{uid}"));
    if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = dir.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "viewer directory must be private"
    );
    Ok(dir.join(name))
}

// Private viewer connection. One length-prefixed request and one result per stream.
async fn send(stream: &mut UnixStream, value: &Value) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(data.len() <= LIMIT, "message exceeds 4 MiB");
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(&data).await?;
    Ok(())
}

async fn receive(stream: &mut UnixStream) -> Result<Value> {
    let n = stream.read_u32().await? as usize;
    ensure!(n <= LIMIT, "message exceeds 4 MiB");
    let mut data = vec![0; n];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

fn read(reader: impl Read) -> Result<Document> {
    let mut data = Vec::new();
    reader.take(LIMIT as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= LIMIT, "document exceeds 4 MiB");
    Document::parse(serde_json::from_slice(&data)?)
}

// Readers such as head and grep -q can finish before a whole frame is written.
fn output(text: &str) -> io::Result<()> {
    match writeln!(io::stdout().lock(), "{text}") {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

async fn start() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let command = args.first().map(String::as_str);
    match (command, args.len()) {
        (Some("mcp"), 1 | 2) => mcp::serve(args.get(1).map(|s| socket(s)).transpose()?).await?,
        (Some("listen"), 2) => viewer::listen(socket(&args[1])?).await?,
        (Some("view"), 2) => viewer::view(read(std::fs::File::open(&args[1])?)?).await?,
        (Some("demo"), 1) => viewer::view(read(include_bytes!("demo.json").as_slice())?).await?,
        (Some("render"), 1) => {
            let doc = read(io::stdin().lock())?;
            if io::stdout().is_terminal() {
                let (w, h) = input::size();
                if let Some((alt, image)) = doc.image {
                    if viewer::graphics() {
                        output(&image.render(w, h / 2))?;
                    }
                    output(&alt)?;
                }
                output(&doc.canvas.panel(w, usize::MAX).rows.join("\n"))?;
            } else {
                output(&doc.plain(72))?;
            }
        }
        (Some("schema"), 1) => output(&serde_json::to_string_pretty(&tool::definition(true))?)?,
        (None, _) | (Some("-h" | "--help"), _) => output(HELP)?,
        (Some("--version"), 1) => output(concat!("tny-ui ", env!("CARGO_PKG_VERSION")))?,
        _ => bail!("{HELP}"),
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    if let Err(e) = start().await {
        eprintln!("tny-ui: {}", tny_ui::clean(&format!("{e:#}")));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
