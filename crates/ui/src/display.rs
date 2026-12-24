//! Terminal policy belongs to the caller. The library and bridge never inspect
//! environment variables, open a path supplied by markup, or probe the screen.
use crate::{
    LIMIT,
    cli::{self, Source},
    output,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    env,
    io::{self, IsTerminal},
};
use tny_ui::{
    document, tool,
    ui::{Images, Session, Theme},
};

#[derive(Default)]
pub struct Assets(BTreeMap<String, Vec<u8>>);

impl Assets {
    fn add(&mut self, spec: &str) -> Result<()> {
        let (name, path) = spec.split_once('=').context("expected --asset ID=FILE")?;
        ensure!(
            self.0.len() < 8 && !self.0.contains_key(name),
            "bind at most eight distinct assets"
        );
        ensure!(
            (1..=48).contains(&name.len())
                && name.as_bytes()[0].is_ascii_alphabetic()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                && !path.is_empty()
                && path != "-",
            "expected --asset ID=FILE with an ASCII ID and a PNG file"
        );
        self.0.insert(name.into(), cli::bytes(path, 2 << 20)?);
        Ok(())
    }

    pub fn arguments(args: &[String]) -> Result<Self> {
        let mut assets = Self::default();
        let mut it = args.iter();
        while let Some(option) = it.next() {
            ensure!(option == "--asset", "expected --asset ID=FILE");
            assets.add(it.next().context("missing asset")?)?;
        }
        Ok(assets)
    }

    pub fn bind(&self, session: &mut Session) -> Result<()> {
        for (name, data) in &self.0 {
            session.asset(name, data).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
}

pub fn theme(name: Option<&str>, tokens: Option<&Value>) -> Result<Theme> {
    let preset = Theme::preset(name.unwrap_or("classic")).map_err(anyhow::Error::msg)?;
    match tokens {
        None => Ok(preset),
        Some(json) => preset.with_tokens(json).map_err(anyhow::Error::msg),
    }
}

pub fn tokens(path: &str) -> Result<Value> {
    ensure!(path != "-", "supply a file for design tokens");
    Ok(serde_json::from_slice(&cli::bytes(path, 65536)?)?)
}

#[derive(Copy, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ImageMode {
    #[default]
    Auto,
    Kitty,
    Unicode,
    Text,
}

#[derive(Copy, Clone)]
pub struct Terminal {
    pub colour: bool,
    pub indexed: bool,
    pub unicode: bool,
    pub query: bool,
}

pub fn dumb() -> bool {
    env::var("TERM").is_ok_and(|term| term == "dumb")
}

impl Terminal {
    pub fn detect(tty: bool) -> Self {
        let terminal = tty && !dumb();
        let term = env::var("TERM").unwrap_or_default().to_lowercase();
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(|key| env::var(key).ok())
            .find(|s| !s.is_empty())
            .unwrap_or_default()
            .to_lowercase()
            .replace('-', "");
        let truecolor = env::var("COLORTERM")
            .is_ok_and(|s| matches!(s.to_lowercase().as_str(), "truecolor" | "24bit"))
            || term.contains("kitty")
            || term.contains("direct")
            || term.contains("ghostty");
        let colour = terminal
            && env::var_os("NO_COLOR").is_none_or(|s| s.is_empty())
            && (truecolor || term.contains("256color"));
        Self {
            colour,
            indexed: colour && !truecolor,
            unicode: colour && locale.contains("utf8"),
            // A multiplexer owns the outer screen. Never tunnel a probe or
            // assume that variables inherited from an outer shell still apply.
            query: colour
                && env::var_os("TMUX").is_none()
                && env::var_os("STY").is_none()
                && !term.starts_with("tmux")
                && !term.starts_with("screen"),
        }
    }

    fn line(self, value: &str) -> io::Result<()> {
        if self.indexed {
            output(&tny_ui::palette::indexed(value))
        } else {
            output(value)
        }
    }

