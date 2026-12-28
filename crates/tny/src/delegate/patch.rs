// Each attempt has its own Git database and index. Never touch the caller's
// index or run a reset in their checkout, including on failure or retry.
use crate::{config::Config, host::Host};
use anyhow::{Context, Result, bail, ensure};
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
    let tree = write_tree(work).await?;
    run(git(work).args(["checkout-index", "-a"])).await?;
    commit(work).await?;
    Ok(tree)
}

async fn write_tree(work: &Path) -> Result<String> {
    Ok(String::from_utf8(run(git(work).arg("write-tree")).await?)?
        .trim()
        .to_owned())
}

async fn commit(work: &Path) -> Result<()> {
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
    Ok(())
}

// Each probe and worker gets a clean index and working directory. Use the
// private snapshot as an object store, never the user's Git database.
pub(super) async fn fork(repo: &Path, tree: &str, dest: &Path) -> Result<()> {
    run(git(repo)
        .args(["clone", "-q", "--shared", "--no-checkout", "--", "."])
        .arg(dest))
    .await?;
    run(git(dest).args(["read-tree", "--reset", "-u", tree])).await?;
    commit(dest).await
}

// Capture only worktree bytes. In particular, disregard a worker's HEAD,
// index, local Git configuration, and any commits made while editing.
pub(super) async fn freeze(repo: &Path, parent: &str, candidate: &Path) -> Result<String> {
    run(git(repo).args(["read-tree", parent])).await?;
    // Test runs can leave interpreter caches even in projects without a
    // .gitignore. Ignore new bytecode before measuring the proposal, while
    // keeping changes to any files already present in the parent index.
    fs::create_dir_all(repo.join(".git/info"))?;
    fs::write(repo.join(".git/info/exclude"), "**/__pycache__/*.pyc\n")?;
    run(git(repo)
        .current_dir(candidate)
        .arg("--git-dir")
        .arg(repo.join(".git"))
        .arg("--work-tree")
        .arg(candidate)
        .args(["add", "-A", "--", "."]))
    .await?;
    write_tree(repo).await
}

// Test a counterfactual after a regression: keep the new work on other paths
// but restore every path that contributed to the best tree. Operate entirely
// on the host's private index, including for deletions and mode changes.
pub(super) async fn recombine(
    repo: &Path,
    base: &str,
    best: &str,
    proposal: &str,
) -> Result<Option<String>> {
    let paths = run(git(repo).args([
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        base,
        best,
        "--",
    ]))
    .await?;
    if paths.is_empty() {
        return Ok(None);
    }
    let list = repo.join(".git/restore-paths");
    fs::write(&list, paths)?;
    run(git(repo).args(["read-tree", proposal])).await?;
    run(git(repo).args([
        "--literal-pathspecs",
        "reset",
        "-q",
        "--pathspec-from-file=.git/restore-paths",
        "--pathspec-file-nul",
        best,
    ]))
    .await?;
    let tree = write_tree(repo).await?;
    Ok((tree != best && tree != proposal).then_some(tree))
}

// Keep both versions of each changed file. A patch alone cannot recover a
// multi-file apply interrupted between two writes.
#[derive(Serialize, Deserialize)]
struct Version {
    blob: String,
    mode: u32,
}

impl Version {
    fn read(&self, blobs: &Path) -> Result<Vec<u8>> {
        let blob = blobs.join(&self.blob);
        fs::read(&blob).with_context(|| format!("read {}", blob.display()))
    }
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
    let candidate = write_tree(work).await?;
    publish_tree(cwd, work, tree, &candidate, dir).await
}

