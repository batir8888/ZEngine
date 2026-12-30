use std::cell::RefCell;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Thread-local xoshiro256** PRNG seeded from OS entropy (zero external dependencies).
struct Rng {
    s: [u64; 4],
}

impl Rng {
    fn from_os_entropy() -> Self {
        let mut bytes = [0u8; 32];
        let ok = fill_os_random(&mut bytes);
        let mut s = [
            u64::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]),
            u64::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]]),
            u64::from_le_bytes([
                bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22], bytes[23],
            ]),
            u64::from_le_bytes([
                bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31],
            ]),
        ];
        if !ok || s == [0; 4] {
            // Fallback mixer if OS RNG is unavailable or somehow returned all zeros.
            static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
            let t =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
            let stack_addr = (&raw const bytes) as usize as u64;
            let mut z =
                t ^ (std::process::id() as u64).rotate_left(32) ^ stack_addr ^ COUNTER.fetch_add(1, Ordering::Relaxed);
            for slot in &mut s {
                z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut x = z;
                x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                *slot = x ^ (x >> 31);
            }
            if s == [0; 4] {
                s[0] = 1;
            }
        }
        Self { s }
    }

    fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }
}

#[cfg(windows)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(alg: *mut std::ffi::c_void, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    // SAFETY: `buf` is a valid writable byte slice of `buf.len()` bytes.
    let status = unsafe {
        BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
    };
    status >= 0
}

#[cfg(unix)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    use std::io::Read;
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).is_ok()
}

#[cfg(not(any(windows, unix)))]
fn fill_os_random(_buf: &mut [u8]) -> bool {
    false
}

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

    /// A random, non-null GUID (thread-local PRNG seeded from OS entropy, zero global lock contention, backlog C-4.2).
    pub fn generate() -> Guid {
        thread_local! {
            static RNG: RefCell<Rng> = RefCell::new(Rng::from_os_entropy());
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
    type Err = !;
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
