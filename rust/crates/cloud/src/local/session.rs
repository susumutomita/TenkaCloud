//! Keeps the managed Simulator alive until the host has drained, then stops only that process.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::lstat;

use crate::local::battle_runtime::not_found;
use crate::local::managed::{Launch, ManagedSimulator, back_up_state};
use crate::local::notice::Notify;
use crate::local::release::Installer;
use crate::local::stop::Stop;
use crate::settings::SimulatorSettings;

const BUNDLE_BUILD: &str = "python3 test/battle/image/build_bundle.py --out <path> in TenkaCloudSimulator (needs Go 1.26.11 and QEMU)";

/// A same-machine Simulator that this host starts and stops.
pub struct Session<'a> {
    pub data_directory: &'a Path,
    /// Replaces the locked official release.
    pub binary: Option<&'a Path>,
    pub battle_bundle: Option<&'a Path>,
    /// Stops the start when the newest release cannot be checked.
    pub update: bool,
    pub installer: &'a Installer,
    pub platform: &'a Rc<dyn Platform>,
    pub notify: &'a Notify,
}

impl Session<'_> {
    /// An explicit path must exist; the default directory is used only when it is present.
    fn bundle(&self) -> Result<Option<PathBuf>> {
        if let Some(explicit) = self.battle_bundle {
            return match lstat(explicit)? {
                Some(_) => Ok(Some(explicit.to_owned())),
                None => Err(not_found(explicit)),
            };
        }
        let default = self.data_directory.join("battle-bundle");
        if lstat(&default)?.is_some() {
            return Ok(Some(default));
        }
        self.notify.info(format!(
            "Battle VM runtime: off. No bundle at {}; Battle problems stay unavailable. Build one with {BUNDLE_BUILD}, or pass --battle-bundle <directory>.",
            default.display()
        ));
        Ok(None)
    }

    async fn install(&self, stop: &Stop) -> Result<PathBuf> {
        let cache = self.data_directory.join("simulator-binaries");
        let install = self.installer.install(&cache, self.update, |from| {
            if let Some(copy) = back_up_state(self.data_directory, from)? {
                let copy = copy.display();
                self.notify.info(format!(
                    "Simulator state copied to {copy} before the update."
                ));
            }
            Ok(())
        });
        tokio::select! {
            biased;
            () = stop.wait() => {
                fail!("Simulator release resolution cancelled; the existing lock was retained.")
            }
            installed = install => installed,
        }
    }

    /// `run` hosts with the started Simulator until the stop it is given, and drains itself. It is
    /// also given the Simulator's binary, for the applications that start one of their own.
    pub async fn host(
        &self,
        stop: &Stop,
        run: impl AsyncFnOnce(&SimulatorSettings, &Path, Stop) -> Result<()>,
    ) -> Result<()> {
        let bundle = self.bundle()?;
        let binary = match self.binary {
            Some(binary) => binary.to_owned(),
            None => self.install(stop).await?,
        };
        let launch = Launch {
            binary: &binary,
            data_directory: self.data_directory,
            battle_bundle: bundle.as_deref(),
            startup: None,
        };
        let simulator = ManagedSimulator::start(launch, self.platform, self.notify, stop).await?;
        if let Some(bundle) = &bundle {
            self.notify
                .info(format!("Battle VM runtime: {}", bundle.display()));
        }
        let (stopping, stopped) = Stop::channel();
        let mut hosting = Box::pin(run(simulator.settings(), &binary, stopped));
        let (finished, unexpected) = tokio::select! {
            biased;
            result = &mut hosting => (Some(result), false),
            () = stop.wait() => (None, false),
            _ = simulator.exited() => (None, true),
        };
        let result = match finished {
            Some(result) => result,
            None => {
                stopping.stop();
                hosting.await
            }
        };
        simulator.stop().await;
        result?;
        if unexpected {
            fail!(
                "Managed Simulator exited unexpectedly. The local host was stopped; retained data and token remain. Restart TenkaCloud after checking local resources. No real AWS fallback was attempted."
            );
        }
        Ok(())
    }
}
