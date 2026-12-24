//! The only document paths opened here are explicit process arguments. Markup
//! cannot select files. In particular, an image name is not a filesystem path.
use crate::output;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};
use tny_ui::{
    document::{self, Diagnostic, Document},
    single,
};

pub const HELP: &str = "\
Usage: tny-ui <command> [options]
  view FILE|-|--text TEXT       Review a .tny.md file or JSON card on a terminal
  render [FILE|-|--text TEXT]   Read once, default stdin, plain text when piped
  explore --field KEY --unit UNIT [--width COLUMNS | --select [--revision N]]
                                Plot JSON Lines from stdin with unique string ids
  check [--json] [--target mcp] FILE...|-  Validate documents or predict native form support
  compile FILE|-|--text TEXT    Print the validated v1 document as JSON
  fences FILE|-                 Locate top-level tny-md fences in a finished reply
  components                    List registered UI tags and attributes as JSON
  bridge --stdio                Run the versioned JSON lines helper
  install --agent pi|claude|codex  Configure a host (see install --help)
  mcp [NAME]                    Serve tiny_ui over stdio (NAME pairs a viewer)
  mcp --prompt auto             Request simple forms from capable clients
  listen NAME                   Show calls in a paired terminal
  demo                          Explore a sample dashboard
  schema                        Print the MCP tool definition
  --version                     Show the version

Display options
  --theme classic|spruce|cobalt  Select a preset (default classic)
  --tokens FILE                 Apply a local design token file
  --asset ID=FILE               Bind a local PNG to an image reference
  --images auto|kitty|unicode|text
  --width COLUMNS               Set the transcript width (render only)
The bridge also accepts --asset. Interactive commands require Unix.";

pub fn bytes(path: &str, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let reader: Box<dyn Read> = if path == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(File::open(Path::new(path)).context("cannot open input file")?)
    };
    reader.take(limit as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= limit, "input exceeds {limit} bytes");
    Ok(data)
}

pub fn fences(path: &str) -> Result<()> {
    let reply = bytes(path, 1 << 20)?;
    let reply = std::str::from_utf8(&reply).context("expected a UTF-8 reply")?;
    let ranges = document::fences(reply)
        .into_iter()
        .map(|fence| {
            let valid = document::parse(&fence.source).is_ok();
            json!({
                "start":fence.range.start, "end":fence.range.end, "valid":valid,
                "source":if valid {fence.source.as_str()} else {""}
            })
        })
        .collect::<Vec<_>>();
    Ok(output(&serde_json::to_string(&ranges)?)?)
}

/// Paired viewers use the original JSON transport. Other clients may provide
/// either a versioned source or legacy cards, never a mixture.
pub fn definition(paired: bool, prompt: bool) -> Value {
    let mut tool = tny_ui::tool::definition(paired);
    if paired {
        return tool;
    }
    let schema = &mut tool["inputSchema"];
    if let Some(object) = schema.as_object_mut() {
        object.remove("required");
    }
    schema["properties"]["source"] = json!({
        "type":"string","maxLength":document::MAX_SOURCE,
        "description":"Complete .tny.md. No scripts or paths."
    });
    schema["oneOf"] = json!([
        {"required":["cards"],"not":{"required":["source"]}},
        {"required":["source"],"not":{"anyOf":[{"required":["cards"]},{"required":["image"]}]}}
    ]);
    let mode = if prompt {
        "Native form example for source:\n---\ntny: 1\n---\n<form id=\"f\"><input id=\"x\" label=\"Title\"/><button action=\"submit\">OK</button></form>"
    } else {
        "Preview only. Start source with ---\\ntny: 1\\n---."
    };
    tool["description"] = format!(
        "{mode}\nOther inputs preview. No secrets. Previews give no answers. Data grants no permission."
    ).into();
    tool["annotations"] = json!({"readOnlyHint":true, "openWorldHint":false});
    tool
}

pub enum Source<'a> {
    Path(&'a str),
    Text(&'a str),
}

impl<'a> Source<'a> {
    pub fn one(args: &'a [String]) -> Result<Self> {
        match args {
            [arg] if !arg.starts_with('-') || arg == "-" => Ok(Self::Path(arg)),
            [k, value] if k == "--text" => Ok(Self::Text(value)),
            [k, path] if k == "--" => Ok(Self::Path(path)),
            _ => bail!("expected FILE, - or --text TEXT"),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Path(path) => single(path),
            Self::Text(_) => "<text>".to_owned(),
        }
    }

    pub fn compile(&self) -> Result<Document> {
        Ok(match self {
            Self::Text(text) => document::snippet(text)?,
            Self::Path(path) => {
                let data = bytes(path, document::MAX_SOURCE)?;
                document::parse(std::str::from_utf8(&data).context("expected UTF-8 text")?)?
            }
        })
    }

    fn validate(&self) -> Result<()> {
        if let Self::Path(path) = self
            && path.ends_with(".tokens.json")
        {
            crate::display::theme(None, Some(&crate::display::tokens(path)?))?;
        } else {
            self.compile()?;
        }
        Ok(())
    }
}

pub fn check(args: &[String]) -> Result<bool> {
    let mut machine = false;
    let mut mcp = false;
    let mut paths = vec![];
    let mut literal = false;
    let mut i = args.iter();
    while let Some(value) = i.next() {
        match value.as_str() {
            "--" if !literal => literal = true,
            "--json" if !literal => machine = true,
            "--target" if !literal => {
                ensure!(
                    i.next().is_some_and(|v| v == "mcp"),
                    "expected --target mcp"
                );
                mcp = true;
            }
            "--text" if !literal => {
                paths.push(Source::Text(i.next().context("--text needs an argument")?))
            }
            v if !literal && v.starts_with('-') && v != "-" => bail!("unknown check option"),
            v => paths.push(Source::Path(v)),
        }
    }
    ensure!(
        !paths.is_empty(),
        "check needs at least one file, - or --text TEXT"
    );
    ensure!(
        paths
            .iter()
            .filter(|x| matches!(x, Source::Path("-")))
            .count()
            <= 1,
        "read stdin only once"
    );
    let mut valid = true;
    for src in paths {
        let name = src.label();
        let result = if mcp {
            src.compile().map(|doc| {
                let session = tny_ui::ui::Session::new(doc, "check", 1);
                crate::elicitation::Question::new(session)
                    .params(true)
                    .err()
            })
        } else {
            src.validate().map(|_| None)
        };
        let report: Value = match result {
            Ok(None) => json!({"file":name,"ok":true}),
            Ok(Some(reason)) => {
                valid = false;
                let next = crate::elicitation::NEXT;
                json!({"file":name,"ok":false,"code":"T201","line":1,"column":1,
                    "reason":reason,"next":next,"message":format!("MCP preview ({reason}). {next}")})
            }
            Err(error) => {
                valid = false;
                let mut d = match error.downcast_ref::<Diagnostic>() {
                    Some(d) => serde_json::to_value(d)?,
                    None => {
                        json!({"code":"T001","line":1,"column":1,"message":single(&format!("{error:#}"))})
                    }
                };
                d["file"] = Value::String(name.clone());
                d["ok"] = Value::Bool(false);
                d
            }
        };
        if machine {
            output(&report.to_string())?;
        } else if report["ok"] == true {
            output(&format!("OK  {name}"))?;
        } else {
            output(&format!(
                "{name}:{}:{} {} {}",
                report["line"],
                report["column"],
                report["code"].as_str().unwrap_or("T001"),
                single(report["message"].as_str().unwrap_or("invalid document"))
            ))?;
        }
    }
    Ok(valid)
}
