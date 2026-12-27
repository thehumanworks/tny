// Each attempt has its own Git database and index. Never touch the caller's
// index or run a reset in their checkout, including on failure or retry.
use crate::{config::Config, host::Host};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};
use tny_kernel::store;
use tokio::process::Command;

fn git(dir: &Path) -> Command {
    let mut command = Host::Git.command();
    command.current_dir(dir).kill_on_drop(true);
    // Never discover a parent checkout when Tiny starts in a subdirectory.
    if let Some(parent) = dir.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    crate::host::clear_git_env(&mut command);
    command
}

async fn run(command: &mut Command) -> Result<Vec<u8>> {
    let output = command
        .output()
        .await
        .context("background jobs require git")?;
    ensure!(
        output.status.success(),
        "git: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn snapshot_lock(root: &Path) -> Result<fs::File> {
    let file = store::private(&root.join("lock"))?;
    file.lock_shared()?;
    Ok(file)
}

pub async fn snapshot(cfg: &Config, work: &Path) -> Result<String> {
    fs::create_dir(work)?;
    run(git(work).args(["init", "-q"])).await?;
    let mut stage = git(&cfg.cwd);
    stage
        .arg("--git-dir")
        .arg(work.join(".git"))
        .arg("--work-tree")
        .arg(&cfg.cwd)
        .args(["add", "-A", "--", "."]);
    // HOME may itself be the workspace. Keep job state and credentials out
    // of both the snapshot and the resulting patch.
    if let Ok(relative) = cfg.root.strip_prefix(&cfg.cwd) {
        ensure!(
            !relative.as_os_str().is_empty(),
            "cannot delegate the state directory"
        );
        stage.arg(format!(":(exclude,literal){}", relative.display()));
    }
    // git add reads the caller's files one by one. Share the jobs lock with
    // other snapshots, excluding apply/revert only until the index is private.
    let reader = snapshot_lock(&crate::control::workspace_dir(cfg).join("jobs"))?;
    run(&mut stage).await?;
    drop(reader);
    let tree = run(git(work).arg("write-tree")).await?;
    run(git(work).args(["checkout-index", "-a"])).await?;
    // Give the worker a clean baseline for git status and git diff.
    run(git(work).args([
        "-c",
        "user.name=Tiny",
        "-c",
        "user.email=tiny@localhost",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Workspace snapshot",
    ]))
    .await?;
    // Reject links escaping the private copy before handing it to a worker.
    let links = run(git(work).args(["ls-files", "--stage", "-z"])).await?;
    for entry in links
        .split(|b| *b == 0)
        .filter(|e| e.starts_with(b"120000 "))
    {
        let (_, path) = std::str::from_utf8(entry)?
            .split_once('\t')
            .context("invalid link")?;
        ensure!(
            work.join(path).canonicalize()?.starts_with(work),
            "link outside job workspace: {path}"
        );
    }
    Ok(String::from_utf8(tree)?.trim().to_owned())
}

// Keep both versions of each changed file. A patch alone cannot recover a
// multi-file apply interrupted between two writes.
#[derive(Serialize, Deserialize)]
struct Version {
    blob: String,
    mode: u32,
}

#[derive(Serialize, Deserialize)]
struct Change {
    path: PathBuf,
    before: Option<Version>,
    after: Option<Version>,
}

async fn version(
    work: &Path,
    dir: &Path,
    mode: &str,
    oid: &str,
    permissions: u32,
) -> Result<Option<Version>> {
    if mode == "000000" {
        return Ok(None);
    }
    ensure!(
        matches!(mode, "100644" | "100755"),
        "jobs can only change regular files"
    );
    let blob = dir.join("blobs").join(oid);
    if !blob.try_exists()? {
        let bytes = run(git(work).args(["cat-file", "blob", oid])).await?;
        store::publish(&blob, bytes)?;
    }
    let mode = if (mode == "100755") == (permissions & 0o100 != 0) {
        permissions
    } else if mode == "100755" {
        permissions | ((permissions & 0o444) >> 2)
    } else {
        permissions & !0o111
    };
    Ok(Some(Version {
        blob: oid.into(),
        mode,
    }))
}

pub async fn publish(cwd: &Path, work: &Path, tree: &str, dir: &Path) -> Result<bool> {
    run(git(work).args(["add", "-A"])).await?;
    let raw = run(git(work).args([
        "diff",
        "--cached",
        "--no-renames",
        "--raw",
        "--no-abbrev",
        "-z",
        tree,
    ]))
    .await?;
    let mut changes = Vec::new();
    let mut fields = std::str::from_utf8(&raw)?.split_terminator('\0');
    while let Some(header) = fields.next() {
        let path = PathBuf::from(fields.next().context("missing changed path")?);
        let fields = header
            .trim_start_matches(':')
            .split_whitespace()
            .collect::<Vec<_>>();
        let [old, new, base, updated, _] = fields.as_slice() else {
            anyhow::bail!("invalid git diff header")
        };
        let permissions = if *old == "000000" {
            fs::symlink_metadata(work.join(&path))?.permissions().mode() & 0o777
        } else {
            fs::symlink_metadata(cwd.join(&path))?.permissions().mode() & 0o777
        };
        changes.push(Change {
            path,
            before: version(work, dir, old, base, permissions).await?,
            after: version(work, dir, new, updated, permissions).await?,
        });
    }
    let bytes = run(git(work).args([
        "diff",
        "--cached",
        "--binary",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        tree,
    ]))
    .await?;
    store::publish(&dir.join("changes.patch"), bytes)?;
    store::publish(&dir.join("files.json"), serde_json::to_vec(&changes)?)?;
    Ok(!changes.is_empty())
}

fn matches_file(path: &Path, blobs: &Path, version: Option<&Version>) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(version.is_none()),
        Err(e) => return Err(e.into()),
    };
    let Some(version) = version else {
        return Ok(false);
    };
    Ok(meta.is_file()
        && meta.permissions().mode() & 0o777 == version.mode
        && fs::read(path)? == fs::read(blobs.join(&version.blob))?)
}

