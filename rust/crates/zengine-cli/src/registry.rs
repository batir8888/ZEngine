//! The command manifest (`zengine commands --json`): built from the clap grammar plus the metadata below, so
//! options never drift from what the CLI parses. A test checks that every command has metadata.

use clap::{Arg, ArgAction, Command, CommandFactory};
use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::Cli;
use crate::exit::Kind;

/// How a command runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Reads and writes project files directly (no editor, no .NET, no GPU).
    Offline,
    /// Runs zengine-editor / zengine-player as a child process.
    Batch,
    /// Starts a process and returns at once.
    Launch,
    /// Calls the running editor's control server (`zengine editor start`).
    Live,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Offline => "offline",
            Mode::Batch => "batch",
            Mode::Launch => "launch",
            Mode::Live => "live",
        }
    }
}

pub struct Meta {
    pub path: &'static str,
    pub mode: Mode,
    /// Whether the command changes files of the project.
    pub writes: bool,
    /// Error kinds the command can end with (besides USAGE and INTERNAL, which every command can).
    pub errors: &'static [Kind],
}

use Kind::*;
use Mode::*;

const P: Kind = ProjectNotFound;

pub const META: &[Meta] = &[
    Meta { path: "version", mode: Offline, writes: false, errors: &[] },
    Meta { path: "commands", mode: Offline, writes: false, errors: &[] },
    Meta { path: "doctor", mode: Offline, writes: false, errors: &[ChecksFailed] },
    Meta { path: "completion", mode: Offline, writes: false, errors: &[] },
    Meta { path: "project new", mode: Offline, writes: true, errors: &[AlreadyExists] },
    Meta { path: "project info", mode: Offline, writes: false, errors: &[P, ProjectInvalid] },
    Meta { path: "project settings get", mode: Offline, writes: false, errors: &[P, ProjectInvalid, NotFound] },
    Meta {
        path: "project settings set",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "project validate", mode: Offline, writes: false, errors: &[P, ValidationFailed] },
    Meta { path: "project upgrade", mode: Offline, writes: true, errors: &[P, ProjectInvalid, ProjectLocked] },
    Meta { path: "project clean", mode: Offline, writes: true, errors: &[P, ProjectLocked] },
    Meta { path: "project open", mode: Launch, writes: false, errors: &[P, ToolMissing] },
    Meta {
        path: "build",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, CompileErrors, BuildFailed, ToolMissing, Timeout],
    },
    Meta { path: "build report", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "build targets", mode: Offline, writes: false, errors: &[] },
    Meta { path: "build profiles", mode: Offline, writes: false, errors: &[P, ProjectInvalid] },
    Meta {
        path: "test list",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, ToolMissing, Timeout],
    },
    Meta {
        path: "test run",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, TestsFailed, ToolMissing, Timeout],
    },
    Meta {
        path: "scripts exec",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectLocked, CompileErrors, NotFound, RunFailed, ToolMissing, Timeout],
    },
    Meta {
        path: "scripts compile",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, ToolMissing, Timeout],
    },
    Meta {
        path: "scripts eval",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, RunFailed, ToolMissing, Timeout],
    },
    Meta { path: "scripts new", mode: Offline, writes: true, errors: &[P, ProjectLocked, AlreadyExists, NotFound] },
    Meta { path: "scripts solution", mode: Offline, writes: true, errors: &[P, ToolMissing] },
    Meta {
        path: "cmd list",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, ToolMissing, Timeout],
    },
    Meta {
        path: "cmd run",
        mode: Batch,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, CompileErrors, NotFound, RunFailed, ToolMissing, Timeout],
    },
    Meta { path: "run", mode: Batch, writes: false, errors: &[P, CompileErrors, RunFailed, ToolMissing, Timeout] },
    Meta {
        path: "editor script",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectLocked, NotFound, RunFailed, ToolMissing, Timeout],
    },
    Meta { path: "skill show", mode: Offline, writes: false, errors: &[] },
    Meta { path: "skill install", mode: Offline, writes: true, errors: &[P, AlreadyExists] },
    Meta { path: "bench run", mode: Batch, writes: false, errors: &[P, RunFailed, ToolMissing, Timeout] },
    Meta { path: "bench compare", mode: Offline, writes: false, errors: &[NotFound, ChecksFailed] },
    Meta { path: "player status", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player logs", mode: Live, writes: false, errors: &[P, Unreachable, NotFound, Timeout] },
    Meta { path: "player screenshot", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player pause", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player resume", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player step", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player input", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "player stop", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta { path: "scene list", mode: Offline, writes: false, errors: &[P] },
    Meta { path: "scene new", mode: Offline, writes: true, errors: &[P, ProjectLocked, AlreadyExists] },
    Meta { path: "scene tree", mode: Offline, writes: false, errors: &[P, ProjectInvalid, NotFound] },
    Meta { path: "scene get", mode: Offline, writes: false, errors: &[P, ProjectInvalid, NotFound] },
    Meta { path: "scene find", mode: Offline, writes: false, errors: &[P, ProjectInvalid, NotFound] },
    Meta {
        path: "scene create",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene delete",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene rename",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene reparent",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene duplicate",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene set-active",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene set-tag",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene component add",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene component remove",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene component set",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene validate",
        mode: Offline,
        writes: false,
        errors: &[P, ProjectInvalid, NotFound, ValidationFailed],
    },
    Meta {
        path: "scene batch",
        mode: Live,
        writes: true,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, ValidationFailed, Timeout],
    },
    Meta {
        path: "scene shard",
        mode: Live,
        writes: true,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta {
        path: "scene merge-shards",
        mode: Live,
        writes: true,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, ValidationFailed, Timeout],
    },
    Meta {
        path: "prefab create",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed, AlreadyExists],
    },
    Meta { path: "prefab variant", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, AlreadyExists] },
    Meta {
        path: "prefab instantiate",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "prefab apply",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "prefab revert",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta {
        path: "prefab unpack",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "asset list", mode: Offline, writes: false, errors: &[P] },
    Meta { path: "asset info", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "asset refresh", mode: Offline, writes: true, errors: &[P, ProjectLocked] },
    Meta {
        path: "asset create",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, AlreadyExists, NotFound, ValidationFailed],
    },
    Meta { path: "asset move", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, AlreadyExists] },
    Meta { path: "asset rename", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, AlreadyExists] },
    Meta { path: "asset duplicate", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, AlreadyExists] },
    Meta { path: "asset delete", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "asset refs", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "asset deps", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "asset import-settings get", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "asset import-settings set", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound] },
    Meta {
        path: "asset material set",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "asset material shader", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound] },
    Meta { path: "asset export-package", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "asset import-package", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound] },
    Meta { path: "model new", mode: Offline, writes: true, errors: &[P, ProjectLocked] },
    Meta {
        path: "model from-asset",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "model brush", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model build", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model op", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta {
        path: "model history",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "model batch", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta {
        path: "model modifier",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "model sculpt", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model remesh", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta {
        path: "model boolean",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "model uv", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model bake", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model lod", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model rig", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model describe", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "model schema", mode: Offline, writes: false, errors: &[] },
    Meta { path: "model validate-recipe", mode: Offline, writes: false, errors: &[NotFound, ValidationFailed] },
    Meta { path: "model explain", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model repair", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model calibrate", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model fit", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta { path: "model inspect", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model measure", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model diff", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model preview", mode: Offline, writes: false, errors: &[P, NotFound, ValidationFailed] },
    Meta { path: "model check", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta { path: "model sheet", mode: Offline, writes: false, errors: &[P, NotFound] },
    Meta {
        path: "model pbr-sheet",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta { path: "model export", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound] },
    Meta { path: "model pack", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ValidationFailed] },
    Meta {
        path: "model optimize",
        mode: Offline,
        writes: true,
        errors: &[P, ProjectLocked, NotFound, ValidationFailed],
    },
    Meta { path: "schema components", mode: Offline, writes: false, errors: &[] },
    Meta { path: "schema component", mode: Offline, writes: false, errors: &[NotFound] },
    Meta { path: "schema scene", mode: Offline, writes: false, errors: &[] },
    Meta {
        path: "schema script",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, NotFound, ToolMissing, Timeout],
    },
    Meta {
        path: "schema api",
        mode: Batch,
        writes: false,
        errors: &[P, ProjectInvalid, ProjectLocked, ToolMissing, Timeout],
    },
    Meta { path: "package list", mode: Offline, writes: false, errors: &[P] },
    Meta { path: "package add", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ResolveFailed] },
    Meta { path: "package remove", mode: Offline, writes: true, errors: &[P, ProjectLocked, NotFound, ResolveFailed] },
    Meta { path: "package resolve", mode: Offline, writes: true, errors: &[P, ProjectLocked, ResolveFailed] },
    Meta { path: "shader compile", mode: Offline, writes: false, errors: &[CompileErrors, NotFound, ToolMissing] },
    Meta { path: "shader check", mode: Offline, writes: false, errors: &[P, CompileErrors, ToolMissing] },
    Meta { path: "shader cache clear", mode: Offline, writes: false, errors: &[] },
    Meta { path: "lighting bake", mode: Offline, writes: true, errors: &[P, ProjectInvalid, ProjectLocked, NotFound] },
    Meta {
        path: "editor start",
        mode: Launch,
        writes: false,
        errors: &[P, ToolMissing, RunFailed, RemoteDisabled, Timeout],
    },
    Meta { path: "editor status", mode: Live, writes: false, errors: &[P, Unreachable, Timeout] },
    Meta {
        path: "editor stop",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, UnsavedChanges, Timeout],
    },
    Meta { path: "editor logs", mode: Live, writes: false, errors: &[P, Unreachable, NotFound, Timeout] },
    Meta { path: "editor screenshot", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "editor command",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta {
        path: "editor undo",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta {
        path: "editor redo",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta { path: "editor save", mode: Live, writes: true, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "editor select",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, Timeout],
    },
    Meta {
        path: "scene open",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, UnsavedChanges, Timeout],
    },
    Meta { path: "scene save", mode: Live, writes: true, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "play start",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, CompileErrors, RunFailed, Timeout],
    },
    Meta { path: "play stop", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "play pause", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "play resume", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "play step", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "play status", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "multiplayer start",
        mode: Live,
        writes: false,
        errors: &[
            P,
            Unreachable,
            RemoteDisabled,
            CompileErrors,
            AlreadyExists,
            ToolMissing,
            UnsavedChanges,
            RunFailed,
            Timeout,
        ],
    },
    Meta { path: "multiplayer status", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "multiplayer stop",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, NotFound, RunFailed, Timeout],
    },
    Meta { path: "profile capture", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "profile trace", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "profile recording", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "profile compare", mode: Offline, writes: false, errors: &[NotFound] },
    Meta { path: "profile memory", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta {
        path: "profile rdoc-capture",
        mode: Live,
        writes: false,
        errors: &[P, Unreachable, RemoteDisabled, Timeout],
    },
    Meta { path: "agent register", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "agent heartbeat", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "agent unregister", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "agent list", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "agent events", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "lease acquire", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "lease renew", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "lease release", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
    Meta { path: "lease list", mode: Live, writes: false, errors: &[P, Unreachable, RemoteDisabled, Timeout] },
];

/// The control-server method of each command that runs live: always (mode `live`), or with `--live` and for
/// writes while the editor has the project open (offline commands).
pub const RPC: &[(&str, &str)] = &[
    ("project info", "project.info"),
    ("project settings get", "project.settings.get"),
    ("project settings set", "project.settings.set"),
    ("scene list", "scene.list"),
    ("scene new", "scene.new"),
    ("scene open", "scene.open"),
    ("scene save", "scene.save"),
    ("scene tree", "scene.tree"),
    ("scene get", "object.get"),
    ("scene find", "object.find"),
    ("scene create", "object.create"),
    ("scene delete", "object.delete"),
    ("scene rename", "object.rename"),
    ("scene reparent", "object.reparent"),
    ("scene duplicate", "object.duplicate"),
    ("scene set-active", "object.update"),
    ("scene set-tag", "object.update"),
    ("scene component add", "component.add"),
    ("scene component remove", "component.remove"),
    ("scene component set", "component.set"),
    ("scene validate", "scene.validate"),
    ("prefab create", "prefab.create"),
    ("prefab variant", "prefab.variant"),
    ("prefab instantiate", "prefab.instantiate"),
    ("prefab apply", "prefab.apply"),
    ("prefab revert", "prefab.revert"),
    ("prefab unpack", "prefab.unpack"),
    ("asset list", "asset.list"),
    ("asset info", "asset.info"),
    ("asset refresh", "asset.refresh"),
    ("asset create", "asset.create"),
    ("asset move", "asset.move"),
    ("asset rename", "asset.rename"),
    ("asset duplicate", "asset.duplicate"),
    ("asset delete", "asset.delete"),
    ("asset refs", "asset.refs"),
    ("asset deps", "asset.deps"),
    ("asset import-settings get", "asset.importSettings.get"),
    ("asset import-settings set", "asset.importSettings.set"),
    ("asset material set", "asset.material.set"),
    ("asset material shader", "asset.material.shader"),
    ("asset export-package", "asset.exportPackage"),
    ("asset import-package", "asset.importPackage"),
    ("model new", "model.new"),
    ("model from-asset", "model.from_asset"),
    ("model build", "model.build"),
    ("model op", "model.op"),
    ("model brush", "model.brush"),
    ("model history", "model.history"),
    ("model batch", "model.batch"),
    ("model modifier", "model.modifier"),
    ("model sculpt", "model.sculpt"),
    ("model remesh", "model.remesh"),
    ("model boolean", "model.boolean"),
    ("model uv", "model.uv"),
    ("model bake", "model.bake"),
    ("model lod", "model.lod"),
    ("model rig", "model.rig"),
    ("model describe", "model.describe"),
    ("model schema", "model.schema"),
    ("model validate-recipe", "model.validate_recipe"),
    ("model explain", "model.explain"),
    ("model repair", "model.repair"),
    ("model calibrate", "model.calibrate"),
    ("model fit", "model.fit"),
    ("model inspect", "model.inspect"),
    ("model measure", "model.measure"),
    ("model diff", "model.diff"),
    ("model preview", "model.preview"),
    ("model check", "model.check"),
    ("model sheet", "model.sheet"),
    ("model pbr-sheet", "model.pbr_sheet"),
    ("model export", "model.export"),
    ("model pack", "model.pack"),
    ("model optimize", "model.optimize"),
    ("editor status", "editor.status"),
    ("editor stop", "editor.quit"),
    ("editor logs", "editor.logs"),
    ("editor screenshot", "editor.screenshot"),
    ("editor command", "editor.command"),
    ("editor undo", "editor.undo"),
    ("editor redo", "editor.redo"),
    ("editor save", "editor.save"),
    ("editor select", "editor.select"),
    ("play start", "play.start"),
    ("play stop", "play.stop"),
    ("play pause", "play.pause"),
    ("play resume", "play.pause"),
    ("play step", "play.step"),
    ("play status", "play.status"),
    ("multiplayer start", "multiplayer.start"),
    ("multiplayer status", "multiplayer.status"),
    ("multiplayer stop", "multiplayer.stop"),
    ("profile capture", "profile.capture"),
    ("profile trace", "profile.trace"),
    ("profile recording", "profile.recording"),
    ("profile memory", "memory.live"),
    ("profile rdoc-capture", "render.rdoc_capture"),
    ("player status", "player.status"),
    ("player logs", "player.logs"),
    ("player screenshot", "player.screenshot"),
    ("player pause", "player.pause"),
    ("player resume", "player.pause"),
    ("player step", "player.step"),
    ("player input", "player.input"),
    ("player stop", "player.quit"),
    ("scripts compile", "scripts.compile"),
    ("test list", "test.list"),
    ("scripts eval", "scripts.eval"),
    ("scripts new", "scripts.new"),
    ("cmd list", "cmd.list"),
    ("cmd run", "cmd.run"),
    ("schema script", "schema.script"),
    ("schema api", "schema.api"),
];

/// Multi-agent control-server methods exposed via `discover_with_multi_agent()` rather than `methods::METHODS`.
pub const MULTI_AGENT_RPC: &[(&str, &str)] = &[
    ("scene batch", "batch.apply"),
    ("scene shard", "scene.shard"),
    ("scene merge-shards", "scene.merge_shards"),
    ("agent register", "agent.register"),
    ("agent heartbeat", "agent.heartbeat"),
    ("agent unregister", "agent.unregister"),
    ("agent list", "agent.list"),
    ("agent events", "events.poll"),
    ("lease acquire", "lease.acquire"),
    ("lease renew", "lease.renew"),
    ("lease release", "lease.release"),
    ("lease list", "lease.list"),
];

/// The control-server method of a command.
pub fn rpc(path: &str) -> Option<&'static str> {
    RPC.iter().chain(MULTI_AGENT_RPC.iter()).find(|(p, _)| *p == path).map(|(_, m)| *m)
}

