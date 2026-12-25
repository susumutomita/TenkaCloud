//! The competition on the executable's own host, across a restart.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::event::{
    DOCKER, Event, PAGE, STACK, Site, VIEWER, application, battle, docker, expect, hello, page,
    register, rematch, running, viewer,
};
use crate::load::{Match, hold, peak_memory, processor_ms};
use crate::terminal::Terminal;
use crate::{Setup, Simulator, io};

/// What `START` asks of the Simulator.
const SDK_DIRECTORY: &str = "-aws-sdk-dir";

/// An application's own start script: it starts a Simulator, deploys into it, and then waits.
const START: &str = r#"#!/bin/sh
set -eu
sdk=$PWD/run/sdk
mkdir -p run
rm -rf "$sdk"
"$TENKA_SIMULATOR" --listen 127.0.0.1:0 --aws-sdk-dir "$sdk" &
simulator=$!
trap 'kill $simulator; echo stopped >> ended.log' EXIT
trap 'exit 130' INT TERM
until [ -s "$sdk/endpoint" ]; do sleep 0.1; done
value() { sed -n "s/^$1 *= *//p" "$sdk/emulator_credentials"; }
curl --silent --show-error --fail --noproxy '*' --cacert "$sdk/ca.pem" --output /dev/null \
  --user "$(value aws_access_key_id):$(value aws_secret_access_key)" \
  --aws-sigv4 aws:amz:us-east-1:cloudformation \
  --data Action=CreateStack --data Version=2010-05-15 --data "StackName=$STACK" \
  --data-urlencode TemplateBody@template.json "$(cat "$sdk/endpoint")/"
echo "The order desk is open"
wait
"#;

/// Writes the application, which knows nothing of TenkaCloud.
fn write_application(directory: &Path) -> std::io::Result<()> {
    fs::create_dir(directory)?;
    let make = format!("local:\n\t@STACK={STACK} sh start.sh\n");
    fs::write(directory.join("Makefile"), make)?;
    fs::write(directory.join("start.sh"), START)?;
    let template = json!({
        "Resources": {
            "Desk": {
                "Type": "AWS::SSM::Parameter",
                "Properties": { "Name": "/desk/open", "Type": "String", "Value": "yes" },
            },
        },
    });
    fs::write(directory.join("template.json"), template.to_string())
}

/// Writes a catalog whose problems have functions.
fn write_catalog(directory: &Path) -> std::io::Result<()> {
    let fixtures = "../../../scripts/problem-pack/test/fixtures/ci-catalog/current/challenges";
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join(fixtures);
    for id in [PAGE, VIEWER] {
        let (source, problem) = (fixtures.join(id), directory.join("challenges").join(id));
        fs::create_dir_all(&problem)?;
        for name in ["metadata.json", "simulation.json", "template.yaml"] {
            fs::copy(source.join(format!("{name}.fixture")), problem.join(name))?;
        }
        // Every problem of a catalog has both.
        for name in ["README.md", "README.ja.md"] {
            fs::write(problem.join(name), id)?;
        }
    }
    Ok(())
}

struct Host {
    terminal: Terminal,
    site: Site,
}

impl Host {
    /// With other problems than the executable's own if `catalog` names some.
    async fn start(setup: &Setup, catalog: Option<&Path>) -> Result<Self> {
        let mut arguments: Vec<&OsStr> = vec!["start".as_ref()];
        match &setup.simulator {
            Simulator::Off => arguments.push("--no-simulator".as_ref()),
            Simulator::BuiltIn => arguments.push("--built-in-simulator".as_ref()),
            Simulator::Managed => {}
            Simulator::Binary(path) => {
                arguments.extend(["--simulator-binary".as_ref(), path.as_os_str()]);
            }
        }
        let own = setup.home.path().join("Order Desk");
        if own.exists() {
            arguments.extend(["--application".as_ref(), own.as_os_str()]);
        }
        if let Some(catalog) = catalog {
            arguments.extend(["--catalog".as_ref(), catalog.as_os_str()]);
        }
        let began = Instant::now();
        let mut terminal = Terminal::open(setup, &arguments, &[])?;
        terminal.wait_for("Ctrl+C or tenkacloud down").await?;
        let site = Site::enter(
            terminal.after("Host console: ")?,
            terminal.after("Participant portal: ")?,
            &terminal.after("Organizer key (shown once): ")?,
        )
        .await?;
        println!("host ready after {:.1} s", began.elapsed().as_secs_f64());
        Ok(Self { terminal, site })
    }

    /// Whether its Simulator can start for an application of its own. A downloaded release may be
    /// older than that; an executable that the caller chose must not be.
    fn starts_applications(&self, setup: &Setup) -> Result<bool> {
        let binary = match &setup.simulator {
            Simulator::Off | Simulator::BuiltIn => return Ok(false),
            Simulator::Managed => self.downloaded()?,
            Simulator::Binary(path) => path.clone(),
        };
        let help = Command::new(&binary).arg("--help").output().map_err(io)?;
        let help = [help.stdout, help.stderr].concat();
        if String::from_utf8_lossy(&help).contains(SDK_DIRECTORY) {
            return Ok(true);
        }
        let reason = format!("{} has no {SDK_DIRECTORY}", binary.display());
        if !matches!(setup.simulator, Simulator::Managed) {
            fail!("{reason}, which an application needs.");
        }
        println!("order-desk is left out: {reason}");
        Ok(false)
    }

