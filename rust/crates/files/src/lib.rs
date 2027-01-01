//! Private host files. Everything here refuses links, other owners and existing shared directories
//! rather than adjusting them.

use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::ops::RangeInclusive;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use rustix::fs::OFlags;
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_core::platform::{Platform, random_token};

const NOFOLLOW: i32 = OFlags::NOFOLLOW.bits() as i32;
/// Also never waits for the other end of a pipe that has taken a file's place.
const PRIVATE: i32 = OFlags::NOFOLLOW.union(OFlags::NONBLOCK).bits() as i32;

pub fn io_fault(path: &Path, error: &std::io::Error) -> Fault {
    Fault::internal(format!("{}: {error}", path.display()))
}

/// An absolute path without `.` or `..`, resolved by name only.
pub fn resolve(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path).map_err(|error| io_fault(path, &error))?;
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            component => result.push(component),
        }
    }
    Ok(result)
}

/// `None` when nothing has this name; a link is returned as itself.
pub fn lstat(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(stat) => Ok(Some(stat)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_fault(path, &error)),
    }
}

pub fn owned(stat: &Metadata) -> bool {
    stat.uid() == rustix::process::getuid().as_raw()
}

/// A directory of this user that nobody else can enter.
pub fn is_private_directory(stat: &Metadata) -> bool {
    stat.is_dir() && owned(stat) && stat.mode() & 0o077 == 0
}

/// A regular file of this user, with one name and no access for anyone else.
pub fn is_private_file(stat: &Metadata) -> bool {
    stat.is_file() && stat.nlink() == 1 && owned(stat) && stat.mode() & 0o077 == 0
}

/// Whether another user could replace what is inside this directory.
pub fn is_unsafely_writable(stat: &Metadata) -> bool {
    stat.mode() & 0o022 != 0 && stat.mode() & 0o1000 == 0
}

/// Why a directory cannot keep files that will be trusted later. Carries no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Insecure {
    /// A link or something else that is not a directory lies on the way.
    Linked,
    /// Another user could replace a directory on the way.
    Replaceable,
    /// The directory itself is shared or belongs to someone else.
    Shared,
    Other,
}

/// Creates `path` for this user alone, or accepts it as it is. Every directory on the way is
/// checked before the next is entered: creating a path recursively would follow links.
pub fn secure_directory(path: &Path) -> std::result::Result<(), Insecure> {
    let enter = |directory: &Path| {
        let stat = lstat(directory).map_err(|_| Insecure::Other)?;
        if let Some(stat) = stat {
            return Ok(stat);
        }
        DirBuilder::new()
            .mode(0o700)
            .create(directory)
            .and_then(|()| fs::symlink_metadata(directory))
            .map_err(|_| Insecure::Other)
    };
    let ancestors: Vec<&Path> = path.ancestors().skip(1).collect();
    for directory in ancestors.into_iter().rev() {
        let stat = enter(directory)?;
        if !stat.is_dir() {
            return Err(Insecure::Linked);
        }
        if is_unsafely_writable(&stat) {
            return Err(Insecure::Replaceable);
        }
    }
    if is_private_directory(&enter(path)?) {
        Ok(())
    } else {
        Err(Insecure::Shared)
    }
}

/// Whether `stat` and the opened `file` are the same inode.
pub fn same_file(stat: &Metadata, file: &File) -> std::io::Result<bool> {
    let opened = file.metadata()?;
    Ok(opened.ino() == stat.ino() && opened.dev() == stat.dev())
}

/// Never follows a link in the last component.
pub fn open_read(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(PRIVATE)
        .open(path)
}

/// A new private file; an existing name, link or not, is an error.
pub fn create_new(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(path)
}

/// Why a private file was not read. The variants carry no path or content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    Missing,
    Denied,
    /// Shared, linked, owned by someone else or not a regular file.
    Unsafe,
    TooLarge,
    Other,
}

