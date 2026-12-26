//! The network of one virtual machine: a gateway in this process, and nothing behind it.
//!
//! QEMU passes every Ethernet frame over a socket of its own. The gateway answers the metadata
//! address, and opens connections to the ports of the machine. It forwards nothing, so a machine
//! reaches neither this computer nor the machines of others nor the Internet.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::io;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, ready};

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, IpCidr, IpListenEndpoint, Ipv4Cidr};
use tenkacloud_core::error::{Fault, Result};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf, duplex};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Sleep, sleep_until};

use crate::metadata::{METADATA_ADDRESS, Metadata};

/// Of the gateway; the machine has the next one.
const GATEWAY: EthernetAddress = EthernetAddress([2, 0, 0, 0, 0, 1]);
pub const MACHINE_MAC: &str = "02:00:00:00:00:02";
/// An Ethernet header and what a network of Amazon VPC carries to the Internet.
const FRAME: usize = 14 + 1500;
/// Of one direction of one connection.
const WINDOW: usize = 64 * 1024;
/// Frames that QEMU has not taken yet. Beyond it, nothing more is sent or received.
const BACKLOG: usize = 1024 * 1024;
/// Connections to the metadata address that wait at the same time.
const LISTENERS: usize = 8;
const MAX_CONNECTIONS: usize = 128;
/// Of those that the machine has to the metadata address at the same time.
const MAX_QUESTIONS: usize = 32;
/// A machine that is silent for so long has lost the connection.
const SILENCE: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(60);

/// Where a machine is in its network. The gateway has the first address of the subnet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

impl Address {
    pub fn gateway(self) -> Ipv4Addr {
        let first = Ipv4Cidr::new(self.ip, self.prefix).network().address();
        Ipv4Addr::from(u32::from(first) + 1)
    }
}

struct Frames {
    /// The part of a frame that has arrived.
    arriving: Vec<u8>,
    arrived: VecDeque<Vec<u8>>,
    /// With the length before each frame, as QEMU reads them.
    leaving: VecDeque<u8>,
}

struct Arrived(Vec<u8>);
struct Leaving<'a>(&'a mut VecDeque<u8>);

impl RxToken for Arrived {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, read: F) -> R {
        read(&self.0)
    }
}

impl TxToken for Leaving<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, write: F) -> R {
        let mut frame = vec![0; length];
        let result = write(&mut frame);
        let length = u32::try_from(length).expect("a frame is short");
        self.0.extend(length.to_be_bytes());
        self.0.extend(frame);
        result
    }
}

impl Device for Frames {
    type RxToken<'a> = Arrived;
    type TxToken<'a> = Leaving<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Arrived, Leaving<'_>)> {
        // Each frame can have an answer.
        if self.full() {
            return None;
        }
        let frame = self.arrived.pop_front()?;
        Some((Arrived(frame), Leaving(&mut self.leaving)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Leaving<'_>> {
        (!self.full()).then_some(Leaving(&mut self.leaving))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ethernet;
        capabilities.max_transmission_unit = FRAME;
        capabilities
    }
}

impl Frames {
    fn full(&self) -> bool {
        self.leaving.len() >= BACKLOG
    }

    /// Takes the whole frames out of what has arrived. Fails for one that no machine may send.
    fn cut(&mut self) -> io::Result<()> {
        let mut from = 0;
        while let Some(length) = self.arriving.get(from..from + 4) {
            let length = u32::from_be_bytes(length.try_into().expect("four bytes")) as usize;
            if length > FRAME {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let Some(frame) = self.arriving.get(from + 4..from + 4 + length) else {
                break;
            };
            self.arrived.push_back(frame.to_vec());
            from += 4 + length;
        }
        self.arriving.drain(..from);
        Ok(())
    }
}

type Dialed = oneshot::Sender<DuplexStream>;

/// A connection, with the end of it that this process holds.
struct Link {
    socket: SocketHandle,
    /// Whether this process opened it, and not the machine.
    dialed: bool,
    own: DuplexStream,
    /// The other end, until the connection is there.
    given: Option<(DuplexStream, Dialed)>,
    /// Nothing more comes from this process, or from the machine.
    sent: bool,
    received: bool,
}

struct Gateway {
    link: UnixStream,
    frames: Frames,
    interface: Interface,
    sockets: SocketSet<'static>,
    listeners: Vec<SocketHandle>,
    links: Vec<Link>,
    dials: mpsc::Receiver<(u16, Dialed)>,
    machine: Ipv4Addr,
    metadata: Rc<Metadata>,
    began: tokio::time::Instant,
    timer: Pin<Box<Sleep>>,
    next_port: u16,
}

fn socket() -> Socket<'static> {
    let buffer = || SocketBuffer::new(vec![0; WINDOW]);
    let mut socket = Socket::new(buffer(), buffer());
    socket.set_timeout(Some(SILENCE));
    socket.set_nagle_enabled(false);
    socket
}

fn listener() -> Socket<'static> {
    let mut listener = socket();
    let at = IpListenEndpoint {
        addr: Some(METADATA_ADDRESS.into()),
        port: 80,
    };
    listener.listen(at).expect("a new socket listens");
    listener
}

