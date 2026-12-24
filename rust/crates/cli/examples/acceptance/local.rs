//! The competition on the executable's own host, across a restart.

use std::ffi::OsStr;
use std::time::Instant;

use serde_json::Value;
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;

use crate::event::{DOCKER, Site, battle, docker, expect, hello, running};
use crate::terminal::Terminal;
use crate::{Setup, Simulator};

struct Host {
    terminal: Terminal,
    site: Site,
}

impl Host {
    async fn start(setup: &Setup) -> Result<Self> {
        let mut arguments: Vec<&OsStr> = vec!["start".as_ref()];
        match &setup.simulator {
            Simulator::Off => arguments.push("--no-simulator".as_ref()),
            Simulator::Managed => {}
            Simulator::Binary(path) => {
                arguments.extend(["--simulator-binary".as_ref(), path.as_os_str()]);
            }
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

pub async fn compete(setup: &Setup) -> Result<()> {
    let host = Host::start(setup).await?;
    let mut events = vec![battle(&host.site).await?];
    if !matches!(setup.simulator, Simulator::Off) {
        events.push(hello(&host.site).await?);
    }
    let mut flag = String::new();
    if setup.docker {
        let event = docker(&host.site).await?;
        flag = running(&host.site, &event, 0).await?;
        events.push(event);
    }
    let mut scores = Vec::<Value>::new();
    for event in &events {
        scores.push(event.problem(&host.site, 0).await?["score"].take());
    }
    host.stop(setup)?;
    let host = Host::start(setup).await?;
    println!("restarted");
    for (event, score) in events.iter().zip(&scores) {
        let kept = event.problem(&host.site, 0).await?;
        let what = format!("{} keeps its score", event.problem);
        expect(&what, &kept["score"], score)?;
        if event.problem == DOCKER && running(&host.site, event, 0).await? != flag {
            fail!("The resumed containers have another flag.");
        }
    }
    for event in &events {
        println!("{} is torn down", event.problem);
        event.tear_down(&host.site).await?;
    }
    host.stop(setup)?;
    println!("{}", setup.run(&["clear".as_ref(), "--yes".as_ref()])?);
    Ok(())
}
