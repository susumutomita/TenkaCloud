//! The SemVer ranges a pack manifest may use: comparators, `^`, `~`, wildcards, `A - B`, `||`.

use std::sync::LazyLock;

use regex::Regex;

const PRERELEASE: &str = r"(?:-[0-9A-Za-z][0-9A-Za-z.-]*)?";
const PART: &str = r"(0|[1-9][0-9]*|[xX*])";
const NUMBER: &str = r"(0|[1-9][0-9]*)";

/// `None` cannot happen for these constant expressions, and would refuse every version.
type Pattern = LazyLock<Option<Regex>>;

static EXACT: Pattern = LazyLock::new(|| {
    let build = r"(?:\+[0-9A-Za-z][0-9A-Za-z.-]*)?";
    Regex::new(&format!(
        r"^{NUMBER}\.{NUMBER}\.{NUMBER}{PRERELEASE}{build}$"
    ))
    .ok()
});
static PLAIN: Pattern =
    LazyLock::new(|| Regex::new(&format!(r"^{PART}(?:\.{PART})?(?:\.{PART})?{PRERELEASE}$")).ok());

fn matches(pattern: &Pattern, value: &str) -> bool {
    pattern.as_ref().is_some_and(|regex| regex.is_match(value))
}

pub(super) fn is_exact(value: &str) -> bool {
    matches(&EXACT, value)
}

pub(super) fn is_range(value: &str) -> bool {
    clauses(value).iter().all(|clause| match clause {
        Clause::Between(lower, upper) => matches(&PLAIN, lower) && matches(&PLAIN, upper),
        Clause::All(comparators) => {
            !comparators.is_empty()
                && comparators
                    .iter()
                    .all(|value| matches(&PLAIN, operator(value).1))
        }
    })
}

/// Whether an exact version is inside a range; an invalid version or range never matches.
pub(super) fn satisfies(version: &str, range: &str) -> bool {
    let Some(version) = Version::exact(version).filter(|_| is_range(range)) else {
        return false;
    };
    clauses(range).iter().any(|clause| match clause {
        Clause::Between(lower, upper) => version.within(&Bounds::of(lower).0, &Bounds::of(upper).1),
        Clause::All(comparators) => comparators.iter().all(|value| satisfied(value, &version)),
    })
}

enum Clause {
    Between(String, String),
    All(Vec<String>),
}

fn clauses(range: &str) -> Vec<Clause> {
    let split = |clause: &str| {
        let space = |c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}';
        let words: Vec<String> = clause
            .split(space)
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        match &words[..] {
            [lower, dash, upper] if dash == "-" => Clause::Between(lower.clone(), upper.clone()),
            _ => Clause::All(words),
        }
    };
    range.split("||").map(split).collect()
}

fn operator(comparator: &str) -> (&str, &str) {
    let known = [">=", "<=", ">", "<", "=", "^", "~"];
    let found = known.into_iter().find(|name| comparator.starts_with(name));
    comparator.split_at(found.map_or(0, str::len))
}

fn satisfied(comparator: &str, version: &Version) -> bool {
    let (operator, token) = operator(comparator);
    let Bounds(lower, upper) = Bounds::of(token);
    if operator == "^" || operator == "~" {
        let release = |major, minor, patch| Version::release([major, minor, patch]);
        let [major, minor, patch] = lower.core;
        let segments = token.split('.').count();
        let upper = match operator {
            "^" if major > 0.0 => release(major + 1.0, 0.0, 0.0),
            "^" if minor > 0.0 => release(0.0, minor + 1.0, 0.0),
            "^" => release(0.0, 0.0, patch + 1.0),
            _ if segments == 1 => release(major + 1.0, 0.0, 0.0),
            _ => release(major, minor + 1.0, 0.0),
        };
        return version.within(&lower, &upper);
    }
    let exact = Version::exact(token);
    let at_least = |other: &Version| version.compare(other) >= 0.0;
    let below = |other: &Version| version.compare(other) < 0.0;
    match (operator, exact) {
        (">", Some(exact)) => version.compare(&exact) > 0.0,
        (">", None) => at_least(&upper),
        (">=", exact) => at_least(&exact.unwrap_or(lower)),
        ("<", exact) => below(&exact.unwrap_or(lower)),
        ("<=", Some(exact)) => version.compare(&exact) <= 0.0,
        ("<=", None) => below(&upper),
        (_, Some(exact)) => version.compare(&exact) == 0.0,
        (_, None) => version.within(&lower, &upper),
    }
}

