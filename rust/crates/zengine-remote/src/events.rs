//! Multi-agent event stream (`EventLog`) and live agent directory (`AgentRegistry`).
//!
//! Both live inside `Server`'s shared state so `events.poll` and `agent.*` respond directly on connection
//! threads without blocking on main-thread compilation or rendering.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::json;
use zengine_core::Json;

use crate::error::{CliError, Kind};

/// Maximum events retained in the ring buffer.
pub const EVENT_LOG_CAP: usize = 2048;

pub const DEFAULT_AGENT_TTL_SECS: u64 = 120;
pub const MIN_AGENT_TTL_SECS: u64 = 10;
pub const MAX_AGENT_TTL_SECS: u64 = 3600;

fn now_unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[derive(Clone, Debug)]
pub struct Event {
    pub seq: u64,
    pub kind: String,
    pub agent_id: Option<String>,
    pub target: Option<String>,
    pub rev: Option<u64>,
    pub data: Json,
    pub ts_ms: u64,
}

impl Event {
    pub fn to_json(&self) -> Json {
        let mut o = serde_json::Map::new();
        o.insert("seq".into(), json!(self.seq));
        o.insert("kind".into(), json!(self.kind));
        if let Some(a) = &self.agent_id {
            o.insert("agentId".into(), json!(a));
        }
        if let Some(t) = &self.target {
            o.insert("target".into(), json!(t));
        }
        if let Some(r) = self.rev {
            o.insert("rev".into(), json!(r));
        }
        if !self.data.is_null() {
            o.insert("data".into(), self.data.clone());
        }
        o.insert("tsMs".into(), json!(self.ts_ms));
        Json::Object(o)
    }
}

/// Bounded ring buffer of multi-agent workspace events.
#[derive(Default)]
pub struct EventLog {
    entries: VecDeque<Event>,
    next_seq: u64,
    oldest_kept_seq: u64,
}

impl EventLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn last_seq(&self) -> u64 {
        self.next_seq
    }

    pub fn push(
        &mut self,
        kind: &str,
        agent_id: Option<&str>,
        target: Option<&str>,
        rev: Option<u64>,
        data: Json,
    ) -> u64 {
        self.next_seq += 1;
        let seq = self.next_seq;
        if self.entries.len() >= EVENT_LOG_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back(Event {
            seq,
            kind: kind.to_owned(),
            agent_id: agent_id.map(str::to_owned),
            target: target.map(str::to_owned),
            rev,
            data,
            ts_ms: now_unix_ms(),
        });
        self.oldest_kept_seq = self.entries.front().map_or(seq, |e| e.seq);
        seq
    }

    /// Returns events with `seq > since`, optionally filtered by `kinds` and excluding `exclude_agent`.
    pub fn poll(
        &self,
        since: Option<u64>,
        limit: usize,
        kinds: Option<&[String]>,
        exclude_agent: Option<&str>,
    ) -> Json {
        let since_seq = since.unwrap_or(0);
        let dropped = since_seq > 0 && self.oldest_kept_seq > since_seq.saturating_add(1);
        let cap = limit.clamp(1, 500);
        let events: Vec<Json> = self
            .entries
            .iter()
            .filter(|e| e.seq > since_seq)
            .filter(|e| kinds.is_none_or(|ks| ks.iter().any(|k| k == &e.kind)))
            .filter(|e| exclude_agent.is_none_or(|me| e.agent_id.as_deref() != Some(me)))
            .take(cap)
            .map(Event::to_json)
            .collect();
        let count = events.len();
        json!({
            "events": events,
            "count": count,
            "last": self.next_seq,
            "dropped": dropped,
        })
    }
}

#[derive(Clone, Debug)]
pub struct AgentRecord {
    pub agent_id: String,
    pub role: String,
    pub note: String,
    pub scopes: Vec<String>,
    pub registered_at_ms: u64,
    pub last_seen: Instant,
    pub expires_at: Instant,
}

impl AgentRecord {
    pub fn to_json(&self, now: Instant) -> Json {
        json!({
            "agentId": self.agent_id,
            "role": self.role,
            "note": self.note,
            "scopes": self.scopes,
            "registeredAtMs": self.registered_at_ms,
            "lastSeenMsAgo": now.saturating_duration_since(self.last_seen).as_millis() as u64,
            "expiresInMs": self.expires_at.saturating_duration_since(now).as_millis() as u64,
        })
    }
}

/// TTL-backed directory of active AI agents connected to the project daemon.
#[derive(Default)]
pub struct AgentRegistry {
    agents: Vec<AgentRecord>,
}