#[cfg(test)]
pub fn meta(path: &str) -> Option<&'static Meta> {
    META.iter().find(|m| m.path == path)
}

/// The clap command at a space-separated path ("project settings set").
pub fn find_command<'a>(root: &'a Command, path: &str) -> Option<&'a Command> {
    let mut c = root;
    for part in path.split(' ') {
        c = c.get_subcommands().find(|s| s.get_name() == part)?;
    }
    Some(c)
}

fn arg_json(a: &Arg) -> Json {
    let takes_value = !matches!(
        a.get_action(),
        ArgAction::SetTrue | ArgAction::SetFalse | ArgAction::Count | ArgAction::Help | ArgAction::Version
    );
    let mut m = Map::new();
    m.insert("name".into(), json!(a.get_id().as_str()));
    if let Some(l) = a.get_long() {
        m.insert("long".into(), json!(format!("--{l}")));
    }
    if let Some(s) = a.get_short() {
        m.insert("short".into(), json!(format!("-{s}")));
    }
    m.insert("positional".into(), json!(a.is_positional()));
    m.insert("required".into(), json!(a.is_required_set()));
    m.insert("takesValue".into(), json!(takes_value));
    if matches!(a.get_action(), ArgAction::Append) {
        m.insert("repeatable".into(), json!(true));
    }
    if let Some(names) = a.get_value_names() {
        m.insert("valueName".into(), json!(names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(" ")));
    }
    let values: Vec<String> = a.get_possible_values().iter().map(|v| v.get_name().to_owned()).collect();
    if takes_value && !values.is_empty() {
        m.insert("values".into(), json!(values));
    }
    let defaults: Vec<String> = a.get_default_values().iter().map(|v| v.to_string_lossy().into_owned()).collect();
    if !defaults.is_empty() {
        m.insert("default".into(), json!(defaults.join(",")));
    }
    if let Some(env) = a.get_env() {
        m.insert("env".into(), json!(env.to_string_lossy()));
    }
    if let Some(h) = a.get_help() {
        m.insert("help".into(), json!(h.to_string()));
    }
    Json::Object(m)
}

