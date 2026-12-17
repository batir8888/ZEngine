//! TTL-based semantic scope leases for multi-agent coordination.
//!
//! Supported scopes:
//! - `scene:<path>` — whole scene (e.g. `scene:Assets/Scenes/Main.scene`)
//! - `scene:<path>#<objectPath>` — a GameObject subtree inside a scene (e.g. `scene:Assets/Scenes/Main.scene#/World/ZoneA`)
//! - `asset:<path>` — an asset file or folder prefix (e.g. `asset:Assets/Prefabs/Boss.prefab`, `asset:Assets/Scripts/Combat`)
//! - `settings` or `settings:<key>` — project settings globally or per setting key
//! - `scripts` — the project's script compilation domain

use std::time::{Duration, Instant};

use serde_json::json;
use zengine_core::Json;

use crate::error::{CliError, Kind};

pub const DEFAULT_TTL_SECS: u64 = 60;
pub const MIN_TTL_SECS: u64 = 5;
pub const MAX_TTL_SECS: u64 = 3600;

/// Canonical parsed scope used for overlap checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Scene { path: String, subtree: Option<String> },
    Asset { path: String },
    Settings { key: Option<String> },
    Scripts,
}

fn norm_path(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    let s = s.trim_matches('/');
    if cfg!(windows) { s.to_ascii_lowercase() } else { s.to_owned() }
}

fn norm_subtree(s: &str) -> Option<String> {
    let normalized = s.trim().replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() { None } else { Some(parts.join("/")) }
}

/// Parses and validates a lease scope string.
pub fn parse_scope(raw: &str) -> Result<(ScopeKind, String), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Lease scope cannot be empty".into());
    }
    if raw.eq_ignore_ascii_case("scripts") {
        return Ok((ScopeKind::Scripts, "scripts".into()));
    }
    if raw.eq_ignore_ascii_case("settings") {
        return Ok((ScopeKind::Settings { key: None }, "settings".into()));
    }
    if let Some(rest) = raw.strip_prefix("settings:") {
        let key = rest.trim();
        if key.is_empty() {
            return Ok((ScopeKind::Settings { key: None }, "settings".into()));
        }
        return Ok((ScopeKind::Settings { key: Some(key.to_owned()) }, format!("settings:{key}")));
    }
    if let Some(rest) = raw.strip_prefix("scene:") {
        let (path_raw, sub_raw) = match rest.split_once('#') {
            Some((p, s)) => (p, Some(s)),
            None => (rest, None),
        };
        let path_clean = path_raw.trim().replace('\\', "/");
        let path_clean = path_clean.trim_matches('/').to_owned();
        if path_clean.is_empty() {
            return Err("scene: scope requires a scene path (e.g. scene:Assets/Scenes/Main.scene)".into());
        }
        let subtree = sub_raw.and_then(norm_subtree);
        let canonical = match &subtree {
            Some(sub) => format!("scene:{path_clean}#/{sub}"),
            None => format!("scene:{path_clean}"),
        };
        return Ok((ScopeKind::Scene { path: norm_path(&path_clean), subtree }, canonical));
    }
    if let Some(rest) = raw.strip_prefix("asset:") {
        let clean = rest.trim().replace('\\', "/");
        let clean = clean.trim_matches('/').to_owned();
        if clean.is_empty() {
            return Err("asset: scope requires an asset or folder path (e.g. asset:Assets/Prefabs)".into());
        }
        return Ok((ScopeKind::Asset { path: norm_path(&clean) }, format!("asset:{clean}")));
    }
    Err(format!(
        "Unknown lease scope '{raw}' (expected scene:<path>[#<objectPath>], asset:<path>, settings[:<key>], or scripts)"
    ))
}

fn path_prefix_overlap(a: &str, b: &str) -> bool {
    a == b
        || (a.len() < b.len() && b.starts_with(a) && b.as_bytes()[a.len()] == b'/')
        || (b.len() < a.len() && a.starts_with(b) && a.as_bytes()[b.len()] == b'/')
}

