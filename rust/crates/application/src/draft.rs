//! The first version of a problem for an application that has none.

use std::fs::{self, DirBuilder, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_files::{io_fault, lstat};

use crate::definition::{SINGLE_CHECK, is_application_problem};
use crate::source::{cdk_projects, start_command};

/// A complete answer check in a few lines, to be replaced by the organizer's own question.
const STACK_NAME_CHECK: &str = include_str!("stack-name.sh");
const MAX_ID: usize = 28;

fn draft_id(application: &str) -> String {
    let lower = application.to_lowercase();
    let words = lower.split(|character: char| !character.is_ascii_alphanumeric());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let mut name = words.join("-");
    name.truncate(MAX_ID);
    let name = name.strip_suffix('-').unwrap_or(&name);
    match name.len() {
        0 => "app-local".into(),
        1 | 2 => format!("app-{name}"),
        _ => name.to_owned(),
    }
}

fn draft_metadata(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "category": "Challenge",
        "status": "draft",
        "difficulty": 1,
        "estimatedDuration": "30 分",
        "shortDescription": format!("{name} が動く環境を調べる問題です。"),
        "description": "取り込んだアプリの下書きです。問題文、配点、checks を書き換えて使ってください。",
        "instructions": "この環境では、アプリが AWS のスタックとしてデプロイされています。\n\nデプロイされたスタックの名前を 1 つ答えてください。",
        "tags": ["application"],
        "exposedPorts": [{ "port": 443, "name": "アプリの画面と AWS API (HTTPS)" }],
        "learningGoals": ["アプリがどのスタックで構成されているかを読み取る"],
        "runtime": { "provider": "aws", "engine": "application", "entry": "application.json" },
        "scoring": { "kind": "verify", "points": 100 },
        "i18n": {
            "en": {
                "name": name,
                "shortDescription": format!("Explore an environment in which {name} runs."),
                "description": "A draft for an imported application. Replace the text, points and checks.",
                "instructions": "The application runs as AWS stacks in this environment.\n\nAnswer with the name of one deployed stack.",
                "learningGoals": ["Read which stacks an application consists of"],
            },
        },
    })
}

pub struct Draft {
    pub directory: PathBuf,
    pub created: bool,
}

fn private_directory(path: &Path) -> Result<()> {
    let made = DirBuilder::new().recursive(true).mode(0o700).create(path);
    made.map_err(|error| io_fault(path, &error))
}

/// The problem directory of `path`. An application itself gets a draft under `drafts`, made once
/// from its own files; the application's directory is only read.
pub fn problem_directory(path: &Path, drafts: &Path) -> Result<Draft> {
    if is_application_problem(path)? {
        return Ok(Draft {
            directory: path.to_owned(),
            created: false,
        });
    }
    let Some(start) = start_command(path)? else {
        fail!(
            "{} is not an application problem, and it has no \"local\" target in a Makefile and no \"local\" script in a package.json. Name a problem directory with an application.json instead.",
            path.display()
        );
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let id = draft_id(&name);
    let directory = drafts.join(&id);
    if lstat(&directory)?.is_some() {
        return Ok(Draft {
            directory,
            created: false,
        });
    }
    private_directory(drafts)?;
    let staged = drafts.join(format!(".{id}.new"));
    if lstat(&staged)?.is_some() {
        fs::remove_dir_all(&staged).map_err(|error| io_fault(&staged, &error))?;
    }
    private_directory(&staged.join("checks"))?;
    let write = |name: &str, content: String| {
        let path = staged.join(name);
        fs::write(&path, content).map_err(|error| io_fault(&path, &error))
    };
    let formatted = |value: &Value| Ok::<_, serde_json::Error>(format!("{value:#}\n"));
    write("metadata.json", formatted(&draft_metadata(&id, &name))?)?;
    let settings = json!({
        "version": 1,
        "directory": path,
        "command": start.command,
        "checks": { SINGLE_CHECK: { "command": ["./checks/stack-name.sh"] } },
    });
    write("application.json", formatted(&settings)?)?;
    write("checks/stack-name.sh", STACK_NAME_CHECK.into())?;
    let check = staged.join("checks/stack-name.sh");
    fs::set_permissions(&check, Permissions::from_mode(0o700))
        .and_then(|()| fs::rename(&staged, &directory))
        .map_err(|error| io_fault(&directory, &error))?;
    Ok(Draft {
        directory,
        created: true,
    })
}

/// What the organizer is told about an application that the host read.
pub fn describe_application(path: &Path) -> Result<String> {
    let start = match start_command(path)? {
        Some(start) => format!("{} ({})", start.command.join(" "), start.file),
        None => "set".into(),
    };
    let projects = cdk_projects(path);
    let projects = match projects.is_empty() {
        true => "none found".into(),
        false => projects.join(", "),
    };
    Ok(format!("start command: {start}; CDK: {projects}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_made_from_the_name_of_the_directory() {
        for (name, id) in [
            ("Order Desk", "order-desk"),
            ("__ab__", "app-ab"),
            ("注文", "app-local"),
            (
                "a-very-long-application-name-with-words",
                "a-very-long-application-name",
            ),
            (
                "abcdefghijklmnopqrstuvwxyz-1-2",
                "abcdefghijklmnopqrstuvwxyz-1",
            ),
            (
                "abcdefghijklmnopqrstuvwxyza-1",
                "abcdefghijklmnopqrstuvwxyza",
            ),
        ] {
            assert_eq!(draft_id(name), id);
        }
    }

    #[test]
    fn a_directory_without_a_start_command_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let refused = problem_directory(root.path(), &root.path().join("drafts"));
        let refused = refused.err().unwrap().to_string();
        assert!(
            refused.contains("is not an application problem"),
            "{refused}"
        );
        assert!(!root.path().join("drafts").exists());
    }
}
