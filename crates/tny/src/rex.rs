use crate::config::var;
use crate::host::Host;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tny_kernel::store;
use tny_ui::rex::PLUGIN;

pub async fn install(home: &Path) -> Result<()> {
    let path = var("REX_CONFIG").map(PathBuf::from).unwrap_or_else(|| {
        var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("rex/init.lua")
    });
    let path = std::path::absolute(path)?;
    ensure!(
        !path.is_symlink(),
        "Rex config is a symlink · include the output of tny rex in its source"
    );
    let original = store::read(&path)?.unwrap_or_default();
    if original.contains(PLUGIN) {
        println!("Tiny is already installed");
        return Ok(());
    }
    ensure!(
        !original.contains("-- begin tny") && !original.contains("resume.trust.tny"),
        "Tiny is already configured · review tny rex before replacing it"
    );
    let combined = format!("{original}\n-- begin tny\ndo\n{PLUGIN}end\n-- end tny\n");
    let stage = path.with_file_name(format!(".tny-{}.lua", tny_kernel::journal::id()?));
    store::publish(&stage, &combined)?;
    let mut cmd = Host::Rex.command();
    let check = cmd
        .args(["config", "check", "--json"])
        .arg(&stage)
        .output()
        .await;
    fs::remove_file(stage)?;
    let check = check.context("rex config check · install the Rex CLI first")?;
    ensure!(
        check.status.success(),
        "Rex rejected the combined configuration · init.lua unchanged"
    );
    let report: serde_json::Value = serde_json::from_slice(&check.stdout)?;
    ensure!(
        report["actions"]
            .as_array()
            .is_some_and(|list| list.iter().any(|a| a["name"] == "tny_a")),
        "Rex did not load Tiny's actions"
    );
    ensure!(
        store::read(&path)?.unwrap_or_default() == original,
        "Rex config changed during installation"
    );
    store::publish(&path, combined)?;
    println!(
        "Installed Tiny in {} · run rex config reload to activate",
        tny_ui::single(&path.to_string_lossy())
    );
    Ok(())
}
