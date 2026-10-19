//! Calling a control server (the `zengine` CLI side).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use zengine_core::Json;

use crate::discovery::{self, Discovery};
use crate::error::{CliError, CliResult, Kind};
use crate::http::{self, ClientError};
use crate::protocol;
use crate::report::Report;

#[derive(Clone, Debug)]
pub struct Client {
    pub discovery: Discovery,
    /// How long one call may take.
    pub timeout: Duration,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Client {
    pub fn new(discovery: Discovery, timeout: Duration) -> Client {
        Client { discovery, timeout }
    }

    /// The live editor server of the project at `root`.
    pub fn find(root: &Path, timeout: Duration) -> Option<Client> {
        discovery::find(root).map(|d| Client::new(d, timeout))
    }

    /// The live server of a kind ("editor", "player") of the project at `root`.
    pub fn find_kind(root: &Path, kind: &str, timeout: Duration) -> Option<Client> {
        discovery::find_kind(root, kind).map(|d| Client::new(d, timeout))
    }

    fn what(&self) -> String {
        format!("The {} (process {}, port {})", self.discovery.kind, self.discovery.pid, self.discovery.port)
    }

    /// Calls `method`; transport failures are `UNREACHABLE` / `TIMEOUT`, server errors keep their token.
    pub fn call(&self, method: &str, params: Json) -> CliResult<Report> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let auth = format!("Bearer {}", self.discovery.token);
        let r =
            http::post(self.discovery.port, "/rpc", &[("Authorization", auth.as_str())], body.as_bytes(), self.timeout);
        let (status, bytes) = match r {
            Ok(x) => x,
            Err(ClientError::Refused(e)) => {
                return Err(CliError::new(Kind::Unreachable, format!("{} did not answer: {e}", self.what())));
            }
            Err(ClientError::Timeout) => {
                return Err(CliError::new(
                    Kind::Timeout,
                    format!("{} did not answer {method} within {} s", self.what(), self.timeout.as_secs_f32()),
                ));
            }
            Err(ClientError::Io(e)) => {
                return Err(CliError::new(Kind::Unreachable, format!("{}: {e}", self.what())));
            }
        };
        let resp: Json = serde_json::from_slice(&bytes).map_err(|e| {
            CliError::new(Kind::Unreachable, format!("{} sent an invalid answer (HTTP {status}): {e}", self.what()))
        })?;
        protocol::parse_response(&resp)
    }
}
