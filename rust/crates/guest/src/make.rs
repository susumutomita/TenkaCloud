//! Makes the disk that machines begin with: the image that Amazon publishes for virtual machines,
//! with an agent that runs commands in it, and with packages for a machine without the Internet.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::js::hex;
use tenkacloud_core::platform::Platform;
use tenkacloud_files::{create_new, private_directory};
use tenkacloud_https::message::{Request, Transport};
use tenkacloud_simulator::{Condition, Machine};
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::sleep;
use url::Url;

use crate::base::{digest, qemu};
use crate::machine::{DISK, Guest, Origin};
use crate::{Shortcut, at, gone};

/// Where Amazon publishes its packages.
pub const PUBLISHER: &str = "https://cdn.amazonlinux.com";
const IMAGE: &str = "https://cdn.amazonlinux.com/al2023/os-images/2023.12.20261112.0/kvm/al2023-kvm-2023.12.20261112.0-kernel-6.1-x86_64.xfs.gpt.qcow2";
const IMAGE_SIZE: usize = 1_768_226_816;
const IMAGE_DIGEST: &str = "ef0fe2cdda2f6a8931dad1e1c66cb21d9f6b49c85e6025b185371e90028ea7e9";
/// The packages of the same release. The image has the key of their signatures.
const PACKAGES: &str =
    "/al2023/core/guids/707b7dfd96f868bd1650473d34d918a106283766d54260bc446abe9beefb6523/x86_64/";
/// A part is short enough for a slow connection to bring it in time.
const PART: usize = 16 * 1024 * 1024;
const ATTEMPTS: u32 = 4;
const PATIENCE: Duration = Duration::from_secs(45 * 60);
const LOOK: Duration = Duration::from_secs(1);

/// Gives the machine its agent, with which this process can go on.
fn beginning() -> String {
    format!(
        "#!/bin/bash\n\
         cat > /etc/yum.repos.d/tenkacloud-make.repo <<'REPOSITORY'\n\
         [tenkacloud-make]\n\
         name=Amazon Linux 2023\n\
         baseurl=http://169.254.169.254{PACKAGES}\n\
         enabled=1\n\
         gpgcheck=1\n\
         gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-amazon-linux-2023\n\
         REPOSITORY\n\
         dnf install -y --disablerepo='*' --enablerepo=tenkacloud-make \
         --setopt=install_weak_deps=False qemu-guest-agent\n\
         # Its rule for the device that starts it is newer than the device.\n\
         udevadm control --reload\n\
         udevadm trigger --action=add --subsystem-match=virtio-ports\n"
    )
}