impl Link {
    /// Moves what can move, and says whether anything did, or `None` once the connection is over.
    fn pump(&mut self, socket: &mut Socket<'_>, cx: &mut Context<'_>) -> Option<bool> {
        let mut moved = false;
        if let Some((end, dialed)) = self.given.take() {
            if socket.may_send() {
                dialed.send(end).ok()?;
                moved = true;
            } else {
                self.given = Some((end, dialed));
                return (socket.state() != State::Closed).then_some(false);
            }
        }
        while !self.sent && socket.can_send() {
            let read = socket.send(|room| {
                let mut buffer = ReadBuf::new(room);
                let read = Pin::new(&mut self.own).poll_read(cx, &mut buffer);
                let length = buffer.filled().len();
                (length, read.map_ok(|()| length))
            });
            match read {
                Ok(Poll::Pending) => break,
                Ok(Poll::Ready(Ok(1..))) => moved = true,
                _ => {
                    self.sent = true;
                    socket.close();
                    moved = true;
                }
            }
        }
        while !self.received {
            let written = socket.recv(|bytes| {
                if bytes.is_empty() {
                    return (0, Poll::Pending);
                }
                match Pin::new(&mut self.own).poll_write(cx, bytes) {
                    Poll::Ready(Ok(length)) => (length, Poll::Ready(true)),
                    Poll::Ready(Err(_)) => (bytes.len(), Poll::Ready(false)),
                    Poll::Pending => (0, Poll::Pending),
                }
            });
            match written {
                Ok(Poll::Pending) => break,
                Ok(Poll::Ready(true)) => moved = true,
                // Nobody here reads any more, or the machine has sent everything.
                ended => {
                    if ended.is_ok() {
                        socket.abort();
                    }
                    self.received = true;
                    moved = true;
                    let _ = Pin::new(&mut self.own).poll_shutdown(cx);
                }
            }
        }
        match socket.state() {
            State::Closed | State::TimeWait if self.received => None,
            _ => Some(moved),
        }
    }
}

impl Gateway {
    fn new(
        link: UnixStream,
        machine: Address,
        metadata: Rc<Metadata>,
        seed: u64,
        dials: mpsc::Receiver<(u16, Dialed)>,
    ) -> Self {
        let began = tokio::time::Instant::now();
        let mut frames = Frames {
            arriving: Vec::new(),
            arrived: VecDeque::new(),
            leaving: VecDeque::new(),
        };
        let mut config = Config::new(GATEWAY.into());
        config.random_seed = seed;
        let mut interface = Interface::new(config, &mut frames, Instant::ZERO);
        interface.update_ip_addrs(|addresses| {
            let own = [
                IpCidr::new(machine.gateway().into(), machine.prefix),
                IpCidr::new(METADATA_ADDRESS.into(), 32),
            ];
            for address in own {
                addresses.push(address).expect("there is room for both");
            }
        });
        let mut sockets = SocketSet::new(Vec::new());
        let listeners = (0..LISTENERS).map(|_| sockets.add(listener())).collect();
        Self {
            link,
            frames,
            interface,
            sockets,
            listeners,
            links: Vec::new(),
            dials,
            machine: machine.ip,
            metadata,
            began,
            timer: Box::pin(sleep_until(began)),
            next_port: 49152 + (seed % 16_000) as u16,
        }
    }

    fn now(&self) -> Instant {
        let elapsed = self.began.elapsed().as_millis();
        Instant::from_millis(i64::try_from(elapsed).unwrap_or(i64::MAX))
    }

