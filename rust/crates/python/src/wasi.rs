//! The part of WASI preview 1 that the interpreter calls. There is no socket, no process and no way
//! to a file of this machine: whatever is not here is refused.

use std::sync::Arc;

use crate::runtime::{Means, START_NS};
use crate::tree::{Files, Node};

const ROOT: u32 = 3;
pub(crate) const BRIDGE: &str = "simulator/bridge";
const LOG_BYTES: usize = 4096;
const MAX_OPEN: usize = 128;

const BAD_FILE: i32 = 8;
const TOO_LARGE: i32 = 22;
const INVALID: i32 = 28;
const TOO_MANY: i32 = 33;
const NO_ENTRY: i32 = 44;
pub(crate) const NOT_SUPPORTED: i32 = 52;
const NOT_A_DIRECTORY: i32 = 54;
const READ_ONLY: i32 = 69;
const NO_SEEK: i32 = 70;

const DEVICE: u8 = 2;
const DIRECTORY: u8 = 3;
const FILE: u8 = 4;
const SEEK_AND_TELL: u64 = 1 << 2 | 1 << 5;

/// Why the interpreter stands still. It goes on once the host has done its part.
#[cfg_attr(
    target_arch = "wasm32",
    expect(dead_code, reason = "a page asks for the whole read once more")
)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Wait {
    /// It reads the answer to what it asked; these are the arguments of that read.
    Answer {
        file: u32,
        parts: u64,
        count: u64,
        length: u64,
    },
    Sleep {
        nanoseconds: u64,
    },
}

impl std::fmt::Display for Wait {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "the function waits")
    }
}

pub(crate) enum Stop {
    Refused(i32),
    Waits(Wait),
}

impl Stop {
    /// An address outside of the memory.
    pub const FAULT: Self = Self::Refused(21);
}

pub(crate) type Answer = Result<(), Stop>;

const fn refused<T>(code: i32) -> Result<T, Stop> {
    Err(Stop::Refused(code))
}

/// The memory of the interpreter.
pub(crate) trait Guest {
    fn take(&self, at: u64, length: u64) -> Result<Vec<u8>, Stop>;
    fn write(&mut self, at: u64, bytes: &[u8]) -> Answer;
}

impl dyn Guest + '_ {
    fn number(&mut self, at: u64, value: usize) -> Answer {
        self.write(at, &(value as u32).to_le_bytes())
    }
    fn long(&mut self, at: u64, value: u64) -> Answer {
        self.write(at, &value.to_le_bytes())
    }
    fn read<const N: usize>(&self, at: u64) -> Result<[u8; N], Stop> {
        let bytes = self.take(at, N as u64)?;
        bytes.try_into().or(Err(Stop::FAULT))
    }
    fn text(&self, at: u64, length: u64) -> Result<String, Stop> {
        String::from_utf8(self.take(at, length)?).or(refused(INVALID))
    }
    /// The parts of memory that one read fills or one write empties.
    fn parts(&self, at: u64, count: u64) -> Result<Vec<(u64, u64)>, Stop> {
        if count > 1024 {
            return refused(INVALID);
        }
        let part = |index| {
            let number = |bytes| u64::from(u32::from_le_bytes(bytes));
            let start = number(self.read(at + index * 8)?);
            Ok((start, number(self.read(at + index * 8 + 4)?)))
        };
        (0..count).map(part).collect()
    }
}

#[derive(Clone)]
enum Open {
    Nothing,
    Log,
    Bridge,
    Directory(String),
    File { content: Arc<[u8]>, at: usize },
}

/// One line to the simulator, then one line back.
#[derive(Default)]
pub(crate) struct Bridge {
    pub asked: Vec<u8>,
    pub answer: Vec<u8>,
    read: usize,
}

pub(crate) struct Host {
    pub bridge: Bridge,
    /// The end of what the function printed.
    pub log: Vec<u8>,
    pub timeout_ns: u64,
    began: u64,
    /// When the function got its order.
    ordered: Option<u64>,
    means: Means,
    files: Files,
    arguments: Vec<String>,
    environment: Vec<String>,
    message_bytes: usize,
    open: Vec<Option<Open>>,
}

pub(crate) struct Parts {
    pub means: Means,
    pub files: Files,
    pub arguments: Vec<String>,
    pub environment: Vec<String>,
    pub message_bytes: usize,
    pub timeout_ns: u64,
}