/// Keeps the packages that problems install, and leaves the machine as if it had never started.
const REST: &str = r#"set -eu
exec 2>&1
kept=/var/local/tenkacloud-packages
from_amazon="dnf --disablerepo=* --enablerepo=tenkacloud-make --setopt=install_weak_deps=False -y"
# What dnf downloads without installing it goes with its next transaction, so this comes first.
$from_amazon install createrepo_c
mkdir -p $kept /root/downloaded
$from_amazon install --downloadonly --downloaddir=/root/downloaded nginx python3
mv /root/downloaded/*.rpm $kept/
rmdir /root/downloaded
rpm -K $kept/*.rpm
createrepo_c --quiet $kept
rpm -e createrepo_c createrepo_c-libs
rm /etc/yum.repos.d/tenkacloud-make.repo
sed -i 's/^enabled *= *1/enabled=0/' /etc/yum.repos.d/*.repo
cat > /etc/yum.repos.d/tenkacloud-packages.repo <<REPOSITORY
[tenkacloud-packages]
name=Packages of Amazon Linux 2023 that this disk brings
baseurl=file://$kept
enabled=1
gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-amazon-linux-2023
metadata_expire=never
REPOSITORY
dnf clean all
dnf install -y --downloadonly nginx python3
dnf clean all
rm -f /etc/systemd/network/*cloud-init* /etc/hostname
cloud-init clean --logs
sync
"#;

/// The directory of the work, which ends with it.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        // The next attempt says so if any of it is left.
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn part(packages: &dyn Transport, url: &Url, from: usize) -> Result<Vec<u8>> {
    let last = (from + PART).min(IMAGE_SIZE) - 1;
    let request = Request::get(url.clone()).header("range", format!("bytes={from}-{last}"));
    let answer = packages.send(request).await?;
    if answer.status != 206 {
        fail!("{url} answered with {}.", answer.status);
    }
    let bytes = answer.read(PART).await?;
    if bytes.len() != last + 1 - from {
        fail!("{url} ended too early.");
    }
    Ok(bytes)
}

async fn download(packages: &dyn Transport, into: &Path, say: &dyn Fn(&str)) -> Result<()> {
    let url = Url::parse(IMAGE).map_err(gone)?;
    let mut file = create_new(into).map_err(at(into))?;
    let mut digest = Sha256::new();
    let mut from = 0;
    while from < IMAGE_SIZE {
        let mut attempt = 1;
        let bytes = loop {
            match part(packages, &url, from).await {
                Ok(bytes) => break bytes,
                Err(fault) if attempt == ATTEMPTS => return Err(fault),
                Err(_) => sleep(Duration::from_secs(1 << attempt)).await,
            }
            attempt += 1;
        };
        file.write_all(&bytes).map_err(at(into))?;
        digest.update(&bytes);
        let tenths = |bytes: usize| bytes * 10 / IMAGE_SIZE;
        if tenths(from + bytes.len()) > tenths(from) {
            say(&format!("  {} %", 10 * tenths(from + bytes.len())));
        }
        from += bytes.len();
    }
    if hex(&digest.finalize()) != IMAGE_DIGEST {
        fail!("{url} is not the image that this executable was made for.");
    }
    Ok(())
}

/// Takes an image that has been downloaded already.
fn copy(image: &Path, into: &Path) -> Result<()> {
    let mut from = File::open(image).map_err(at(image))?;
    let mut copied = create_new(into).map_err(at(into))?;
    io::copy(&mut from, &mut copied).map_err(at(into))?;
    if digest(into)? != IMAGE_DIGEST {
        fail!("{} is not {IMAGE}.", image.display());
    }
    Ok(())
}

/// Writes the disk into the new file `output`, from `image` if that is given. It takes a quarter of
/// an hour or longer.
pub async fn make_disk(
    output: &Path,
    image: Option<&Path>,
    packages: Rc<dyn Transport>,
    platform: &Rc<dyn Platform>,
    say: &dyn Fn(&str),
) -> Result<()> {
    let qemu = qemu()?;
    if output.exists() {
        fail!("{} exists already.", output.display());
    }
    let work = output.with_extension("unfinished");
    if work.exists() {
        fail!(
            "Remove {} first, unless another command uses it.",
            work.display()
        );
    }
    let work = Work(private_directory(&work)?);
    let disk = work.0.join(DISK);
    if let Some(image) = image {
        let (image, disk) = (image.to_owned(), disk.clone());
        let copied = spawn_blocking(move || copy(&image, &disk));
        copied.await.map_err(gone)??;
    } else {
        say("Downloading the image of Amazon Linux 2023 (1.8 GB).");
        download(&*packages, &disk, say).await?;
    }

    say("Starting it once, to prepare it.");
    let short = Shortcut::new(&work.0, &**platform)?;
    let machine = Machine {
        id: "i-disk".to_owned(),
        memory_mib: 2048,
        ip: Ipv4Addr::new(10, 0, 0, 4),
        prefix: 24,
        host_name: "disk".to_owned(),
        user_data: beginning().into_bytes(),
        metadata: BTreeMap::new(),
    };
    let origin = Origin::Image { qemu, packages };
    let guest = Guest::new(machine, short.0.clone(), origin, Rc::clone(platform));
    let ready = Cell::new(false);
    let prepares = async {
        while *guest.condition.borrow() != Condition::Runs {
            sleep(LOOK).await;
        }
        say("Collecting its packages.");
        let ran = guest
            .agent
            .run("/bin/bash", &["-c", REST], PATIENCE)
            .await?;
        match ran {
            Some(ran) if ran.code == Some(0) => {}
            Some(ran) => fail!("The image could not be prepared:\n{}", ran.output),
            None => fail!("The image could not be prepared in time."),
        }
        ready.set(true);
        guest.agent.start("/usr/sbin/poweroff", &[], false).await?;
        std::future::pending::<Result<()>>().await
    };
    let starts = Semaphore::new(1);
    tokio::select! {
        ended = guest.run(&starts) => ended?,
        failed = prepares => failed?,
    }
    if !ready.get() {
        fail!("The machine ended before it was prepared.");
    }
    fs::rename(&disk, output).map_err(at(output))
}