    fn downloaded(&self) -> Result<PathBuf> {
        let state = PathBuf::from(self.terminal.after("State: ")?);
        let cache = state.with_file_name("simulator-binaries");
        for entry in fs::read_dir(&cache).map_err(io)? {
            let entry = entry.map_err(io)?;
            if entry.file_name().to_string_lossy().starts_with('v') {
                return Ok(entry.path());
            }
        }
        fail!("The host kept no Simulator in {}.", cache.display())
    }

    /// The host's own terminal tells more about a failure than its answers do.
    async fn explain<T>(&self, done: Result<T>) -> Result<T> {
        if done.is_err() {
            // What it showed last may still be on its way.
            tokio::time::sleep(Duration::from_millis(200)).await;
            eprintln!("{}", self.terminal.shown());
        }
        done
    }

    /// Another terminal's `tenkacloud down` ends this one.
    fn stop(mut self, setup: &Setup) -> Result<()> {
        setup.run(&["down".as_ref()])?;
        let status = self.terminal.ended()?;
        if !status.success() {
            fail!("The host ended with {status}:\n{}", self.terminal.shown());
        }
        Ok(())
    }
}

/// What was played before the restart, and must be the same after it.
struct Played {
    events: Vec<Event>,
    scores: Vec<Value>,
    flag: String,
    applications: bool,
}

impl Played {
    async fn play(setup: &Setup, host: &Host) -> Result<Self> {
        let site = &host.site;
        let mut events = vec![battle(site).await?];
        rematch(site, &events[0]).await?;
        if setup.simulated() {
            register(site).await?;
            events.push(hello(site).await?);
        }
        let applications = host.starts_applications(setup)?;
        if applications {
            events.push(application(site).await?);
        }
        let mut flag = String::new();
        if setup.docker {
            let event = docker(site).await?;
            flag = running(site, &event, 0).await?;
            events.push(event);
        }
        let mut scores = Vec::new();
        for event in &events {
            scores.push(event.problem(site, 0).await?["score"].take());
        }
        Ok(Self {
            events,
            scores,
            flag,
            applications,
        })
    }

    async fn finish(&self, site: &Site) -> Result<()> {
        for (event, score) in self.events.iter().zip(&self.scores) {
            let kept = event.problem(site, 0).await?;
            let what = format!("{} keeps its score", event.problem);
            expect(&what, &kept["score"], score)?;
            if event.problem == DOCKER && running(site, event, 0).await? != self.flag {
                fail!("The resumed containers have another flag.");
            }
        }
        for event in &self.events {
            println!("{} is torn down", event.problem);
            event.tear_down(site).await?;
        }
        Ok(())
    }
}

/// 100 people at once in 20 teams, while another event comes and goes every minute.
async fn carry(host: &Host, time: Duration) -> Result<()> {
    let (site, process) = (&host.site, host.terminal.id());
    let matches = [Match::begin(site, 20).await?];
    let others = async {
        let mut minutes = tokio::time::interval(Duration::from_secs(60));
        loop {
            minutes.tick().await;
            battle(site).await?.tear_down(site).await?;
        }
    };
    let before = processor_ms(process)?;
    let origins = std::slice::from_ref(&site.participant);
    tokio::select! {
        played = hold(&matches, origins, 5, time) => played?,
        failed = others => return failed,
    }
    println!(
        "  {:.1} s of processor time, {:.0} MB of memory at most",
        (processor_ms(process)? - before) / 1_000.0,
        peak_memory(process)?
    );
    Ok(())
}

pub async fn compete(setup: &Setup) -> Result<()> {
    if let Some(time) = setup.load {
        let host = Host::start(setup, None).await?;
        let carried = carry(&host, time).await;
        host.explain(carried).await?;
        return host.stop(setup);
    }
    let own = setup.home.path().join("Order Desk");
    if setup.applications() {
        write_application(&own).map_err(io)?;
    }
    let host = Host::start(setup, None).await?;
    let played = Played::play(setup, &host).await;
    let played = host.explain(played).await?;
    host.stop(setup)?;
    if played.applications && fs::read_to_string(own.join("ended.log")).map_err(io)? != "stopped\n"
    {
        fail!("The application did not end with the host.");
    }
    // Saved events keep their problems, whatever the restarted host offers.
    let other = setup.home.path().join("other-problems");
    if setup.simulated() {
        write_catalog(&other).map_err(io)?;
    }
    let host = Host::start(setup, setup.simulated().then_some(&other)).await?;
    println!("restarted");
    let finished = async {
        if setup.simulated() {
            page(&host.site).await?.tear_down(&host.site).await?;
            viewer(&host.site).await?.tear_down(&host.site).await?;
        }
        played.finish(&host.site).await
    };
    let finished = finished.await;
    host.explain(finished).await?;
    host.stop(setup)?;
    println!("{}", setup.run(&["clear".as_ref(), "--yes".as_ref()])?);
    Ok(())
}
