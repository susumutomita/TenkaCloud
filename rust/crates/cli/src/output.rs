//! What the host tells its terminal. A terminal that has gone away never fails the host: the
//! cleanup after it closed still has to run.

use std::fmt::Display;
use std::io::Write;

pub fn say(line: impl Display) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

pub fn warn(line: impl Display) {
    let _ = writeln!(std::io::stderr(), "{line}");
}
