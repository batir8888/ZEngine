//! Scene, prefab, asset and project-settings operations, by method name with JSON parameters ([`crate::methods`]).
//!
//! The `zengine` CLI runs them on the project's files ([`run_offline`]): it opens a [`Workspace`] (its own asset
//! database), loads the scene file, runs the operation and saves. The editor runs the very same functions on its
//! open scene and its asset database ([`Workspace::attach`], [`scene::call`]), so a live command answers with the
//! same data, warnings and errors as the offline one.

pub mod asset;
#[cfg(feature = "modeling")]
pub mod model;
pub mod prefab;
pub mod project;
pub mod props;
pub mod scene;
pub mod workspace;

use std::path::Path;

use serde_json::Map;
use zengine_core::Json;
use zengine_math::Vec3;

pub use workspace::{Access, Workspace};

use crate::error::{CliError, CliResult, Kind, err};
use crate::methods::{self, Scope};
use crate::report::Report;

/// The parameters of a call (checked against the method's list by [`methods::check_params`]).
#[derive(Clone, Copy)]
pub struct Params<'a>(pub &'a Json);

impl<'a> Params<'a> {
    pub fn new(j: &'a Json) -> Params<'a> {
        Params(j)
    }

    /// A parameter that is present and not null.
    pub fn get(&self, k: &str) -> Option<&'a Json> {
        self.0.get(k).filter(|v| !v.is_null())
    }

    pub fn opt_str(&self, k: &str) -> Option<&'a str> {
        self.get(k).and_then(Json::as_str)
    }

    pub fn str(&self, k: &str) -> CliResult<&'a str> {
        self.opt_str(k).ok_or_else(|| CliError::new(Kind::Usage, format!("Missing parameter '{k}'")))
    }

    /// An object address: a hierarchy path, or an id given as a number.
    pub fn addr(&self, k: &str) -> CliResult<String> {
        match self.get(k) {
            Some(Json::String(s)) => Ok(s.clone()),
            Some(Json::Number(n)) => Ok(n.to_string()),
            Some(v) => err(Kind::Usage, format!("'{k}' is an object id or path, not {v}")),
            None => err(Kind::Usage, format!("Missing parameter '{k}'")),
        }
    }

    pub fn bool(&self, k: &str) -> bool {
        self.opt_bool(k).unwrap_or(false)
    }

    pub fn opt_bool(&self, k: &str) -> Option<bool> {
        self.get(k).and_then(Json::as_bool)
    }

    pub fn opt_u64(&self, k: &str) -> Option<u64> {
        self.get(k).and_then(Json::as_u64)
    }

    pub fn strs(&self, k: &str) -> Vec<String> {
        self.get(k)
            .and_then(Json::as_array)
            .map(|a| a.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect())
            .unwrap_or_default()
    }

    pub fn obj(&self, k: &str) -> Option<&'a Map<String, Json>> {
        self.get(k).and_then(Json::as_object)
    }

    /// `"x,y,z"` or `[x, y, z]`.
    pub fn vec3(&self, k: &str) -> CliResult<Option<Vec3>> {
        match self.get(k) {
            None => Ok(None),
            Some(Json::String(s)) => props::parse_vec3(s).map(Some),
            Some(v @ Json::Array(_)) => props::parse_vec3(&v.to_string()).map(Some),
            Some(v) => err(Kind::Usage, format!("'{k}' is not x,y,z: {v}")),
        }
    }
}

/// Runs a method on the project's files (the CLI without a running editor).
pub fn run_offline(root: &Path, method: &str, params: &Json) -> CliResult<Report> {
    let m = methods::find(method).ok_or_else(|| CliError::new(Kind::NotFound, format!("Unknown method '{method}'")))?;
    methods::check_params(m, params)?;
    let p = Params::new(params);
    let access = if m.mutates && !p.bool("dryRun") { Access::Write } else { Access::Read };
    match m.scope {
        Scope::Scene => scene::run_file(&mut Workspace::open(root, access)?, m, &p),
        Scope::Assets => run_assets(&mut Workspace::open(root, access)?, m.name, &p),
        Scope::Settings => project::run(root, m.name, &p, false),
        Scope::Editor | Scope::Server => {
            err(Kind::Unreachable, format!("{method} needs a running editor (`zengine editor start`)"))
        }
        Scope::Scripts => {
            err(Kind::Unreachable, format!("{method} runs in an editor (live, or `zengine-editor --rpc`)"))
        }
        Scope::Player => err(Kind::Unreachable, format!("{method} needs a running game (`zengine run --remote`)")),
    }
}

/// Methods of [`Scope::Assets`]: the asset database and files (also creating and checking scene files).
pub fn run_assets(ws: &mut Workspace, method: &str, p: &Params) -> CliResult<Report> {
    if method.starts_with("model.") {
        #[cfg(feature = "modeling")]
        {
            return model::run(ws, method, p);
        }
        #[cfg(not(feature = "modeling"))]
        {
            let _ = (ws, p);
            return err(Kind::Usage, format!("{method} is not available in this build"));
        }
    }
    match method {
        "scene.list" | "scene.new" | "scene.validate" => scene::run_project(ws, method, p),
        "prefab.variant" => prefab::variant(ws, p),
        _ => asset::run(ws, method, p),
    }
}

/// Wildcard match: `*` any run of characters except `/`, `**` any run, `?` one character except `/`.
pub fn glob(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) if rest.first() == Some(&'*') => {
                let rest = &rest[1..];
                (0..=t.len()).any(|i| go(rest, &t[i..]))
            }
            Some(('*', rest)) => {
                for i in 0..=t.len() {
                    if go(rest, &t[i..]) {
                        return true;
                    }
                    if i < t.len() && t[i] == '/' {
                        break;
                    }
                }
                false
            }
            Some(('?', rest)) => t.first().is_some_and(|&c| c != '/') && go(rest, &t[1..]),
            Some((c, rest)) => t.first().is_some_and(|x| x.eq_ignore_ascii_case(c)) && go(rest, &t[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&p, &t)
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn wildcards() {
        assert!(glob("Enemy*", "Enemy (2)"));
        assert!(glob("assets/materials/*", "Assets/Materials/Red.mat"));
        assert!(!glob("Assets/*", "Assets/Materials/Red.mat"));
        assert!(glob("Assets/**.mat", "Assets/Materials/Red.mat"));
        assert!(glob("C?be", "Cube"));
        assert!(!glob("Cube", "Cube 1"));
    }
}