impl Host {
    pub fn new(parts: Parts, order: Vec<u8>) -> Self {
        let root = Open::Directory(String::new());
        Self {
            bridge: Bridge {
                answer: order,
                ..Bridge::default()
            },
            log: Vec::new(),
            timeout_ns: parts.timeout_ns,
            began: (parts.means.now)(),
            ordered: None,
            means: parts.means,
            files: parts.files,
            arguments: parts.arguments,
            environment: parts.environment,
            message_bytes: parts.message_bytes,
            open: [Open::Nothing, Open::Log, Open::Log, root].map(Some).into(),
        }
    }
    fn now(&self) -> u64 {
        (self.means.now)()
    }
    /// Nanoseconds until the function has to be done.
    pub fn left(&self) -> u64 {
        let ends = match self.ordered {
            Some(ordered) => ordered + self.timeout_ns,
            None => self.began + START_NS,
        };
        ends.saturating_sub(self.now())
    }
    /// What the function asks of the simulator.
    pub fn asked(&self) -> String {
        String::from_utf8_lossy(self.bridge.asked.trim_ascii_end()).into_owned()
    }
    pub fn answer(&mut self, mut line: String) {
        line.push('\n');
        self.bridge.asked.clear();
        self.bridge.answer = line.into_bytes();
        self.bridge.read = 0;
    }

    fn file(&mut self, file: u32) -> Result<&mut Open, Stop> {
        let open = self.open.get_mut(file as usize).and_then(Option::as_mut);
        open.ok_or(Stop::Refused(BAD_FILE))
    }

