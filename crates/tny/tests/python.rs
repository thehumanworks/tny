//! Lets `cargo mutants` run the Python tests against the binary Cargo just
//! built from the mutated source. `make test` runs them itself.
use std::process::Command;

#[test]
#[ignore = "run by make mutants"]
fn python() {
    // Quickest first, so most broken versions fail early.
    for script in ["programmable", "goals", "delegation", "agent_mcp"] {
        // A test of the built program, not workspace work.
        // ast-grep-ignore: kernel-launch
        let status = Command::new("python3")
            .args(["-B", &format!("tests/{script}.py")])
            .arg(env!("CARGO_BIN_EXE_tny"))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .status()
            .expect("python3");
        assert!(status.success(), "tests/{script}.py failed");
    }
}
