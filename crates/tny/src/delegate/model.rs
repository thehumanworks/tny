//! Transitions for tests/formal/Jobs.tla.
//!
//! Every combination of two job records and the files they share is written to
//! disk, then applied or reverted by the real command. The steps that replace
//! one file and put files back also run on their own, with an edit by the user
//! in between. Set TNY_JOBS_TLA to a path to write the results as the TLA+
//! module RustJobs.
use super::*;
use crate::config::Args;
use clap::Parser;
use std::os::unix::fs::PermissionsExt;

const STATES: [&str; 4] = ["Done", "Applying", "Applied", "Reverting"];
// A file holds the original, a job's version or the user's edit, which is 3.
// The second file starts absent.
const NAMES: [&str; 2] = ["first", "second"];

fn put(path: &Path, value: usize, original: bool) {
    if value == 0 && !original {
        let _ = fs::remove_file(path);
    } else {
        fs::write(path, value.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }
}

fn get(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |s| s.parse().unwrap())
}

struct Fixture {
    home: std::path::PathBuf,
    cfg: Config,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

impl Fixture {
    // The second job starts from the original files or from the first job's.
    fn new(chained: bool) -> Self {
        let home = std::env::temp_dir().join(format!("tny-jobs-{}", journal::id().unwrap()));
        let project = home.join("project");
        fs::create_dir_all(&project).unwrap();
        let options = "tny --provider local --base-url http://localhost/v1 --model test --cwd";
        let args = options.split(' ').map(Into::into);
        let args = Args::parse_from(args.chain([project.into_os_string()]));
        let cfg = Config::new(&args, home.clone()).unwrap();
        let fixture = Self { home, cfg };
        let version = |n: usize| json!({"blob":n.to_string(),"mode":0o644});
        let base = usize::from(chained);
        for (id, changes) in [
            (
                1,
                json!([
                    {"path":NAMES[0],"before":version(0),"after":version(1)},
                    {"path":NAMES[1],"before":null,"after":version(1)},
                ]),
            ),
            (
                2,
                json!([{"path":NAMES[0],"before":version(base),"after":version(2)}]),
            ),
        ] {
            let dir = fixture.job(id);
            fs::create_dir_all(dir.join("blobs")).unwrap();
            fs::write(dir.join("files.json"), changes.to_string()).unwrap();
            for n in 0..3 {
                put(&dir.join("blobs").join(n.to_string()), n, true);
            }
        }
        fixture
    }

    fn job(&self, id: usize) -> std::path::PathBuf {
        control::workspace_dir(&self.cfg)
            .join("jobs")
            .join(id.to_string())
    }

    fn load(&self, files: [usize; 2], states: [&str; 2]) {
        for (i, name) in NAMES.iter().enumerate() {
            put(&self.cfg.cwd.join(name), files[i], i == 0);
            let record = json!({"id":(i + 1).to_string(),"agent":"test","source":"","task":"",
                "attempt":1,"state":states[i].to_lowercase(),"result":"","changes":true});
            fs::write(self.job(i + 1).join("job.json"), record.to_string()).unwrap();
        }
        // Each job left a complete and an unfinished copy when it stopped.
        for id in [1, 2] {
            let [copy, part] = self.copies(id);
            put(&copy, id, true);
            fs::write(part, "").unwrap();
        }
    }

    fn copies(&self, id: usize) -> [std::path::PathBuf; 2] {
        ["", ".part"].map(|end| self.cfg.cwd.join(format!(".stage-{id}-0{end}")))
    }

    fn put_all(&self, files: [usize; 2]) {
        for (i, name) in NAMES.iter().enumerate() {
            put(&self.cfg.cwd.join(name), files[i], i == 0);
        }
    }