/// True when two scopes intersect (modifying one could conflict with holding the other).
pub fn scopes_overlap(a: &ScopeKind, b: &ScopeKind) -> bool {
    match (a, b) {
        (ScopeKind::Scene { path: pa, subtree: sa }, ScopeKind::Scene { path: pb, subtree: sb }) => {
            if pa != pb {
                return false;
            }
            match (sa, sb) {
                (None, _) | (_, None) => true,
                (Some(xa), Some(xb)) => path_prefix_overlap(xa, xb),
            }
        }
        (ScopeKind::Asset { path: pa }, ScopeKind::Asset { path: pb }) => path_prefix_overlap(pa, pb),
        (ScopeKind::Settings { key: ka }, ScopeKind::Settings { key: kb }) => match (ka, kb) {
            (None, _) | (_, None) => true,
            (Some(xa), Some(xb)) => xa == xb,
        },
        (ScopeKind::Scripts, ScopeKind::Scripts) => true,
        _ => false,
    }
}

/// Active lease entry.
#[derive(Clone, Debug)]
pub struct Lease {
    pub id: String,
    pub owner: String,
    pub scope: String,
    pub kind: ScopeKind,
    pub reason: String,
    pub expires_at: Instant,
}

impl Lease {
    pub fn expires_in_ms(&self, now: Instant) -> u64 {
        self.expires_at.saturating_duration_since(now).as_millis() as u64
    }

    pub fn to_json(&self, now: Instant) -> Json {
        json!({
            "leaseId": self.id,
            "owner": self.owner,
            "scope": self.scope,
            "reason": self.reason,
            "expiresInMs": self.expires_in_ms(now),
        })
    }
}

/// Details returned when a lease acquisition or write collides with another agent's lease.
#[derive(Clone, Debug)]
pub struct LeaseConflict {
    pub lease_id: String,
    pub owner: String,
    pub held_scope: String,
    pub requested_scope: String,
    pub reason: String,
    pub expires_in_ms: u64,
}

impl LeaseConflict {
    pub fn into_cli_error(self) -> CliError {
        let mut msg = format!(
            "Scope '{}' conflicts with lease {} held by '{}' on '{}' (expires in {} ms)",
            self.requested_scope, self.lease_id, self.owner, self.held_scope, self.expires_in_ms
        );
        if !self.reason.is_empty() {
            msg.push_str(&format!(": {}", self.reason));
        }
        CliError::new(Kind::Conflict, msg).with_data(json!({
            "leaseId": self.lease_id,
            "owner": self.owner,
            "heldScope": self.held_scope,
            "requestedScope": self.requested_scope,
            "reason": self.reason,
            "expiresInMs": self.expires_in_ms,
        }))
    }
}

/// In-memory table of active TTL leases.
#[derive(Default)]
pub struct LeaseTable {
    leases: Vec<Lease>,
    next_id: u64,
}

impl LeaseTable {
    pub fn new() -> Self {
        Self::default()
    }

    fn purge_expired(&mut self, now: Instant) {
        self.leases.retain(|l| l.expires_at > now);
    }

    pub fn active_count(&mut self) -> usize {
        self.purge_expired(Instant::now());
        self.leases.len()
    }

    pub fn active_count_at(&self, now: Instant) -> usize {
        self.leases.iter().filter(|l| l.expires_at > now).count()
    }

    /// Acquires (or idempotently renews if already held by `owner` on the exact same scope) a lease.
    pub fn acquire(
        &mut self,
        owner: &str,
        raw_scope: &str,
        ttl_secs: Option<u64>,
        reason: Option<&str>,
    ) -> Result<(Lease, bool), CliError> {
        let (kind, canonical) = parse_scope(raw_scope).map_err(|e| CliError::new(Kind::Usage, e))?;
        let ttl = Duration::from_secs(ttl_secs.unwrap_or(DEFAULT_TTL_SECS).clamp(MIN_TTL_SECS, MAX_TTL_SECS));
        let now = Instant::now();
        self.purge_expired(now);

        for l in &self.leases {
            if l.owner != owner && scopes_overlap(&l.kind, &kind) {
                return Err(LeaseConflict {
                    lease_id: l.id.clone(),
                    owner: l.owner.clone(),
                    held_scope: l.scope.clone(),
                    requested_scope: canonical,
                    reason: l.reason.clone(),
                    expires_in_ms: l.expires_in_ms(now),
                }
                .into_cli_error());
            }
        }

        if let Some(existing) = self.leases.iter_mut().find(|l| l.owner == owner && l.kind == kind) {
            existing.expires_at = now + ttl;
            if let Some(r) = reason {
                existing.reason = r.to_owned();
            }
            return Ok((existing.clone(), true));
        }

        self.next_id += 1;
        let lease = Lease {
            id: format!("lease-{}", self.next_id),
            owner: owner.to_owned(),
            scope: canonical,
            kind,
            reason: reason.unwrap_or("").to_owned(),
            expires_at: now + ttl,
        };
        self.leases.push(lease.clone());
        Ok((lease, false))
    }

