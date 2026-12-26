//! Participant shells. Only the service a problem declares, built from its participant stage and
//! still owned by this environment, may receive one.

mod pty;
mod session;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::rc::Rc;

use async_trait::async_trait;
use serde_json::Value;
use tenkacloud_core::engine::{AssertCurrent, TerminalHandlers, TerminalProcess};
use tenkacloud_core::error::{Fault, Result};
use tenkacloud_core::fail;

use crate::compose::{ComposeCli, DockerCli};
use crate::problem::service_name;
use crate::unit::ComposeUnit;
use pty::Pty;
use session::{CLEANUP, Cleanup, Identity, WRAPPER};

const UNVERIFIED: &str = "Unable to verify the terminal's Compose configuration.";
const CHANGED: &str = "Terminal container ownership changed.";

/// The commands that inspect and enter one environment's container.
#[derive(Clone)]
struct Inspector {
    docker: DockerCli,
    environment: BTreeMap<OsString, OsString>,
}

fn arguments(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

impl Inspector {
    /// One JSON document, or one per line, as Compose releases differ; an object counts as a list
    /// of itself.
    async fn list(&self, program: &str, args: &[OsString]) -> Result<Vec<Value>> {
        let answer = self.docker.query(program, args, &self.environment).await;
        let Some(answer) = answer else {
            fail!("{UNVERIFIED}")
        };
        match serde_json::from_str(&answer) {
            Ok(Value::Array(items)) => Ok(items),
            Ok(item) => Ok(vec![item]),
            Err(_) => {
                let lines = answer.lines().filter(|line| !line.trim().is_empty());
                let items = lines.map(serde_json::from_str).collect::<Result<_, _>>();
                items.map_err(|_| Fault::internal(UNVERIFIED))
            }
        }
    }

    async fn assert_participant_stage(
        &self,
        cli: ComposeCli,
        project: &[OsString],
        service: &str,
    ) -> Result<()> {
        let mut args = project.to_vec();
        args.extend(arguments(&["config", "--format", "json"]));
        let config = self.list(cli.program(), &args).await?;
        let target = config.first().and_then(|config| {
            let service = config.get("services")?.get(service)?;
            service.get("build")?.get("target")?.as_str()
        });
        if target != Some("participant") {
            fail!("The declared terminal service must build the participant target.");
        }
        Ok(())
    }

    /// The ID of the service's one running container, checked against this environment.
    async fn container(
        &self,
        cli: ComposeCli,
        project: &[OsString],
        unit: &ComposeUnit,
        service: &str,
    ) -> Result<String> {
        let mut args = project.to_vec();
        args.extend(arguments(&[
            "ps",
            "--format",
            "json",
            "--no-trunc",
            service,
        ]));
        let listed = self.list(cli.program(), &args).await?;
        let [listed] = listed.as_slice() else {
            fail!("Terminal container is missing.")
        };
        let field = |name: &str| listed.get(name).and_then(Value::as_str);
        let id = field("ID").filter(|id| container_id(id));
        let owned = field("Project") == Some(&unit.compose_project_name)
            && field("Service") == Some(service)
            && field("State") == Some("running");
        let Some(id) = id.filter(|_| owned) else {
            fail!("Terminal container is missing.")
        };
        let details = self.list("docker", &arguments(&["inspect", id])).await?;
        let [details] = details.as_slice() else {
            fail!("Terminal container is missing.")
        };
        let label = |name: &str| details.pointer("/Config/Labels")?.get(name)?.as_str();
        let compose_path = unit.compose_path.to_str();
        let files = label("com.docker.compose.project.config_files").unwrap_or_default();
        let valid = details.get("Id").and_then(Value::as_str) == Some(id)
            && details.pointer("/State/Running") == Some(&Value::Bool(true))
            && label("com.docker.compose.project") == Some(&unit.compose_project_name)
            && label("com.docker.compose.service") == Some(service)
            && files.split(',').any(|file| Some(file) == compose_path)
            && (!unit.isolated()
                || label("tenkacloud.isolation.generation")
                    == unit.isolation_generation.as_deref());
        if !valid {
            fail!("{CHANGED}");
        }
        Ok(id.to_owned())
    }
}

fn container_id(id: &str) -> bool {
    let digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    id.len() == 64 && id.bytes().all(digit)
}

struct ContainerCleanup {
    inspector: Inspector,
    container: String,
}

#[async_trait(?Send)]
impl Cleanup for ContainerCleanup {
    async fn confirm_gone(&self, identity: &Identity) -> Result<()> {
        let id = self.container.as_str();
        let (pid, start_time) = (&identity.pid, &identity.start_time);
        let args = [
            "exec",
            id,
            "/bin/sh",
            "-c",
            CLEANUP,
            "terminal-cleanup",
            pid,
            start_time,
        ];
        let Inspector {
            docker,
            environment,
        } = &self.inspector;
        if docker
            .query("docker", &arguments(&args), environment)
            .await
            .is_some()
        {
            return Ok(());
        }
        // A container that stopped or is gone holds no shell; a daemon that fails proves nothing.
        let args = [
            "container",
            "ls",
            "--all",
            "--no-trunc",
            "--format",
            "{{json .}}",
        ];
        for container in self.inspector.list("docker", &arguments(&args)).await? {
            let field = |name: &str| container.get(name).and_then(Value::as_str);
            let (Some(listed), Some(state)) = (field("ID"), field("State")) else {
                fail!("{UNVERIFIED}")
            };
            if listed == id && !matches!(state, "exited" | "dead") {
                fail!("Terminal cleanup unconfirmed; admission retained.");
            }
        }
        Ok(())
    }
}

/// Opens a shell in `service`. Access is checked again after every step that takes time.
pub(crate) async fn open(
    docker: &DockerCli,
    unit: &ComposeUnit,
    service: &str,
    handlers: Rc<dyn TerminalHandlers>,
    assert_current: AssertCurrent,
) -> Result<Rc<dyn TerminalProcess>> {
    if !service_name(service) {
        fail!("Invalid declared terminal service.");
    }
    assert_current()?;
    let cli = docker.compose_cli().await?;
    let directory: &Path = &unit.project_directory;
    let project = cli.project(unit, Some(directory))?;
    let inspector = Inspector {
        docker: docker.clone(),
        environment: docker.terminal_environment(unit),
    };
    inspector
        .assert_participant_stage(cli, &project, service)
        .await?;
    assert_current()?;
    let container = inspector.container(cli, &project, unit, service).await?;
    assert_current()?;
    let args = arguments(&[
        "exec",
        "--interactive",
        "--tty",
        "--detach-keys=ctrl-@",
        "-e",
        "TERM=xterm-256color",
        &container,
        "/bin/sh",
        "-c",
        WRAPPER,
    ]);
    let (pty, child) = Pty::spawn("docker", &args, &inspector.environment)
        .map_err(|error| Fault::internal(format!("The terminal could not be started: {error}")))?;
    let cleanup = ContainerCleanup {
        inspector,
        container,
    };
    Ok(session::start(
        pty,
        child,
        Box::new(cleanup),
        handlers,
        assert_current,
    ))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    use tokio::task::LocalSet;

    use super::*;
    use crate::testing::FakeDocker;

    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[derive(Default)]
    struct Browser {
        output: RefCell<String>,
        exit: Cell<Option<Option<i32>>>,
    }

    impl TerminalHandlers for Browser {
        fn on_data(&self, chunk: &str) {
            self.output.borrow_mut().push_str(chunk);
        }
        fn on_exit(&self, code: Option<i32>) {
            assert_eq!(self.exit.replace(Some(code)), None, "exited twice");
        }
    }

    impl Browser {
        async fn until(&self, done: impl Fn(&Self) -> bool) {
            let waited = async {
                while !done(self) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let waited = tokio::time::timeout(Duration::from_secs(10), waited).await;
            assert!(waited.is_ok(), "{:?}", self.output.borrow());
        }
        async fn until_output(&self, text: &str) {
            self.until(|browser| browser.output.borrow().contains(text))
                .await;
        }
    }

    /// Answers the inspections of a correct environment and runs `exec` on this machine.
    fn docker(changes: &[(&str, &str)]) -> FakeDocker {
        let mut script = format!(
            r#"case "$*" in
*"config --format json") echo '{{"services":{{"shell":{{"build":{{"target":"participant"}}}}}}}}';;
*"ps --format json --no-trunc shell") echo '{{"ID":"{ID}","Project":"tch-1","Service":"shell","State":"running"}}';;
"inspect "*) echo '[{{"Id":"{ID}","State":{{"Running":true}},"Config":{{"Labels":{{"com.docker.compose.project":"tch-1","com.docker.compose.service":"shell","com.docker.compose.project.config_files":"/other.yml,/run/tch-1.compose.yml"}}}}}}]';;
"container ls"*) echo '{{"ID":"{ID}","State":"running"}}';;
"exec --interactive --tty --detach-keys=ctrl-@ -e TERM=xterm-256color {ID} "*) shift 7; exec "$@";;
"exec {ID} "*) shift 2; exec "$@";;
esac"#
        );
        for (from, to) in changes {
            assert!(script.contains(from), "{from}");
            script = script.replace(from, to);
        }
        FakeDocker::new(&script)
    }

    struct Opened {
        browser: Rc<Browser>,
        shell: Rc<dyn TerminalProcess>,
        current: Rc<Cell<bool>>,
    }

    async fn try_open(docker: &FakeDocker) -> Result<Opened> {
        let browser = Rc::new(Browser::default());
        let current = Rc::new(Cell::new(true));
        let allowed = Rc::clone(&current);
        let assert_current = move || match allowed.get() {
            true => Ok(()),
            false => Err(Fault::internal("revoked")),
        };
        let unit = ComposeUnit::sample("/run/tch-1.compose.yml");
        let handlers: Rc<dyn TerminalHandlers> = Rc::clone(&browser) as _;
        let shell = open(
            &docker.cli(),
            &unit,
            "shell",
            handlers,
            Rc::new(assert_current),
        )
        .await?;
        Ok(Opened {
            browser,
            shell,
            current,
        })
    }

    #[tokio::test]
    async fn a_shell_is_a_terminal_that_can_be_typed_into_and_resized() {
        let test = async {
            let docker = docker(&[]);
            let Opened { browser, shell, .. } = try_open(&docker).await.unwrap();
            shell
                .write("stty size; echo \"$TERM-$((40+2))\"\n")
                .unwrap();
            browser.until_output("xterm-256color-42").await;
            assert!(browser.output.borrow().contains("24 80"));
            assert!(!browser.output.borrow().contains("TENKACLOUD"));
            shell.resize(120, 40).unwrap();
            shell.write("stty size\n").unwrap();
            browser.until_output("40 120").await;
            shell.write("exit 7\n").unwrap();
            shell.closed().await.unwrap();
            browser.until(|browser| browser.exit.get().is_some()).await;
            assert_eq!(browser.exit.get(), Some(Some(7)));
            assert!(
                docker
                    .calls()
                    .iter()
                    .any(|call| call.contains("terminal-cleanup"))
            );
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn ending_the_session_ends_the_shell_inside_the_container() {
        let test = async {
            for end in ["kill", "detach", "revoked"] {
                let docker = docker(&[]);
                let Opened {
                    browser,
                    shell,
                    current,
                } = try_open(&docker).await.unwrap();
                shell.write("trap '' HUP; echo p''id=$$.\n").unwrap();
                browser.until_output("pid=").await;
                let output = browser.output.borrow().clone();
                let pid = output.rsplit("pid=").next().unwrap();
                let pid = pid.split('.').next().unwrap().to_owned();
                match end {
                    "kill" => shell.kill(),
                    "detach" => shell.write("a\0b").unwrap(),
                    _ => {
                        current.set(false);
                        shell.write("echo late\n").unwrap();
                    }
                }
                shell.closed().await.unwrap();
                browser.until(|browser| browser.exit.get().is_some()).await;
                assert_eq!(browser.exit.get(), Some(None));
                assert!(!browser.output.borrow().contains("late"));
                assert!(!Path::new("/proc").join(pid).exists(), "{end}");
            }
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn a_shell_that_may_still_run_keeps_its_slot() {
        let test = async {
            let failing = ("shift 2; exec \"$@\"", "exit 1");
            let docker_down = docker(&[failing]);
            let Opened { browser, shell, .. } = try_open(&docker_down).await.unwrap();
            shell.write("echo rea''dy\n").unwrap();
            browser.until_output("ready").await;
            shell.kill();
            let refused = shell.closed().await.unwrap_err().to_string();
            assert!(refused.contains("admission retained"), "{refused}");
            browser.until(|browser| browser.exit.get().is_some()).await;
            let gone = (
                "\"State\":\"running\"}';;\n\"exec",
                "\"State\":\"exited\"}';;\n\"exec",
            );
            let removed = docker(&[failing, gone]);
            let Opened { shell, .. } = try_open(&removed).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
            shell.kill();
            shell.closed().await.unwrap();
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn a_shell_that_does_not_announce_itself_is_never_connected() {
        let test = async {
            let silent = docker(&[("shift 7; exec \"$@\"", "echo Error response from daemon")]);
            let Opened { browser, shell, .. } = try_open(&silent).await.unwrap();
            shell.write("id\n").unwrap();
            let refused = shell.closed().await.unwrap_err().to_string();
            assert!(refused.contains("identity was not confirmed"), "{refused}");
            assert_eq!(*browser.output.borrow(), "");
        };
        LocalSet::new().run_until(test).await;
    }

    #[tokio::test]
    async fn only_the_declared_and_owned_container_is_entered() {
        let test = async {
            for (from, to, message) in [
                (
                    "\"participant\"",
                    "\"runtime\"",
                    "must build the participant target",
                ),
                (
                    "\"Project\":\"tch-1\"",
                    "\"Project\":\"tch-2\"",
                    "container is missing",
                ),
                ("\"Running\":true", "\"Running\":false", "ownership changed"),
                (
                    "/run/tch-1.compose.yml",
                    "/run/other.yml",
                    "ownership changed",
                ),
                ("echo '[", "echo '{", "Unable to verify"),
            ] {
                let docker = docker(&[(from, to)]);
                let refused = try_open(&docker).await.err().unwrap().to_string();
                assert!(refused.contains(message), "{refused}");
                let entered = |call: &String| call.contains("--interactive");
                assert!(!docker.calls().iter().any(entered));
            }
        };
        LocalSet::new().run_until(test).await;
    }
}
