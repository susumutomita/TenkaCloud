//! The private directory of one environment: its generated Compose file, its secrets and the
//! marker that proves this host created it.

use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit as _, Mac};
use indexmap::IndexMap;
use sha2::Sha256;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::platform::Platform;
use tenkacloud_core::{fail, js};
use tenkacloud_files::{
    Unreadable, create_new, io_fault, lstat, owned, private_directory, read_private, resolve,
};

use crate::writable::{COPIES, remove_copies};

pub(crate) const OWNER_FILE: &str = ".tenkacloud-runtime-owner";
pub(crate) const SECRET_FILE: &str = "problem-secrets.key";
const ENVIRONMENT_FILE: &str = "compose.env";

pub(crate) fn owner(job_id: &str) -> String {
    format!("tenkacloud-runtime-v1:{job_id}\n")
}

/// The name of the Compose project and of everything else this environment owns.
pub(crate) fn project_name(job_id: &str) -> String {
    format!("tch-{}", job_id.to_ascii_lowercase())
}

fn directory(data: &Path, job_id: &str) -> Result<PathBuf> {
    let segment = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
    if job_id.is_empty() || !job_id.bytes().all(segment) {
        fail!("Unsafe runtime job ID.");
    }
    private_directory(data)?;
    Ok(private_directory(&data.join("runtimes"))?.join(job_id))
}

/// `claim_new` marks a directory created by this call as this host's to delete.
pub(crate) fn prepare_runtime_directory(
    data: &Path,
    job_id: &str,
    claim_new: bool,
) -> Result<PathBuf> {
    let directory = directory(data, job_id)?;
    let existed = lstat(&directory)?.is_some();
    private_directory(&directory)?;
    if claim_new && !existed {
        write_new(&directory.join(OWNER_FILE), &owner(job_id))?;
    }
    Ok(directory)
}

fn write_new(path: &Path, content: &str) -> Result<()> {
    let written = create_new(path).and_then(|mut file| file.write_all(content.as_bytes()));
    written.map_err(|error| io_fault(path, &error))
}

/// The empty file beside the Compose file of an environment.
pub(crate) fn no_variables(compose_path: &Path) -> Result<PathBuf> {
    let path = compose_path.with_file_name(ENVIRONMENT_FILE);
    if lstat(&path)?.is_none() {
        write_new(&path, "")?;
    }
    Ok(path)
}

fn assert_removable(path: &Path) -> Result<()> {
    let regular =
        lstat(path)?.is_some_and(|stat| stat.is_file() && stat.nlink() == 1 && owned(&stat));
    if !regular {
        fail!("Refusing to remove an unsafe runtime file.");
    }
    Ok(())
}

fn unlink(path: &Path) -> Result<()> {
    fs::remove_file(path).map_err(|error| io_fault(path, &error))
}

/// Only after the exact owned Compose project is confirmed gone; a pause never calls this.
/// Deletes nothing it cannot name: unknown content leaves the directory as it is.
pub(crate) fn remove_runtime_files(data: &Path, job_id: &str, compose_path: &Path) -> Result<()> {
    let directory = private_directory(&directory(data, job_id)?)?;
    let compose_name = format!("{}.compose.yml", project_name(job_id));
    let expected = directory.join(&compose_name);
    if resolve(compose_path)? != expected {
        fail!("Runtime cleanup path mismatch.");
    }
    let marker = directory.join(OWNER_FILE);
    if lstat(&marker)?.is_none() {
        // An older job owns its Compose project, but not the rest of this directory.
        assert_removable(&expected)?;
        return unlink(&expected);
    }
    assert_removable(&marker)?;
    let marked = fs::read(&marker).map_err(|error| io_fault(&marker, &error))?;
    if marked != owner(job_id).as_bytes() {
        fail!("Runtime directory ownership changed; refusing cleanup.");
    }
    let fault = |error: std::io::Error| io_fault(&directory, &error);
    let mut payload = Vec::new();
    for entry in fs::read_dir(&directory).map_err(fault)? {
        let entry = entry.map_err(fault)?;
        let name = entry.file_name();
        if name == COPIES {
            continue;
        }
        let known = [&*compose_name, SECRET_FILE, OWNER_FILE, ENVIRONMENT_FILE];
        if !known.iter().any(|known| name == **known) {
            fail!("Runtime contains unknown files; refusing cleanup.");
        }
        assert_removable(&entry.path())?;
        if name != OWNER_FILE {
            payload.push(entry.path());
        }
    }
    remove_copies(&directory)?;
    // The marker goes last, so that a failed removal can be tried again.
    for path in &payload {
        unlink(path)?;
    }
    unlink(&marker)?;
    fs::remove_dir(&directory).map_err(fault)
}

/// This environment's master secret, created on first use. It decides every answer of the
/// environment, so it survives a restart and is neither shared nor logged.
pub(crate) fn master_secret(directory: &Path, platform: &dyn Platform) -> Result<String> {
    let path = directory.join(SECRET_FILE);
    let valid = |stored: &str| {
        let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        stored.len() == 64 && stored.bytes().all(digit)
    };
    match read_private(&path, 4096) {
        Ok(stored) => {
            let stored = String::from_utf8_lossy(&stored);
            let stored = js::trim(&stored);
            if valid(stored) {
                return Ok(stored.to_owned());
            }
            // Deriving from something that is not a key would silently change every answer.
            unlink(&path)?;
        }
        Err(Unreadable::Missing) => {}
        Err(_) => fail!("The environment's secret file could not be read safely."),
    }
    let mut bytes = [0_u8; 32];
    platform.random(&mut bytes);
    let created = js::hex(&bytes);
    write_new(&path, &format!("{created}\n"))?;
    Ok(created)
}

