use std::cell::RefCell;
use std::fmt;
use std::str::FromStr;

use rand::{RngCore, SeedableRng, rngs::StdRng};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 128-bit asset identifier, stored in `<asset>.meta` files as 32 hex digits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Guid {
    pub hi: u64,
    pub lo: u64,
}

impl Guid {
    pub const NULL: Guid = Guid { hi: 0, lo: 0 };

    pub fn is_null(&self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// Parses 32 hex digits; anything else yields the null GUID (like the C++ `Guid::Parse`).
    pub fn parse(s: &str) -> Guid {
        if s.len() != 32 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Guid::NULL;
        }
        match (u64::from_str_radix(&s[..16], 16), u64::from_str_radix(&s[16..], 16)) {
            (Ok(hi), Ok(lo)) => Guid { hi, lo },
            _ => Guid::NULL,
        }
    }

    /// A random, non-null GUID (thread-local CSPRNG, zero global lock contention, backlog C-4.2).
    pub fn generate() -> Guid {
        thread_local! {
            static RNG: RefCell<StdRng> = RefCell::new(StdRng::from_entropy());
        }
        RNG.with(|cell| {
            let mut rng = cell.borrow_mut();
            loop {
                let g = Guid { hi: rng.next_u64(), lo: rng.next_u64() };
                if !g.is_null() {
                    return g;
                }
            }
        })
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}{:016x}", self.hi, self.lo)
    }
}

impl FromStr for Guid {
    type Err = std::convert::Infallible;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Guid::parse(s))
    }
}

impl Serialize for Guid {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Guid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        Ok(Guid::parse(&s))
    }
}