fn changes(dir: &Path) -> Result<Vec<Change>> {
    Ok(serde_json::from_slice(&fs::read(dir.join("files.json"))?)?)
}

/// Whether two jobs change the same file, or one a file where the other has a
/// directory.
pub fn overlap(one: &Path, two: &Path) -> Result<bool> {
    let two = changes(two)?;
    Ok(changes(one)?.iter().any(|a| {
        two.iter()
            .any(|b| a.path.starts_with(&b.path) || b.path.starts_with(&a.path))
    }))
}

type Edit = (PathBuf, Option<Version>, Option<Version>);

// Preflight the whole set. An interrupted job may hold either version of each file.
fn plan(cfg: &Config, dir: &Path, reverse: bool, interrupted: bool) -> Result<Vec<Edit>> {
    let changes = changes(dir)?;
    let blobs = dir.join("blobs");
    let mut pending = Vec::new();
    for change in changes {
        let mut path = cfg.cwd.clone();
        for part in change.path.components() {
            ensure!(
                matches!(part, Component::Normal(name) if name != ".git"),
                "invalid job path"
            );
            path.push(part);
            ensure!(
                !path.is_symlink(),
                "symlink in job path: {}",
                path.display()
            );
        }
        ensure!(!path.starts_with(&cfg.root), "job cannot change Tiny state");
        let (from, to) = if reverse {
            (change.after, change.before)
        } else {
            (change.before, change.after)
        };
        if interrupted && matches_file(&path, &blobs, to.as_ref())? {
            continue;
        }
        ensure!(
            matches_file(&path, &blobs, from.as_ref())?,
            "conflicting changes in {}",
            path.display()
        );
        pending.push((path, from, to));
    }
    Ok(pending)
}

/// Whether an interrupted job can still be finished or undone. Both directions
/// accept the same files.
pub fn resolvable(cfg: &Config, dir: &Path) -> bool {
    plan(cfg, dir, false, true).is_ok()
}

pub fn apply(
    cfg: &Config,
    dir: &Path,
    reverse: bool,
    interrupted: bool,
    begin: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let pending = plan(cfg, dir, reverse, interrupted)?;
    let blobs = dir.join("blobs");
    // Record intent only after the preflight. Each atomic replacement then
    // leaves exactly one of the two known versions for recovery.
    begin()?;
    for (path, from, to) in pending {
        ensure!(
            matches_file(&path, &blobs, from.as_ref())?,
            "concurrent change in {}",
            path.display()
        );
        if let Some(version) = to {
            store::publish_mode(
                &path,
                fs::read(blobs.join(version.blob))?,
                Some(version.mode),
            )?;
        } else {
            fs::remove_file(&path)?;
            fs::File::open(path.parent().unwrap())?.sync_all()?;
        }
    }
    Ok(())
}

#[test]
fn snapshot_observations() -> Result<()> {
    let root = std::env::temp_dir().join(format!("tny-lock-{}", tny_kernel::journal::id()?));
    let reader = snapshot_lock(&root)?;
    let other = store::private(&root.join("lock"))?;
    other.try_lock_shared()?;
    other.unlock()?;
    let write_during_read = super::lock(&root).is_ok();
    drop(reader);
    let writer = super::lock(&root)?;
    let read_during_write = other.try_lock_shared().is_ok();
    drop(writer);
    fs::remove_dir_all(root)?;
    if let Some(path) = std::env::var_os("TNY_SNAPSHOT_TLA") {
        let flag = |value| if value { "TRUE" } else { "FALSE" };
        fs::write(
            path,
            format!(
                "---- MODULE RustSnapshot ----\nWriteDuringRead == {}\nReadDuringWrite == {}\n====\n",
                flag(write_during_read),
                flag(read_during_write)
            ),
        )?;
    }
    assert!(!write_during_read && !read_during_write);
    Ok(())
}