    /// Extends the TTL of an existing lease held by `owner` (matched by `lease_id` or `scope`).
    pub fn renew(
        &mut self,
        owner: &str,
        lease_id: Option<&str>,
        raw_scope: Option<&str>,
        ttl_secs: Option<u64>,
    ) -> Result<Lease, CliError> {
        let parsed_scope = match raw_scope {
            Some(s) => Some(parse_scope(s).map_err(|e| CliError::new(Kind::Usage, e))?.0),
            None => None,
        };
        if lease_id.is_none() && parsed_scope.is_none() {
            return Err(CliError::new(Kind::Usage, "lease.renew requires 'leaseId' or 'scope'"));
        }
        let ttl = Duration::from_secs(ttl_secs.unwrap_or(DEFAULT_TTL_SECS).clamp(MIN_TTL_SECS, MAX_TTL_SECS));
        let now = Instant::now();
        self.purge_expired(now);

        let Some(entry) = self
            .leases
            .iter_mut()
            .find(|l| lease_id.is_some_and(|id| l.id == id) || parsed_scope.as_ref().is_some_and(|k| &l.kind == k))
        else {
            return Err(CliError::new(Kind::NotFound, "Lease not found or already expired"));
        };
        if entry.owner != owner {
            return Err(LeaseConflict {
                lease_id: entry.id.clone(),
                owner: entry.owner.clone(),
                held_scope: entry.scope.clone(),
                requested_scope: entry.scope.clone(),
                reason: entry.reason.clone(),
                expires_in_ms: entry.expires_in_ms(now),
            }
            .into_cli_error());
        }
        entry.expires_at = now + ttl;
        Ok(entry.clone())
    }

    /// Releases one lease (`lease_id` or `scope`) or all leases owned by `owner` (`all = true`).
    pub fn release(
        &mut self,
        owner: Option<&str>,
        lease_id: Option<&str>,
        raw_scope: Option<&str>,
        all: bool,
        force: bool,
    ) -> Result<Vec<String>, CliError> {
        let now = Instant::now();
        self.purge_expired(now);
        if all {
            let Some(own) = owner else {
                return Err(CliError::new(Kind::Usage, "lease.release with all: true requires agentId"));
            };
            let mut released = Vec::new();
            self.leases.retain(|l| {
                if l.owner == own {
                    released.push(l.id.clone());
                    false
                } else {
                    true
                }
            });
            return Ok(released);
        }
        let parsed_scope = match raw_scope {
            Some(s) => Some(parse_scope(s).map_err(|e| CliError::new(Kind::Usage, e))?.0),
            None => None,
        };
        if lease_id.is_none() && parsed_scope.is_none() {
            return Err(CliError::new(Kind::Usage, "lease.release requires 'leaseId', 'scope', or all: true"));
        }
        let Some(pos) = self
            .leases
            .iter()
            .position(|l| lease_id.is_some_and(|id| l.id == id) || parsed_scope.as_ref().is_some_and(|k| &l.kind == k))
        else {
            return Err(CliError::new(Kind::NotFound, "Lease not found or already expired"));
        };
        if !force && owner != Some(self.leases[pos].owner.as_str()) {
            let l = &self.leases[pos];
            return Err(LeaseConflict {
                lease_id: l.id.clone(),
                owner: l.owner.clone(),
                held_scope: l.scope.clone(),
                requested_scope: l.scope.clone(),
                reason: l.reason.clone(),
                expires_in_ms: l.expires_in_ms(now),
            }
            .into_cli_error());
        }
        let removed = self.leases.remove(pos);
        Ok(vec![removed.id])
    }

    /// Lists active leases (optionally filtered by owner or overlapping scope).
    pub fn list(&mut self, owner_filter: Option<&str>, scope_filter: Option<&str>) -> Result<Vec<Json>, CliError> {
        let scope_kind = match scope_filter {
            Some(s) => Some(parse_scope(s).map_err(|e| CliError::new(Kind::Usage, e))?.0),
            None => None,
        };
        let now = Instant::now();
        self.purge_expired(now);
        Ok(self
            .leases
            .iter()
            .filter(|l| owner_filter.is_none_or(|o| l.owner == o))
            .filter(|l| scope_kind.as_ref().is_none_or(|k| scopes_overlap(&l.kind, k)))
            .map(|l| l.to_json(now))
            .collect())
    }

