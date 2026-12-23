//! A host with no terminal dependencies. Read a complete versioned file on
//! stdin and print a read-only transcript. Supply a fresh instance to accept
//! events in the host's own input loop.
use std::io::{self, Read, Write};
use tny_ui::{
    document::{self, MAX_SOURCE},
    ui::Session,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut source = String::new();
    io::stdin()
        .take(MAX_SOURCE as u64 + 1)
        .read_to_string(&mut source)?;
    let doc = document::parse(&source)?;
    let review = Session::new(doc, "", 0);
    writeln!(io::stdout().lock(), "{}", review.transcript(72).join("\n"))?;
    Ok(())
}
