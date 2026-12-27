// Each attempt has its own Git database and index. Never touch the caller's
// index or run a reset in their checkout, including on failure or retry.
use crate::{config::Config, host::Host};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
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

// A save replaces the file or touches its times.
fn stamp(meta: &fs::Metadata) -> [i64; 5] {
    [
        meta.ino().cast_signed(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ]
}

/// How to clear the first file that keeps a partway job from being finished or
/// undone. The saved copies are whole files, unlike the diff.
pub fn restore(cfg: &Config, dir: &Path) -> Result<Option<String>> {
    let changes: Vec<Change> = serde_json::from_slice(&fs::read(dir.join("files.json"))?)?;
    let blobs = dir.join("blobs");
    for Change {
        path,
        before,
        after,
    } in changes
    {
        let path = cfg.cwd.join(path);
        let below = || path.ancestors().take_while(|p| *p != cfg.cwd);
        if !below().any(Path::is_symlink)
            && [&before, &after]
                .into_iter()
                .any(|v| matches_file(&path, &blobs, v.as_ref()).unwrap_or(false))
        {
            continue;
        }
        // The file itself, or a file or link where its folder was.
        let blocker = below()
            .filter(|p| p.is_symlink() || p.exists() && (*p == path || !p.is_dir()))
            .last();
        let away = blocker.map(|p| format!("Move {} away.", p.display()));
        // Without the file, a job that added or deleted it can go on.
        let (Some(before), Some(after)) = (before, after) else {
            return Ok(away);
        };
        return Ok(Some(format!(
            "{} Copy {} (original, mode {:o}) or {} (job's version, mode {:o}) to {}.",
            away.unwrap_or_default(),
            blobs.join(before.blob).display(),
            before.mode,
            blobs.join(after.blob).display(),
            after.mode,
            path.display()
        )));
    }
    Ok(None)
}

fn matches_file(path: &Path, blobs: &Path, version: Option<&Version>) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(version.is_none()),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let Some(version) = version else {
        return Ok(false);
    };
    Ok(meta.is_file()
        && meta.permissions().mode() & 0o777 == version.mode
        && fs::read(blobs.join(&version.blob))? == fs::read(path)?
        // Reading a large file takes long enough for an edit to land.
        && fs::symlink_metadata(path).is_ok_and(|now| stamp(&now) == stamp(&meta)))
}

pub struct Edit {
    path: PathBuf,
    // The new version waits here, beside the file it replaces, and the old one
    // stays here until every file is replaced. The name holds the job's random
    // ID, so a later run finds what a killed one left.
    stage: PathBuf,
    from: Option<Version>,
    to: Option<Version>,
    pending: bool,
    // The path holds the new version.
    done: bool,
}

impl Edit {
    fn conflict(&self) -> String {
        format!("conflicting changes in {}", self.path.display())
    }

    /// Where a copy is written before it is complete. It is never swapped, so
    /// only here can Tiny's own copy be cut short.
    fn part(&self) -> PathBuf {
        self.stage.with_extension("part")
    }

    /// Prepare the new version. Adds the directories it had to create to `made`.
    pub fn stage(&self, blobs: &Path, made: &mut Vec<PathBuf>) -> Result<()> {
        let Some(version) = &self.to else {
            return Ok(());
        };
        let dir = self.path.parent().unwrap();
        let missing = dir.ancestors().take_while(|d| !d.exists());
        let missing = missing.map(Path::to_owned).collect::<Vec<_>>();
        made.extend(missing.into_iter().rev());
        fs::create_dir_all(dir)?;
        let bytes = fs::read(blobs.join(&version.blob))?;
        store::publish_via(&self.part(), &self.stage, bytes, Some(version.mode))
    }

    fn check(&self, blobs: &Path) -> Result<bool> {
        matches_file(&self.path, blobs, self.from.as_ref())
    }

    /// Whether the file that was swapped out is the old version.
    fn intact(&self, blobs: &Path) -> bool {
        fs::symlink_metadata(&self.stage).is_err()
            || matches_file(&self.stage, blobs, self.from.as_ref()).unwrap_or(false)
    }