fn own_args(c: &Command) -> Vec<Json> {
    c.get_arguments().filter(|a| !a.is_global_set() && !is_builtin(a)).map(arg_json).collect()
}

fn is_builtin(a: &Arg) -> bool {
    matches!(a.get_action(), ArgAction::Help | ArgAction::Version | ArgAction::HelpShort | ArgAction::HelpLong)
}

/// Every command, global option and exit code.
pub fn manifest() -> Json {
    let root = Cli::command();
    let globals: Vec<Json> =
        root.get_arguments().filter(|a| a.is_global_set() && !is_builtin(a)).map(arg_json).collect();
    let commands: Vec<Json> = META
        .iter()
        .filter_map(|m| {
            let c = find_command(&root, m.path)?;
            let mut errors: Vec<&str> = vec![Kind::Usage.token(), Kind::Internal.token()];
            errors.extend(m.errors.iter().map(|k| k.token()));
            let method = rpc(m.path);
            if method.is_some() && matches!(m.mode, Mode::Offline | Mode::Batch) {
                // Through the editor: with --live, and while it has the project open.
                for k in [Kind::Unreachable, Kind::RemoteDisabled, Kind::Timeout] {
                    if !errors.contains(&k.token()) {
                        errors.push(k.token());
                    }
                }
            }
            Some(json!({
                "name": m.path,
                "summary": c.get_about().map(|s| s.to_string()).unwrap_or_default(),
                "mode": m.mode.name(),
                "live": method.is_some(),
                "rpc": method,
                "writes": m.writes,
                "args": own_args(c),
                "errors": errors,
            }))
        })
        .collect();
    json!({
        "name": "zengine",
        "version": env!("CARGO_PKG_VERSION"),
        "output": {
            "formats": ["human", "json", "ndjson"],
            "envelope": {"ok": "bool", "command": "string", "data": "any", "errors": "[{code, message, file?, line?, col?, id?}]", "warnings": "[string]", "durationMs": "number"},
            "ndjson": "frames {type: log|progress, ...} then exactly one {type: result, ...envelope}",
        },
        "globalOptions": globals,
        "exitCodes": Kind::manifest(),
        "commands": commands,
    })
}