    /// The absolute path of what is named relative to an open directory.
    fn path(
        &mut self,
        guest: &mut dyn Guest,
        from: u32,
        at: u64,
        length: u64,
    ) -> Result<String, Stop> {
        let named = guest.text(at, length)?;
        let Open::Directory(directory) = self.file(from)? else {
            return refused(NOT_A_DIRECTORY);
        };
        let mut parts: Vec<&str> = directory
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        for part in named.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ => parts.push(part),
            }
        }
        Ok(parts.join("/"))
    }

    fn strings(guest: &mut dyn Guest, strings: &[String], table: u64, buffer: u64) -> Answer {
        let mut at = buffer;
        for (index, string) in (0..).zip(strings) {
            guest.number(table + index * 4, at as usize)?;
            guest.write(at, string.as_bytes())?;
            guest.write(at + string.len() as u64, &[0])?;
            at += string.len() as u64 + 1;
        }
        Ok(())
    }
    fn sizes(guest: &mut dyn Guest, strings: &[String], count: u64, bytes: u64) -> Answer {
        let length: usize = strings.iter().map(|string| string.len() + 1).sum();
        guest.number(count, strings.len())?;
        guest.number(bytes, length)
    }

    fn args_get(&mut self, guest: &mut dyn Guest, table: u64, buffer: u64) -> Answer {
        Self::strings(guest, &self.arguments, table, buffer)
    }
    fn args_sizes_get(&mut self, guest: &mut dyn Guest, count: u64, bytes: u64) -> Answer {
        Self::sizes(guest, &self.arguments, count, bytes)
    }
    fn environ_get(&mut self, guest: &mut dyn Guest, table: u64, buffer: u64) -> Answer {
        Self::strings(guest, &self.environment, table, buffer)
    }
    fn environ_sizes_get(&mut self, guest: &mut dyn Guest, count: u64, bytes: u64) -> Answer {
        Self::sizes(guest, &self.environment, count, bytes)
    }

    fn clock_res_get(&mut self, guest: &mut dyn Guest, _: u32, at: u64) -> Answer {
        guest.long(at, 1000)
    }
    fn clock_time_get(&mut self, guest: &mut dyn Guest, _: u32, _: u64, at: u64) -> Answer {
        guest.long(at, self.now())
    }
    fn random_get(&mut self, guest: &mut dyn Guest, at: u64, length: u64) -> Answer {
        let mut bytes = guest.take(at, length)?;
        (self.means.random)(&mut bytes);
        guest.write(at, &bytes)
    }
    fn sched_yield(&mut self, _: &mut dyn Guest) -> Answer {
        Ok(())
    }

    fn fd_close(&mut self, _: &mut dyn Guest, file: u32) -> Answer {
        self.file(file)?;
        self.open[file as usize] = None;
        Ok(())
    }
    fn fd_prestat_get(&mut self, guest: &mut dyn Guest, file: u32, at: u64) -> Answer {
        if file != ROOT {
            return refused(BAD_FILE);
        }
        guest.number(at, 0)?;
        guest.number(at + 4, 1)
    }
    fn fd_prestat_dir_name(&mut self, guest: &mut dyn Guest, file: u32, at: u64, _: u32) -> Answer {
        if file != ROOT {
            return refused(BAD_FILE);
        }
        guest.write(at, b"/")
    }
    fn fd_fdstat_get(&mut self, guest: &mut dyn Guest, file: u32, at: u64) -> Answer {
        let (kind, rights) = match self.file(file)? {
            // A device that cannot seek is a terminal, for which Python writes line by line.
            Open::Nothing | Open::Log | Open::Bridge => (DEVICE, !SEEK_AND_TELL),
            Open::Directory(_) => (DIRECTORY, u64::MAX),
            Open::File { .. } => (FILE, u64::MAX),
        };
        guest.write(at, &[0; 24])?;
        guest.write(at, &[kind])?;
        guest.long(at + 8, rights)?;
        guest.long(at + 16, u64::MAX)
    }
    fn stat(guest: &mut dyn Guest, at: u64, kind: u8, size: usize, name: &str) -> Answer {
        // The same file has the same number, whatever it was opened with.
        let number = name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
        });
        guest.write(at, &[0; 64])?;
        guest.long(at, 1)?;
        guest.long(at + 8, number)?;
        guest.write(at + 16, &[kind])?;
        guest.long(at + 24, 1)?;
        guest.long(at + 32, size as u64)
    }
    fn fd_filestat_get(&mut self, guest: &mut dyn Guest, file: u32, at: u64) -> Answer {
        match self.file(file)? {
            Open::Nothing | Open::Log | Open::Bridge => Self::stat(guest, at, DEVICE, 0, ""),
            Open::Directory(path) => Self::stat(guest, at, DIRECTORY, 0, path),
            Open::File { content, .. } => Self::stat(guest, at, FILE, content.len(), ""),
        }
    }
    fn path_filestat_get(
        &mut self,
        guest: &mut dyn Guest,
        from: u32,
        _: u32,
        name: u64,
        length: u64,
        at: u64,
    ) -> Answer {
        let path = self.path(guest, from, name, length)?;
        match self.files.find(&path) {
            Some(Node::Directory) => Self::stat(guest, at, DIRECTORY, 0, &path),
            Some(Node::File(content)) => Self::stat(guest, at, FILE, content.len(), &path),
            None => refused(NO_ENTRY),
        }
    }
    #[allow(clippy::too_many_arguments, reason = "WASI has that many")]
    fn path_open(
        &mut self,
        guest: &mut dyn Guest,
        from: u32,
        _: u32,
        name: u64,
        length: u64,
        options: u64,
        rights: u64,
        _: u64,
        _: u32,
        at: u64,
    ) -> Answer {
        let path = self.path(guest, from, name, length)?;
        let (create, directory, truncate) = (options & 1 != 0, options & 2 != 0, options & 8 != 0);
        let writes = rights & (1 << 6) != 0;
        let open = if path == BRIDGE {
            Open::Bridge
        } else {
            match self.files.find(&path) {
                Some(Node::Directory) => Open::Directory(path),
                Some(Node::File(_)) if directory => return refused(NOT_A_DIRECTORY),
                Some(Node::File(_)) if writes || truncate => return refused(READ_ONLY),
                Some(Node::File(content)) => Open::File { content, at: 0 },
                None if create => return refused(READ_ONLY),
                None => return refused(NO_ENTRY),
            }
        };
        let free = self.open.iter().position(Option::is_none);
        let file = free.unwrap_or(self.open.len());
        if file >= MAX_OPEN {
            return refused(TOO_MANY);
        }
        guest.number(at, file)?;
        if free.is_none() {
            self.open.push(None);
        }
        self.open[file] = Some(open);
        Ok(())
    }

    /// Fills the parts of memory from `source`.
    fn fill(guest: &mut dyn Guest, parts: &[(u64, u64)], source: &[u8]) -> Result<usize, Stop> {
        let mut rest = source;
        for (at, length) in parts {
            let taken = rest.len().min(*length as usize);
            guest.write(*at, &rest[..taken])?;
            rest = &rest[taken..];
        }
        Ok(source.len() - rest.len())
    }
    pub fn fd_read(
        &mut self,
        guest: &mut dyn Guest,
        file: u32,
        parts: u64,
        count: u64,
        length: u64,
    ) -> Answer {
        let into = guest.parts(parts, count)?;
        let read = match self.file(file)? {
            Open::Nothing => 0,
            Open::Bridge => {
                let bridge = &mut self.bridge;
                if bridge.read == bridge.answer.len() {
                    let wait = Wait::Answer {
                        file,
                        parts,
                        count,
                        length,
                    };
                    return Err(Stop::Waits(wait));
                }
                let read = Self::fill(guest, &into, &bridge.answer[bridge.read..])?;
                bridge.read += read;
                let now = self.now();
                self.ordered.get_or_insert(now);
                read
            }
            Open::File { content, at } => {
                let read = Self::fill(guest, &into, &content[(*at).min(content.len())..])?;
                *at += read;
                read
            }
            Open::Log | Open::Directory(_) => return refused(BAD_FILE),
        };
        guest.number(length, read)
    }
    fn fd_pread(
        &mut self,
        guest: &mut dyn Guest,
        file: u32,
        parts: u64,
        count: u64,
        from: u64,
        length: u64,
    ) -> Answer {
        let into = guest.parts(parts, count)?;
        let Open::File { content, .. } = self.file(file)? else {
            return refused(NO_SEEK);
        };
        let from = usize::try_from(from)
            .unwrap_or(usize::MAX)
            .min(content.len());
        let read = Self::fill(guest, &into, &content[from..])?;
        guest.number(length, read)
    }
    fn fd_seek(&mut self, guest: &mut dyn Guest, file: u32, by: u64, from: u32, to: u64) -> Answer {
        let Open::File { content, at } = self.file(file)? else {
            return refused(NO_SEEK);
        };
        let base = match from {
            0 => 0,
            1 => *at as i64,
            2 => content.len() as i64,
            _ => return refused(INVALID),
        };
        let wanted = base.checked_add(by as i64);
        let wanted = wanted.and_then(|wanted| usize::try_from(wanted).ok());
        *at = wanted.ok_or(Stop::Refused(INVALID))?;
        guest.long(to, *at as u64)
    }
    fn fd_tell(&mut self, guest: &mut dyn Guest, file: u32, to: u64) -> Answer {
        self.fd_seek(guest, file, 0, 1, to)
    }
    fn fd_write(
        &mut self,
        guest: &mut dyn Guest,
        file: u32,
        parts: u64,
        count: u64,
        length: u64,
    ) -> Answer {
        let mut written = 0;
        for (at, part) in guest.parts(parts, count)? {
            match self.file(file)? {
                Open::Log => {
                    // Only the end of it stays, however much a function prints.
                    let skipped = part.saturating_sub(LOG_BYTES as u64);
                    self.log.extend(guest.take(at + skipped, part - skipped)?);
                    let excess = self.log.len().saturating_sub(LOG_BYTES);
                    self.log.drain(..excess);
                }
                Open::Bridge => {
                    let asked = &mut self.bridge.asked;
                    if asked.len() as u64 + part > self.message_bytes as u64 {
                        return refused(TOO_LARGE);
                    }
                    asked.extend(guest.take(at, part)?);
                }
                _ => return refused(BAD_FILE),
            }
            written += part as usize;
        }
        guest.number(length, written)
    }
    fn fd_readdir(
        &mut self,
        guest: &mut dyn Guest,
        file: u32,
        at: u64,
        length: u64,
        from: u64,
        used: u64,
    ) -> Answer {
        let Open::Directory(path) = self.file(file)? else {
            return refused(NOT_A_DIRECTORY);
        };
        let path = path.clone();
        let mut entries = Vec::new();
        let names = (1_u64..).zip(self.files.list(&path));
        for (next, (name, directory)) in names.skip(usize::try_from(from).unwrap_or(usize::MAX)) {
            if entries.len() >= length as usize {
                break;
            }
            entries.extend(next.to_le_bytes());
            entries.extend(next.to_le_bytes());
            entries.extend((name.len() as u32).to_le_bytes());
            entries.extend([if directory { DIRECTORY } else { FILE }, 0, 0, 0]);
            entries.extend(name.as_bytes());
        }
        entries.truncate(length as usize);
        guest.write(at, &entries)?;
        guest.number(used, entries.len())
    }

    /// Only waits for time: whatever could be waited for in a file is always ready.
    fn poll_oneoff(
        &mut self,
        guest: &mut dyn Guest,
        wanted: u64,
        happened: u64,
        count: u64,
        number: u64,
    ) -> Answer {
        if count == 0 || count > 64 {
            return refused(INVALID);
        }
        let now = self.now();
        let mut soonest: Option<(u64, [u8; 8])> = None;
        let mut ready = 0_u64;
        for index in 0..count {
            let at = wanted + index * 48;
            let user: [u8; 8] = guest.read(at)?;
            let [kind] = guest.read(at + 8)?;
            if kind != 0 {
                guest.write(happened + ready * 32, &[0; 32])?;
                guest.write(happened + ready * 32, &user)?;
                guest.write(happened + ready * 32 + 10, &[kind])?;
                ready += 1;
                continue;
            }
            let until = u64::from_le_bytes(guest.read(at + 24)?);
            let absolute = u16::from_le_bytes(guest.read(at + 40)?) & 1 != 0;
            let wait = if absolute {
                until.saturating_sub(now)
            } else {
                until
            };
            if soonest.is_none_or(|(sooner, _)| wait < sooner) {
                soonest = Some((wait, user));
            }
        }
        guest.number(number, ready.max(1) as usize)?;
        match soonest {
            Some((nanoseconds, user)) if ready == 0 => {
                guest.write(happened, &[0; 32])?;
                guest.write(happened, &user)?;
                Err(Stop::Waits(Wait::Sleep { nanoseconds }))
            }
            _ => Ok(()),
        }
    }
}

