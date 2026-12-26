//! What finished and interrupted environments left in the data directory. Only directories whose
//! whole content is known to come from this host are ever removed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::model::{DefinitionKind, Job, JobStatus, definition_kind};
use tenkacloud_core::{fail, js};
use tenkacloud_files::{io_fault, lstat, owned, private_directory};

use crate::pattern;
use crate::policy::assert_compose_policy;
use crate::runtime_directory::{
    OWNER_FILE, SECRET_FILE, owner, project_name, remove_runtime_files,
};
use crate::writable::{COPIES, are_own};

static SEED: LazyLock<Regex> = LazyLock::new(|| pattern(r"\A[0-9a-f]{64}\n\z"));

/// The directory of one environment, verified to hold nothing but this host's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDirectory {
    pub job_id: String,
    pub path: PathBuf,
    /// Created before directories were marked with their owner.
    pub legacy: bool,
    pub files: Vec<String>,
}

fn quoted(path: &Path) -> String {
    json!(path.to_string_lossy()).to_string()
}

fn compose_name(job_id: &str) -> String {
    format!("{}.compose.yml", project_name(job_id))
}

fn assert_plain_file(path: &Path) -> Result<()> {
    let plain = lstat(path)?.is_some_and(|stat| {
        use std::os::unix::fs::MetadataExt;
        stat.is_file() && stat.nlink() == 1 && owned(&stat)
    });
    if !plain {
        fail!("Unsafe runtime file {}; history retained.", quoted(path));
    }
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|error| io_fault(path, &error))
}

fn names(directory: &Path) -> Result<Vec<String>> {
    let fault = |error: std::io::Error| io_fault(directory, &error);
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(fault)? {
        let name = entry.map_err(fault)?.file_name();
        names.push(name.to_string_lossy().into_owned());
    }
    names.sort_by(|left, right| js::locale_compare(left, right));
    Ok(names)
}

/// A failed start removed its containers and its unit before it recorded FAILED. A crash, a retry
/// or a teardown can leave the same seed in the other states below.
fn assert_legacy_remainder(path: &Path, job: &Job) -> Result<()> {
    let interrupted = matches!(
        job.status,
        JobStatus::Failed | JobStatus::Pending | JobStatus::InProgress | JobStatus::Deleting
    );
    let definition: Value = serde_json::from_str(&job.definition)?;
    let text = |pointer: &str| definition.pointer(pointer).and_then(Value::as_str);
    let known = text("/problem/problemId") == Some(job.problem_id.as_str());
    let plan = (
        text("/composeText"),
        text("/problem/problemDir"),
        text("/problem/composePath"),
    );
    match plan {
        (Some(compose), Some(problem), Some(file)) if interrupted && known => {
            assert_compose_policy(compose, Path::new(problem), Path::new(file)).map(|_| ())
        }
        _ => fail!(
            "Unverified legacy runtime directory {}; history retained.",
            quoted(path)
        ),
    }
}

impl RuntimeDirectory {
    fn inspect(data: &Path, job: &Job) -> Result<Self> {
        let path = private_directory(&data.join("runtimes").join(&job.job_id))?;
        let marker = path.join(OWNER_FILE);
        let legacy = lstat(&marker)?.is_none();
        // An older deleted or unit-backed directory is recognized by its job alone.
        let remainder = legacy && job.unit.is_none() && job.status != JobStatus::Deleted;
        let mut known = vec![SECRET_FILE.to_owned()];
        if !legacy {
            assert_plain_file(&marker)?;
            if read(&marker)? != owner(&job.job_id).as_bytes() {
                fail!(
                    "Runtime ownership changed for {}; history retained.",
                    quoted(&path)
                );
            }
            known.push(OWNER_FILE.to_owned());
            known.push(COPIES.to_owned());
        } else if remainder {
            assert_legacy_remainder(&path, job)?;
        }
        // Older cleanups removed the Compose file but kept the seed. An unmarked Compose file
        // needs a durable unit, which the engine verifies in full before it uses the file.
        if !legacy || job.unit.is_some() {
            known.push(compose_name(&job.job_id));
        }
        let files = names(&path)?;
        for name in &files {
            let file = path.join(name);
            if !known.contains(name) {
                fail!("Unknown runtime file {}; history retained.", quoted(&file));
            }
            if name == COPIES {
                if !are_own(&file)? {
                    fail!("Unsafe runtime file {}; history retained.", quoted(&file));
                }
                continue;
            }
            assert_plain_file(&file)?;
            let seed = remainder && name == SECRET_FILE;
            if seed && !SEED.is_match(&String::from_utf8_lossy(&read(&file)?)) {
                fail!(
                    "Unverified legacy runtime seed {}; history retained.",
                    quoted(&file)
                );
            }
        }
        Ok(Self {
            job_id: job.job_id.clone(),
            path,
            legacy,
            files,
        })
    }

