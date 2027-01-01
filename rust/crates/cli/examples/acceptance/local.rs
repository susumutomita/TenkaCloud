//! The competition on the executable's own host, across a restart.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tenkacloud_cloud::{Credentials, SimulatorToken, StackReader};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_host::platform::LocalPlatform;
use tenkacloud_https::http::DirectTransport;

use crate::event::{
    DOCKER, Event, PAGE, STACK, Site, VIEWER, application, battle, docker, expect, hello, page,
    rematch, running, viewer,
};
use crate::load::{Match, hold, peak_memory, processor_ms};
use crate::terminal::Terminal;
use crate::{SAMPLES, Setup, io};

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

/// Writes a catalog of the problems whose stacks have functions.
fn write_catalog(directory: &Path) -> std::io::Result<()> {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/samples");
    for id in [PAGE, VIEWER] {
        let problem = Path::new("challenges").join(id);
        let (source, target) = (samples.join(&problem), directory.join(&problem));
        fs::create_dir_all(&target)?;
        for file in fs::read_dir(source)? {
            let file = file?;
            fs::copy(file.path(), target.join(file.file_name()))?;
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
        Self::launch(setup, Some(catalog.unwrap_or(Path::new(SAMPLES)))).await
    }

    async fn launch(setup: &Setup, catalog: Option<&Path>) -> Result<Self> {
        let mut arguments: Vec<&OsStr> = vec![
            "start".as_ref(),
            "--no-browser".as_ref(),
            "--details".as_ref(),
        ];
        if !setup.simulator {
            arguments.push("--no-simulator".as_ref());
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
        terminal.wait_for("Events and results stay.").await?;
        let site = Site::enter(
            terminal.after("Host console: ")?,
            terminal.after("Participant portal: ")?,
            &terminal.after("Organizer key (shown once): ")?,
        )
        .await?;
        println!("host ready after {:.1} s", began.elapsed().as_secs_f64());
        Ok(Self { terminal, site })
    }

    /// Ask the running Simulator itself, independent of the host's event history.
    async fn practice_stacks(&self) -> Result<Vec<String>> {
        let shown = self.terminal.shown();
        let state = shown.lines().find_map(|line| line.strip_prefix("State: "));
        let Some(state) = state else {
            fail!("The host did not show its data directory.")
        };
        let token = Path::new(state)
            .with_file_name("simulator")
            .join("simulator-token");
        let reader = StackReader {
            origin: self.terminal.after("AWS Simulator: ")?,
            region: "ap-northeast-1".into(),
            credentials: Credentials {
                access_key_id: "TCSIMOPERATOR".into(),
                secret_access_key: SimulatorToken::File(token).read()?,
                session_token: None,
                expiration: None,
            },
            transport: Rc::new(DirectTransport::new()),
            platform: Rc::new(LocalPlatform),
        };
        Ok(reader
            .list(&[])
            .await?
            .into_iter()
            .map(|stack| stack.name)
            .filter(|name| name.starts_with("tc-sample-"))
            .collect())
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
}

impl Played {
    async fn play(setup: &Setup, host: &Host) -> Result<Self> {
        let site = &host.site;
        let mut events = vec![battle(site).await?];
        rematch(site, &events[0]).await?;
        if setup.simulator {
            let connections = site
                .organize(
                    "GET",
                    "/api/admin/competitor-accounts",
                    serde_json::Value::Null,
                )
                .await?;
            if connections["items"][0]["verified"] != true {
                tenkacloud_core::fail!("The host did not verify its own simulator.");
            }
            super::event::verify(site).await?;
            events.push(hello(site).await?);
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
    if setup.simulator {
        write_application(&own).map_err(io)?;
    }
    let host = Host::start(setup, None).await?;
    let played = Played::play(setup, &host).await;
    let played = host.explain(played).await?;
    host.stop(setup)?;
    if setup.simulator && fs::read_to_string(own.join("ended.log")).map_err(io)? != "stopped\n" {
        fail!("The application did not end with the host.");
    }
    // Saved events keep their problems, whatever the restarted host offers.
    let other = setup.home.path().join("other-problems");
    if setup.simulator {
        write_catalog(&other).map_err(io)?;
    }
    let host = Host::start(setup, setup.simulator.then_some(&other)).await?;
    println!("restarted");
    let finished = async {
        if setup.simulator {
            page(&host.site).await?.tear_down(&host.site).await?;
            viewer(&host.site).await?.tear_down(&host.site).await?;
        }
        played.finish(&host.site).await
    };
    let finished = finished.await;
    host.explain(finished).await?;
    if setup.simulator {
        // Go straight from a successful deployment to down and clear, without teardown.
        Event::create(&host.site, VIEWER).await?;
        let stacks = host.practice_stacks().await?;
        if !matches!(stacks.as_slice(), [stack] if stack.starts_with(&format!("tc-{VIEWER}-"))) {
            fail!("Expected one {VIEWER} stack before clear, found {stacks:?}.");
        }
    }
    host.stop(setup)?;
    println!("{}", setup.run(&["clear".as_ref(), "--yes".as_ref()])?);
    if setup.simulator {
        let host = Host::start(setup, None).await?;
        if !host.site.events().await?.is_empty() || !host.practice_stacks().await?.is_empty() {
            fail!("An event or a practice stack survived clear.");
        }
        // The registered account must still work without registering it again.
        hello(&host.site).await?.tear_down(&host.site).await?;
        let dual = host
            .terminal
            .shown()
            .contains("This executable includes the Rust Simulator.");
        host.stop(setup)?;
        let pin: Value = serde_json::from_str(include_str!("../../../../../simulator.json"))?;
        if dual || pin.get("rust_sha256").is_some() {
            let bundled = Host::launch(setup, None).await?;
            let result = super::event::verified(&bundled.site).await;
            bundled.stop(setup)?;
            result?;
        }
    }
    Ok(())
}