macro_rules! calls {
    ($($name:ident($($argument:ident: $kind:ty),*);)+) => {
        impl Host {
            /// What the interpreter imports by that name. Of `proc_exit` the caller takes care.
            pub fn call(&mut self, guest: &mut dyn Guest, name: &str, given: &[u64]) -> Answer {
                let mut given = given.iter();
                match name {
                    $(stringify!($name) => {
                        $(let $argument = *given.next().ok_or(Stop::Refused(INVALID))? as $kind;)*
                        self.$name(guest, $($argument),*)
                    })+
                    "fd_advise" | "fd_sync" | "fd_datasync" => Ok(()),
                    // Nothing is a link.
                    "path_readlink" => refused(INVALID),
                    _ if name.starts_with("sock") => refused(NOT_SUPPORTED),
                    _ => refused(READ_ONLY),
                }
            }
        }
    };
}

calls! {
    args_get(table: u64, buffer: u64);
    args_sizes_get(count: u64, bytes: u64);
    environ_get(table: u64, buffer: u64);
    environ_sizes_get(count: u64, bytes: u64);
    clock_res_get(clock: u32, at: u64);
    clock_time_get(clock: u32, precision: u64, at: u64);
    random_get(at: u64, length: u64);
    sched_yield();
    fd_close(file: u32);
    fd_prestat_get(file: u32, at: u64);
    fd_prestat_dir_name(file: u32, at: u64, length: u32);
    fd_fdstat_get(file: u32, at: u64);
    fd_filestat_get(file: u32, at: u64);
    path_filestat_get(from: u32, flags: u32, name: u64, length: u64, at: u64);
    path_open(from: u32, flags: u32, name: u64, length: u64, options: u64, rights: u64, inherited: u64, modes: u32, at: u64);
    fd_read(file: u32, parts: u64, count: u64, length: u64);
    fd_pread(file: u32, parts: u64, count: u64, from: u64, length: u64);
    fd_seek(file: u32, by: u64, from: u32, to: u64);
    fd_tell(file: u32, to: u64);
    fd_write(file: u32, parts: u64, count: u64, length: u64);
    fd_readdir(file: u32, at: u64, length: u64, from: u64, used: u64);
    poll_oneoff(wanted: u64, happened: u64, count: u64, number: u64);
}
