//! Private host files. Everything here refuses links, other owners and existing shared directories
//! rather than adjusting them.

use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::{Platform, random_token};

pub fn io_fault(path: &Path, error: &std::io::Error) -> Fault {
    Fault::internal(format!("{}: {error}", path.display()))
}

fn assert_owner(uid: u32) -> Result<()> {
    if rustix::process::getuid().as_raw() != uid {
        fail!("Local-host files must belong to the current user.");
    }
    Ok(())
}

/// Creates the private state directory, or accepts an existing one only when it is already
/// private. The mode of an existing directory is never changed: `--data` may point at any
/// directory the organizer owns, and silently applying 0700 to a shared project or home directory
/// would lock other users and services out of unrelated files.
pub fn private_directory(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path).map_err(|error| io_fault(path, &error))?;
    let fault = |error: &std::io::Error| io_fault(&absolute, error);
    let build = |recursive| {
        DirBuilder::new()
            .recursive(recursive)
            .mode(0o700)
            .create(&absolute)
    };
    let created = match build(false) {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
        Err(_) => build(true).map(|()| true).map_err(|error| fault(&error))?,
    };
    let stat = absolute.symlink_metadata().map_err(|error| fault(&error))?;
    if !stat.is_dir() {
        fail!("Local-host state directory must not be a symlink.");
    }
    assert_owner(stat.uid())?;
    if created {
        // Our own fresh directory: pin the mode regardless of the process umask.
        let mut options = OpenOptions::new();
        let directory = options
            .read(true)
            .custom_flags(libc_flags::NOFOLLOW)
            .open(&absolute);
        directory
            .and_then(|directory| directory.set_permissions(Permissions::from_mode(0o700)))
            .map_err(|error| fault(&error))?;
    } else if stat.mode() & 0o077 != 0 {
        fail!(
            "Refusing to use {}: it is readable by other users. Run chmod 700 on it, or pass a dedicated --data directory.",
            absolute.display()
        );
    }
    Ok(absolute)
}

mod libc_flags {
    use rustix::fs::OFlags;
    pub const NOFOLLOW: i32 = OFlags::NOFOLLOW.bits() as i32;
    pub const PRIVATE: i32 = OFlags::NOFOLLOW.union(OFlags::NONBLOCK).bits() as i32;
}

fn assert_regular(stat: &std::fs::Metadata) -> Result<()> {
    if !stat.is_file() || stat.nlink() != 1 {
        fail!("Expected a regular private file, not a link.");
    }
    assert_owner(stat.uid())
}

/// `Ok(Err(_))` is the operating system's refusal; `Err` is ours.
fn open_private(path: &Path, options: &mut OpenOptions) -> Result<std::io::Result<File>> {
    let file = match options
        .mode(0o600)
        .custom_flags(libc_flags::PRIVATE)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => return Ok(Err(error)),
    };
    assert_regular(&file.metadata().map_err(|error| io_fault(path, &error))?)?;
    let private = file.set_permissions(Permissions::from_mode(0o600));
    private.map_err(|error| io_fault(path, &error))?;
    Ok(Ok(file))
}

pub fn prepare_database(path: &Path) -> Result<()> {
    let mut options = OpenOptions::new();
    open_private(path, options.read(true).write(true).create(true))?
        .map(drop)
        .map_err(|error| io_fault(path, &error))
}

/// Check before opening SQLite: a missing key must not migrate or initialize restored state.
pub fn has_database_state(path: &Path) -> Result<bool> {
    let stat = match path.symlink_metadata() {
        Ok(stat) => stat,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_fault(path, &error)),
    };
    assert_regular(&stat)?;
    Ok(stat.len() > 0)
}

pub fn persistent_key(path: &Path, platform: &dyn Platform, allow_create: bool) -> Result<String> {
    let name = path.file_name().unwrap_or_default().display();
    let mut options = OpenOptions::new();
    options.read(true);
    let opened = if allow_create {
        open_private(path, options.write(true).create_new(true))?
    } else {
        open_private(path, &mut options)?
    };
    let (mut file, created) = match opened {
        Ok(file) => (file, allow_create),
        Err(error) if !allow_create && error.kind() == ErrorKind::NotFound => fail!(
            "Missing {name} file for existing host state; restore the complete data directory from backup. Refusing to generate a replacement."
        ),
        Err(error) if allow_create && error.kind() == ErrorKind::AlreadyExists => {
            let existing = open_private(path, OpenOptions::new().read(true))?;
            (existing.map_err(|error| io_fault(path, &error))?, false)
        }
        Err(error) => return Err(io_fault(path, &error)),
    };
    if created {
        let value = random_token(platform);
        writeln!(file, "{value}")
            .and_then(|()| file.sync_all())
            .map_err(|error| io_fault(path, &error))?;
        return Ok(value);
    }
    let mut value = String::new();
    file.read_to_string(&mut value)
        .map_err(|error| io_fault(path, &error))?;
    let value = value.trim();
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if value.len() != 43 || !value.bytes().all(valid) {
        fail!("Invalid {name} file; refusing to replace it.");
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::LocalPlatform;

    fn directory() -> Result<tempfile::TempDir> {
        tempfile::tempdir().map_err(|error| Fault::internal(error.to_string()))
    }
    fn refusal<T>(result: Result<T>) -> String {
        result
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn an_existing_shared_directory_is_refused_unchanged() -> Result<()> {
        let root = directory()?;
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).map_err(|error| io_fault(&shared, &error))?;
        let open = Permissions::from_mode(0o755);
        std::fs::set_permissions(&shared, open).map_err(|error| io_fault(&shared, &error))?;
        assert!(refusal(private_directory(&shared)).contains("Run chmod 700"));
        let stat = shared
            .metadata()
            .map_err(|error| io_fault(&shared, &error))?;
        assert_eq!(stat.mode() & 0o777, 0o755);
        let link = root.path().join("link");
        let private = private_directory(&root.path().join("a/b"))?;
        std::os::unix::fs::symlink(&private, &link).map_err(|error| io_fault(&link, &error))?;
        assert!(refusal(private_directory(&link)).contains("symlink"));
        Ok(())
    }

    #[test]
    fn the_key_is_created_once_and_never_replaced() -> Result<()> {
        let root = directory()?;
        let path = root.path().join("host-key");
        assert!(refusal(persistent_key(&path, &LocalPlatform, false)).starts_with("Missing"));
        let key = persistent_key(&path, &LocalPlatform, true)?;
        assert_eq!(persistent_key(&path, &LocalPlatform, true)?, key);
        assert_eq!(persistent_key(&path, &LocalPlatform, false)?, key);
        std::fs::write(&path, "short\n").map_err(|error| io_fault(&path, &error))?;
        assert!(refusal(persistent_key(&path, &LocalPlatform, true)).starts_with("Invalid"));
        let hard = root.path().join("copy");
        std::fs::hard_link(&path, &hard).map_err(|error| io_fault(&hard, &error))?;
        assert!(refusal(has_database_state(&path)).contains("not a link"));
        Ok(())
    }
}