/// Bounds the read and refuses links, devices, shared files and another user's files.
pub fn read_private(path: &Path, limit: u64) -> std::result::Result<Vec<u8>, Unreadable> {
    let other = |_| Unreadable::Other;
    let file = open_read(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Unreadable::Missing,
        ErrorKind::PermissionDenied => Unreadable::Denied,
        _ => Unreadable::Other,
    })?;
    if !is_private_file(&file.metadata().map_err(other)?) {
        return Err(Unreadable::Unsafe);
    }
    let mut content = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut content)
        .map_err(other)?;
    if content.len() as u64 > limit {
        return Err(Unreadable::TooLarge);
    }
    Ok(content)
}

fn assert_owner(stat: &Metadata) -> Result<()> {
    if !owned(stat) {
        fail!("Local-host files must belong to the current user.");
    }
    Ok(())
}

/// Creates the private state directory, or accepts an existing one only when it is already
/// private. The mode of an existing directory is never changed: `--data` may point at any
/// directory the organizer owns, and silently applying 0700 to a shared project or home directory
/// would lock other users and services out of unrelated files.
pub fn private_directory(path: &Path) -> Result<PathBuf> {
    let (directory, mode) = own_mode(path)?;
    if mode & 0o077 != 0 {
        fail!(
            "Refusing to use {}: it is readable by other users. Run chmod 700 on it, or pass a dedicated --data directory.",
            directory.display()
        );
    }
    Ok(directory)
}

/// The same for a directory whose files protect themselves: others may look into it, as into the
/// home of TenkaCloud after a start with the usual umask, but not change what is in it.
pub fn own_directory(path: &Path) -> Result<PathBuf> {
    let (directory, mode) = own_mode(path)?;
    if mode & 0o022 != 0 {
        fail!(
            "Refusing to use {}: other users can change it. Run chmod go-w on it.",
            directory.display()
        );
    }
    Ok(directory)
}

/// A directory of this user, created for nobody else if it is missing, and its mode.
fn own_mode(path: &Path) -> Result<(PathBuf, u32)> {
    let absolute = resolve(path)?;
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
    assert_owner(&stat)?;
    if created {
        // Our own fresh directory: pin the mode regardless of the process umask.
        open_read(&absolute)
            .and_then(|directory| directory.set_permissions(Permissions::from_mode(0o700)))
            .map_err(|error| fault(&error))?;
        return Ok((absolute, 0o700));
    }
    Ok((absolute, stat.mode()))
}

fn assert_regular(stat: &Metadata) -> Result<()> {
    if !stat.is_file() || stat.nlink() != 1 {
        fail!("Expected a regular private file, not a link.");
    }
    assert_owner(stat)
}