    pub fn images(self, requested: ImageMode, confirmed: bool) -> Images {
        if requested == ImageMode::Text || !self.colour {
            Images::Text
        } else if requested != ImageMode::Unicode && confirmed {
            Images::Kitty
        } else if self.unicode {
            Images::Unicode
        } else {
            Images::Text
        }
    }
}

#[derive(Default)]
struct Options<'a> {
    input: Option<Source<'a>>,
    width: Option<usize>,
    theme: Option<&'a str>,
    tokens: Option<Value>,
    mode: ImageMode,
    assets: Assets,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String], view: bool) -> Result<Self> {
        let mut options = Options::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .map(String::as_str)
                    .context("missing option value")
            };
            let src = match arg.as_str() {
                "--asset" => {
                    options.assets.add(value()?)?;
                    continue;
                }
                "--theme" => {
                    options.theme = Some(value()?);
                    continue;
                }
                "--tokens" => {
                    options.tokens = Some(tokens(value()?)?);
                    continue;
                }
                "--images" => {
                    options.mode = match value()? {
                        "auto" => ImageMode::Auto,
                        "kitty" => ImageMode::Kitty,
                        "unicode" => ImageMode::Unicode,
                        "text" => ImageMode::Text,
                        _ => bail!("expected --images auto|kitty|unicode|text"),
                    };
                    continue;
                }
                "--width" if !view => {
                    let width = value()?
                        .parse::<usize>()
                        .context("expected --width 1 to 1024")?;
                    ensure!((1..=1024).contains(&width), "expected --width 1 to 1024");
                    options.width = Some(width);
                    continue;
                }
                "--" => {
                    let file = Source::Path(value()?);
                    ensure!(args.len() == 0, "expected a single path after --");
                    file
                }
                "--text" => Source::Text(value()?),
                path if !path.starts_with('-') || path == "-" => Source::Path(path),
                _ => bail!("unknown viewer option, see tny-ui --help"),
            };
            ensure!(
                options.input.replace(src).is_none(),
                "supply only one document"
            );
        }
        ensure!(
            options.input.is_some() || !view,
            "view needs FILE, - or --text TEXT"
        );
        Ok(options)
    }
}

pub fn dimensions(tty: bool) -> (usize, usize) {
    #[cfg(unix)]
    if tty {
        return tny_ui::input::size_on(&io::stdout());
    }
    let _ = tty;
    (72, 24)
}

pub fn run(args: &[String], view: bool) -> Result<()> {
    let options = Options::parse(args, view)?;
    let tty = io::stdout().is_terminal();
    let terminal = Terminal::detect(tty);
    let (cols, rows) = dimensions(tty);
    let width = options.width.unwrap_or(cols);
    // A one-shot render cannot read replies from a terminal. Only an
    // explicit capability assertion may select Kitty there. The interactive
    // viewer probes and requires a timely affirmative reply.
    let images = terminal.images(
        options.mode,
        options.mode == ImageMode::Kitty && terminal.query,
    );
    let doc = match options.input.unwrap_or(Source::Path("-")) {
        Source::Text(text) => document::snippet(text)?,
        Source::Path(path) => {
            let data = cli::bytes(
                path,
                if path.ends_with(".tny.md") {
                    document::MAX_SOURCE
                } else {
                    LIMIT
                },
            )?;
            let value = std::str::from_utf8(&data).context("expected UTF-8 text")?;
            if !path.ends_with(".tny.md") && value.trim_start().starts_with(['{', '[']) {
                ensure!(
                    options.assets.0.is_empty()
                        && options.tokens.is_none()
                        && options.theme.is_none(),
                    "theme and asset options need a tny Markdown document"
                );
                let doc = tool::Document::parse(serde_json::from_str(value)?)?;
                if view {
                    #[cfg(unix)]
                    return crate::blocking(crate::viewer::view(doc));
                    #[cfg(not(unix))]
                    bail!("the interactive viewer needs Unix");
                }
                if !terminal.colour {
                    return Ok(output(&doc.plain(width))?);
                }
                if let Some((alt, image)) = doc.image {
                    let art =
                        tny_ui::ui::preview(&image, width, rows / 2, images, &Theme::default());
                    for row in art.ansi() {
                        terminal.line(&row)?;
                    }
                    output(&alt)?;
                }
                return Ok(terminal.line(&doc.canvas.panel(width, usize::MAX).rows.join("\n"))?);
            }
            document::parse(value)?
        }
    };
    let theme = theme(options.theme, options.tokens.as_ref())?;
    let mut session = Session::new(doc, "standalone", 1);
    options.assets.bind(&mut session)?;
    if view {
        #[cfg(unix)]
        {
            let result = crate::blocking(crate::viewer::review(
                session,
                theme,
                options.mode,
                !options.assets.0.is_empty(),
                None,
            ))?;
            return Ok(output(&result.to_string())?);
        }
        #[cfg(not(unix))]
        bail!("the interactive viewer needs Unix");
    }
    if !terminal.colour {
        return Ok(output(&session.transcript(width).join("\n"))?);
    }
    let frame = session.render(width, usize::MAX, &theme, images);
    Ok(terminal.line(&frame.ansi().join("\n"))?)
}
