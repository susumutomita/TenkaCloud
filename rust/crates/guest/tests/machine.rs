//! A machine from a disk that `tenkacloud simulator prepare` made:
//! `TENKACLOUD_MACHINE_DISK=<file> cargo test -p tenkacloud-guest -- --ignored`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use tenkacloud_core::engine::TerminalHandlers;
use tenkacloud_core::platform::Platform;
use tenkacloud_guest::Guests;
use tenkacloud_simulator::{Condition, Machine, Machines, Progress};
use tokio::task::LocalSet;
use tokio::time::{Instant, sleep};

const ID: &str = "i-0123456789abcdef0";

struct Clock;

impl Platform for Clock {
    fn now(&self) -> i64 {
        0
    }
    fn random(&self, bytes: &mut [u8]) {
        getrandom::fill(bytes).unwrap();
    }
    fn log(&self, message: &str) {
        println!("{message}");
    }
    fn sleep(&self, milliseconds: u64) -> LocalBoxFuture<'static, ()> {
        Box::pin(sleep(Duration::from_millis(milliseconds)))
    }
    fn ports_free(&self, _: Vec<u16>, _: String) -> LocalBoxFuture<'static, bool> {
        unreachable!()
    }
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        tokio::task::spawn_local(task);
    }
}

#[derive(Default)]
struct Screen {
    shown: RefCell<String>,
    ended: RefCell<Option<Option<i32>>>,
}

impl TerminalHandlers for Screen {
    fn on_data(&self, chunk: &str) {
        self.shown.borrow_mut().push_str(chunk);
    }
    fn on_exit(&self, code: Option<i32>) {
        *self.ended.borrow_mut() = Some(code);
    }
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let from = Instant::now();
    while !done() {
        assert!(from.elapsed() < Duration::from_secs(600), "{what}");
        sleep(Duration::from_millis(100)).await;
    }
    println!("{what}: {:?}", from.elapsed());
}

fn machine() -> Machine {
    let user_data = "#!/bin/bash\n\
        dnf install -y nginx\n\
        TOKEN=$(curl -sX PUT http://169.254.169.254/latest/api/token \
        -H 'X-aws-ec2-metadata-token-ttl-seconds: 60')\n\
        curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
        http://169.254.169.254/latest/meta-data/public-hostname > /usr/share/nginx/html/index.html\n\
        systemctl enable --now nginx\n";
    Machine {
        id: ID.to_owned(),
        memory_mib: 1024,
        ip: Ipv4Addr::new(10, 99, 1, 4),
        prefix: 24,
        host_name: "ip-10-99-1-4".to_owned(),
        user_data: user_data.into(),
        metadata: BTreeMap::from([("public-hostname".to_owned(), "a.simulator.invalid".into())]),
    }
}

impl Screen {
    async fn shows(&self, what: &str, expected: &[&str]) {
        let from = Instant::now();
        let shown = || {
            let shown = self.shown.borrow();
            expected.iter().all(|part| shown.contains(part))
        };
        while !shown() {
            let patient = from.elapsed() < Duration::from_secs(60);
            assert!(patient, "{what}: {:?}", self.shown.borrow());
            sleep(Duration::from_millis(100)).await;
        }
        println!("{what}: {:?}", from.elapsed());
    }
}

async fn page(guests: &Guests) -> String {
    let request = b"GET / HTTP/1.0\r\nHost: a\r\n\r\n";
    let answer = guests.exchange(ID, 80, request, b"\0").await;
    answer.map_or_else(
        |fault| fault.to_string(),
        |answer| String::from_utf8(answer).unwrap(),
    )
}

async fn command(guests: &Guests, name: &str, script: &str) -> Progress {
    guests.run(ID, name, script.to_owned(), 60);
    until(name, || guests.progress(name) != Progress::Runs).await;
    guests.progress(name)
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "needs a machine disk"]
async fn a_machine_serves_takes_commands_and_survives_the_host() {
    let disk = PathBuf::from(std::env::var_os("TENKACLOUD_MACHINE_DISK").unwrap());
    let temporary = tempfile::tempdir().unwrap();
    let directory = temporary.path().join("guests");
    let open = || Guests::open(&disk, &directory, Rc::new(Clock));
    LocalSet::new()
        .run_until(async {
            let guests = open().unwrap();
            guests.keep(vec![machine()]);
            assert_eq!(guests.condition(ID), Condition::Starts);
            until("starts", || guests.condition(ID) != Condition::Starts).await;
            assert_eq!(guests.condition(ID), Condition::Runs);
            let shown = page(&guests).await;
            assert!(shown.starts_with("HTTP/1.1 200 OK\r\n"), "{shown}");
            assert!(shown.ends_with("\r\n\r\na.simulator.invalid"), "{shown}");

            let progress =
                command(&guests, "stop", "systemctl stop nginx; echo done; exit 3").await;
            let Progress::Ended(ran) = progress else {
                panic!("{progress:?}");
            };
            assert_eq!((ran.code, &*ran.output), (Some(3), "done\n"));
            assert_eq!(
                page(&guests).await,
                "The machine does not answer at port 80."
            );
            guests.run(ID, "slow", "sleep 30".to_owned(), 1);
            until("slow", || guests.progress("slow") != Progress::Runs).await;
            assert_eq!(guests.progress("slow"), Progress::TimedOut);

            for turn in 0..2 {
                let screen = Rc::new(Screen::default());
                let shell = guests.terminal(ID, Rc::clone(&screen) as _).await.unwrap();
                shell.resize(100, 30).unwrap();
                screen.shows("prompt", &["$ "]).await;
                shell
                    .write("whoami; sudo systemctl start nginx; tty\n")
                    .unwrap();
                screen.shows("answer", &["/dev/hvc1"]).await;
                sleep(Duration::from_secs(1)).await;
                shell.write("stty size; echo 端末\n").unwrap();
                screen.shows("size", &["30 100", "\r\n端末"]).await;
                assert!(screen.shown.borrow().contains("\rssm-user\r\n"));
                if turn == 0 {
                    shell.write("exit 7\n").unwrap();
                } else {
                    shell.kill();
                }
                shell.closed().await.unwrap();
                let code = if turn == 0 { Some(7) } else { None };
                assert_eq!(*screen.ended.borrow(), Some(code), "{:?}", screen.shown);
            }
            assert!(page(&guests).await.starts_with("HTTP/1.1 200 OK\r\n"));

            // The next process finds a disk with everything on it.
            guests.close().await;
            let guests = open().unwrap();
            guests.keep(vec![machine()]);
            until("starts again", || guests.condition(ID) != Condition::Starts).await;
            assert_eq!(guests.condition(ID), Condition::Runs);
            assert!(page(&guests).await.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(matches!(
                command(&guests, "off", "systemctl poweroff").await,
                Progress::Ended(_) | Progress::Lost
            ));
            until("off", || guests.condition(ID) != Condition::Runs).await;
            let ended = Condition::Ended("The machine was shut down.".to_owned());
            assert_eq!(guests.condition(ID), ended);
            guests.keep(Vec::new());
            until("removed", || !directory.join(ID).exists()).await;
            guests.close().await;
        })
        .await;
}
