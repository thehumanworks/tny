//! Lets `cargo mutants` run the Python and Node tests against the binary Cargo
//! just built from the mutated source. `make test` runs them itself.
use std::{path::Path, process::Command};

#[test]
#[ignore = "run by make mutants"]
fn python() {
    let binary = Path::new(env!("CARGO_BIN_EXE_tny"));
    // Quickest first, so most broken versions fail early.
    for script in [
        "harness.mjs",
        "kitty.py",
        "workspace.py",
        "programmable.py",
        "goals.py",
        "delegation.py",
        "witness.py",
        "agent_mcp.py",
    ] {
        let (program, argument) = if script.ends_with(".mjs") {
            ("node", binary.parent().unwrap())
        } else {
            ("python3", binary)
        };
        // A test of the built program, not workspace work.
        // ast-grep-ignore: kernel-launch
        let status = Command::new(program)
            .arg(format!("tests/{script}"))
            .arg(argument)
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .status()
            .expect(program);
        assert!(status.success(), "tests/{script} failed");
    }
}
