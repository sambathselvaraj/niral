use serde::{Deserialize, Deserializer, Serialize};
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

/// A length in whole micrometres. Integer so that layout is exact and reproducible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "types", derive(ts_rs::TS))]
#[serde(transparent)]
pub struct Um(pub i64);

/// Scripts divide lengths, so fractions are rounded rather than refused.
impl<'de> Deserialize<'de> for Um {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged, expecting = "expected a length, such as 5000 or mm(5)")]
        enum Length {
            Whole(i64),
            Fraction(f64),
        }
        Ok(match Length::deserialize(deserializer)? {
            Length::Whole(um) => Um(um),
            Length::Fraction(um) => Um(um.round() as i64),
        })
    }
}

const UM_PER_PT: f64 = 25_400.0 / 72.0;

impl Um {
    pub const ZERO: Um = Um(0);

    pub const fn mm(mm: i64) -> Um {
        Um(mm * 1000)
    }

    pub fn to_pt(self) -> f32 {
        (self.0 as f64 / UM_PER_PT) as f32
    }

    /// Rounds up, so that measured content always fits in the result.
    pub fn from_pt_ceil(pt: f32) -> Um {
        Um((f64::from(pt) * UM_PER_PT).ceil() as i64)
    }

    pub fn from_pt(pt: f32) -> Um {
        Um((f64::from(pt) * UM_PER_PT).round() as i64)
    }
}

impl Add for Um {
    type Output = Um;
    fn add(self, rhs: Um) -> Um {
        Um(self.0 + rhs.0)
    }
}

impl Sub for Um {
    type Output = Um;
    fn sub(self, rhs: Um) -> Um {
        Um(self.0 - rhs.0)
    }
}

impl Neg for Um {
    type Output = Um;
    fn neg(self) -> Um {
        Um(-self.0)
    }
}

impl AddAssign for Um {
    fn add_assign(&mut self, rhs: Um) {
        self.0 += rhs.0;
    }
}

impl SubAssign for Um {
    fn sub_assign(&mut self, rhs: Um) {
        self.0 -= rhs.0;
    }
}

impl Sum for Um {
    fn sum<I: Iterator<Item = Um>>(iter: I) -> Um {
        Um(iter.map(|u| u.0).sum())
    }
}