    /// Checks whether `actor` (`None` = anonymous caller) is allowed to mutate `raw_scope`.
    /// Fails with [`Kind::Conflict`] if any other agent holds an overlapping active lease.
    pub fn check_write(&mut self, actor: Option<&str>, raw_scope: &str) -> Result<(), CliError> {
        let Ok((kind, canonical)) = parse_scope(raw_scope) else { return Ok(()) };
        let now = Instant::now();
        self.purge_expired(now);
        for l in &self.leases {
            if actor != Some(l.owner.as_str()) && scopes_overlap(&l.kind, &kind) {
                return Err(LeaseConflict {
                    lease_id: l.id.clone(),
                    owner: l.owner.clone(),
                    held_scope: l.scope.clone(),
                    requested_scope: canonical,
                    reason: l.reason.clone(),
                    expires_in_ms: l.expires_in_ms(now),
                }
                .into_cli_error());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtree_leases_allow_disjoint_zones_and_block_overlap() {
        let mut table = LeaseTable::new();
        let (l1, renewed) =
            table.acquire("agent-a", "scene:Assets/Scenes/Main.scene#/World/ZoneA", Some(60), None).unwrap();
        assert!(!renewed);
        assert_eq!(l1.scope, "scene:Assets/Scenes/Main.scene#/World/ZoneA");

        // Agent B can lease ZoneB in the exact same scene without conflict.
        let (l2, _) = table.acquire("agent-b", "scene:Assets/Scenes/Main.scene#/World/ZoneB", Some(60), None).unwrap();
        assert_ne!(l1.id, l2.id);

        // Agent B cannot lease a child inside ZoneA, nor the parent /World, nor the whole scene.
        assert_eq!(
            table.acquire("agent-b", "scene:Assets/Scenes/Main.scene#/World/ZoneA/Tree1", None, None).unwrap_err().kind,
            Kind::Conflict
        );
        assert_eq!(
            table.acquire("agent-b", "scene:Assets/Scenes/Main.scene#/World", None, None).unwrap_err().kind,
            Kind::Conflict
        );
        assert_eq!(
            table.acquire("agent-b", "scene:Assets/Scenes/Main.scene", None, None).unwrap_err().kind,
            Kind::Conflict
        );

        // Write checks enforce ownership accurately.
        assert!(table.check_write(Some("agent-a"), "scene:Assets/Scenes/Main.scene#/World/ZoneA/Tree1").is_ok());
        assert_eq!(
            table.check_write(Some("agent-b"), "scene:Assets/Scenes/Main.scene#/World/ZoneA/Tree1").unwrap_err().kind,
            Kind::Conflict
        );
        assert_eq!(
            table.check_write(None, "scene:Assets/Scenes/Main.scene#/World/ZoneA/Tree1").unwrap_err().kind,
            Kind::Conflict
        );

        // Re-acquiring exact same scope by same owner is idempotent renewal.
        let (l1_again, renewed) = table
            .acquire("agent-a", "scene:Assets/Scenes/Main.scene#/World/ZoneA", Some(120), Some("editing"))
            .unwrap();
        assert!(renewed);
        assert_eq!(l1_again.id, l1.id);

        // Release frees the scope for Agent B.
        assert_eq!(table.release(Some("agent-a"), Some(&l1.id), None, false, false).unwrap(), vec![l1.id]);
        assert!(table.acquire("agent-b", "scene:Assets/Scenes/Main.scene#/World/ZoneA", None, None).is_ok());
    }

    #[test]
    fn asset_and_settings_scope_overlap() {
        let mut table = LeaseTable::new();
        table.acquire("agent-a", "asset:Assets/Scripts/Combat", None, None).unwrap();
        assert!(table.check_write(Some("agent-b"), "asset:Assets/Scripts/UI/Hud.cs").is_ok());
        assert_eq!(
            table.check_write(Some("agent-b"), "asset:Assets/Scripts/Combat/Sword.cs").unwrap_err().kind,
            Kind::Conflict
        );

        table.acquire("agent-b", "settings:tags", None, None).unwrap();
        assert!(table.check_write(Some("agent-a"), "settings:layers").is_ok());
        assert_eq!(table.check_write(Some("agent-a"), "settings").unwrap_err().kind, Kind::Conflict);
    }
}