/// One secret for each declared name. Restarting the environment keeps its answers; another
/// problem, team or host has different ones.
pub(crate) fn secret_env(
    master: &str,
    problem_id: &str,
    names: &[String],
) -> Result<IndexMap<String, String>> {
    let secret = |name: &String| {
        let mut mac = Hmac::<Sha256>::new_from_slice(master.as_bytes())
            .map_err(|_| Fault::internal("The environment's secret has an invalid length."))?;
        // The separator keeps `a` + `bc` apart from `ab` + `c`.
        mac.update(format!("{problem_id}\0{name}").as_bytes());
        Ok((name.clone(), js::hex(&mac.finalize().into_bytes())))
    };
    names.iter().map(secret).collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use futures_util::future::LocalBoxFuture;

    use super::*;

    struct Fixed;

    impl Platform for Fixed {
        fn now(&self) -> i64 {
            0
        }
        fn random(&self, out: &mut [u8]) {
            out.fill(0xab);
        }
        fn log(&self, _: &str) {}
        fn spawn(&self, _: LocalBoxFuture<'static, ()>) {}
        fn sleep(&self, _: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(async {})
        }
        fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
            Box::pin(async { true })
        }
    }

    fn data() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("host");
        (root, data)
    }

    fn compose(directory: &Path) -> PathBuf {
        let path = directory.join("tch-01job.compose.yml");
        fs::write(&path, "services: {}\n").unwrap();
        path
    }

    #[test]
    fn an_owned_directory_is_removed_only_when_everything_in_it_is_known() {
        let (_root, data) = data();
        let directory = prepare_runtime_directory(&data, "01JOB", true).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join(OWNER_FILE)).unwrap(),
            "tenkacloud-runtime-v1:01JOB\n"
        );
        let path = compose(&directory);
        master_secret(&directory, &Fixed).unwrap();
        let refusal = |path: &Path| {
            let refused = remove_runtime_files(&data, "01JOB", path);
            refused.unwrap_err().to_string()
        };
        assert!(refusal(&directory.join("other.yml")).contains("path mismatch"));
        fs::write(directory.join("notes"), "").unwrap();
        assert!(refusal(&path).contains("unknown files"));
        fs::remove_file(directory.join("notes")).unwrap();
        remove_runtime_files(&data, "01JOB", &path).unwrap();
        assert!(!directory.exists());
        assert!(prepare_runtime_directory(&data, "../x", true).is_err());
    }

    #[test]
    fn an_older_directory_loses_only_its_compose_file() {
        let (_root, data) = data();
        let directory = prepare_runtime_directory(&data, "01JOB", false).unwrap();
        let path = compose(&directory);
        fs::write(directory.join("kept"), "").unwrap();
        remove_runtime_files(&data, "01JOB", &path).unwrap();
        assert!(!path.exists() && directory.join("kept").exists());
    }

    #[test]
    fn a_link_or_a_changed_owner_stops_the_cleanup() {
        let (_root, data) = data();
        let directory = prepare_runtime_directory(&data, "01JOB", true).unwrap();
        let path = directory.join("tch-01job.compose.yml");
        std::os::unix::fs::symlink("/etc/hostname", &path).unwrap();
        let refused = remove_runtime_files(&data, "01JOB", &path).unwrap_err();
        assert!(refused.to_string().contains("unsafe runtime file"));
        fs::write(directory.join(OWNER_FILE), "someone else").unwrap();
        let refused = remove_runtime_files(&data, "01JOB", &path).unwrap_err();
        assert!(refused.to_string().contains("ownership changed"));
    }

    #[test]
    fn answers_survive_a_restart_and_differ_between_names() {
        let (_root, data) = data();
        let directory = prepare_runtime_directory(&data, "01JOB", true).unwrap();
        let path = directory.join(SECRET_FILE);
        let master = master_secret(&directory, &Fixed).unwrap();
        assert_eq!(master, "ab".repeat(32));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::write(&path, format!("{}\n", "0".repeat(64))).unwrap();
        assert_eq!(master_secret(&directory, &Fixed).unwrap(), "0".repeat(64));
        fs::write(&path, "truncated").unwrap();
        assert_eq!(master_secret(&directory, &Fixed).unwrap(), master);
        // The HMAC-SHA-256 of the problem and the name, worked out with another program.
        let names = ["FLAG_SEED".to_owned(), "OTHER".to_owned()];
        let env = secret_env(&"0".repeat(64), "sample-container", &names).unwrap();
        assert_eq!(env.keys().collect::<Vec<_>>(), ["FLAG_SEED", "OTHER"]);
        assert_eq!(
            env["FLAG_SEED"],
            "5104ca3942b3fa9c7207c20f6109e1c9f5b4973cbce41d8ed44023bb885f6984"
        );
    }
}