    /// The files with an edit that was saved under a name of its own.
    fn take_saved(&self) -> Vec<usize> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.cfg.cwd).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if let Some((name, _)) = name.split_once(".saved-") {
                assert_eq!(get(&path), 4);
                found.push(NAMES.iter().position(|n| *n == name).unwrap());
                fs::remove_file(&path).unwrap();
            }
        }
        found.sort_unstable();
        found
    }

    /// The edits of one job, whose files are ready to be replaced.
    fn plan(&self, id: usize, reverse: bool, chained: bool) -> Vec<patch::Edit> {
        let first = match (id, reverse) {
            (_, true) => id,
            (1, false) => 0,
            (_, false) => usize::from(chained),
        };
        self.put_all([first, usize::from(id == 1 && reverse)]);
        patch::plan(&self.cfg, &self.job(id), reverse, false).unwrap()
    }

    /// Replaces file `i` just after the user changed it to `value`.
    fn swap(&self, edit: &mut patch::Edit, blobs: &Path, i: usize, value: usize) -> String {
        let path = self.cfg.cwd.join(NAMES[i]);
        edit.stage(blobs, &mut Vec::new()).unwrap();
        put(&path, value, i == 0);
        let swapped = edit.swap(blobs).unwrap();
        if !swapped {
            let mut notes = Vec::new();
            edit.put_back(blobs, &mut Vec::new(), &mut notes).unwrap();
            assert!(notes.is_empty(), "{notes:?}");
        }
        // Only a copy of the job is left.
        assert!(edit.clear(blobs).unwrap().is_none());
        let swapped = swapped.to_string().to_uppercase();
        format!("<<{},{swapped}>>", get(&path))
    }

    fn record(&self) -> String {
        let files = NAMES.map(|name| get(&self.cfg.cwd.join(name)));
        let states = [1, 2].map(|id| {
            let state = json!(Job::read(&self.job(id)).unwrap().state);
            STATES
                .into_iter()
                .find(|s| state == s.to_lowercase())
                .unwrap()
        });
        tuple(files, states)
    }
}

fn tuple(files: [usize; 2], states: [&str; 2]) -> String {
    let [a, b] = files;
    let [s, t] = states;
    format!("<<<<{a},{b}>>,<<\"{s}\",\"{t}\">>>>")
}

