//! Transitions for tests/formal/Jobs.tla.
//!
//! Every combination of two job records and the files they share is written to
//! disk, then applied or reverted by the real command. Set TNY_JOBS_TLA to a
//! path to write the accepted edits as the TLA+ module RustJobs.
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
        // Each job left an unfinished copy when it stopped.
        for id in [1, 2] {
            fs::write(self.copy(id), "").unwrap();
        }
    }

    fn copy(&self, id: usize) -> std::path::PathBuf {
        self.cfg.cwd.join(format!(".stage-{id}-0"))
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
    let mut steps = Vec::new();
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
                    let other = if id == "1" { 2 } else { 1 };
                    assert!(
                        fixture.copy(other).exists(),
                        "{command} {id} took another's copy"
                    );
                    let own = fixture.copy(3 - other);
                    assert_eq!(own.exists(), !accepted, "{command} {id} and its copy");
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
    if let Ok(path) = std::env::var("TNY_JOBS_TLA") {
        let text = format!(
            "---- MODULE RustJobs ----\nStep(b, s, j, r) == CASE\n   {}\n[] OTHER -> <<>>\n====\n",
            steps.join("\n[] ")
        );
        fs::write(path, text).unwrap();
    }
}
