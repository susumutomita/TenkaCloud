//! Files and directories of a problem that its containers may write to. Every environment has a
//! copy of its own: those of the catalog are shared by all teams, and an edition never changes.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;
use tenkacloud_files::{io_fault, lstat, owned, private_directory};
use tenkacloud_yaml::{Yaml, parse, stringify};

use crate::policy::static_text;

/// Where the copies are, in the environment's private directory.
pub(crate) const COPIES: &str = "writable";
const OF_ANOTHER_USER: &str =
    "The environment is gone, but another user owns files that its containers wrote.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Writable {
    source: PathBuf,
    copy: PathBuf,
}

/// `./a/../b` below `directory`, without asking the disk: the policy already refused links.
fn below(directory: &Path, source: &str) -> PathBuf {
    let mut path = directory.to_owned();
    for part in Path::new(source).components() {
        match part {
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(name) => path.push(name),
            _ => {}
        }
    }
    path
}

/// The reviewed Compose text with every writable mount of a file of the problem moved to a copy
/// below `directory`. A text without one stays as it is.
pub(crate) fn own_mounts(
    text: &str,
    compose_directory: &Path,
    directory: &Path,
) -> Result<(String, Vec<Writable>)> {
    let document = parse(text)?.value()?;
    let mut found: Vec<Writable> = Vec::new();
    let services = document
        .as_map()
        .and_then(|document| document.get("services"));
    let Some(Yaml::Map(services)) = services else {
        return Ok((text.to_owned(), found));
    };
    for (_, service) in services.entries() {
        let Yaml::Map(service) = service else {
            continue;
        };
        let Some(Yaml::Seq(volumes)) = service.get("volumes") else {
            continue;
        };
        let mut entries = volumes.items().clone();
        let mut moved = false;
        for entry in &mut entries {
            let Yaml::String(declared) = &*entry else {
                continue;
            };
            let Some(resolved) = static_text(declared) else {
                continue;
            };
            let mut parts = resolved.splitn(3, ':');
            let (source, target) = (parts.next(), parts.next());
            let (Some(source), Some(target)) = (source, target) else {
                continue;
            };
            let options = parts.next();
            let read_only = options.is_some_and(|options| options.split(',').any(|it| it == "ro"));
            if read_only || !source.starts_with('.') {
                continue;
            }
            let source = below(compose_directory, source);
            let known = found.iter().find(|each| each.source == source).cloned();
            let own = known.unwrap_or_else(|| {
                let copy = directory.join(COPIES).join(found.len().to_string());
                let own = Writable { source, copy };
                found.push(own.clone());
                own
            });
            let copy = own.copy.to_string_lossy();
            if copy.contains(':') {
                fail!("Docker cannot mount a directory whose path contains a colon: {copy}");
            }
            let options = options.map(|options| format!(":{options}"));
            let options = options.unwrap_or_default();
            // Compose expands variables in the generated file as well.
            let copy = copy.replace('$', "$$");
            *entry = format!("{copy}:{target}{options}").as_str().into();
            moved = true;
        }
        if moved {
            service.set("volumes", Yaml::Seq(entries.into_iter().collect()));
        }
    }
    if found.is_empty() {
        return Ok((text.to_owned(), found));
    }
    Ok((stringify(&document), found))
}

/// The images of the containers that write below `copies`, where `own_mounts` moved their mounts.
/// Compose names what it builds after the project, and Compose 1 does so in another way.
pub(crate) fn writers(text: &str, copies: &Path, project: &str) -> Result<Vec<String>> {
    let document = parse(text)?.value()?;
    let services = document
        .as_map()
        .and_then(|document| document.get("services"));
    let Some(Yaml::Map(services)) = services else {
        return Ok(Vec::new());
    };
    let copies = copies.to_string_lossy().replace('$', "$$");
    let mounted = |volume: &Yaml| {
        matches!(volume, Yaml::String(volume)
            if volume.strip_prefix(&*copies).is_some_and(|rest| rest.starts_with('/')))
    };
    let mut images = Vec::new();
    for (name, service) in services.entries() {
        let Yaml::Map(service) = service else {
            continue;
        };
        let writes = matches!(service.get("volumes"), Some(Yaml::Seq(volumes))
            if volumes.items().iter().any(mounted));
        if !writes {
            continue;
        }
        match service.get("image") {
            Some(Yaml::String(image)) => images.extend(static_text(&image)),
            _ => images.extend([format!("{project}-{name}"), format!("{project}_{name}")]),
        }
    }
    Ok(images)
}

/// The user of a container can be anyone, and nobody else reaches a private directory.
fn open(path: &Path, mode: u32) -> Result<()> {
    let opened = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    opened.map_err(|error| io_fault(path, &error))
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    let Some(stat) = lstat(source)? else {
        // Docker would create a directory that only root can write to.
        fs::create_dir(target).map_err(|error| io_fault(target, &error))?;
        return open(target, 0o777);
    };
    if stat.is_file() {
        fs::copy(source, target).map_err(|error| io_fault(source, &error))?;
        let runs = stat.permissions().mode() & 0o111 != 0;
        return open(target, if runs { 0o777 } else { 0o666 });
    }
    if !stat.is_dir() {
        fail!(
            "Only files and directories of a problem can be mounted: {}",
            source.display()
        );
    }
    fs::create_dir(target).map_err(|error| io_fault(target, &error))?;
    let fault = |error: std::io::Error| io_fault(source, &error);
    for entry in fs::read_dir(source).map_err(fault)? {
        let name = entry.map_err(fault)?.file_name();
        copy(&source.join(&name), &target.join(&name))?;
    }
    open(target, 0o777)
}