/// Numbers are `f64` because an open upper bound is infinite and a malformed part matches nothing.
#[derive(Debug, Clone)]
struct Version {
    core: [f64; 3],
    prerelease: Vec<String>,
}

impl Version {
    fn release(core: [f64; 3]) -> Self {
        Self {
            core,
            prerelease: Vec::new(),
        }
    }
    fn exact(value: &str) -> Option<Self> {
        if !is_exact(value) {
            return None;
        }
        let version = value.split('+').next().unwrap_or(value);
        let (core, prerelease) = version.split_once('-').unwrap_or((version, ""));
        let mut numbers = core.split('.').map(leading_number);
        let mut next = || numbers.next().unwrap_or(f64::NAN);
        let prerelease = match prerelease {
            "" => Vec::new(),
            parts => parts.split('.').map(str::to_owned).collect(),
        };
        Some(Self {
            core: [next(), next(), next()],
            prerelease,
        })
    }
    fn within(&self, lower: &Self, upper: &Self) -> bool {
        self.compare(lower) >= 0.0 && self.compare(upper) < 0.0
    }
    /// Negative, zero or positive; NaN when a part was not a number.
    fn compare(&self, other: &Self) -> f64 {
        let mut difference = 0.0;
        for (left, right) in self.core.iter().zip(other.core) {
            difference = left - right;
            if difference != 0.0 && !difference.is_nan() {
                return difference;
            }
        }
        if difference.is_nan() {
            return difference;
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (true, true) => return 0.0,
            (true, false) => return 1.0,
            (false, true) => return -1.0,
            (false, false) => {}
        }
        let pairs = self.prerelease.iter().zip(&other.prerelease);
        let first = pairs.map(|(left, right)| identifiers(left, right));
        let lengths = self.prerelease.len() as f64 - other.prerelease.len() as f64;
        first
            .into_iter()
            .find(|order| *order != 0.0)
            .unwrap_or(lengths)
    }
}

fn identifiers(left: &str, right: &str) -> f64 {
    let numeric =
        |value: &str| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match (numeric(left), numeric(right)) {
        (true, true) => leading_number(left) - leading_number(right),
        (true, false) => -1.0,
        (false, true) => 1.0,
        (false, false) => f64::from(left.cmp(right) as i8),
    }
}

/// `Number.parseInt`: the digits a part starts with, or NaN.
fn leading_number(part: &str) -> f64 {
    let end = part.bytes().take_while(u8::is_ascii_digit).count();
    part[..end].parse().unwrap_or(f64::NAN)
}

/// The half-open interval a possibly partial or wildcard version stands for.
struct Bounds(Version, Version);

impl Bounds {
    fn of(token: &str) -> Self {
        let mut parts = token.split('.');
        let mut next = || {
            let part = parts
                .next()
                .filter(|part| !matches!(*part, "x" | "X" | "*"));
            part.map(leading_number)
        };
        let (major, minor, patch) = (next(), next(), next());
        let lower = [major, minor, patch].map(|part| part.unwrap_or(0.0));
        let upper = match (major, minor, patch) {
            (None, _, _) => [f64::INFINITY, 0.0, 0.0],
            (Some(major), None, _) => [major + 1.0, 0.0, 0.0],
            (Some(major), Some(minor), None) => [major, minor + 1.0, 0.0],
            (Some(major), Some(minor), Some(patch)) => [major, minor, patch + 1.0],
        };
        Self(Version::release(lower), Version::release(upper))
    }
}