pub(super) async fn publish_tree(
    cwd: &Path,
    work: &Path,
    tree: &str,
    candidate: &str,
    dir: &Path,
) -> Result<bool> {
    let raw = run(git(work).args([
        "diff",
        "--no-renames",
        "--raw",
        "--no-abbrev",
        "-z",
        tree,
        candidate,
        "--",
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
        let permissions = if *old == "000000" && !work.join(&path).try_exists()? {
            // A verified proposal lives in the object store only.
            0o600
        } else if *old == "000000" {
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
        "--binary",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        tree,
        candidate,
        "--",
    ]))
    .await?;
    store::publish(&dir.join("changes.patch"), bytes)?;
    store::publish(&dir.join("files.json"), serde_json::to_vec(&changes)?)?;
    Ok(!changes.is_empty())
}

// An append or chmod can share the previous write's filesystem timestamp.
fn stamp(meta: &fs::Metadata) -> [i64; 7] {
    [
        meta.ino().cast_signed(),
        meta.len().cast_signed(),
        i64::from(meta.mode()),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ]
}

/// Whether an error says that there is nothing at a path.
pub fn missing(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    matches!(error.kind(), NotFound | NotADirectory)
}

/// Whether a file could not be looked at. It may still be fine, so this is no
/// conflict.
pub fn unreadable(error: &anyhow::Error) -> bool {
    let cause = error.root_cause().downcast_ref();
    cause.is_some_and(|e| !missing(e))
}

/// How to clear the first file that keeps a partway job from being finished or
/// undone. The saved copies are whole files, unlike the diff. Fails if that
/// file cannot be read, because it may not be in the way.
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
        if !below().any(Path::is_symlink) {
            match matches_file(&path, &blobs, &[before.as_ref(), after.as_ref()]) {
                Ok(true) => continue,
                Err(e) if unreadable(&e) => return Err(e),
                _ => {}
            }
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

/// Nothing there is None. Any other failure says nothing about the file.
fn stat(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        meta => meta
            .map(Some)
            .with_context(|| format!("read {}", path.display())),
    }
}

/// Whether `accept` takes what a file holds. It gets a single read, and the last
/// look comes after it, because an edit can land while a large file is read or
/// compared.
fn judge(path: &Path, accept: impl FnOnce(u32, &[u8]) -> Result<bool>) -> Result<bool> {
    let Some(meta) = stat(path)?.filter(fs::Metadata::is_file) else {
        return Ok(false);
    };
    let accepted = fs::read(path)
        .with_context(|| format!("read {}", path.display()))
        .and_then(|found| accept(meta.permissions().mode() & 0o777, &found));
    if stat(path)?.is_none_or(|now| stamp(&now) != stamp(&meta)) {
        return Ok(false);
    }
    accepted
}

/// Whether a file holds one of these versions. None is no file.
fn matches_file(path: &Path, blobs: &Path, versions: &[Option<&Version>]) -> Result<bool> {
    if stat(path)?.is_none() {
        return Ok(versions.iter().any(Option::is_none));
    }
    judge(path, |mode, found| {
        for version in versions.iter().flatten() {
            if version.mode == mode && version.read(blobs)? == found {
                return Ok(true);
            }
        }
        Ok(false)
    })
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
    // The new version was put in place, and the stage has what came out.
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
        let mut missing = Vec::new();
        for dir in dir.ancestors() {
            if stat(dir)?.is_some() {
                break;
            }
            missing.push(dir.to_owned());
        }
        made.extend(missing.into_iter().rev());
        fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
        let bytes = version.read(blobs)?;
        store::publish_via(&self.part(), &self.stage, bytes, Some(version.mode))
    }

    fn check(&self, blobs: &Path) -> Result<bool> {
        matches_file(&self.path, blobs, &[self.from.as_ref()])
    }

    /// Put the new version in place. Returns false if the file did not hold the
    /// old one, which can have changed since it was checked. If that shows only
    /// in what came out, `done` is set and `put_back` has to follow.
    pub fn swap(&mut self, blobs: &Path) -> Result<bool> {
        use std::io::ErrorKind::{AlreadyExists, NotFound};
        let (a, b) = if self.to.is_some() {
            (&self.stage, &self.path)
        } else {
            (&self.path, &self.stage)
        };
        let both = self.from.is_some() && self.to.is_some();
        let kept = match store::rename_keeping(a, b, both) {
            // Some filesystems cannot swap. An edit saved since the check is
            // lost there.
            Ok(false) if self.to.is_some() => fs::rename(a, b).map(|()| false),
            Ok(false) => fs::remove_file(a).map(|()| false),
            kept => kept,
        };
        let kept = match kept {
            Err(e) if matches!(e.kind(), AlreadyExists | NotFound) => return Ok(false),
            kept => kept.with_context(|| self.path.display().to_string())?,
        };
        self.done = true;
        Ok(!kept || matches_file(&self.stage, blobs, &[self.from.as_ref()])?)
    }

    /// Restore the old version if the new one is still in place, and delete the
    /// copies. A save by the user stays in place, and any other text of the user
    /// gets a name of its own, as `notes` says. If two saves land around the swap
    /// here, the earlier one stays in place.
    pub fn put_back(
        &mut self,
        blobs: &Path,
        made: &mut Vec<PathBuf>,
        notes: &mut Vec<String>,
    ) -> Result<()> {
        let path = self.path.display().to_string();
        if std::mem::take(&mut self.done) {
            std::mem::swap(&mut self.from, &mut self.to);
            if stat(&self.stage)?.is_none() {
                self.stage(blobs, made)?;
            }
            if !(self.check(blobs)? && self.swap(blobs)?) {
                if self.done {
                    // A save landed after the check. It goes in place again.
                    std::mem::swap(&mut self.from, &mut self.to);
                    self.swap(blobs)?;
                }
                notes.push(format!(
                    "You changed {path} after it was replaced, so it keeps your \
                     change and may include the job's changes"
                ));
            }
        }
        while let Some(copy) = self.clear(blobs)? {
            let id = tny_kernel::journal::id()?;
            let saved = self.path.with_added_extension(format!("saved-{id}"));
            fs::rename(&copy, &saved).with_context(|| copy.display().to_string())?;
            notes.push(format!(
                "Another edit of {path} is now in {}",
                saved.display()
            ));
        }
        self.sync()
    }

    // A directory that is gone or cannot be read cannot be synced.
    fn sync(&self) -> Result<()> {
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        let dir = self.path.parent().unwrap();
        match fs::File::open(dir) {
            Err(e) if matches!(e.kind(), NotFound | PermissionDenied) => Ok(()),
            file => file
                .and_then(|file| file.sync_all())
                .with_context(|| format!("sync {}", dir.display())),
        }
    }

    /// Delete this job's copies. Anything else under their names belongs to the
    /// user, like an edit that was swapped out. Stops there and returns it.
    pub fn clear(&self, blobs: &Path) -> Result<Option<PathBuf>> {
        let versions = [self.from.as_ref(), self.to.as_ref()];
        for copy in [self.stage.clone(), self.part()] {
            if stat(&copy)?.is_none() {
                continue;
            }
            let ours = if copy == self.stage {
                matches_file(&copy, blobs, &versions)?
            } else {
                judge(&copy, |_, found| {
                    for version in versions.into_iter().flatten() {
                        if version.read(blobs)?.starts_with(found) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })?
            };
            if !ours {
                return Ok(Some(copy));
            }
            fs::remove_file(&copy).with_context(|| copy.display().to_string())?;
        }
        Ok(None)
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
                stat(&path)?.is_none_or(|meta| !meta.is_symlink()),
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
            pending: !(interrupted && matches_file(&path, &blobs, &[to.as_ref()])?),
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
        if let Some(copy) = edit.clear(&blobs)? {
            bail!(
                "{} is not Tiny's copy and may be your edit of {}. \
                 Move it, then run the command again",
                copy.display(),
                edit.path.display()
            );
        }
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
            ensure!(edit.clear(&blobs)?.is_none(), edit.conflict());
        }
        edits.iter().try_for_each(Edit::sync)
    })();
    let Err(error) = result else {
        return Ok(());
    };
    let mut message = vec![format!("{error:#}")];
    let undone = undo(&mut edits, &blobs, made, &mut message);
    if let Err(error) = undone.and_then(|()| partway(false)) {
        message.push(format!(
            "Undoing that failed too, so the job may have stopped partway: {error:#}"
        ));
    }
    bail!(message.join(". "))
}

/// Put every file back. Goes on after a failure and returns the first one.
pub fn undo(
    edits: &mut [Edit],
    blobs: &Path,
    mut made: Vec<PathBuf>,
    notes: &mut Vec<String>,
) -> Result<()> {
    let mut result = Ok(());
    for edit in edits.iter_mut().rev() {
        result = result.and(edit.put_back(blobs, &mut made, notes));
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
