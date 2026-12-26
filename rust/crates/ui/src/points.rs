//! Points of a score. Nearly all of them are whole numbers, but a battle may give fractions.

use std::cmp::Ordering;
use std::fmt::{self, Display, Formatter};
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg};

use serde::{Deserialize, Serialize};
use tenkacloud_core::js::Num;

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Points(Num);

impl Points {
    pub fn value(self) -> f64 {
        self.0.0
    }

    /// The fewest first. Unlike `<` it knows an order for everything.
    pub fn order(self, other: Self) -> Ordering {
        self.value().total_cmp(&other.value())
    }
}

impl From<i32> for Points {
    fn from(points: i32) -> Self {
        Self(Num(points.into()))
    }
}

impl PartialEq<i32> for Points {
    fn eq(&self, other: &i32) -> bool {
        *self == Self::from(*other)
    }
}

impl PartialOrd<i32> for Points {
    fn partial_cmp(&self, other: &i32) -> Option<Ordering> {
        self.partial_cmp(&Self::from(*other))
    }
}

impl Add for Points {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(Num(self.value() + other.value()))
    }
}

impl AddAssign for Points {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Neg for Points {
    type Output = Self;
    fn neg(self) -> Self {
        Self(Num(-self.value()))
    }
}

impl Sum for Points {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), Self::add)
    }
}

/// With two digits after the point at most: 0.1 and 0.2 are 0.3.
impl Display for Points {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        // Nobody has -0 points.
        let rounded = (self.value() * 100.0).round() / 100.0 + 0.0;
        Display::fmt(&rounded, formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn are_read_and_written_as_people_do() {
        let read = |text: &str| serde_json::from_str::<Points>(text).expect("points");
        for (text, shown) in [
            ("100", "100"),
            ("-0.0", "0"),
            ("2.5", "2.5"),
            ("-33.333333", "-33.33"),
            ("9007199254740991", "9007199254740991"),
        ] {
            assert_eq!(read(text).to_string(), shown);
        }
        let sum: Points = ["0.1", "0.2", "-7"].map(read).into_iter().sum();
        assert_eq!(
            (sum.to_string(), format!("{:+}", -sum)),
            ("-6.7".into(), "+6.7".into())
        );
        assert_eq!(format!("{:+}", read("5")), "+5");
        assert!(sum < 0 && read("0") == 0 && read("1").order(sum).is_gt());
        assert_eq!(
            serde_json::to_string(&read("5.0")).ok().as_deref(),
            Some("5")
        );
    }
}
