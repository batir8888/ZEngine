//! Prism Engine — core types: ids, GUIDs, JSON alias, logging, file helpers.
//!
//! Port of `engine/include/prism/Core.h` + `engine/src/Core.cpp`.

pub mod base64;
pub mod files;
mod guid;
pub mod log;

pub use guid::Guid;
pub use log::{LogEntry, LogLevel};

/// Ordered JSON document (insertion order is kept, like `nlohmann::ordered_json`).
pub type Json = serde_json::Value;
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