    /// Put the new version in place, or change nothing and return false if the
    /// file no longer holds the old one. The file may have changed since it was
    /// checked.
    pub fn swap(&mut self, blobs: &Path) -> Result<bool> {
        use std::io::ErrorKind::{AlreadyExists, NotFound};
        let swap = self.from.is_some() && self.to.is_some();
        let (a, b) = if self.to.is_some() {
            (&self.stage, &self.path)
        } else {
            (&self.path, &self.stage)
        };
        match store::rename_keeping(a, b, swap) {
            Ok(true) => {}
            // Some filesystems cannot swap. An edit saved since the check is
            // lost there.
            Ok(false) if self.to.is_some() => fs::rename(a, b)?,
            Ok(false) => fs::remove_file(a)?,
            Err(e) if matches!(e.kind(), AlreadyExists | NotFound) => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        self.done = true;
        if self.intact(blobs) {
            return Ok(true);
        }
        store::rename_keeping(b, a, swap)?;
        self.done = false;
        Ok(false)
    }

    // A directory that is gone or cannot be read cannot be synced.
    fn sync(&self) -> Result<()> {
        if let Ok(dir) = fs::File::open(self.path.parent().unwrap()) {
            dir.sync_all()?;
        }
        Ok(())
    }

    /// Delete this job's copies. Anything else under their names belongs to
    /// the user. It can be an edit that was swapped out just before a crash.
    pub fn clear(&self, blobs: &Path) -> Result<()> {
        for copy in [self.stage.clone(), self.part()] {
            let Ok(meta) = fs::symlink_metadata(&copy) else {
                continue;
            };
            let mut ours = false;
            for version in [&self.from, &self.to].into_iter().flatten() {
                ours |= if copy == self.stage {
                    matches_file(&copy, blobs, Some(version))?
                } else {
                    meta.is_file()
                        && fs::read(blobs.join(&version.blob))?.starts_with(&fs::read(&copy)?)
                };
            }
            ensure!(
                ours,
                "{} is not Tiny's copy and may be your edit of {}. \
                 Move it, then run the command again",
                copy.display(),
                self.path.display()
            );
            fs::remove_file(copy)?;
        }
        Ok(())
    }
}

// Preflight the whole set. An interrupted job may hold either version of each file.
pub fn plan(cfg: &Config, dir: &Path, reverse: bool, interrupted: bool) -> Result<Vec<Edit>> {
    let changes: Vec<Change> = serde_json::from_slice(&fs::read(dir.join("files.json"))?)?;
    let id = dir.file_name().unwrap().display();
    let blobs = dir.join("blobs");
    let mut edits = Vec::new();
    for (index, change) in changes.into_iter().enumerate() {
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
        let edit = Edit {
            pending: !(interrupted && matches_file(&path, &blobs, to.as_ref())?),
            stage: path.with_file_name(format!(".stage-{id}-{index}")),
            path,
            from,
            to,
            done: false,
        };
        ensure!(!edit.pending || edit.check(&blobs)?, edit.conflict());
        edits.push(edit);
    }
    Ok(edits)
}

/// Whether an interrupted job can still be finished or undone, or what stops
/// it. Both directions accept the same files.
pub fn resolvable(cfg: &Config, dir: &Path) -> Result<()> {
    plan(cfg, dir, false, true).map(drop)
}

/// Replace every file or none. `partway(true)` must save that the job is
/// partway before the first change, `partway(false)` that it is as before.
pub fn apply(
    cfg: &Config,
    dir: &Path,
    reverse: bool,
    interrupted: bool,
    mut partway: impl FnMut(bool) -> Result<()>,
) -> Result<()> {
    let mut edits = plan(cfg, dir, reverse, interrupted)?;
    let blobs = dir.join("blobs");
    for edit in &edits {
        edit.clear(&blobs)?;
    }
    edits.retain(|edit| edit.pending);
    let mut made = Vec::new();
    let result = (|| -> Result<()> {
        // Each atomic replacement leaves exactly one of the two known versions
        // for recovery. Staged copies exist only while the job is partway.
        partway(true)?;
        // Writing is slow. Do all of it before the first replacement, then
        // look for edits saved meanwhile.
        for edit in &edits {
            edit.stage(&blobs, &mut made)?;
        }
        for edit in &edits {
            ensure!(edit.check(&blobs)?, edit.conflict());
        }
        for edit in &mut edits {
            ensure!(edit.check(&blobs)? && edit.swap(&blobs)?, edit.conflict());
        }
        for edit in &edits {
            // A program that had the old file open may have written to it.
            ensure!(edit.intact(&blobs), edit.conflict());
            edit.clear(&blobs)?;
        }
        edits.iter().try_for_each(Edit::sync)
    })();
    let Err(error) = result else {
        return Ok(());
    };
    undo(&mut edits, &blobs, made)
        .and_then(|()| partway(false))
        .map_err(|undo| {
            anyhow!(
                "{error:#}. Undoing that failed too, so the job may have stopped partway: {undo:#}"
            )
        })?;
    Err(error)
}

/// Restore every file that was replaced and delete the staged copies. Goes on
/// after a failure and returns the first one.
pub fn undo(edits: &mut [Edit], blobs: &Path, mut made: Vec<PathBuf>) -> Result<()> {
    let mut result = Ok(());
    for edit in edits.iter_mut().rev().filter(|edit| edit.done) {
        std::mem::swap(&mut edit.from, &mut edit.to);
        let staged = if fs::symlink_metadata(&edit.stage).is_ok() {
            Ok(())
        } else {
            edit.stage(blobs, &mut made)
        };
        // A file that changed again after it was replaced stays as it is.
        let restored = staged.and_then(|()| Ok(edit.check(blobs)? && edit.swap(blobs)?));
        result = result.and(restored.map(drop));
    }
    for edit in &*edits {
        result = result.and(edit.clear(blobs)).and(edit.sync());
    }
    for dir in made.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
    result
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