    fn count(&self, dialed: bool) -> usize {
        let links = self.links.iter();
        links.filter(|link| link.dialed == dialed).count()
    }

    fn dial(&mut self, port: u16, dialed: Dialed) {
        if self.count(true) >= MAX_CONNECTIONS {
            return;
        }
        // Each connection has another port here for as long as the last ones are remembered.
        self.next_port = self.next_port.checked_add(1).unwrap_or(49152);
        let mut socket = socket();
        let context = self.interface.context();
        if socket
            .connect(context, (self.machine, port), self.next_port)
            .is_ok()
        {
            let socket = self.sockets.add(socket);
            self.adopt(socket, Some(dialed));
        }
    }

    fn adopt(&mut self, socket: SocketHandle, dialed: Option<Dialed>) {
        let (own, given) = duplex(WINDOW);
        let outward = dialed.is_some();
        let given = match dialed {
            Some(dialed) => Some((given, dialed)),
            None => {
                let metadata = Rc::clone(&self.metadata);
                tokio::task::spawn_local(async move { metadata.answer(given).await });
                None
            }
        };
        self.links.push(Link {
            socket,
            dialed: outward,
            own,
            given,
            sent: false,
            received: false,
        });
    }

    fn accept(&mut self) -> bool {
        // The others wait, and the machine is refused when nobody listens any more.
        if self.count(false) >= MAX_QUESTIONS {
            return false;
        }
        let sockets = &self.sockets;
        let taken = self.listeners.iter().position(|listener| {
            let socket = sockets.get::<Socket<'_>>(*listener);
            !matches!(socket.state(), State::Listen | State::SynReceived)
        });
        let Some(taken) = taken else {
            return false;
        };
        let socket = self.listeners.swap_remove(taken);
        self.listeners.push(self.sockets.add(listener()));
        self.adopt(socket, None);
        true
    }

    /// Reads what QEMU has sent, unless there still is something to work on.
    fn read(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if !self.frames.arrived.is_empty() {
            return Poll::Ready(Ok(()));
        }
        let mut bytes = [0; 64 * 1024];
        let mut buffer = ReadBuf::new(&mut bytes);
        ready!(Pin::new(&mut self.link).poll_read(cx, &mut buffer))?;
        if buffer.filled().is_empty() {
            return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
        }
        self.frames.arriving.extend_from_slice(buffer.filled());
        Poll::Ready(self.frames.cut())
    }

    fn write(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while !self.frames.leaving.is_empty() {
            let (front, _) = self.frames.leaving.as_slices();
            let written = ready!(Pin::new(&mut self.link).poll_write(cx, front))?;
            self.frames.leaving.drain(..written);
        }
        Poll::Ready(Ok(()))
    }

    /// Works until it has to wait. Ends when QEMU does, or when nobody has this network any more.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            let mut moved = match self.read(cx) {
                Poll::Ready(read) => {
                    read?;
                    true
                }
                Poll::Pending => false,
            };
            while let Poll::Ready(dial) = self.dials.poll_recv(cx) {
                let Some((port, dialed)) = dial else {
                    return Poll::Ready(Ok(()));
                };
                self.dial(port, dialed);
                moved = true;
            }
            let now = self.now();
            self.interface
                .poll(now, &mut self.frames, &mut self.sockets);
            while self.accept() {
                moved = true;
            }
            let sockets = &mut self.sockets;
            self.links.retain_mut(|link| {
                let pumped = link.pump(sockets.get_mut(link.socket), cx);
                moved |= pumped.unwrap_or(true);
                if pumped.is_none() {
                    sockets.remove(link.socket);
                }
                pumped.is_some()
            });
            if let Poll::Ready(written) = self.write(cx) {
                written?;
            }
            if self.frames.full() {
                // `write` goes on as soon as QEMU takes something.
                return Poll::Pending;
            }
            if moved || !self.frames.arrived.is_empty() {
                continue;
            }
            let Some(delay) = self.interface.poll_delay(now, &self.sockets) else {
                return Poll::Pending;
            };
            let at = tokio::time::Instant::now() + delay.into();
            self.timer.as_mut().reset(at);
            if self.timer.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
        }
    }
}

/// The way to the ports of one machine. The network ends when the last of these is gone.
#[derive(Clone)]
pub struct Network(mpsc::Sender<(u16, Dialed)>);

