//! ZEngine — core types: ids, GUIDs, JSON alias, logging, file helpers.
//!
//! Port of `engine/include/zengine/Core.h` + `engine/src/Core.cpp`.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod archive;
pub mod base64;
pub mod files;
mod guid;
pub mod hash;
pub mod jobs;
pub mod log;
pub mod mem_track;
pub mod pak;
pub mod panics;
pub mod progress;
pub mod time;

pub use guid::Guid;
pub use jobs::JobSystem;
pub use log::{LogEntry, LogLevel};

/// Ordered JSON document (insertion order is kept, like `nlohmann::ordered_json`).
pub type Json = serde_json::Value;
/// Hash map and set for engine-internal keys (ids, pointers, asset refs): FxHash, several times cheaper than the
/// default DoS-resistant SipHash on small keys. Not for keys an attacker controls.
pub type FastMap<K, V> = rustc_hash::FxHashMap<K, V>;
pub type FastSet<K> = rustc_hash::FxHashSet<K>;

pub type ObjectId = u32;
pub const NULL_ID: ObjectId = 0;

/// `Log::info!`-style macros that format like `std::format` in the C++ engine.
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::log::write($crate::LogLevel::Info, format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::log::write($crate::LogLevel::Warning, format!($($arg)*)) };
}
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::log::write($crate::LogLevel::Error, format!($($arg)*)) };
}