#[test]
fn job_transitions() {
    let [mut steps, mut swaps, mut undos] = [const { Vec::new() }; 3];
    for (base, chained) in [("Same", false), ("Chain", true)] {
        let fixture = Fixture::new(chained);
        for code in 0..4 * 3 * STATES.len() * STATES.len() {
            let files = [code % 4, [0, 1, 3][code / 4 % 3]];
            let states = [STATES[code / 12 % 4], STATES[code / 48]];
            let from = tuple(files, states);
            for id in ["1", "2"] {
                for (command, reverse) in [("apply", "FALSE"), ("revert", "TRUE")] {
                    fixture.load(files, states);
                    let accepted = jobs(&fixture.cfg, &[command, id]).is_ok();
                    let to = fixture.record();
                    for owner in [1, 2] {
                        let kept = !accepted || id != owner.to_string();
                        for copy in fixture.copies(owner) {
                            assert_eq!(copy.exists(), kept, "{command} {id}: {copy:?}");
                        }
                    }
                    if accepted {
                        steps.push(format!(
                            "b = \"{base}\" /\\ s = {from} /\\ j = {id} /\\ r = {reverse} -> {to}"
                        ));
                    } else {
                        assert_eq!(from, to, "{command} {id} was refused after a change");
                    }
                }
            }
        }
    }
    for (base, chained) in [("Same", false), ("Chain", true)] {
        let fixture = Fixture::new(chained);
        for (id, reverse) in [(1, false), (1, true), (2, false), (2, true)] {
            let blobs = fixture.job(id).join("blobs");
            let when = format!(
                "b = \"{base}\" /\\ j = {id} /\\ r = {}",
                reverse.to_string().to_uppercase()
            );
            let plan = || fixture.plan(id, reverse, chained);
            let count = plan().len();
            for (i, name) in NAMES.iter().enumerate().take(count) {
                for value in [0, 1, 2, 3] {
                    let result = fixture.swap(&mut plan()[i], &blobs, i, value);
                    let f = i + 1;
                    swaps.push(format!("{when} /\\ f = {f} /\\ v = {value} -> {result}"));
                }
                // Changing only the mode is an edit too.
                let mut edit = plan().remove(i);
                let path = fixture.cfg.cwd.join(name);
                if path.exists() {
                    edit.stage(&blobs, &mut Vec::new()).unwrap();
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
                    assert!(!edit.swap(&blobs).unwrap());
                    edit.put_back(&blobs, &mut Vec::new(), &mut Vec::new())
                        .unwrap();
                    let mode = fs::metadata(&path).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o755);
                    assert!(edit.clear(&blobs).unwrap().is_none());
                }
            }
            // An old file that was swapped out can get a late write, here 4.
            for code in 0..(1 << count) * (1 << count) * 4 * 3 {
                let set = |bits: usize| (0..count).filter(move |i| bits >> i & 1 == 1);
                let done = set(code).collect::<Vec<_>>();
                let late = set(code >> count).collect::<Vec<_>>();
                let rest = code >> (2 * count);
                let files = [rest % 4, [0, 1, 3][rest / 4]];
                let copy = |i| fixture.cfg.cwd.join(format!(".stage-{id}-{i}"));
                // There is no old file to write to if the job made this one.
                plan();
                let had = |i: &usize| fixture.cfg.cwd.join(NAMES[*i]).exists();
                if !late.iter().all(|i| done.contains(i) && had(i)) {
                    continue;
                }
                // The old file may still be in its copy or already deleted.
                let results = [false, true].map(|cleared| {
                    let mut edits = plan();
                    let mut changed = Vec::new();
                    for &i in &done {
                        edits[i].stage(&blobs, &mut Vec::new()).unwrap();
                        assert!(edits[i].swap(&blobs).unwrap());
                        if files[i] != get(&fixture.cfg.cwd.join(NAMES[i])) {
                            changed.push(i);
                        }
                        if late.contains(&i) {
                            fs::write(copy(i), "4").unwrap();
                        } else if cleared {
                            assert!(edits[i].clear(&blobs).unwrap().is_none());
                        }
                    }
                    fixture.put_all(files);
                    let mut notes = Vec::new();
                    patch::undo(&mut edits, &blobs, Vec::new(), &mut notes).unwrap();
                    assert!((0..count).all(|i| !copy(i).exists()));
                    // The message names every file that did not come back.
                    for (i, name) in NAMES.iter().enumerate().take(count) {
                        let path = fixture.cfg.cwd.join(name).display().to_string();
                        let named = notes.iter().any(|note| note.contains(&path));
                        assert_eq!(named, changed.contains(&i), "{notes:?}");
                    }
                    let saved = fixture.take_saved();
                    (NAMES.map(|name| get(&fixture.cfg.cwd.join(name))), saved)
                });
                assert_eq!(results[0], results[1]);
                let ([a, b], ([x, y], saved)) = (files, &results[0]);
                let [done, late, saved] = [&done, &late, saved].map(|set| {
                    let set = set.iter().map(|i| (i + 1).to_string());
                    set.collect::<Vec<_>>().join(",")
                });
                undos.push(format!(
                    "{when} /\\ d = {{{done}}} /\\ l = {{{late}}} /\\ s = <<{a},{b}>> \
                     -> <<<<{x},{y}>>,{{{saved}}}>>"
                ));
            }
        }
    }
    if let Ok(path) = std::env::var("TNY_JOBS_TLA") {
        let mut text = String::from("---- MODULE RustJobs ----\n");
        for (name, cases) in [
            ("Step(b, s, j, r)", steps),
            ("Swapped(b, j, r, f, v)", swaps),
            ("Restored(b, j, r, d, l, s)", undos),
        ] {
            let cases = cases.join("\n[] ");
            text += &format!("{name} == CASE\n   {cases}\n[] OTHER -> <<>>\n");
        }
        fs::write(path, text + "====\n").unwrap();
    }
}

#[test]
fn undo_goes_on_after_a_failure() {
    let fixture = Fixture::new(false);
    let blobs = fixture.job(1).join("blobs");
    let mut edits = fixture.plan(1, true, false);
    for edit in &mut edits {
        edit.stage(&blobs, &mut Vec::new()).unwrap();
        assert!(edit.swap(&blobs).unwrap());
    }
    // The second file can only come back from its blob, and it goes first.
    assert!(edits[1].clear(&blobs).unwrap().is_none());
    fs::remove_file(blobs.join("1")).unwrap();
    assert!(patch::undo(&mut edits, &blobs, Vec::new(), &mut Vec::new()).is_err());
    assert_eq!(get(&fixture.cfg.cwd.join(NAMES[0])), 1);
}

#[test]
fn a_copy_that_cannot_be_seen_is_not_gone() {
    let fixture = Fixture::new(false);
    let blobs = fixture.job(1).join("blobs");
    let mut edit = fixture.plan(1, false, false).remove(0);
    edit.stage(&blobs, &mut Vec::new()).unwrap();
    assert!(edit.swap(&blobs).unwrap());
    // A link to itself stops every user, unlike permissions.
    let (project, away) = (&fixture.cfg.cwd, fixture.home.join("away"));
    fs::rename(project, &away).unwrap();
    std::os::unix::fs::symlink(project, project).unwrap();
    assert!(edit.clear(&blobs).is_err());
    fs::remove_file(project).unwrap();
    fs::rename(&away, project).unwrap();
    assert!(fixture.copies(1)[0].exists());
}

