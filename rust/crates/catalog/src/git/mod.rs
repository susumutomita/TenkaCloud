//! Fetching one pinned commit over Git's smart HTTP protocol, without a Git executable.
//!
//! The server is not trusted: every received object is identified by hashing its bytes, and the
//! tree that gets written is the one reached from the requested commit's own hash.

mod checkout;
mod objects;
mod packet;
mod protocol;

use std::path::Path;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::https::Https;
pub use crate::source::GitRequest;
use crate::source::{check_reference, checked_repository, is_hex};

/// Where Git catalogs come from. Tests supply one that needs no network.
pub trait GitRemote {
    /// The full commit `reference` names now.
    fn resolve(&self, url: &str, reference: &str) -> Result<String>;
    /// Writes the pinned tree into an empty directory and returns its executable files, as
    /// slash-separated paths below `destination`.
    fn fetch(&self, request: &GitRequest, destination: &Path) -> Result<Vec<String>>;
}

/// Public repositories over verified HTTPS, through the environment's proxy if it names one.
pub struct HttpsGit;

impl GitRemote for HttpsGit {
    fn resolve(&self, url: &str, reference: &str) -> Result<String> {
        let url = checked_repository(url)?;
        if is_hex(reference, 40) {
            return Ok(reference.to_ascii_lowercase());
        }
        check_reference(reference)?;
        let names = reference_names(reference);
        let https = Https::new()?;
        let rows = protocol::Session::open(&https, &url)?.references(&names)?;
        single_commit(&rows)
    }

    fn fetch(&self, request: &GitRequest, destination: &Path) -> Result<Vec<String>> {
        let https = Https::new()?;
        let pack = protocol::Session::open(&https, &request.url)?.pack(&request.commit)?;
        let objects = objects::Objects::read(&pack)?;
        checkout::write(&objects, &request.commit, &request.subdir, destination)
    }
}

/// `git ls-remote` patterns for a branch, tag, `HEAD` or full ref name.
fn reference_names(reference: &str) -> Vec<String> {
    if reference == "HEAD" || reference.starts_with("refs/heads/") {
        vec![reference.to_owned()]
    } else if reference.starts_with("refs/tags/") {
        vec![reference.to_owned(), format!("{reference}^{{}}")]
    } else {
        vec![
            format!("refs/heads/{reference}"),
            format!("refs/tags/{reference}"),
            format!("refs/tags/{reference}^{{}}"),
        ]
    }
}