impl AgentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn purge_expired(&mut self, now: Instant) {
        self.agents.retain(|a| a.expires_at > now);
    }

    pub fn active_count(&mut self) -> usize {
        self.purge_expired(Instant::now());
        self.agents.len()
    }

    /// Registers or updates an agent entry; returns `(record_json, updated)`.
    pub fn register(
        &mut self,
        agent_id: &str,
        role: Option<&str>,
        note: Option<&str>,
        scopes: Option<Vec<String>>,
        ttl_secs: Option<u64>,
    ) -> (Json, bool) {
        let now = Instant::now();
        self.purge_expired(now);
        let ttl = Duration::from_secs(
            ttl_secs.unwrap_or(DEFAULT_AGENT_TTL_SECS).clamp(MIN_AGENT_TTL_SECS, MAX_AGENT_TTL_SECS),
        );
        if let Some(existing) = self.agents.iter_mut().find(|a| a.agent_id == agent_id) {
            if let Some(r) = role {
                existing.role = r.to_owned();
            }
            if let Some(n) = note {
                existing.note = n.to_owned();
            }
            if let Some(sc) = scopes {
                existing.scopes = sc;
            }
            existing.last_seen = now;
            existing.expires_at = now + ttl;
            return (existing.to_json(now), true);
        }
        let rec = AgentRecord {
            agent_id: agent_id.to_owned(),
            role: role.unwrap_or("general").to_owned(),
            note: note.unwrap_or("").to_owned(),
            scopes: scopes.unwrap_or_default(),
            registered_at_ms: now_unix_ms(),
            last_seen: now,
            expires_at: now + ttl,
        };
        let out = rec.to_json(now);
        self.agents.push(rec);
        (out, false)
    }

    /// Refreshes TTL and optional status note/scopes of a registered agent.
    pub fn heartbeat(
        &mut self,
        agent_id: &str,
        note: Option<&str>,
        scopes: Option<Vec<String>>,
        ttl_secs: Option<u64>,
    ) -> Result<Json, CliError> {
        let now = Instant::now();
        self.purge_expired(now);
        let ttl = Duration::from_secs(
            ttl_secs.unwrap_or(DEFAULT_AGENT_TTL_SECS).clamp(MIN_AGENT_TTL_SECS, MAX_AGENT_TTL_SECS),
        );
        let Some(existing) = self.agents.iter_mut().find(|a| a.agent_id == agent_id) else {
            return Err(CliError::new(
                Kind::NotFound,
                format!("Agent '{agent_id}' is not registered (call agent.register first)"),
            ));
        };
        if let Some(n) = note {
            existing.note = n.to_owned();
        }
        if let Some(sc) = scopes {
            existing.scopes = sc;
        }
        existing.last_seen = now;
        existing.expires_at = now + ttl;
        Ok(existing.to_json(now))
    }

    pub fn unregister(&mut self, agent_id: &str) -> bool {
        let now = Instant::now();
        self.purge_expired(now);
        let before = self.agents.len();
        self.agents.retain(|a| a.agent_id != agent_id);
        self.agents.len() != before
    }

    pub fn list(&mut self, role_filter: Option<&str>) -> Vec<Json> {
        let now = Instant::now();
        self.purge_expired(now);
        self.agents.iter().filter(|a| role_filter.is_none_or(|r| a.role == r)).map(|a| a.to_json(now)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_log_filters_by_since_kind_and_exclude_self() {
        let mut log = EventLog::new();
        let s1 = log.push("scene.changed", Some("agent-a"), Some("Main.scene"), Some(1), json!({}));
        let s2 = log.push("settings.changed", Some("agent-b"), Some("physics"), Some(2), json!({}));
        let _s3 = log.push("scene.changed", Some("agent-b"), Some("UI.scene"), Some(1), json!({}));

        let all = log.poll(Some(s1), 100, None, None);
        assert_eq!(all["count"], 2);
        assert_eq!(all["last"], 3);

        let only_scene_others = log.poll(None, 100, Some(&["scene.changed".into()]), Some("agent-a"));
        assert_eq!(only_scene_others["count"], 1);
        assert_eq!(only_scene_others["events"][0]["target"], "UI.scene");

        let from_s2 = log.poll(Some(s2), 100, None, None);
        assert_eq!(from_s2["count"], 1);
    }

    #[test]
    fn agent_registry_register_heartbeat_list_unregister() {
        let mut reg = AgentRegistry::new();
        let (a, updated) =
            reg.register("agent-a", Some("level"), Some("zone A"), Some(vec!["scene:Main.scene#/A".into()]), Some(60));
        assert!(!updated);
        assert_eq!(a["role"], "level");
        reg.register("agent-b", Some("qa"), None, None, Some(60));
        assert_eq!(reg.list(None).len(), 2);
        assert_eq!(reg.list(Some("qa")).len(), 1);

        let hb = reg.heartbeat("agent-a", Some("done"), None, Some(120)).unwrap();
        assert_eq!(hb["note"], "done");
        assert!(reg.unregister("agent-a"));
        assert!(!reg.unregister("agent-a"));
        assert_eq!(reg.active_count(), 1);
    }
}