    /// Removes the directory after its environment is gone. `job` is its current record.
    pub fn remove(&self, data: &Path, job: &Job) -> Result<()> {
        if lstat(&self.path)?.is_none() {
            return Ok(());
        }
        if !self.legacy {
            let compose = self.path.join(compose_name(&self.job_id));
            return remove_runtime_files(data, &self.job_id, &compose);
        }
        // Only the engine may remove a verified Compose file. Whatever else is here now was not
        // reviewed, and an old directory never gains a marker that would allow its deletion.
        let current = Self::inspect(data, job)?;
        if !current.legacy || current.files.iter().any(|name| name != SECRET_FILE) {
            fail!(
                "Legacy runtime cleanup changed for {}; history retained.",
                quoted(&self.path)
            );
        }
        for name in &current.files {
            let file = self.path.join(name);
            fs::remove_file(&file).map_err(|error| io_fault(&file, &error))?;
        }
        fs::remove_dir(&self.path).map_err(|error| io_fault(&self.path, &error))
    }
}

/// Every directory below `runtimes`; each must belong to one of `jobs`.
pub fn runtime_directories(data: &Path, jobs: &[Job]) -> Result<Vec<RuntimeDirectory>> {
    let parent = data.join("runtimes");
    if lstat(&parent)?.is_none() {
        return Ok(Vec::new());
    }
    private_directory(&parent)?;
    let mut directories = Vec::new();
    for name in names(&parent)? {
        let job = jobs.iter().find(|job| job.job_id == name);
        let container = job
            .map(|job| definition_kind(&job.definition))
            .transpose()?;
        let Some(job) = job.filter(|_| container == Some(DefinitionKind::Compose)) else {
            fail!(
                "Untracked runtime directory {}; history retained.",
                quoted(&parent.join(&name))
            )
        };
        directories.push(RuntimeDirectory::inspect(data, job)?);
    }
    Ok(directories)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use tempfile::TempDir;

    use super::*;

    /// A job whose directory predates owner markers, as an interrupted start left it.
    struct Legacy {
        data: TempDir,
        job: Job,
    }

    fn private(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    impl Legacy {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            private(data.path());
            let problem = data.path().join("problem");
            private(&problem);
            let compose = "services:\n  app:\n    image: alpine:3.21\n    volumes: [\"work:/work\"]\nvolumes:\n  work: {}\n";
            let definition = json!({
                "composeText": compose,
                "hashes": {},
                "problem": {
                    "problemId": "old-problem",
                    "problemDir": problem,
                    "composePath": problem.join("compose.yml"),
                },
            });
            let job = json!({
                "jobId": "old-job", "eventId": "event", "teamId": "team",
                "problemId": "old-problem", "definition": definition.to_string(), "offset": 1000,
                "status": "FAILED", "unit": null,
            });
            let legacy = Self {
                data,
                job: serde_json::from_value(job).unwrap(),
            };
            private(&legacy.data.path().join("runtimes"));
            private(&legacy.directory());
            legacy.write(SECRET_FILE, &format!("{}\n", "1".repeat(64)));
            legacy
        }
        fn directory(&self) -> PathBuf {
            self.data.path().join("runtimes/old-job")
        }
        fn write(&self, name: &str, text: &str) {
            fs::write(self.directory().join(name), text).unwrap();
        }
        fn found(&self) -> Result<Vec<RuntimeDirectory>> {
            runtime_directories(self.data.path(), std::slice::from_ref(&self.job))
        }
        fn refusal(&self) -> String {
            self.found().unwrap_err().to_string()
        }
        fn definition(&mut self, change: impl FnOnce(&mut Value)) {
            let mut definition = serde_json::from_str(&self.job.definition).unwrap();
            change(&mut definition);
            self.job.definition = definition.to_string().into();
        }
    }

    #[test]
    fn the_remainder_of_an_interrupted_start_is_recognized_and_removed() {
        for status in [
            JobStatus::Failed,
            JobStatus::Pending,
            JobStatus::InProgress,
            JobStatus::Deleting,
            JobStatus::Deleted,
        ] {
            for seeded in [true, false] {
                let mut legacy = Legacy::new();
                legacy.job.status = status;
                if !seeded {
                    fs::remove_file(legacy.directory().join(SECRET_FILE)).unwrap();
                }
                let found = legacy.found().unwrap();
                assert_eq!(found.len(), 1);
                assert!(found[0].legacy);
                assert_eq!(found[0].files.len(), usize::from(seeded));
                found[0].remove(legacy.data.path(), &legacy.job).unwrap();
                assert!(!legacy.directory().exists());
                // A repeated cleanup finds nothing left to do.
                found[0].remove(legacy.data.path(), &legacy.job).unwrap();
            }
        }
    }

    #[test]
    fn deleted_and_unit_backed_jobs_need_no_newer_definition_or_seed() {
        let mut legacy = Legacy::new();
        legacy.write(SECRET_FILE, "retained legacy seed");
        legacy.job.definition = "{}".into();
        legacy.job.status = JobStatus::Deleted;
        assert!(legacy.found().is_ok());
        legacy.job.status = JobStatus::Stopped;
        legacy.job.unit = Some("{}".into());
        legacy.write("tch-old-job.compose.yml", "services: {}\n");
        let found = legacy.found().unwrap();
        // The engine removes the Compose file, after it verified the unit.
        let refusal = found[0].remove(legacy.data.path(), &legacy.job);
        let refusal = refusal.unwrap_err().to_string();
        assert!(refusal.starts_with("Legacy runtime cleanup changed for"));
        assert!(legacy.directory().join(SECRET_FILE).exists());
    }

    #[test]
    fn nothing_unknown_or_unverified_is_accepted() {
        type Damage = fn(&mut Legacy);
        let cases: [(&str, Damage); 14] = [
            ("Unknown runtime file", |f| f.write("user-work", "keep")),
            ("Unknown runtime file", |f| {
                f.write("tch-old-job.compose.yml", "services: {}\n");
            }),
            ("Unsafe runtime file", |f| {
                fs::remove_file(f.directory().join(SECRET_FILE)).unwrap();
                symlink("/etc/hostname", f.directory().join(SECRET_FILE)).unwrap();
            }),
            ("Unsafe runtime file", |f| {
                let seed = f.directory().join(SECRET_FILE);
                fs::hard_link(seed, f.data.path().join("other-link")).unwrap();
            }),
            ("Unverified legacy runtime seed", |f| {
                f.write(SECRET_FILE, "not a generated seed\n");
            }),
            ("Unverified legacy runtime directory", |f| {
                f.job.definition = "{}".into();
            }),
            ("Unverified legacy runtime directory", |f| {
                f.job.problem_id = "somebody-else".into();
            }),
            ("Unverified legacy runtime directory", |f| {
                f.job.status = JobStatus::Stopped;
            }),
            ("Unverified legacy runtime directory", |f| {
                f.job.status = JobStatus::Complete;
            }),
            ("privileged", |f| {
                f.definition(|definition| {
                    definition["composeText"] =
                        "services:\n  app:\n    image: alpine\n    privileged: true\n".into();
                });
            }),
            ("Untracked runtime directory", |f| {
                f.job.definition = r#"{"kind":"coordination"}"#.into();
            }),
            ("Untracked runtime directory", |f| {
                f.job.definition = r#"{"kind":"cloudformation"}"#.into();
            }),
            ("Untracked runtime directory", |f| {
                private(&f.data.path().join("runtimes/not-our-job"));
            }),
            ("Runtime ownership changed", |f| {
                f.write(OWNER_FILE, "tenkacloud-runtime-v1:another\n");
            }),
        ];
        for (index, (message, damage)) in cases.into_iter().enumerate() {
            let mut legacy = Legacy::new();
            damage(&mut legacy);
            let refusal = legacy.refusal();
            assert!(refusal.contains(message), "{index}: {refusal}");
            assert!(legacy.directory().exists());
        }
    }

    #[test]
    fn an_owned_directory_is_removed_with_its_compose_file() {
        let legacy = Legacy::new();
        legacy.write(OWNER_FILE, &owner("old-job"));
        legacy.write("tch-old-job.compose.yml", "services: {}\n");
        let found = legacy.found().unwrap();
        assert!(!found[0].legacy);
        assert_eq!(found[0].files.len(), 3);
        let copies = legacy.directory().join(COPIES);
        symlink("/etc", &copies).unwrap();
        assert!(legacy.refusal().contains("Unsafe runtime file"));
        fs::remove_file(&copies).unwrap();
        fs::create_dir_all(copies.join("0/written")).unwrap();
        let found = legacy.found().unwrap();
        found[0].remove(legacy.data.path(), &legacy.job).unwrap();
        assert!(!legacy.directory().exists());
    }
}