/// An annotated tag counts as the commit it points at; a branch and tag that differ are refused.
fn single_commit(rows: &[(String, String)]) -> Result<String> {
    let peeled = rows.iter().any(|(_, name)| name.ends_with("^{}"));
    let mut commits: Vec<&String> = rows
        .iter()
        .filter(|(_, name)| !peeled || !name.starts_with("refs/tags/") || name.ends_with("^{}"))
        .map(|(commit, _)| commit)
        .collect();
    commits.sort();
    commits.dedup();
    match commits[..] {
        [commit] => Ok(commit.clone()),
        _ => fail!("Catalog ref is missing or ambiguous; specify a full commit"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::io::{Cursor, Write};
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};

    use tempfile::TempDir;
    use tenkacloud_core::error::Fault;
    use url::Url;

    use super::*;
    use crate::https::{Reply, Transport};

    /// A real `git-upload-pack` behind the transport, so no test depends on what we believe a
    /// server answers.
    struct Repository {
        directory: TempDir,
        current: bool,
        posts: RefCell<Vec<Vec<u8>>>,
    }

    /// Git without the repository of whoever runs the tests: a hook names it in these variables.
    fn git() -> Command {
        let mut command = Command::new("git");
        let names = std::env::vars_os().map(|(name, _)| name);
        for name in names.filter(|name| name.to_string_lossy().starts_with("GIT_")) {
            command.env_remove(name);
        }
        command
    }

    impl Repository {
        fn new(current: bool) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let repository = Self {
                directory,
                current,
                posts: RefCell::default(),
            };
            repository.git(&["init", "--quiet", "--initial-branch=main"]);
            repository.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
            repository
        }
        fn git(&self, arguments: &[&str]) -> String {
            let output = git()
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
                .args(arguments)
                .current_dir(self.directory.path())
                .output()
                .unwrap();
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{arguments:?}: {error}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }
        fn commit(&self) -> String {
            self.git(&["add", "--all"]);
            self.git(&["commit", "--quiet", "--allow-empty", "--message=x"]);
            self.git(&["rev-parse", "HEAD"])
        }
        fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.directory.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        fn serve(&self, options: &[&str], input: &[u8]) -> Vec<u8> {
            let mut command = git();
            command.args(["upload-pack", "--stateless-rpc"]);
            command.args(options).arg(".");
            command.current_dir(self.directory.path());
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if self.current {
                command.env("GIT_PROTOCOL", "version=2");
            }
            let mut child = command.spawn().unwrap();
            // A server that refuses the request closes its input early.
            let _ = child.stdin.take().unwrap().write_all(input);
            child.wait_with_output().unwrap().stdout
        }
        fn session(&self) -> protocol::Session<'_> {
            protocol::Session::open(self, &url()).unwrap()
        }
        fn resolve(&self, reference: &str) -> Result<String> {
            single_commit(&self.session().references(&reference_names(reference))?)
        }
        fn checkout(&self, commit: &str, subdir: &str) -> Result<(TempDir, Vec<String>)> {
            let destination = tempfile::tempdir().unwrap();
            let pack = self.session().pack(commit)?;
            let objects = objects::Objects::read(&pack)?;
            let executables = checkout::write(&objects, commit, subdir, destination.path())?;
            Ok((destination, executables))
        }
    }

    fn url() -> Url {
        Url::parse("https://git.example.invalid/team/catalog.git").unwrap()
    }

    fn answer(url: &Url, kind: &str, body: Vec<u8>) -> Reply {
        Reply {
            url: url.clone(),
            content_type: format!("application/x-git-upload-pack-{kind}"),
            body: Box::new(Cursor::new(body)),
        }
    }

    impl Transport for Repository {
        fn get(&self, url: &Url) -> Result<Reply> {
            assert_eq!(
                url.as_str(),
                "https://git.example.invalid/team/catalog.git/info/refs?service=git-upload-pack"
            );
            let mut body = b"001e# service=git-upload-pack\n0000".to_vec();
            body.extend(self.serve(&["--http-backend-info-refs"], b""));
            Ok(answer(url, "advertisement", body))
        }
        fn post(&self, url: &Url, _: &str, current: bool, body: Vec<u8>) -> Result<Reply> {
            assert_eq!(current, self.current);
            let answered = self.serve(&[], &body);
            self.posts.borrow_mut().push(body);
            Ok(answer(url, "result", answered))
        }
    }

    #[test]
    fn a_pinned_commit_is_written_without_git_in_both_protocols() {
        for current in [true, false] {
            let repository = Repository::new(current);
            // Similar large files make the server send deltas.
            let text: String = (0..4000).map(|line| format!("line {line}\n")).collect();
            repository.write("packs/a/one.txt", &text);
            repository.write("packs/a/two.txt", text.replace("line 2000\n", "changed\n"));
            repository.write("packs/a/run.sh", "#!/bin/sh\n");
            repository.write("packs/a/binary", b"\x00\xff\r\n");
            repository.write(".gitattributes", "*.txt text eol=crlf\n");
            repository.git(&["add", "--all"]);
            repository.git(&["update-index", "--chmod=+x", "packs/a/run.sh"]);
            repository.git(&["commit", "--quiet", "--message=x"]);
            let commit = repository.git(&["rev-parse", "HEAD"]);
            repository.git(&["gc", "--quiet"]);
            repository.write("packs/a/one.txt", "later");
            repository.commit();

            let (tree, executables) = repository.checkout(&commit, "").unwrap();
            assert_eq!(executables, ["packs/a/run.sh"]);
            let read = |name: &str| fs::read(tree.path().join("packs/a").join(name)).unwrap();
            assert_eq!(read("one.txt"), text.as_bytes());
            assert_eq!(
                read("two.txt"),
                text.replace("line 2000\n", "changed\n").as_bytes()
            );
            assert_eq!(read("binary"), b"\x00\xff\r\n");
            assert!(tree.path().join(".gitattributes").exists());

            let (tree, executables) = repository.checkout(&commit, "packs/a").unwrap();
            assert_eq!(executables, ["run.sh"]);
            assert!(tree.path().join("one.txt").exists());
            let asked = String::from_utf8_lossy(&repository.posts.borrow()[0]).into_owned();
            assert!(asked.contains(&format!("want {commit}")), "{asked}");
            assert!(asked.contains("deepen 1"), "{asked}");
        }
    }

    #[test]
    fn references_name_one_commit_or_nothing() {
        for current in [true, false] {
            let repository = Repository::new(current);
            let first = repository.commit();
            repository.git(&["tag", "light"]);
            repository.git(&["tag", "--annotate", "--message=x", "annotated"]);
            repository.git(&["branch", "same"]);
            repository.git(&["tag", "same"]);
            repository.git(&["tag", "differs"]);
            let second = repository.commit();
            repository.git(&["branch", "differs"]);
            for (reference, commit) in [
                ("main", &second),
                ("HEAD", &second),
                ("refs/heads/main", &second),
                ("light", &first),
                ("annotated", &first),
                ("refs/tags/annotated", &first),
                ("same", &first),
            ] {
                assert_eq!(
                    &repository.resolve(reference).unwrap(),
                    commit,
                    "{reference}"
                );
            }
            for reference in ["absent", "differs", "mai", "refs/heads/light"] {
                let error = repository.resolve(reference).unwrap_err().to_string();
                assert!(error.contains("missing or ambiguous"), "{error}");
            }
        }
    }

    #[test]
    fn links_and_missing_roots_are_refused() {
        let repository = Repository::new(true);
        repository.write("safe/nested/file", "x");
        let root = repository.directory.path().to_owned();
        symlink("/etc", root.join("pack")).unwrap();
        symlink("safe", root.join("parent")).unwrap();
        let commit = repository.commit();
        let refused = |subdir: &str| {
            repository
                .checkout(&commit, subdir)
                .unwrap_err()
                .to_string()
        };
        assert!(refused("pack").contains("symbolic link"));
        assert!(refused("parent/nested").contains("symbolic link"));
        assert!(refused("absent").contains("was not found"));
        assert!(refused("safe/nested/file").contains("was not found"));
        assert!(refused("").contains("symbolic link"));
        assert!(repository.checkout(&commit, "safe/nested").is_ok());
        let unknown = repository.checkout(&"a".repeat(40), "");
        assert!(unknown.is_err());
    }

    #[test]
    fn damaged_packs_are_refused() {
        let repository = Repository::new(true);
        repository.write("file", "content");
        let commit = repository.commit();
        let pack = repository.session().pack(&commit).unwrap();
        assert!(objects::Objects::read(&pack).is_ok());
        for position in [0, 8, 14, pack.len() / 2, pack.len() - 1] {
            let mut damaged = pack.clone();
            damaged[position] ^= 1;
            assert!(objects::Objects::read(&damaged).is_err(), "{position}");
        }
        for length in [0, 11, 20, pack.len() - 1] {
            assert!(objects::Objects::read(&pack[..length]).is_err(), "{length}");
        }
        // An intact pack without the requested commit proves nothing about it.
        let objects = objects::Objects::read(&pack).unwrap();
        let destination = tempfile::tempdir().unwrap();
        let other = checkout::write(&objects, &"b".repeat(40), "", destination.path());
        assert!(
            other
                .unwrap_err()
                .to_string()
                .contains("did not send object")
        );
    }

    #[test]
    fn unsafe_requests_never_reach_the_network() {
        for (url, reason) in [
            ("ssh://git@example.invalid/x.git", "HTTPS"),
            ("git@example.invalid:x.git", "HTTPS"),
            ("https://u:p@example.invalid/x.git", "credentials"),
            ("https://example.invalid/x.git#y", "fragment"),
        ] {
            let error = HttpsGit.resolve(url, "main").unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
        }
        let url = "https://example.invalid/x.git";
        for reference in ["", "-x", "a..b", "a b", "a^{commit}", "--upload-pack=x"] {
            let error = HttpsGit.resolve(url, reference).unwrap_err().to_string();
            assert!(error.contains("Invalid catalog ref"), "{error}");
        }
        let commit = "ABCDEF0123456789abcdef0123456789abcdef01";
        let resolved = HttpsGit.resolve(url, commit).unwrap();
        assert_eq!(resolved, commit.to_ascii_lowercase());
        for commit in ["main", "HEAD", &commit[..12], &format!("{commit}0")] {
            let error: Fault = GitRequest::new(url, commit, None).unwrap_err();
            assert!(error.to_string().contains("40-character"), "{error}");
        }
        let request = GitRequest::new(url, commit, Some("./packs//cloud/")).unwrap();
        assert_eq!(request.subdir, "packs/cloud");
    }
}
