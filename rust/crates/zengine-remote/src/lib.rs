//! ZEngine control server for external agents (FR-CLI-04) and what the `zengine` CLI and the editor share.
//!
//! - [`server`]: JSON-RPC 2.0 over HTTP on 127.0.0.1 (random port, bearer token), calls queued for the main thread.
//! - [`discovery`]: `<project>/Temp/ZEngineRemote.json`, how clients find the server.
//! - [`client`]: calling a server from the CLI.
//! - [`protocol`], [`methods`]: messages, error codes, every method and its parameters (`rpc.discover`).
//! - [`ops`]: the scene, prefab, asset and project-settings operations. The CLI runs them on the project's files;
//!   the editor runs the same code on its open scene and asset database, so a live command answers exactly as the
//!   offline one.
//! - [`scripts`]: results of the methods on the project's C# code (compile, eval, `[CliCommand]`).
//! - [`error`], [`report`]: error kinds (stable tokens, CLI exit codes) and results.

pub mod client;
pub mod discovery;
pub mod error;
pub mod events;
pub mod http;
pub mod leases;
pub mod logs;
pub mod methods;
pub mod ops;
pub mod protocol;
pub mod report;
pub mod scripts;
pub mod server;

pub use client::Client;
pub use discovery::Discovery;
pub use error::{CliError, CliResult, Diag, Kind, err};
pub use events::{AgentRegistry, Event, EventLog};
pub use leases::{Lease, LeaseConflict, LeaseTable};
pub use report::Report;
pub use server::{CallMeta, Config, Incoming, Server, Waker};