/// `|` and line breaks would break a table cell.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

/// The command reference as Markdown (`zengine commands --markdown`, docs/CLI-REFERENCE.md).
pub fn markdown(m: &Json) -> String {
    let s = |j: &Json, k: &str| j.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
    let arg = |a: &Json| {
        let value = match a.get("valueName").and_then(Json::as_str) {
            Some(v) if a["takesValue"] == true => format!(" <{v}>"),
            _ => String::new(),
        };
        let mut name = if a["positional"] == true {
            format!("<{}>", a.get("valueName").and_then(Json::as_str).unwrap_or(&s(a, "name")).to_uppercase())
        } else {
            let short = a.get("short").and_then(Json::as_str).map(|x| format!("{x}, ")).unwrap_or_default();
            format!("{short}{}{value}", s(a, "long"))
        };
        if a["repeatable"] == true {
            name += " …";
        }
        let mut notes = Vec::new();
        if a["required"] == true {
            notes.push("required".to_owned());
        }
        if let Some(v) = a.get("values").and_then(Json::as_array) {
            notes.push(v.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(" \\| "));
        }
        if let Some(d) = a.get("default").and_then(Json::as_str) {
            notes.push(format!("default {d}"));
        }
        if let Some(e) = a.get("env").and_then(Json::as_str) {
            notes.push(format!("env {e}"));
        }
        format!("| `{}` | {} | {} |\n", name, notes.join("; "), cell(&s(a, "help")))
    };
    let mut out = String::from(
        "# `zengine` command reference\n\n\
         Generated by `zengine commands --markdown` from the command grammar: do not edit by hand. The output contract, \
         the modes and the examples are in [CLI.md](CLI.md).\n\n## Global options\n\n| Option | | Description |\n|---|---|---|\n",
    );
    out.extend(m["globalOptions"].as_array().into_iter().flatten().map(&arg));
    out += "\n## Exit codes\n\n| Code | Token | Retry | Meaning |\n|---|---|---|---|\n";
    out.extend(m["exitCodes"].as_array().into_iter().flatten().map(|c| {
        let token = c["token"].as_str().map(|t| format!("`{t}`")).unwrap_or_else(|| "—".into());
        let retry = if c["retryable"] == true { "yes" } else { "" };
        format!("| {} | {token} | {retry} | {} |\n", c["code"], cell(&s(c, "description")))
    }));
    out += "\n## Commands\n";
    for c in m["commands"].as_array().into_iter().flatten() {
        out += &format!("\n### `zengine {}`\n\n{}\n\n", s(c, "name"), s(c, "summary"));
        let mut facts = vec![format!("mode: {}", s(c, "mode"))];
        if c["writes"] == true {
            facts.push("writes the project".into());
        }
        if let Some(r) = c["rpc"].as_str() {
            facts.push(format!("control-server method `{r}`"));
        }
        out += &format!("{}\n", facts.join(" · "));
        let args = c["args"].as_array().cloned().unwrap_or_default();
        if !args.is_empty() {
            out += "\n| Argument | | Description |\n|---|---|---|\n";
            out.extend(args.iter().map(&arg));
        }
        let errors: Vec<String> =
            c["errors"].as_array().into_iter().flatten().filter_map(Json::as_str).map(|e| format!("`{e}`")).collect();
        out += &format!("\nErrors: {}\n", errors.join(", "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/CLI-REFERENCE.md is what `zengine commands --markdown` prints now.
    #[test]
    fn reference_doc_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/CLI-REFERENCE.md");
        let doc = std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n");
        let now = markdown(&manifest());
        assert!(
            doc.trim_end() == now.trim_end(),
            "docs/CLI-REFERENCE.md is out of date: zengine commands --markdown --format human > docs/CLI-REFERENCE.md"
        );
    }

    /// Runnable clap commands: leaves, and groups that take arguments themselves (`build`).
    fn runnable(c: &Command, prefix: &str, out: &mut Vec<String>) {
        for s in c.get_subcommands() {
            if s.get_name() == "help" {
                continue;
            }
            let path = if prefix.is_empty() { s.get_name().to_owned() } else { format!("{prefix} {}", s.get_name()) };
            let has_subs = s.get_subcommands().any(|x| x.get_name() != "help");
            if !has_subs || s.get_arguments().any(|a| !a.is_global_set() && !is_builtin(a)) {
                out.push(path.clone());
            }
            runnable(s, &path, out);
        }
    }

    #[test]
    fn every_command_has_metadata() {
        let root = Cli::command();
        root.clone().debug_assert();
        let mut paths = Vec::new();
        runnable(&root, "", &mut paths);
        for p in &paths {
            assert!(meta(p).is_some(), "no registry entry for `{p}`");
        }
        for m in META {
            assert!(find_command(&root, m.path).is_some(), "registry entry `{}` is not a command", m.path);
            assert!(paths.contains(&m.path.to_owned()), "`{}` is not runnable", m.path);
            if m.mode == Mode::Live {
                assert!(rpc(m.path).is_some(), "live command `{}` has no control-server method", m.path);
            }
        }
    }

    /// Commands and server methods agree (`rpc.discover`): each method a command calls exists, and each method but
    /// `rpc.discover` is reachable from a command.
    #[test]
    fn rpc_methods_match_the_server() {
        for (path, method) in RPC {
            assert!(meta(path).is_some(), "RPC entry `{path}` is not a command");
            assert!(zengine_remote::methods::find(method).is_some(), "`{path}` calls unknown method {method}");
        }
        for m in zengine_remote::methods::METHODS {
            if m.name != "rpc.discover" {
                assert!(RPC.iter().any(|(_, x)| *x == m.name), "method {} has no command", m.name);
            }
        }
        let doc = zengine_remote::server::discover_with_multi_agent();
        let all: Vec<&str> =
            doc["methods"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
        for (path, method) in MULTI_AGENT_RPC {
            assert!(meta(path).is_some(), "MULTI_AGENT_RPC entry `{path}` is not a command");
            assert!(all.contains(method), "`{path}` calls unknown multi-agent method {method}");
        }
    }
}
