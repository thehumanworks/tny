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
        // The copy is the job's again, or this fails.
        edit.clear(blobs).unwrap();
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
                    let mode = fs::metadata(&path).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o755);
                    edit.clear(&blobs).unwrap();
                }
            }
            for code in 0..(1 << count) * 4 * 3 {
                let done = (0..count)
                    .filter(|i| code >> i & 1 == 1)
                    .collect::<Vec<_>>();
                let rest = code >> count;
                let files = [rest % 4, [0, 1, 3][rest / 4]];
                // The old file may still be in its copy or already deleted.
                let results = [false, true].map(|cleared| {
                    let mut edits = plan();
                    for &i in &done {
                        edits[i].stage(&blobs, &mut Vec::new()).unwrap();
                        assert!(edits[i].swap(&blobs).unwrap());
                        if cleared {
                            edits[i].clear(&blobs).unwrap();
                        }
                    }
                    fixture.put_all(files);
                    patch::undo(&mut edits, &blobs, Vec::new()).unwrap();
                    NAMES.map(|name| get(&fixture.cfg.cwd.join(name)))
                });
                assert_eq!(results[0], results[1]);
                let ([a, b], [x, y]) = (files, results[0]);
                let done = done.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>();
                undos.push(format!(
                    "{when} /\\ d = {{{}}} /\\ s = <<{a},{b}>> -> <<{x},{y}>>",
                    done.join(",")
                ));
            }
        }
    }
    if let Ok(path) = std::env::var("TNY_JOBS_TLA") {
        let mut text = String::from("---- MODULE RustJobs ----\n");
        for (name, cases) in [
            ("Step(b, s, j, r)", steps),
            ("Swapped(b, j, r, f, v)", swaps),
            ("Restored(b, j, r, d, s)", undos),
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
    edits[1].clear(&blobs).unwrap();
    fs::remove_file(blobs.join("1")).unwrap();
    assert!(patch::undo(&mut edits, &blobs, Vec::new()).is_err());
    assert_eq!(get(&fixture.cfg.cwd.join(NAMES[0])), 1);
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
}