impl Network {
    /// Serves the machine whose QEMU is at the other end of `link`.
    pub fn new(link: UnixStream, machine: Address, metadata: Rc<Metadata>, seed: u64) -> Self {
        let (sender, dials) = mpsc::channel(8);
        let mut gateway = Gateway::new(link, machine, metadata, seed, dials);
        // How it ends says nothing that the end of QEMU does not say.
        tokio::task::spawn_local(async move { poll_fn(|cx| gateway.poll(cx)).await });
        Self(sender)
    }

    /// A connection to a port of the machine.
    pub async fn connect(&self, port: u16) -> Result<DuplexStream> {
        let refused = || Fault::internal(format!("The machine does not answer at port {port}."));
        let (dialed, answer) = oneshot::channel();
        self.0.send((port, dialed)).await.map_err(|_| refused())?;
        answer.await.map_err(|_| refused())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::future::join_all;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::task::{LocalSet, spawn_local};
    use tokio::time::timeout;

    use super::*;

    /// An ARP packet of the machine that asks who has the metadata address, with its length.
    const QUESTION: &[u8] = b"\0\0\0\x2a\xff\xff\xff\xff\xff\xff\x02\0\0\0\0\x02\x08\x06\
        \0\x01\x08\0\x06\x04\0\x01\x02\0\0\0\0\x02\x0a\x63\x01\x04\0\0\0\0\0\0\xa9\xfe\xa9\xfe";

    fn gateway(link: UnixStream, ip: [u8; 4], prefix: u8) -> (Network, Gateway) {
        let ip = ip.into();
        let metadata = Rc::new(Metadata {
            values: Default::default(),
            user_data: Vec::new(),
            token: "secret".to_owned(),
            packages: None,
        });
        let (sender, dials) = mpsc::channel(8);
        let gateway = Gateway::new(link, Address { ip, prefix }, metadata, 0, dials);
        (Network(sender), gateway)
    }

    fn run(test: impl Future<Output = ()>) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        LocalSet::new().block_on(&runtime.unwrap(), test);
    }

    #[test]
    fn a_machine_that_does_not_read_is_not_read_either() {
        const QUESTIONS: usize = 100_000;
        run(async {
            let (machine, link) = UnixStream::pair().unwrap();
            let (_network, mut gateway) = gateway(link, [10, 99, 1, 4], 24);
            let (mut from, mut to) = machine.into_split();
            let asks = spawn_local(async move {
                to.write_all(&QUESTION.repeat(QUESTIONS)).await.unwrap();
                to
            });
            let serves = poll_fn(|cx| gateway.poll(cx));
            assert!(timeout(Duration::from_secs(1), serves).await.is_err());
            assert!(gateway.frames.full() && !asks.is_finished());
            assert!(gateway.frames.leaving.len() < BACKLOG + FRAME);
            // It goes on when the machine does.
            let mut answers = vec![0; QUESTION.len() * QUESTIONS];
            let reads = timeout(Duration::from_secs(60), from.read_exact(&mut answers));
            tokio::select! {
                read = reads => drop(read.unwrap().unwrap()),
                _ = poll_fn(|cx| gateway.poll(cx)) => panic!("the network ended"),
            }
            assert!(asks.is_finished());
        });
    }

    #[test]
    fn a_machine_has_only_so_many_connections_to_its_metadata() {
        run(async {
            let (machine, link) = UnixStream::pair().unwrap();
            let (_network, mut gateway) = self::gateway(link, [10, 99, 1, 4], 24);
            // The same code at the other end, which has 10.99.1.5.
            let (network, mut machine) = self::gateway(machine, [10, 99, 1, 4], 30);
            machine.machine = METADATA_ADDRESS;
            spawn_local(async move { poll_fn(|cx| machine.poll(cx)).await });
            let asks = async {
                let mut asked = Vec::new();
                // As many at once as listeners.
                for _ in 0..10 {
                    let connections = (0..LISTENERS).map(|_| network.connect(80));
                    asked.extend(join_all(connections).await.into_iter().flatten());
                }
                asked.len()
            };
            let asked = tokio::select! {
                asked = timeout(Duration::from_secs(9), asks) => asked.unwrap(),
                _ = poll_fn(|cx| gateway.poll(cx)) => panic!("the network ended"),
            };
            assert_eq!(asked, MAX_QUESTIONS + LISTENERS);
            assert_eq!(gateway.count(false), MAX_QUESTIONS);
        });
    }
}