/// Writes the copies of a new environment. An interrupted start may have left older ones.
pub(crate) fn write_copies(directory: &Path, copies: &[Writable]) -> Result<()> {
    remove_copies(directory)?;
    if !copies.is_empty() {
        private_directory(&directory.join(COPIES))?;
    }
    copies
        .iter()
        .try_for_each(|each| copy(&each.source, &each.copy))
}

/// Whether nothing but this host's own directory is where the copies belong.
pub(crate) fn are_own(copies: &Path) -> Result<bool> {
    Ok(lstat(copies)?.is_some_and(|stat| stat.is_dir() && owned(&stat)))
}

/// Only after the containers are confirmed gone.
pub(crate) fn remove_copies(directory: &Path) -> Result<()> {
    let copies = directory.join(COPIES);
    if lstat(&copies)?.is_none() {
        return Ok(());
    }
    if !are_own(&copies)? {
        fail!("Refusing to remove an unsafe runtime file.");
    }
    match fs::remove_dir_all(&copies) {
        Err(error) if error.kind() == ErrorKind::PermissionDenied => fail!(
            "{OF_ANOTHER_USER} Delete {} as an administrator, and try again.",
            copies.display()
        ),
        removed => removed.map_err(|error| io_fault(&copies, &error)),
    }
}

/// Whether only a container can remove the copies, because one of them wrote as somebody else.
pub(crate) fn needs_container(fault: &Fault) -> bool {
    matches!(fault, Fault::Internal(message) if message.starts_with(OF_ANOTHER_USER))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPOSE: &str = "services:
  app:
    volumes:
      - ./config:/app/config:ro
      - ./state:/app/state
      - data:/data
  job:
    volumes: ['./x/../state/:/state:rw', '${SEED:-./seed.txt}:/seed']
volumes:
  data: {}
";

    #[test]
    fn only_what_a_container_may_write_to_is_moved() {
        let own = |text| own_mounts(text, Path::new("/problem"), Path::new("/data/run$s/1"));
        let (text, found) = own(COMPOSE).unwrap();
        let sources: Vec<&Path> = found.iter().map(|each| &*each.source).collect();
        assert_eq!(
            sources,
            ["/problem/state", "/problem/seed.txt"].map(Path::new)
        );
        for mount in [
            "- ./config:/app/config:ro\n",
            "- /data/run$$s/1/writable/0:/app/state\n",
            "- data:/data\n",
            "- /data/run$$s/1/writable/0:/state:rw\n",
            "- /data/run$$s/1/writable/1:/seed\n",
        ] {
            assert!(text.contains(mount), "{mount} {text}");
        }
        // Reading it again finds nothing more to move.
        assert_eq!(own(&text).unwrap(), (text.clone(), Vec::new()));
        let copies = Path::new("/data/run$s/1/writable");
        let built = ["tch-1-app", "tch-1_app", "tch-1-job", "tch-1_job"];
        assert_eq!(writers(&text, copies, "tch-1").unwrap(), built);
        let pulled = text.replace("  job:\n", "  job:\n    image: ${IMAGE:-a@sha256:1}\n");
        assert_eq!(
            writers(&pulled, copies, "tch-1").unwrap()[2..],
            ["a@sha256:1"]
        );
        let none = writers(COMPOSE, copies, "tch-1").unwrap();
        assert_eq!(none, Vec::<String>::new());
        // What an earlier host wrote for other problems must stay the same, byte for byte.
        let untouched = "services: {a: {volumes: [ './c:/c:ro' ]}} # as written\n";
        assert_eq!(own(untouched).unwrap().0, untouched);
        let colon = own_mounts(COMPOSE, Path::new("/problem"), Path::new("/a:b"));
        assert!(colon.unwrap_err().to_string().contains("colon"));
    }

    #[test]
    fn a_copy_is_open_to_the_container_and_the_catalog_stays_as_it_is() {
        let root = tempfile::tempdir().unwrap();
        let (problem, run) = (root.path().join("problem"), root.path().join("run"));
        fs::create_dir_all(problem.join("state/deep")).unwrap();
        fs::write(problem.join("state/deep/a"), "1").unwrap();
        private_directory(&run).unwrap();
        let text = "services: {a: {volumes: ['./state:/s', './missing:/m']}}";
        let (_, copies) = own_mounts(text, &problem, &run).unwrap();
        write_copies(&run, &copies).unwrap();
        let mode = |path: &str| {
            let stat = fs::metadata(run.join(COPIES).join(path)).unwrap();
            stat.permissions().mode() & 0o777
        };
        assert_eq!((mode(""), mode("0"), mode("0/deep")), (0o700, 0o777, 0o777));
        assert_eq!((mode("0/deep/a"), mode("1")), (0o666, 0o777));
        fs::write(run.join(COPIES).join("0/deep/a"), "2").unwrap();
        assert_eq!(fs::read(problem.join("state/deep/a")).unwrap(), b"1");
        assert!(!problem.join("missing").exists());
        // A new environment never starts with what another one left.
        write_copies(&run, &copies).unwrap();
        assert_eq!(fs::read(run.join(COPIES).join("0/deep/a")).unwrap(), b"1");
        remove_copies(&run).unwrap();
        remove_copies(&run).unwrap();
        assert!(!run.join(COPIES).exists());
        std::os::unix::fs::symlink(&problem, run.join(COPIES)).unwrap();
        assert!(remove_copies(&run).is_err() && problem.join("state").exists());
    }
}