#[test]
fn an_edit_during_the_last_look_is_kept() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt, sync::atomic};
    let mut edited = 0;
    // The saved version is a pipe, so reading it waits until the edit is made.
    for blob in ["0", "1"] {
        let fixture = Fixture::new(false);
        let blobs = fixture.job(1).join("blobs");
        let mut edit = fixture.plan(1, false, false).remove(0);
        edit.stage(&blobs, &mut Vec::new()).unwrap();
        assert!(edit.swap(&blobs).unwrap());
        let (copy, pipe) = (&fixture.copies(1)[0], &blobs.join(blob));
        let mut late = fs::OpenOptions::new().append(true).open(copy).unwrap();
        fs::remove_file(pipe).unwrap();
        let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the path is a valid C string for the length of the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let ended = atomic::AtomicBool::new(false);
        let kept = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                let mut pipe = fs::OpenOptions::new().write(true).open(pipe).unwrap();
                if ended.load(atomic::Ordering::SeqCst) {
                    return false;
                }
                late.write_all(b"mine").unwrap();
                pipe.write_all(blob.as_bytes()).unwrap();
                true
            });
            let kept = edit.clear(&blobs).unwrap().is_some();
            ended.store(true, atomic::Ordering::SeqCst);
            // Release the writer if nothing had to read this version.
            let _reader = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(pipe);
            let written = writer.join().unwrap();
            edited += usize::from(written);
            kept || !written
        });
        assert!(kept, "deleted an edit made while version {blob} was read");
    }
    assert!(edited > 0);
}

#[test]
fn a_failed_read_is_not_a_conflict() {
    let fixture = Fixture::new(false);
    let start = ([0, 0], ["Applying", "Done"]);
    fixture.load(start.0, start.1);
    // Reading a directory fails for every user, unlike a file without
    // permissions.
    let blob = fixture.job(1).join("blobs/0");
    fs::remove_file(&blob).unwrap();
    fs::create_dir(&blob).unwrap();
    let Err(error) = jobs(&fixture.cfg, &["apply", "2"]) else {
        panic!("the first job can no longer be finished");
    };
    assert!(
        format!("{error:#}").contains("cannot check job 1"),
        "{error:#}"
    );
    assert_eq!(fixture.record(), tuple(start.0, start.1));
    // Nor is the file in the way, so nothing says to replace it.
    let Err(error) = jobs(&fixture.cfg, &["remove", "1"]) else {
        panic!("removed a job that stopped partway");
    };
    let text = format!("{error:#}");
    assert!(
        text.contains("blobs/0: ") && text.contains(". Fix that. Then"),
        "{text}"
    );
}

#[test]
fn a_record_that_cannot_be_read_is_not_gone() {
    let fixture = Fixture::new(false);
    let start = ([0, 0], ["Applying", "Done"]);
    let [record, away] = ["job.json", "away"].map(|name| fixture.job(1).join(name));
    for (action, state) in [("apply", "Done"), ("remove", "Applied")] {
        fixture.load(start.0, [start.1[0], state]);
        fs::rename(&record, &away).unwrap();
        std::os::unix::fs::symlink(&record, &record).unwrap();
        let refused = jobs(&fixture.cfg, &[action, "2"]);
        // A list only informs, so it goes on and shows that job as unreadable.
        let list = jobs(&fixture.cfg, &["list"]).unwrap();
        let mut list: Vec<Value> = serde_json::from_str(&list.text).unwrap();
        list.sort_by_key(|job| job["id"].to_string());
        assert_eq!(list[0], json!({"id":"1","state":"unreadable"}));
        assert_eq!((&list[1]["id"], list.len()), (&json!("2"), 2));
        fs::remove_file(&record).unwrap();
        fs::rename(&away, &record).unwrap();
        let Err(error) = refused else {
            panic!("{action} did not notice the first job");
        };
        assert!(format!("{error:#}").contains("job.json"), "{error:#}");
        assert_eq!(fixture.record(), tuple(start.0, [start.1[0], state]));
    }
    // A job that is still being created or deleted has no record.
    fixture.load(start.0, start.1);
    fs::remove_file(&record).unwrap();
    assert!(jobs(&fixture.cfg, &["apply", "2"]).is_ok());
}