/// `Ok(Err(_))` is the operating system's refusal; `Err` is ours.
fn open_private(path: &Path, options: &mut OpenOptions) -> Result<std::io::Result<File>> {
    let file = match options.mode(0o600).custom_flags(PRIVATE).open(path) {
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
    let Some(stat) = lstat(path)? else {
        return Ok(false);
    };
    assert_regular(&stat)?;
    Ok(stat.len() > 0)
}

/// The 43-character key kept at `path`, created only when the caller allows it.
pub fn persistent_key(path: &Path, platform: &dyn Platform, allow_create: bool) -> Result<String> {
    kept(path, platform, allow_create, 43..=43)
}

/// Keeps a key at `path` that was kept somewhere else, where there is none.
pub fn restore_key(path: &Path, key: &str) -> Result<()> {
    let mut options = OpenOptions::new();
    let file = open_private(path, options.write(true).create_new(true))?;
    file.and_then(|mut file| writeln!(file, "{key}").and_then(|()| file.sync_all()))
        .map_err(|error| io_fault(path, &error))
}

/// The token of the Simulator kept at `path`, created if there is none. The Simulator before this
/// one wrote 64 characters, so every length that the host accepts for a token is kept.
pub fn persistent_token(path: &Path, platform: &dyn Platform) -> Result<String> {
    kept(path, platform, true, 32..=256)
}

fn kept(
    path: &Path,
    platform: &dyn Platform,
    allow_create: bool,
    length: RangeInclusive<usize>,
) -> Result<String> {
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
    file.take(4096)
        .read_to_string(&mut value)
        .map_err(|error| io_fault(path, &error))?;
    let value = value.trim();
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if !length.contains(&value.len()) || !value.bytes().all(valid) {
        fail!("Invalid {name} file; refusing to replace it.");
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use futures_util::future::LocalBoxFuture;

    use super::*;

    struct Entropy;

    impl Platform for Entropy {
        fn now(&self) -> i64 {
            0
        }
        fn random(&self, out: &mut [u8]) {
            getrandom::fill(out).unwrap_or_else(|error| panic!("{error}"));
        }
        fn log(&self, _message: &str) {}
        fn spawn(&self, _task: LocalBoxFuture<'static, ()>) {}
        fn sleep(&self, _milliseconds: u64) -> LocalBoxFuture<'static, ()> {
            Box::pin(async {})
        }
        fn ports_free(&self, _ports: Vec<u16>, _host: String) -> LocalBoxFuture<'static, bool> {
            Box::pin(async { true })
        }
    }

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
        assert_eq!(own_directory(&shared)?, resolve(&shared)?);
        let stat = shared
            .metadata()
            .map_err(|error| io_fault(&shared, &error))?;
        assert_eq!(stat.mode() & 0o777, 0o755);
        let open = Permissions::from_mode(0o775);
        std::fs::set_permissions(&shared, open).map_err(|error| io_fault(&shared, &error))?;
        assert!(refusal(own_directory(&shared)).contains("chmod go-w"));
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
        assert!(refusal(persistent_key(&path, &Entropy, false)).starts_with("Missing"));
        let key = persistent_key(&path, &Entropy, true)?;
        assert_eq!(persistent_key(&path, &Entropy, true)?, key);
        assert_eq!(persistent_key(&path, &Entropy, false)?, key);
        // What is kept somewhere else replaces nothing.
        assert!(restore_key(&path, &key).is_err());
        let elsewhere = path.with_extension("restored");
        restore_key(&elsewhere, &key)?;
        assert_eq!(persistent_key(&elsewhere, &Entropy, false)?, key);
        std::fs::write(&path, "short\n").map_err(|error| io_fault(&path, &error))?;
        assert!(refusal(persistent_key(&path, &Entropy, true)).starts_with("Invalid"));
        let earlier = "0a".repeat(32);
        std::fs::write(&path, format!("{earlier}\n")).map_err(|error| io_fault(&path, &error))?;
        assert!(refusal(persistent_key(&path, &Entropy, true)).starts_with("Invalid"));
        assert_eq!(persistent_token(&path, &Entropy)?, earlier);
        std::fs::write(&path, "short\n").map_err(|error| io_fault(&path, &error))?;
        assert!(refusal(persistent_token(&path, &Entropy)).starts_with("Invalid"));
        let hard = root.path().join("copy");
        std::fs::hard_link(&path, &hard).map_err(|error| io_fault(&hard, &error))?;
        assert!(refusal(has_database_state(&path)).contains("not a link"));
        Ok(())
    }

    #[test]
    fn a_private_read_is_bounded_and_refuses_shared_files_and_links() -> Result<()> {
        let root = directory()?;
        let path = root.path().join("token");
        let fault = |error: std::io::Error| Fault::internal(error.to_string());
        assert_eq!(read_private(&path, 4), Err(Unreadable::Missing));
        create_new(&path)
            .and_then(|mut file| file.write_all(b"12345"))
            .map_err(fault)?;
        assert_eq!(read_private(&path, 4), Err(Unreadable::TooLarge));
        assert_eq!(read_private(&path, 5).as_deref(), Ok(&b"12345"[..]));
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&path, &link).map_err(fault)?;
        assert_eq!(read_private(&link, 5), Err(Unreadable::Other));
        fs::set_permissions(&path, Permissions::from_mode(0o640)).map_err(fault)?;
        assert_eq!(read_private(&path, 5), Err(Unreadable::Unsafe));
        assert_eq!(read_private(root.path(), 5), Err(Unreadable::Unsafe));
        Ok(())
    }
}
