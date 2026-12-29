//! The command line grammar (clap). `registry.rs` adds the per-command metadata of the manifest.

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::output::Format;

#[derive(Parser, Debug)]
#[command(
    name = "zengine",
    bin_name = "zengine",
    version,
    about = "ZEngine command line for developers and AI agents",
    long_about = "ZEngine command line for developers and AI agents.\n\n\
        Prints human text on a terminal and a JSON envelope {ok, command, data, errors, warnings} otherwise \
        (--format). Exit codes and every command are listed by `zengine commands --json`.\n\n\
        Environment variables: ZENGINE_PROJECT, ZENGINE_FORMAT, ZENGINE_EDITOR, ZENGINE_PLAYER, \
        ZENGINE_MANAGED_DIR, ZENGINE_PLAYERS_DIR, ZENGINE_DXC, ZENGINE_SESSION (isolated player instance), \
        ZENGINE_AGENT (X-ZEngine-Agent identity), ZENGINE_IF_MATCH_REV (optimistic scene revision check).",
    propagate_version = true,
    max_term_width = 110
)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Cmd,
}

#[derive(Args, Debug)]
pub struct Global {
    /// Project folder (default: the current folder or the nearest parent holding a project)
    #[arg(short = 'p', long, global = true, env = "ZENGINE_PROJECT", value_name = "DIR")]
    pub project: Option<PathBuf>,
    /// Output format (default: human on a terminal, json otherwise)
    #[arg(long, global = true, value_enum, env = "ZENGINE_FORMAT")]
    pub format: Option<Format>,
    /// Same as --format json
    #[arg(long, global = true)]
    pub json: bool,
    /// Only the result and errors (no progress or child log on stderr)
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// Stop a child editor/player run after this many seconds (exit 9, TIMEOUT)
    #[arg(long, global = true, value_name = "SECONDS")]
    pub timeout: Option<u64>,
    /// Log file of the child editor/player run
    #[arg(long, global = true, value_name = "PATH")]
    pub log_file: Option<PathBuf>,
    /// zengine-editor executable (default: next to zengine, then PATH)
    #[arg(long, global = true, env = "ZENGINE_EDITOR", value_name = "EXE")]
    pub editor: Option<PathBuf>,
    /// zengine-player executable (default: next to zengine, then PATH)
    #[arg(long, global = true, env = "ZENGINE_PLAYER", value_name = "EXE")]
    pub player: Option<PathBuf>,
    /// Run a scene, prefab, asset, model, project or script command through the running editor (its open scene,
    /// unsaved state); writes go through it anyway whenever it has the project open with its control server on
    #[arg(long, global = true)]
    pub live: bool,
    /// Run a scene or profile command in the game started with `zengine run --remote` (scene edits are not saved)
    #[arg(long, global = true, conflicts_with = "live")]
    pub game: bool,
    /// Isolated player session name (Temp/ZEngineRemote.player.<NAME>.json, Logs/player.<NAME>.log)
    #[arg(long, global = true, env = "ZENGINE_SESSION", value_name = "NAME")]
    pub session: Option<String>,
    /// Agent identifier sent via X-ZEngine-Agent for leases, events, selective undo, and check-only compiles
    #[arg(long, global = true, env = "ZENGINE_AGENT", value_name = "ID")]
    pub agent: Option<String>,
    /// Optimistic concurrency check: expected scene revision (sent via X-ZEngine-If-Match-Rev)
    #[arg(long, global = true, env = "ZENGINE_IF_MATCH_REV", value_name = "REV")]
    pub if_match_rev: Option<u64>,
}

impl Global {
    pub fn resolved_format(&self) -> Format {
        if self.json {
            return Format::Json;
        }
        if let Some(f) = self.format {
            return f;
        }
        if std::io::stdout().is_terminal() { Format::Human } else { Format::Json }
    }
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Versions of the CLI, the editor, the project format and the script interop
    Version,
    /// Machine-readable manifest of every command, option and exit code
    Commands {
        /// The reference as Markdown (docs/CLI-REFERENCE.md is generated with it)
        #[arg(long)]
        markdown: bool,
    },
    /// Checks the installation (editor, player, .NET, DXC) and the project
    Doctor,
    /// Prints a shell completion script
    Completion {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Create, inspect, validate, upgrade and clean projects
    #[command(subcommand)]
    Project(ProjectCmd),
    /// Build the player (`zengine build`), or show the last build report
    Build(BuildCmd),
    /// Run the project's C# tests
    #[command(subcommand)]
    Test(TestCmd),
    /// C# scripts of the project: compile, run snippets, create
    #[command(subcommand)]
    Scripts(ScriptsCmd),
    /// The project's own commands: static methods marked [CliCommand] in its editor code
    #[command(subcommand, name = "cmd")]
    Custom(CustomCmd),
    /// Run the game in the player (windowed, or headless with a screenshot)
    Run(RunArgs),
    /// Drive a running editor (start it with its control server, status, logs, undo, screenshots...)
    #[command(subcommand)]
    Editor(EditorCmd),
    /// Play Mode of the running editor
    #[command(subcommand)]
    Play(PlayCmd),
    /// Multiplayer Play Mode of the running editor
    #[command(subcommand)]
    Multiplayer(MultiplayerCmd),
    /// The game started with `zengine run --remote`: status, log, screenshots, pause, step, stop
    #[command(subcommand)]
    Player(PlayerCmd),
    /// Profiler of the running editor or game (`--game`), plus offline comparison of .zprof.json recordings
    #[command(subcommand)]
    Profile(ProfileCmd),
    /// Multi-agent directory and event stream on the running editor
    #[command(subcommand)]
    Agent(AgentCmd),
    /// TTL scope leases on the running editor for multi-agent coordination
    #[command(subcommand)]
    Lease(LeaseCmd),
    /// Scenes: hierarchy, objects, components (offline on scene files, or live with --live/--game)
    #[command(subcommand)]
    Scene(SceneCmd),
    /// Prefab assets and instances
    #[command(subcommand)]
    Prefab(PrefabCmd),
    /// Assets: list, inspect, create, move, delete, references, import settings, materials, packages
    #[command(subcommand)]
    Asset(AssetCmd),
    /// 3D modeling for AI agents: BMesh edit ops, procedural ops, material layers, sculpt, remesh, UV, bake, LOD, rig, pack, optimize, GLB
    #[command(subcommand)]
    Model(ModelCmd),
    /// JSON Schemas of components and scene files
    #[command(subcommand)]
    Schema(SchemaCmd),
    /// Packages of Packages/manifest.json
    #[command(subcommand)]
    Package(PackageCmd),
    /// Compile and check shaders with DXC
    #[command(subcommand)]
    Shader(ShaderCmd),
    /// Baked lighting: probe volumes and lightmaps (Lighting > Generate Lighting)
    #[command(subcommand)]
    Lighting(LightingCmd),
    /// Frame-time benchmarks of the game, and comparing runs
    #[command(subcommand)]
    Bench(BenchCmd),
    /// The guide for AI agents: print it, or install it into a project (Claude Code skill, AGENTS.md)
    #[command(subcommand)]
    Skill(SkillCmd),
}

impl Cmd {
    /// "project new", "build", "build report"...: the command's name in the envelope and the manifest.
    pub fn path(&self) -> String {
        let (group, sub): (&str, Option<&str>) = match self {
            Cmd::Version => ("version", None),
            Cmd::Commands { .. } => ("commands", None),
            Cmd::Doctor => ("doctor", None),
            Cmd::Completion { .. } => ("completion", None),
            Cmd::Project(p) => ("project", Some(p.name())),
            Cmd::Build(b) => ("build", b.sub.as_ref().map(BuildSub::name)),
            Cmd::Test(t) => ("test", Some(t.name())),
            Cmd::Scripts(s) => ("scripts", Some(s.name())),
            Cmd::Custom(c) => ("cmd", Some(c.name())),
            Cmd::Run(_) => ("run", None),
            Cmd::Editor(e) => ("editor", Some(e.name())),
            Cmd::Play(c) => ("play", Some(c.name())),
            Cmd::Multiplayer(c) => ("multiplayer", Some(c.name())),
            Cmd::Player(c) => ("player", Some(c.name())),
            Cmd::Profile(c) => ("profile", Some(c.name())),
            Cmd::Agent(c) => ("agent", Some(c.name())),
            Cmd::Lease(c) => ("lease", Some(c.name())),
            Cmd::Scene(c) => ("scene", Some(c.name())),
            Cmd::Prefab(c) => ("prefab", Some(c.name())),
            Cmd::Asset(c) => ("asset", Some(c.name())),
            Cmd::Model(c) => ("model", Some(c.name())),
            Cmd::Schema(c) => ("schema", Some(c.name())),
            Cmd::Package(c) => ("package", Some(c.name())),
            Cmd::Shader(c) => ("shader", Some(c.name())),
            Cmd::Lighting(c) => ("lighting", Some(c.name())),
            Cmd::Bench(c) => ("bench", Some(c.name())),
            Cmd::Skill(c) => ("skill", Some(c.name())),
        };
        match sub {
            Some(s) => format!("{group} {s}"),
            None => group.into(),
        }
    }
}

// ------------------------------------------------------------------------------------------------ project

#[derive(Subcommand, Debug)]
pub enum ProjectCmd {
    /// Create a project
    New {
        /// Folder of the new project (created if needed; must not hold a project)
        dir: PathBuf,
        /// Product name (default: the folder name)
        #[arg(long)]
        name: Option<String>,
        /// No template scripts and no Physics scene: Main has a camera, a light and a few primitives
        #[arg(long)]
        empty: bool,
        /// ECS multiplayer sample with separate client, dedicated server and shared assemblies
        #[arg(long, conflicts_with = "empty")]
        multiplayer: bool,
    },
    /// Name, versions, scenes, packages, whether an editor has it open
    Info,
    /// Read or change ProjectSettings/ProjectSettings.json
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// Check .meta files, GUIDs, asset references, object references and scene lists
    Validate,
    /// Upgrade the project to this editor's format
    Upgrade {
        /// Only report what would change
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete generated folders (Library, Temp, Logs)
    Clean {
        /// Library/ (import cache, compiled scripts, build report)
        #[arg(long)]
        library: bool,
        /// Temp/
        #[arg(long)]
        temp: bool,
        /// Logs/
        #[arg(long)]
        logs: bool,
        /// Library, Temp and Logs
        #[arg(long)]
        all: bool,
        /// Only report what would be deleted
        #[arg(long)]
        dry_run: bool,
    },
    /// Open the project in the editor window (returns at once)
    Open {
        /// Scene to open (project-relative path)
        #[arg(long)]
        scene: Option<String>,
    },
}

impl ProjectCmd {
    fn name(&self) -> &'static str {
        match self {
            ProjectCmd::New { .. } => "new",
            ProjectCmd::Info => "info",
            ProjectCmd::Settings(SettingsCmd::Get { .. }) => "settings get",
            ProjectCmd::Settings(SettingsCmd::Set { .. }) => "settings set",
            ProjectCmd::Validate => "validate",
            ProjectCmd::Upgrade { .. } => "upgrade",
            ProjectCmd::Clean { .. } => "clean",
            ProjectCmd::Open { .. } => "open",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum SettingsCmd {
    /// Print all settings, or one by key path (e.g. productName, buildScenes, gravity, layers.8)
    Get { key: Option<String> },
    /// Set a value by key path; VALUE is JSON (strings may be written without quotes)
    Set {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Only report the change
        #[arg(long)]
        dry_run: bool,
        /// Write even when the engine would read the value differently (wrong type, out of range)
        #[arg(long)]
        force: bool,
    },
}

// ------------------------------------------------------------------------------------------------ build

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct BuildCmd {
    #[command(subcommand)]
    pub sub: Option<BuildSub>,
    #[command(flatten)]
    pub args: BuildArgs,
}

#[derive(Args, Debug)]
pub struct BuildArgs {
    /// Build profile name from ProjectSettings.json (default: activeBuildProfile)
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,
    /// Output folder (default: the Build Profile folder, else Build/<ProductName>-<Profile>)
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
    /// Development build, whatever the Build Profile says
    #[arg(long)]
    pub development: bool,
    /// Target platform instead of the Build Profile one (another OS needs the editor's players/<rid>/: `build targets`)
    #[arg(long, value_enum)]
    pub target: Option<BuildTarget>,
    /// Scripting backend instead of the Build Profile one (aot: NativeAOT, for this machine's OS only)
    #[arg(long, value_enum)]
    pub backend: Option<ScriptingBackend>,
    /// Dedicated server build (no window, renderer or audio; textures, audio and fonts left out)
    #[arg(long)]
    pub server: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BuildTarget {
    Windows,
    Linux,
    /// WebGPU or WebGL 2 in the browser (WebAssembly; C# scripts on the Mono interpreter)
    Web,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScriptingBackend {
    /// CoreCLR with the JIT; the .NET runtime goes along
    Coreclr,
    /// NativeAOT: the scripts compiled to native code (needs the .NET SDK and the platform linker)
    Aot,
}

#[derive(Subcommand, Debug)]
pub enum BuildSub {
    /// The last build report (Library/LastBuildReport.json)
    Report,
    /// Build targets and scripting backends this machine can build
    Targets,
    /// Build profiles configured in ProjectSettings.json
    Profiles,
}

impl BuildSub {
    fn name(&self) -> &'static str {
        match self {
            BuildSub::Report => "report",
            BuildSub::Targets => "targets",
            BuildSub::Profiles => "profiles",
        }
    }
}

// ------------------------------------------------------------------------------------------------ test

#[derive(Subcommand, Debug)]
pub enum TestCmd {
    /// The project's tests: id, full name, class, assembly, edit or play mode, categories
    List {
        #[arg(long, value_enum, default_value = "all")]
        platform: TestPlatform,
        /// Only tests whose full name contains this text
        #[arg(long)]
        filter: Option<String>,
    },
    /// Run tests ([Test], [TestCase], [ZEngineTest]); exit 6 when some fail
    Run {
        #[arg(long, value_enum, default_value = "edit")]
        platform: TestPlatform,
        /// Only tests whose full name contains this text
        #[arg(long)]
        filter: Option<String>,
        /// NUnit 3 XML results (default: <project>/TestResults/EditMode.xml, PlayMode.xml)
        #[arg(long, value_name = "FILE")]
        results: Option<PathBuf>,
    },
}

impl TestCmd {
    fn name(&self) -> &'static str {
        match self {
            TestCmd::List { .. } => "list",
            TestCmd::Run { .. } => "run",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum TestPlatform {
    Edit,
    Play,
    All,
}

// ------------------------------------------------------------------------------------------------ scripts

#[derive(Subcommand, Debug)]
pub enum ScriptsCmd {
    /// Compile the C# scripts: every error and warning with file, line and column; exit 5 when they do not compile
    Compile {
        /// editor: the editor's assemblies (what Play Mode runs); windows, linux: a player's defines, into
        /// Temp/ScriptCheck (nothing of the editor changes)
        #[arg(long, value_enum, default_value = "editor")]
        platform: ScriptPlatform,
        /// Compile only shared and dedicated server DLLs for this OS, without opening the editor or packing assets
        #[arg(long, conflicts_with_all = ["platform", "client", "check_only"])]
        server: bool,
        /// Compile only shared and client DLLs for this OS, without opening the editor or packing assets
        #[arg(long, conflicts_with_all = ["platform", "check_only"])]
        client: bool,
        /// Warnings fail too (exit 5)
        #[arg(long)]
        strict: bool,
        /// Isolated multi-agent check: compile into Temp/ScriptCheck/<agent> without replacing live assemblies
        #[arg(long)]
        check_only: bool,
    },
    /// Run C# in the editor and print the value: an expression, or statements whose last line is an expression or
    /// that return a value (ZEngine, ZEngineEditor, System.Linq are imported; the project's types are the live ones)
    Eval {
        /// The snippet
        #[arg(allow_hyphen_values = true, required_unless_present = "file", conflicts_with = "file")]
        code: Option<String>,
        /// Read the snippet from a file
        #[arg(long, value_name = "FILE")]
        file: Option<PathBuf>,
    },
    /// Create a C# script from a template (MonoBehaviour by default)
    New {
        /// Class name (also the file name)
        name: String,
        /// monobehaviour, empty, interface, edit-mode-test, play-mode-test, scriptableobject, assembly-definition,
        /// test-assembly, or a template of Assets/ScriptTemplates
        #[arg(long)]
        template: Option<String>,
        /// Folder (default Assets/Scripts; Edit Mode tests Assets/Editor/Tests, Play Mode tests Assets/Tests)
        #[arg(long, value_name = "DIR")]
        dir: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Write the IDE projects: one .csproj per script assembly, the .sln and .slnx
    Solution,
    /// Run a static method of the project's editor code (Namespace.Class.Method)
    Exec { method: String },
}

impl ScriptsCmd {
    fn name(&self) -> &'static str {
        match self {
            ScriptsCmd::Compile { .. } => "compile",
            ScriptsCmd::Eval { .. } => "eval",
            ScriptsCmd::New { .. } => "new",
            ScriptsCmd::Solution => "solution",
            ScriptsCmd::Exec { .. } => "exec",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ScriptPlatform {
    Editor,
    Windows,
    Linux,
}

impl ScriptPlatform {
    pub fn name(self) -> &'static str {
        match self {
            ScriptPlatform::Editor => "editor",
            ScriptPlatform::Windows => "windows",
            ScriptPlatform::Linux => "linux",
        }
    }
}

// ------------------------------------------------------------------------------------------------ cmd

#[derive(Subcommand, Debug)]
pub enum CustomCmd {
    /// The project's [CliCommand] methods with their arguments and types
    List,
    /// Run a [CliCommand] method; prints what it returns
    Run {
        /// Command name (`zengine cmd list`)
        name: String,
        /// Argument NAME=VALUE (repeatable); VALUE is JSON, or a plain string
        #[arg(long = "arg", value_name = "NAME=VALUE", allow_hyphen_values = true)]
        args: Vec<String>,
        /// Arguments as a JSON object
        #[arg(long = "args", value_name = "JSON")]
        json_args: Option<String>,
    },
}

impl CustomCmd {
    fn name(&self) -> &'static str {
        match self {
            CustomCmd::List => "list",
            CustomCmd::Run { .. } => "run",
        }
    }
}

// ------------------------------------------------------------------------------------------------ run

#[derive(Args, Debug)]
pub struct RunArgs {
    /// Scene to start (default: the first build scene, else the start scene)
    #[arg(long)]
    pub scene: Option<String>,
    /// No window: render offscreen (fixed 1/60 s steps; needs --frames)
    #[arg(long)]
    pub headless: bool,
    /// Stop after this many frames
    #[arg(long, value_name = "N")]
    pub frames: Option<i32>,
    /// PNG of the last frame (with --frames)
    #[arg(long, value_name = "PNG")]
    pub screenshot: Option<PathBuf>,
    /// Resolution, e.g. 1280x720
    #[arg(long, value_name = "WxH")]
    pub size: Option<String>,
    /// Dedicated server: no window, renderer or audio
    #[arg(long)]
    pub server: bool,
    /// Server ticks per second
    #[arg(long, value_name = "N")]
    pub tickrate: Option<i32>,
    /// Reuse a build of the matching role (scripts compile --server or --client) when available
    #[arg(long)]
    pub no_compile: bool,
    /// Keep the sound on in headless runs (they are silent by default)
    #[arg(long)]
    pub audio: bool,
    /// Frame pacing: 0 VSync, N FPS cap, -1 unlimited
    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    pub fps: Option<i32>,
    /// Environment variable for the game, KEY=VALUE (repeatable)
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Start the game with its control server and return once it answers (it keeps running): drive it with
    /// `zengine player ...` and the scene commands with --game
    #[arg(long)]
    pub remote: bool,
    /// Port of the game's control server (default: a free one)
    #[arg(long, value_name = "PORT", requires = "remote")]
    pub remote_port: Option<u16>,
}

// ------------------------------------------------------------------------------------------------ editor

#[derive(Subcommand, Debug)]
pub enum EditorCmd {
    /// Start the editor on the project with its control server; returns once it answers (--wait: once it is ready)
    Start {
        /// No window (offscreen rendering)
        #[arg(long)]
        headless: bool,
        /// Scene to open (project-relative path)
        #[arg(long)]
        scene: Option<String>,
        /// Also wait until the project is open and the scripts compiled (--timeout, default 300 s)
        #[arg(long)]
        wait: bool,
        /// Port of the control server (default: a free one)
        #[arg(long, value_name = "PORT")]
        port: Option<u16>,
    },
    /// Whether an editor runs, compiles, plays, has unsaved changes or waits on a dialog
    Status {
        /// Wait until an editor runs and is ready (--timeout, default 300 s)
        #[arg(long)]
        wait: bool,
    },
    /// Close the editor; refuses when the open scene has unsaved changes (UNSAVED_CHANGES)
    Stop {
        /// Save the open scene first
        #[arg(long, conflicts_with = "force")]
        save: bool,
        /// Discard unsaved changes
        #[arg(long)]
        force: bool,
    },
    /// The editor log (without a running editor: the end of Logs/editor.log)
    Logs {
        /// Keep printing new entries until the editor exits (or --timeout)
        #[arg(long)]
        follow: bool,
        /// Lowest level shown: info, warning, error
        #[arg(long, value_name = "LEVEL")]
        level: Option<String>,
        /// Only entries after this sequence number (the `seq` of an entry, `last` of the previous call)
        #[arg(long, value_name = "SEQ")]
        since: Option<u64>,
        /// At most this many of the newest entries
        #[arg(long, value_name = "N")]
        limit: Option<u64>,
    },
    /// PNG of the editor window
    Screenshot {
        out: PathBuf,
        /// Bring the Scene or Game view to the front first
        #[arg(long, value_enum)]
        view: Option<EditorView>,
    },
    /// Run an editor automation command (play, stop, save, menu:..., window:..., open-scene:..., ...)
    Command {
        #[arg(allow_hyphen_values = true)]
        command: String,
    },
    /// Undo the last scene change (with --agent: selective undo when commuting)
    Undo {
        /// Target cached or open scene (Assets/... path or GUID)
        #[arg(long, value_name = "SCENE")]
        scene: Option<String>,
    },
    /// Redo the last undone scene change (with --agent: selective redo when commuting)
    Redo {
        /// Target cached or open scene (Assets/... path or GUID)
        #[arg(long, value_name = "SCENE")]
        scene: Option<String>,
    },
    /// Save the open scene (or the prefab being edited)
    Save {
        /// Also the project settings
        #[arg(long)]
        all: bool,
    },
    /// Select objects in the hierarchy (none: clear the selection)
    Select {
        /// Object ids or hierarchy paths
        objects: Vec<String>,
    },
    /// Run an editor test script ({"steps":[...]}) in a hidden editor and collect its screenshots
    Script {
        /// The script (JSON)
        file: PathBuf,
        /// Show the editor window instead of running headless
        #[arg(long)]
        window: bool,
        /// Scene to open first
        #[arg(long)]
        scene: Option<String>,
    },
}

impl EditorCmd {
    fn name(&self) -> &'static str {
        match self {
            EditorCmd::Start { .. } => "start",
            EditorCmd::Status { .. } => "status",
            EditorCmd::Stop { .. } => "stop",
            EditorCmd::Logs { .. } => "logs",
            EditorCmd::Screenshot { .. } => "screenshot",
            EditorCmd::Command { .. } => "command",
            EditorCmd::Undo { .. } => "undo",
            EditorCmd::Redo { .. } => "redo",
            EditorCmd::Save { .. } => "save",
            EditorCmd::Select { .. } => "select",
            EditorCmd::Script { .. } => "script",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum EditorView {
    Scene,
    Game,
}

// ------------------------------------------------------------------------------------------------ play, profile

#[derive(Subcommand, Debug)]
pub enum PlayCmd {
    /// Enter Play Mode
    Start,
    /// Leave Play Mode
    Stop,
    /// Pause Play Mode
    Pause,
    /// Resume a paused Play Mode
    Resume,
    /// Pause and advance Play Mode by frames
    Step {
        #[arg(default_value_t = 1, value_name = "FRAMES")]
        frames: u32,
    },
    /// Whether the editor plays or is paused
    Status,
}

impl PlayCmd {
    fn name(&self) -> &'static str {
        match self {
            PlayCmd::Start => "start",
            PlayCmd::Stop => "stop",
            PlayCmd::Pause => "pause",
            PlayCmd::Resume => "resume",
            PlayCmd::Step { .. } => "step",
            PlayCmd::Status => "status",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum MultiplayerCmd {
    /// Compile both roles and start a local server and 1-8 virtual players
    Start {
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=8))]
        players: u8,
        /// Run clients without windows
        #[arg(long)]
        headless: bool,
        /// Use the server as a match service and elect a player host (requires game support)
        #[arg(long)]
        peer_hosted: bool,
        /// Game port (0 selects a free port)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Wait until every process has completed its first frame
        #[arg(long)]
        wait: bool,
    },
    /// List the group's roles, session names, processes and logs
    Status,
    /// Stop the whole group or just one virtual player (1-based)
    Stop {
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=8))]
        index: Option<u8>,
    },
}

impl MultiplayerCmd {
    fn name(&self) -> &'static str {
        match self {
            Self::Start { .. } => "start",
            Self::Status => "status",
            Self::Stop { .. } => "stop",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum PlayerCmd {
    /// Whether the game runs: scene, frame, time, paused, size
    Status,
    /// The game's log (without a running game: the end of Logs/player.log)
    Logs {
        /// Lowest level shown: info, warning, error
        #[arg(long, value_name = "LEVEL")]
        level: Option<String>,
        /// Only entries after this sequence number
        #[arg(long, value_name = "SEQ")]
        since: Option<u64>,
        /// At most this many of the newest entries
        #[arg(long, value_name = "N")]
        limit: Option<u64>,
    },
    /// PNG of the next frame the game draws
    Screenshot { out: PathBuf },
    /// Pause the game
    Pause,
    /// Resume a paused game
    Resume,
    /// Pause and advance the game by frames
    Step {
        #[arg(default_value_t = 1, value_name = "FRAMES")]
        frames: u32,
    },
    /// Inject keyboard, mouse, wheel, or text input into the running game
    Input {
        /// Key name (e.g. Escape, W, Space, Tab, F1) or virtual-key code
        #[arg(long, value_name = "KEY")]
        key: Option<String>,
        /// Key/button pressed (true) or released (false); omit with --key for single-frame tap
        #[arg(long, value_name = "BOOL")]
        down: Option<bool>,
        /// Mouse cursor X in client pixels
        #[arg(long, value_name = "PX", allow_hyphen_values = true)]
        mouse_x: Option<f64>,
        /// Mouse cursor Y in client pixels
        #[arg(long, value_name = "PX", allow_hyphen_values = true)]
        mouse_y: Option<f64>,
        /// Raw relative mouse delta X (for locked cursor look)
        #[arg(long, value_name = "DX", allow_hyphen_values = true)]
        mouse_delta_x: Option<f64>,
        /// Raw relative mouse delta Y (for locked cursor look)
        #[arg(long, value_name = "DY", allow_hyphen_values = true)]
        mouse_delta_y: Option<f64>,
        /// Mouse button index (0 left, 1 right, 2 middle)
        #[arg(long, value_name = "BUTTON")]
        mouse_button: Option<i32>,
        /// Mouse wheel scroll notches
        #[arg(long, value_name = "NOTCHES", allow_hyphen_values = true)]
        wheel: Option<f64>,
        /// Unicode text characters to type
        #[arg(long, value_name = "TEXT")]
        text: Option<String>,
        /// Clear all held keys and buttons
        #[arg(long)]
        reset: bool,
    },
    /// Quit the game (as Application.Quit) and wait until it exited
    Stop,
}

impl PlayerCmd {
    fn name(&self) -> &'static str {
        match self {
            PlayerCmd::Status => "status",
            PlayerCmd::Logs { .. } => "logs",
            PlayerCmd::Screenshot { .. } => "screenshot",
            PlayerCmd::Pause => "pause",
            PlayerCmd::Resume => "resume",
            PlayerCmd::Step { .. } => "step",
            PlayerCmd::Input { .. } => "input",
            PlayerCmd::Stop => "stop",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum ProfileCmd {
    /// Profiler samples of the recent frames as CSV (supports --game)
    Capture {
        /// Wait this many frames first (editor only)
        #[arg(long, value_name = "N", default_value_t = 0)]
        frames: u32,
        /// Write the CSV to this file instead of printing it
        #[arg(long, value_name = "CSV")]
        out: Option<PathBuf>,
    },
    /// Export Chrome Trace / Perfetto JSON of recent CPU and GPU spans (supports --game)
    Trace {
        /// Write Chrome Trace JSON to this file
        #[arg(long, value_name = "JSON")]
        out: PathBuf,
    },
    /// Save a .zprof.json recording from the running editor or game (`--game`)
    Recording {
        /// Write recording JSON to this file
        #[arg(long, value_name = "JSON")]
        out: PathBuf,
    },
    /// Compare two saved .zprof.json recordings and show regressions
    Compare { base: PathBuf, new: PathBuf },
    /// Live process, GPU memory breakdown and native memory tag statistics (supports --game)
    Memory,
    /// Trigger a RenderDoc frame capture when RenderDoc is attached (supports --game)
    RdocCapture,
}

impl ProfileCmd {
    fn name(&self) -> &'static str {
        match self {
            ProfileCmd::Capture { .. } => "capture",
            ProfileCmd::Trace { .. } => "trace",
            ProfileCmd::Recording { .. } => "recording",
            ProfileCmd::Compare { .. } => "compare",
            ProfileCmd::Memory => "memory",
            ProfileCmd::RdocCapture => "rdoc-capture",
        }
    }
}

// ------------------------------------------------------------------------------------------------ agent, lease

#[derive(Subcommand, Debug)]
pub enum AgentCmd {
    /// Register or update this agent in the running editor's directory (uses --agent / ZENGINE_AGENT)
    Register {
        /// Agent role (e.g. level, code, qa)
        #[arg(long, value_name = "ROLE")]
        role: Option<String>,
        /// Short task summary visible to peer agents
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Scope this agent intends to work on (repeatable)
        #[arg(long = "scope", value_name = "SCOPE")]
        scopes: Vec<String>,
        /// Registration TTL in seconds (10..3600, default 120)
        #[arg(long, value_name = "SECS")]
        ttl: Option<u64>,
    },
    /// Refresh registration TTL and note for this agent (uses --agent / ZENGINE_AGENT)
    Heartbeat {
        /// Updated task summary
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Updated working scope (repeatable)
        #[arg(long = "scope", value_name = "SCOPE")]
        scopes: Vec<String>,
        /// New TTL in seconds (10..3600, default 120)
        #[arg(long, value_name = "SECS")]
        ttl: Option<u64>,
    },
    /// Remove this agent from the active directory (uses --agent / ZENGINE_AGENT)
    Unregister,
    /// List active registered agents
    List {
        /// Filter by agent role
        #[arg(long, value_name = "ROLE")]
        role: Option<String>,
    },
    /// Poll workspace change events since a sequence cursor
    Events {
        /// Return events with seq > SINCE
        #[arg(long, value_name = "SEQ")]
        since: Option<u64>,
        /// Maximum events returned (1..500, default 100)
        #[arg(long, value_name = "N")]
        limit: Option<u64>,
        /// Filter by event kind (repeatable)
        #[arg(long = "kind", value_name = "KIND")]
        kinds: Vec<String>,
        /// Exclude events emitted by this agent (--agent / ZENGINE_AGENT)
        #[arg(long)]
        exclude_self: bool,
    },
}

impl AgentCmd {
    fn name(&self) -> &'static str {
        match self {
            AgentCmd::Register { .. } => "register",
            AgentCmd::Heartbeat { .. } => "heartbeat",
            AgentCmd::Unregister => "unregister",
            AgentCmd::List { .. } => "list",
            AgentCmd::Events { .. } => "events",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum LeaseCmd {
    /// Acquire or renew a TTL scope lease (scene:<path>[#<obj>], asset:<path>, settings[:<key>], scripts)
    Acquire {
        scope: String,
        /// Lease TTL in seconds (5..3600, default 60)
        #[arg(long, value_name = "SECS")]
        ttl: Option<u64>,
        /// Short description shown to conflicting agents
        #[arg(long, value_name = "TEXT")]
        reason: Option<String>,
    },
    /// Extend the TTL of an existing lease held by this agent
    Renew {
        /// Lease id returned by `lease acquire`
        #[arg(long, value_name = "ID")]
        id: Option<String>,
        /// Exact scope string of the lease
        #[arg(long, value_name = "SCOPE")]
        scope: Option<String>,
        /// New TTL in seconds (5..3600, default 60)
        #[arg(long, value_name = "SECS")]
        ttl: Option<u64>,
    },
    /// Release one lease (by --id/--scope) or all leases held by this agent (--all)
    Release {
        /// Lease id to release
        #[arg(long, value_name = "ID")]
        id: Option<String>,
        /// Scope to release
        #[arg(long, value_name = "SCOPE")]
        scope: Option<String>,
        /// Release all leases owned by this agent
        #[arg(long)]
        all: bool,
        /// Force-release another agent's lease
        #[arg(long)]
        force: bool,
    },
    /// List active TTL scope leases
    List {
        /// Filter by owner agentId
        #[arg(long, value_name = "AGENT")]
        owner: Option<String>,
        /// Filter by overlapping scope
        #[arg(long, value_name = "SCOPE")]
        scope: Option<String>,
    },
}

impl LeaseCmd {
    fn name(&self) -> &'static str {
        match self {
            LeaseCmd::Acquire { .. } => "acquire",
            LeaseCmd::Renew { .. } => "renew",
            LeaseCmd::Release { .. } => "release",
            LeaseCmd::List { .. } => "list",
        }
    }
}

// ------------------------------------------------------------------------------------------------ shared options

#[derive(Args, Debug)]
pub struct SceneOpt {
    /// Scene file (Assets/... path or GUID; default: the project's start scene)
    #[arg(long, value_name = "SCENE")]
    pub scene: Option<String>,
}

#[derive(Args, Debug)]
pub struct DryRun {
    /// Only report what would change; nothing is written
    #[arg(long)]
    pub dry_run: bool,
}

// ------------------------------------------------------------------------------------------------ scene

#[derive(Subcommand, Debug)]
pub enum SceneCmd {
    /// Every .scene of the project with its GUID and whether it is in the build
    List,
    /// Create a scene file (with a .meta)
    New {
        /// Path of the scene (Assets/....scene)
        path: String,
        /// default: a camera and a directional light; empty: no objects
        #[arg(long, value_enum, default_value = "default")]
        template: SceneTemplate,
        #[command(flatten)]
        w: DryRun,
    },
    /// Open a scene in the running editor
    Open {
        /// Scene (Assets/... path or GUID)
        path: String,
        /// Save the open scene first
        #[arg(long, conflicts_with = "force")]
        save: bool,
        /// Discard the open scene's unsaved changes
        #[arg(long)]
        force: bool,
    },
    /// Save the running editor's open scene, or save it as a new file
    Save {
        /// Save as this Assets/....scene
        path: Option<String>,
    },
    /// The object hierarchy: ids, names, paths, active, tags, component types
    Tree {
        /// Scene file (same as --scene)
        #[arg(value_name = "SCENE", conflicts_with = "scene")]
        file: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
        /// Levels below the roots to show (0: roots only)
        #[arg(long, value_name = "N")]
        depth: Option<usize>,
        /// Every component with its properties
        #[arg(long)]
        components: bool,
    },
    /// An object with all its components and properties
    Get {
        /// Object id or hierarchy path (Root/Child, Name#2 for the second of that name)
        object: String,
        /// Only this component (type, C# class, or Type#2)
        #[arg(long, value_name = "TYPE")]
        component: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
    },
    /// Objects by name pattern, tag and component type
    Find {
        /// Name pattern (* and ? wildcards)
        #[arg(long, value_name = "GLOB")]
        name: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        /// Component type or C# class the object has
        #[arg(long, value_name = "TYPE")]
        component: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
    },
    /// Create an object; prints its id and path
    Create {
        name: String,
        /// Parent object (default: a root object)
        #[arg(long, value_name = "OBJECT")]
        parent: Option<String>,
        /// Local position x,y,z
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        pos: Option<String>,
        /// Local rotation as Euler angles x,y,z in degrees
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        rot: Option<String>,
        /// Local scale x,y,z
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        scale: Option<String>,
        /// Built-in mesh with its collider, as GameObject > 3D Object does
        #[arg(long, value_enum)]
        primitive: Option<Primitive>,
        /// Component to add (repeatable)
        #[arg(long = "component", value_name = "TYPE")]
        components: Vec<String>,
        #[arg(long)]
        tag: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Delete an object and its children
    Delete {
        object: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Rename an object
    Rename {
        object: String,
        name: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Move an object under another parent ("/" for the scene root)
    Reparent {
        object: String,
        parent: String,
        /// Keep the world position, rotation and scale
        #[arg(long)]
        keep_world: bool,
        /// Position among the new siblings (default: last)
        #[arg(long, value_name = "N")]
        index: Option<usize>,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Copy an object and its children (placed right after it)
    Duplicate {
        object: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Activate or deactivate an object
    SetActive {
        object: String,
        #[arg(action = clap::ArgAction::Set, value_parser = clap::builder::BoolishValueParser::new(), value_name = "true|false")]
        active: bool,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Set an object's tag
    SetTag {
        object: String,
        tag: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Add, remove and edit components
    #[command(subcommand)]
    Component(ComponentCmd),
    /// Check object ids, parents, references, component types and assets; all scenes when none is named
    Validate {
        /// Scene file (same as --scene)
        #[arg(value_name = "SCENE", conflicts_with = "scene")]
        file: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
    },
    /// Apply up to 256 scene operations atomically on the running editor (`batch.apply`)
    Batch {
        /// JSON array of {method, params?}, file path, or @file.json
        ops: String,
        /// Custom undo step label
        #[arg(long, value_name = "TEXT")]
        label: Option<String>,
        /// Keep edits to a non-open cached scene in memory until `scene save`
        #[arg(long)]
        defer_save: bool,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Export a scene into per-root-subtree shards (<scene>.d/) on the running editor
    Shard {
        /// Do not delete obsolete shard files for removed roots
        #[arg(long)]
        no_prune: bool,
        #[command(flatten)]
        s: SceneOpt,
    },
    /// Reassemble a scene from its <scene>.d/ root shards on the running editor
    MergeShards {
        /// Do not write the merged .scene file to disk
        #[arg(long)]
        no_save: bool,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
}

impl SceneCmd {
    fn name(&self) -> &'static str {
        match self {
            SceneCmd::List => "list",
            SceneCmd::New { .. } => "new",
            SceneCmd::Open { .. } => "open",
            SceneCmd::Save { .. } => "save",
            SceneCmd::Tree { .. } => "tree",
            SceneCmd::Get { .. } => "get",
            SceneCmd::Find { .. } => "find",
            SceneCmd::Create { .. } => "create",
            SceneCmd::Delete { .. } => "delete",
            SceneCmd::Rename { .. } => "rename",
            SceneCmd::Reparent { .. } => "reparent",
            SceneCmd::Duplicate { .. } => "duplicate",
            SceneCmd::SetActive { .. } => "set-active",
            SceneCmd::SetTag { .. } => "set-tag",
            SceneCmd::Component(ComponentCmd::Add { .. }) => "component add",
            SceneCmd::Component(ComponentCmd::Remove { .. }) => "component remove",
            SceneCmd::Component(ComponentCmd::Set { .. }) => "component set",
            SceneCmd::Validate { .. } => "validate",
            SceneCmd::Batch { .. } => "batch",
            SceneCmd::Shard { .. } => "shard",
            SceneCmd::MergeShards { .. } => "merge-shards",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SceneTemplate {
    Default,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Primitive {
    Cube,
    Sphere,
    Capsule,
    Cylinder,
    Plane,
    Quad,
}

impl Primitive {
    pub fn mesh(self) -> &'static str {
        match self {
            Primitive::Cube => "Cube",
            Primitive::Sphere => "Sphere",
            Primitive::Capsule => "Capsule",
            Primitive::Cylinder => "Cylinder",
            Primitive::Plane => "Plane",
            Primitive::Quad => "Quad",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum ComponentCmd {
    /// Add a component: a type from `zengine schema components`, or a C# class (a Script component)
    Add {
        object: String,
        #[arg(value_name = "TYPE")]
        type_name: String,
        /// Properties to set, a JSON object
        #[arg(long, value_name = "JSON")]
        props: Option<String>,
        /// Values the engine reads differently (wrong type) are a warning, not an error
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Remove a component (Type#2 for the second of a type)
    Remove {
        object: String,
        #[arg(value_name = "TYPE")]
        type_name: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Set properties: `<PROP> <VALUE>` or --props '{...}'. Values are JSON; Assets/... paths in asset fields
    /// become GUIDs, "@Root/Child" in object fields becomes {"$ref": id}
    Set {
        object: String,
        #[arg(value_name = "TYPE")]
        type_name: String,
        prop: Option<String>,
        #[arg(allow_hyphen_values = true)]
        value: Option<String>,
        /// Several properties, a JSON object
        #[arg(long, value_name = "JSON", conflicts_with_all = ["prop", "value"])]
        props: Option<String>,
        /// Values the engine reads differently (wrong type) are a warning, not an error
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
}

// ------------------------------------------------------------------------------------------------ prefab

#[derive(Subcommand, Debug)]
pub enum PrefabCmd {
    /// Save an object (with its children) as a prefab asset; the object becomes an instance of it
    Create {
        object: String,
        /// The new asset (Assets/....prefab)
        out: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Create a variant of a prefab
    Variant {
        base: String,
        /// The new asset (Assets/....prefab)
        out: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Place an instance of a prefab in the scene; prints its id
    Instantiate {
        prefab: String,
        #[arg(long, value_name = "OBJECT")]
        parent: Option<String>,
        /// Local position x,y,z
        #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
        pos: Option<String>,
        /// Name of the instance (default: the prefab's root name)
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Write an instance's changes back to its prefab asset
    Apply {
        object: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Drop an instance's overrides (restores removed objects and components)
    Revert {
        object: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
    /// Turn an instance into plain objects
    Unpack {
        object: String,
        #[command(flatten)]
        s: SceneOpt,
        #[command(flatten)]
        w: DryRun,
    },
}

impl PrefabCmd {
    fn name(&self) -> &'static str {
        match self {
            PrefabCmd::Create { .. } => "create",
            PrefabCmd::Variant { .. } => "variant",
            PrefabCmd::Instantiate { .. } => "instantiate",
            PrefabCmd::Apply { .. } => "apply",
            PrefabCmd::Revert { .. } => "revert",
            PrefabCmd::Unpack { .. } => "unpack",
        }
    }
}

// ------------------------------------------------------------------------------------------------ asset

#[derive(Subcommand, Debug)]
pub enum AssetCmd {
    /// Assets with path, GUID and type
    List {
        /// Asset type (material, scene, prefab, texture, model, script, shader, folder...)
        #[arg(long = "type", value_name = "TYPE")]
        asset_type: Option<String>,
        /// Path pattern (* and ? wildcards; ** across folders), e.g. Assets/Materials/*
        #[arg(long, value_name = "GLOB")]
        path: Option<String>,
    },
    /// An asset's .meta, import settings and sub-assets (meshes, materials, clips of a model)
    Info { asset: String },
    /// Scan the project and create the missing .meta files (new GUIDs)
    Refresh {
        #[command(flatten)]
        w: DryRun,
    },
    /// Create an asset (file and .meta)
    Create {
        #[arg(value_enum)]
        kind: AssetKind,
        /// Path of the new asset (the extension is added when missing)
        path: String,
        /// Material properties, or the field values of a ScriptableObject asset: a JSON object
        #[arg(long, value_name = "JSON")]
        props: Option<String>,
        /// ScriptableObject class (full C# name) of a scriptable-object asset
        #[arg(long, value_name = "CLASS")]
        class: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Move an asset or folder with its .meta (the GUID stays): to a new path, or into an existing folder
    Move {
        src: String,
        dst: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Rename an asset or folder (the extension is kept)
    Rename {
        asset: String,
        name: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Copy an asset with a new GUID (next to it as "Name 1.ext", or to DST)
    Duplicate {
        asset: String,
        dst: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Delete an asset or folder with its .meta; refuses while other assets reference it
    Delete {
        asset: String,
        /// Delete even when other assets reference it
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Assets that reference this asset
    Refs { asset: String },
    /// Assets this asset references
    Deps {
        asset: String,
        /// Also their dependencies
        #[arg(long)]
        recursive: bool,
    },
    /// Import settings ("importer" in the .meta)
    #[command(subcommand)]
    ImportSettings(ImportSettingsCmd),
    /// Edit materials
    #[command(subcommand)]
    Material(MaterialCmd),
    /// Write assets (files and .meta, GUIDs kept) to a .zenginepackage file
    ExportPackage {
        out: PathBuf,
        /// Assets or folders
        #[arg(required = true)]
        paths: Vec<String>,
        /// Also the assets they depend on
        #[arg(long)]
        deps: bool,
    },
    /// Import a .zenginepackage file (an asset with the same GUID is replaced where it is)
    ImportPackage {
        file: PathBuf,
        #[command(flatten)]
        w: DryRun,
    },
}

impl AssetCmd {
    fn name(&self) -> &'static str {
        match self {
            AssetCmd::List { .. } => "list",
            AssetCmd::Info { .. } => "info",
            AssetCmd::Refresh { .. } => "refresh",
            AssetCmd::Create { .. } => "create",
            AssetCmd::Move { .. } => "move",
            AssetCmd::Rename { .. } => "rename",
            AssetCmd::Duplicate { .. } => "duplicate",
            AssetCmd::Delete { .. } => "delete",
            AssetCmd::Refs { .. } => "refs",
            AssetCmd::Deps { .. } => "deps",
            AssetCmd::ImportSettings(ImportSettingsCmd::Get { .. }) => "import-settings get",
            AssetCmd::ImportSettings(ImportSettingsCmd::Set { .. }) => "import-settings set",
            AssetCmd::Material(MaterialCmd::Set { .. }) => "material set",
            AssetCmd::Material(MaterialCmd::Shader { .. }) => "material shader",
            AssetCmd::ExportPackage { .. } => "export-package",
            AssetCmd::ImportPackage { .. } => "import-package",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AssetKind {
    Folder,
    Material,
    Scene,
    Prefab,
    Script,
    Shader,
    Shadergraph,
    Compute,
    Controller,
    Animation,
    Text,
    /// Data asset of a C# ScriptableObject class (.asset); needs --class
    #[value(name = "scriptable-object", alias = "config")]
    ScriptableObject,
}

#[derive(Subcommand, Debug)]
pub enum ImportSettingsCmd {
    /// The "importer" object of an asset's .meta (defaults for textures when it has none)
    Get { asset: String },
    /// Merge keys into the "importer" object (JSON object); the asset is reimported when next used
    Set {
        asset: String,
        #[arg(value_name = "JSON")]
        settings: String,
        /// Replace the whole object instead of merging keys
        #[arg(long)]
        replace: bool,
        #[command(flatten)]
        w: DryRun,
    },
}

#[derive(Subcommand, Debug)]
pub enum MaterialCmd {
    /// Set a material property (color, metallic, albedoMap, ...; a custom shader's own properties by name)
    Set {
        material: String,
        prop: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Write values the material would read differently (clamped, wrong type)
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Set a material's shader: Standard, Unlit, or a .shader / .shadergraph asset
    Shader {
        material: String,
        shader: String,
        #[command(flatten)]
        w: DryRun,
    },
}

// ------------------------------------------------------------------------------------------------ schema

#[derive(Subcommand, Debug)]
pub enum SchemaCmd {
    /// Component types that can be added (and the Transform / Script specials)
    Components,
    /// JSON Schema of a component's properties (types, ranges, defaults, asset types)
    Component {
        #[arg(value_name = "TYPE")]
        type_name: String,
    },
    /// JSON Schema of .scene and .prefab files
    Scene,
    /// JSON Schema of the serialized fields of a C# script class (MonoBehaviour or ScriptableObject)
    Script {
        /// Class name (full, or short when only one class has it)
        class: String,
    },
    /// The public C# API: every type and member of ZEngine (and the project's scripts with --project-code)
    Api {
        /// Write the JSON to this file instead of printing it
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Also the project's script assemblies
        #[arg(long)]
        project_code: bool,
        /// Only types whose full name contains this text
        #[arg(long, value_name = "TEXT")]
        filter: Option<String>,
    },
}

impl SchemaCmd {
    fn name(&self) -> &'static str {
        match self {
            SchemaCmd::Components => "components",
            SchemaCmd::Component { .. } => "component",
            SchemaCmd::Scene => "scene",
            SchemaCmd::Script { .. } => "script",
            SchemaCmd::Api { .. } => "api",
        }
    }
}

// ------------------------------------------------------------------------------------------------ package

#[derive(Subcommand, Debug)]
pub enum PackageCmd {
    /// Dependencies of Packages/manifest.json and what they resolved to
    List,
    /// Add a dependency (NAME, NAME@VERSION, or NAME@<file:path | git URL>) and resolve
    Add {
        #[arg(value_name = "NAME[@VERSION]")]
        spec: String,
        /// Registry (folder or http(s) URL with index.json) to take this package from
        #[arg(long, value_name = "URL")]
        registry: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Remove a dependency and resolve
    Remove {
        name: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Resolve the manifest: fetch packages, write packages-lock.json and the mounts
    Resolve {
        #[command(flatten)]
        w: DryRun,
    },
}

impl PackageCmd {
    fn name(&self) -> &'static str {
        match self {
            PackageCmd::List => "list",
            PackageCmd::Add { .. } => "add",
            PackageCmd::Remove { .. } => "remove",
            PackageCmd::Resolve { .. } => "resolve",
        }
    }
}

// ------------------------------------------------------------------------------------------------ shader

#[derive(Subcommand, Debug)]
pub enum ShaderCmd {
    /// Compile a shader with DXC: .shader, .shadergraph, .compute (every entry), or .hlsl (--entry, --stage)
    Compile {
        /// Shader file: an Assets/... path or a file path
        file: String,
        /// Entry point (default: the shader's own; "main" for .hlsl)
        #[arg(long)]
        entry: Option<String>,
        /// Stage of --entry (needed for .hlsl)
        #[arg(long, value_enum)]
        stage: Option<ShaderStage>,
        /// Preprocessor define or shader keyword, NAME or NAME=VALUE (repeatable)
        #[arg(long = "define", value_name = "NAME[=VALUE]")]
        defines: Vec<String>,
    },
    /// Compile every .shader, .shadergraph and .compute of the project
    Check,
    /// The compiled shader cache
    #[command(subcommand)]
    Cache(ShaderCacheCmd),
}

#[derive(Subcommand, Debug)]
pub enum ShaderCacheCmd {
    /// Delete the compiled shader cache (%LOCALAPPDATA%/ZEngine/ShaderCache)
    Clear {
        #[command(flatten)]
        w: DryRun,
    },
}

impl ShaderCmd {
    fn name(&self) -> &'static str {
        match self {
            ShaderCmd::Compile { .. } => "compile",
            ShaderCmd::Check => "check",
            ShaderCmd::Cache(ShaderCacheCmd::Clear { .. }) => "cache clear",
        }
    }
}

// ------------------------------------------------------------------------------------------------ lighting

#[derive(Subcommand, Debug)]
pub enum LightingCmd {
    /// Bake the scene's probe volumes and the lightmaps of its static objects into
    /// <scene folder>/<scene name>/LightingData.lighting and point the scene at it, as Generate Lighting does
    Bake {
        /// Scene: an Assets/... path or a GUID (default: the project's start scene)
        scene: Option<String>,
        /// Rays per probe (default 2048)
        #[arg(long, value_name = "N")]
        samples: Option<u32>,
        /// Rays per lightmap texel (default 256)
        #[arg(long, value_name = "N")]
        lightmap_samples: Option<u32>,
        /// Bounces after the first hit (default 2)
        #[arg(long, value_name = "N")]
        bounces: Option<u32>,
        /// Most light a ray brings back from the surface it hits, in its brightest channel: keeps bright specks
        /// (the ceiling right above a lamp) out of the probes, and their light with them (default 0: no limit)
        #[arg(long, value_name = "LIGHT")]
        max_bounced: Option<f32>,
    },
}

impl LightingCmd {
    fn name(&self) -> &'static str {
        match self {
            LightingCmd::Bake { .. } => "bake",
        }
    }
}

// ------------------------------------------------------------------------------------------------ skill

#[derive(Subcommand, Debug)]
pub enum SkillCmd {
    /// Print the guide: how agents use zengine (rules, exit codes, addressing, the edit / compile / run loops)
    Show,
    /// Write the guide into a project: .claude/skills/zengine/SKILL.md, or a section of AGENTS.md
    Install {
        /// claude: a Claude Code skill; agents-md: a section of AGENTS.md (other content of the file is kept)
        #[arg(long, value_enum, default_value = "claude")]
        target: SkillTarget,
        /// Folder to write into (default: the project root)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Replace a SKILL.md that was changed by hand
        #[arg(long)]
        force: bool,
        /// Only report what would be written
        #[arg(long)]
        dry_run: bool,
    },
}

impl SkillCmd {
    fn name(&self) -> &'static str {
        match self {
            SkillCmd::Show => "show",
            SkillCmd::Install { .. } => "install",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SkillTarget {
    Claude,
    AgentsMd,
}

// ------------------------------------------------------------------------------------------------ bench

#[derive(Subcommand, Debug)]
pub enum BenchCmd {
    /// Run scenes headless in the player and record frame times (avg, p95, p99, fps), load times, memory and
    /// managed allocations: one JSON per scene
    Run {
        /// Scene to measure (repeatable; default: the game's first scene)
        #[arg(long = "scene", value_name = "SCENE")]
        scenes: Vec<String>,
        /// Measured frames
        #[arg(long, default_value_t = 600)]
        frames: i32,
        /// Frames run before measuring
        #[arg(long, default_value_t = 120)]
        warmup: i32,
        /// Folder of the results (default: Logs/Bench/<date-time>)
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Resolution, e.g. 1920x1080
        #[arg(long, value_name = "WxH")]
        size: Option<String>,
        /// Compile the scripts first (default: the prebuilt ones, as in a built game)
        #[arg(long)]
        compile: bool,
    },
    /// Compare two runs (result folders or single files): base, new and the change; beyond the noise threshold a
    /// change is better or worse (lower is better, except fps)
    Compare {
        base: PathBuf,
        new: PathBuf,
        /// Noise threshold in percent
        #[arg(long, default_value_t = 5.0, value_name = "PERCENT")]
        threshold: f64,
        /// Exit 1 (CHECKS_FAILED) when a metric got worse beyond the threshold
        #[arg(long)]
        fail_on_worse: bool,
    },
}

impl BenchCmd {
    fn name(&self) -> &'static str {
        match self {
            BenchCmd::Run { .. } => "run",
            BenchCmd::Compare { .. } => "compare",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ShaderStage {
    Vs,
    Ps,
    Cs,
}

// ------------------------------------------------------------------------------------------------ model

#[derive(Subcommand, Debug)]
pub enum ModelCmd {
    /// Create a new editable .zmodel asset from a base primitive
    New {
        /// Output .zmodel path (Assets/Models/...)
        path: String,
        /// Model name
        #[arg(long)]
        name: Option<String>,
        /// Initial part name (default: Body)
        #[arg(long)]
        part: Option<String>,
        /// PrimitiveSpec JSON (or @file.json)
        #[arg(long)]
        primitive: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Import an existing .glb/.gltf/.fbx asset into an editable .zmodel without losing rig, weights, UVs or morphs
    FromAsset {
        /// Source model asset path or GUID
        src: String,
        /// Output .zmodel path
        dst: String,
        /// Keep triangulated topology instead of recovering coplanar quads
        #[arg(long)]
        no_quadrangulate: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Execute a declarative JSON modeling recipe into a .zmodel (with optional GLB export, check and sheet)
    Build {
        /// Recipe JSON file path or inline JSON object
        recipe: String,
        /// Output .zmodel path
        out: String,
        /// Also export evaluated model to .glb
        #[arg(long)]
        export_glb: Option<String>,
        /// Also render a 4-view contact sheet PNG
        #[arg(long)]
        sheet: Option<String>,
        /// Run topology & spatial contact check
        #[arg(long)]
        check: bool,
        /// Preserve a branchable history of the recipe steps
        #[arg(long)]
        history: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Browse and create texture brushes or preview a stroke on a temporary surface
    Brush {
        /// list | create | inspect | import | capture | preview | export | users | update
        action: String,
        /// builtin:<id>, .zbrush.json or an input PNG, matrix or .zmodel
        source: Option<String>,
        /// Destination .zbrush.json or PNG
        #[arg(long)]
        out: Option<String>,
        /// Brush definition, search or preview settings as JSON or @file.json
        #[arg(long)]
        opts: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// List, inspect, name or switch revisions stored inside a .zmodel
    History {
        model: String,
        /// list | show | checkpoint | undo | redo | switch
        #[arg(default_value = "list")]
        action: String,
        /// Checkpoint name for checkpoint or switch
        #[arg(long)]
        name: Option<String>,
        /// Revision index for show, switch or redo at a branch
        #[arg(long)]
        id: Option<usize>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Apply a single modeling operation step (JSON or @file.json) to a .zmodel
    Op {
        model: String,
        /// RecipeStep JSON (or @file.json)
        step: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Apply a batch of modeling steps (JSON array or file path) to a .zmodel
    Batch {
        model: String,
        /// JSON array of RecipeStep or path to JSON file
        steps: String,
        #[command(flatten)]
        w: DryRun,
    },
    /// Manage non-destructive modifiers on a part: add, remove, clear, apply
    Modifier {
        model: String,
        /// add | remove | clear | apply
        action: String,
        #[arg(long)]
        part: Option<String>,
        /// Modifier JSON (for add)
        #[arg(long)]
        modifier: Option<String>,
        /// Modifier index (for remove)
        #[arg(long)]
        index: Option<i64>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Apply a parametric sculpt brush or 3D stroke to a part
    Sculpt {
        model: String,
        /// SculptOp JSON (or @file.json)
        sculpt: String,
        #[arg(long)]
        part: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Voxel remesh (SDF + Surface Nets) one or more parts into a clean all-quad watertight base
    Remesh {
        model: String,
        #[arg(long)]
        part: Option<String>,
        /// Fuse multiple parts via SDF union (repeatable)
        #[arg(long = "merge-part")]
        merge_parts: Vec<String>,
        #[arg(long, default_value_t = 0.05)]
        voxel_size: f32,
        #[arg(long, default_value_t = 0.0)]
        smooth_union: f32,
        #[arg(long, default_value_t = 2)]
        smooth_iters: i64,
        #[arg(long)]
        no_project: bool,
        #[arg(long, default_value_t = 128)]
        max_res: i64,
        #[command(flatten)]
        w: DryRun,
    },
    /// Apply CSG boolean (union, difference, intersection) using another part as cutter
    Boolean {
        model: String,
        cutter_part: String,
        /// union | difference | intersection
        mode: String,
        #[arg(long)]
        part: Option<String>,
        #[arg(long)]
        no_quadrangulate: bool,
        #[arg(long)]
        remove_cutter: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// UV tools: auto_seams, unwrap (lscm/box/planar/cylindrical/spherical), pack, check
    Uv {
        model: String,
        /// auto_seams | unwrap | pack | check
        action: String,
        #[arg(long)]
        part: Option<String>,
        #[arg(long)]
        method: Option<String>,
        #[arg(long)]
        angle: Option<f32>,
        #[arg(long)]
        margin: Option<i64>,
        #[arg(long)]
        atlas_size: Option<i64>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Bake highpoly -> lowpoly maps (albedo, normal, roughness, metallic, emissive, ao, curvature, height, thickness, material_id)
    Bake {
        model: String,
        #[arg(long)]
        low: String,
        #[arg(long)]
        high: String,
        /// Map kinds to bake (repeatable)
        #[arg(long = "map")]
        maps: Vec<String>,
        #[arg(long)]
        out_dir: Option<String>,
        #[arg(long)]
        stem: Option<String>,
        #[arg(long, default_value_t = 512)]
        size: i64,
        #[arg(long, default_value_t = 0.05)]
        cage: f32,
        #[arg(long, default_value_t = 0.25)]
        ray_dist: f32,
        #[arg(long, default_value_t = 8)]
        padding: i64,
        #[arg(long, default_value_t = 32)]
        ao_samples: i64,
        #[arg(long, default_value_t = 0.5)]
        ao_radius: f32,
        /// Embed baked maps in the lowpoly material
        #[arg(long)]
        embed: bool,
        #[arg(long)]
        no_meta: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Generate QEM-decimated LOD levels for a part
    Lod {
        model: String,
        #[arg(long)]
        part: Option<String>,
        /// Target triangle ratios per LOD (repeatable, e.g. --ratio 0.5 --ratio 0.25)
        #[arg(long = "ratio")]
        ratios: Vec<f32>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Rigging, auto-skinning, weight painting/mirroring and morph target tools
    Rig {
        model: String,
        /// template | add_bone | mirror_bones | auto_skin | paint_weight | mirror_weights | split_morph_lr
        action: String,
        #[arg(long)]
        part: Option<String>,
        /// Action-specific JSON arguments (or @file.json)
        #[arg(long)]
        args: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Numeric summary of a .zmodel (parts, verts, faces, quads, dimensions, tags, morphs, skeleton)
    Describe {
        model: String,
        /// Describe raw base cage before modifiers
        #[arg(long)]
        raw: bool,
    },
    /// Recover a fixed camera from corresponding model points and image pixels
    Calibrate {
        model: String,
        /// Projection, tile size and 3D to pixel landmarks (JSON or @file.json)
        #[arg(long)]
        opts: String,
    },
    /// Compare part masks and landmarks, then optionally apply a multi-view fit
    Fit {
        model: String,
        /// Targets with fixed views, masks, landmarks and protected vertex tags (JSON or @file.json)
        #[arg(long)]
        opts: String,
        /// Before and after error map with correction vectors
        #[arg(long)]
        out: Option<String>,
        /// Save the fitted model and record replayable edits
        #[arg(long)]
        apply: bool,
        /// Return the portable apply_fit step in the JSON report
        #[arg(long)]
        include_step: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Inspect editable faces, neighbors, edge loops, tags and available operations
    Inspect {
        model: String,
        #[arg(long)]
        part: Option<String>,
        /// JSON with faces (FaceQuery), edge ID, symmetry, offset and limit (or @file.json)
        #[arg(long)]
        opts: Option<String>,
    },
    /// Measure geometry in assembly space, returning values, units and locations
    Measure {
        model: String,
        /// A measurement or array of measurements as JSON (or @file.json)
        #[arg(long)]
        opts: String,
        /// Measure the base mesh before modifiers
        #[arg(long)]
        raw: bool,
    },
    /// Print the versioned JSON Schema for all modeling recipes
    Schema,
    /// Check recipe fields, references, units and selectors without writing a model
    ValidateRecipe {
        /// Recipe path, @file.json or inline JSON
        recipe: String,
    },
    /// Trace a part, face or check issue through the stored recipe
    Explain {
        model: String,
        /// JSON with part, face or issue code and optional checks (or @file.json)
        #[arg(long)]
        opts: String,
    },
    /// Preview a local repair, check it, and save only with --apply
    Repair {
        model: String,
        /// JSON with part, fix (winding, slivers, hole) and local selection
        #[arg(long)]
        opts: String,
        /// Side-by-side PNG
        #[arg(long)]
        out: Option<String>,
        /// SheetOpts for the paired views
        #[arg(long)]
        sheet_opts: Option<String>,
        /// CheckOpts for the before and after reports
        #[arg(long)]
        check_opts: Option<String>,
        /// Save the repaired asset after checking it
        #[arg(long)]
        apply: bool,
        #[command(flatten)]
        w: DryRun,
    },
    /// Compare versions by part and optionally render displacement heatmaps
    Diff {
        model: String,
        other: String,
        /// Side-by-side PNG, blue at zero and red at scale-m
        #[arg(long)]
        out: Option<String>,
        /// Distance in metres represented by red (default is the largest change)
        #[arg(long)]
        scale_m: Option<f32>,
        /// SheetOpts JSON for views, tile size, focus and evaluated geometry
        #[arg(long)]
        opts: Option<String>,
    },
    /// Render a proposed edit and return checks without saving the model
    Preview {
        model: String,
        /// A recipe operation or array of operations (JSON or @file.json)
        step: String,
        /// Side-by-side PNG
        out: String,
        /// SheetOpts JSON (or @file.json)
        #[arg(long)]
        opts: Option<String>,
        /// CheckOpts JSON (or @file.json)
        #[arg(long)]
        check_opts: Option<String>,
    },
    /// Check topology, contacts, animation, pose deviation, triangle budgets and per-LOD performance
    Check {
        model: String,
        #[arg(long)]
        part: Option<String>,
        /// CheckOpts JSON (or @file.json)
        #[arg(long)]
        opts: Option<String>,
    },
    /// Render a multi-view contact sheet PNG (fast CPU clay/wireframe/normals/uv/weights, or GPU --mode pbr)
    Sheet {
        model: String,
        out: PathBuf,
        /// clay | color | normal_map | height | roughness | wireframe | normals | uv_checker | weights | pbr
        #[arg(long)]
        mode: Option<String>,
        /// Preview a multires level (0 = base cage, default = finest)
        #[arg(long, conflicts_with = "raw")]
        level: Option<usize>,
        #[arg(long)]
        tile_size: Option<u32>,
        /// View names (repeatable: front, side, top, persp, back, left, bottom, persp_back)
        #[arg(long = "view")]
        views: Vec<String>,
        /// Sample a CPU sheet pixel x,y (repeatable, absolute PNG coordinates from top left)
        #[arg(long = "pick")]
        picks: Vec<String>,
        /// Highlight face/edge tags in red (repeatable)
        #[arg(long = "highlight")]
        highlight: Vec<String>,
        /// Tile external reference PNG/JPG alongside views (repeatable)
        #[arg(long = "ref")]
        refs: Vec<PathBuf>,
        /// Close-up world bbox: x0,y0,z0,x1,y1,z1
        #[arg(long)]
        focus: Option<String>,
        #[arg(long)]
        no_wireframe: bool,
        #[arg(long)]
        raw: bool,
        /// Full SheetOpts JSON (or @file.json)
        #[arg(long)]
        opts: Option<String>,
    },
    /// Render a 4-view GPU PBR contact sheet PNG in the running editor
    PbrSheet {
        model: String,
        out: PathBuf,
        #[arg(long, default_value_t = 512)]
        tile_size: u32,
    },
    /// Export an evaluated .zmodel to standard glTF 2.0 binary (.glb)
    Export {
        model: String,
        out: PathBuf,
        /// Export a PNG map (albedo, normal, roughness, metallic, occlusion, emissive, height)
        #[arg(long)]
        map: Option<String>,
        /// Source material slot for --map (default 0)
        #[arg(long, requires = "map")]
        material: Option<u16>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Pack a multi-part .zmodel into a target draw-call and texture-atlas budget (.zmodel or .glb)
    Pack {
        /// Source .zmodel path
        model: String,
        /// Output .zmodel or .glb path
        out: PathBuf,
        /// PackOpts JSON (or @file.json): max_draw_calls, max_atlases, atlas_size, texels_per_meter, lod_ratios, bake_ao
        #[arg(long)]
        opts: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
    /// Optimize a .zmodel under polygon, texture, and geometric-error budgets (.zmodel or .glb)
    Optimize {
        /// Source .zmodel path
        model: String,
        /// Output .zmodel or .glb path
        out: PathBuf,
        /// OptimizeOpts JSON (or @file.json): max_tris, max_texture_size, max_error, preserve_uv_seams
        #[arg(long)]
        opts: Option<String>,
        #[command(flatten)]
        w: DryRun,
    },
}

impl ModelCmd {
    fn name(&self) -> &'static str {
        match self {
            ModelCmd::New { .. } => "new",
            ModelCmd::FromAsset { .. } => "from-asset",
            ModelCmd::Build { .. } => "build",
            ModelCmd::Brush { .. } => "brush",
            ModelCmd::History { .. } => "history",
            ModelCmd::Op { .. } => "op",
            ModelCmd::Batch { .. } => "batch",
            ModelCmd::Modifier { .. } => "modifier",
            ModelCmd::Sculpt { .. } => "sculpt",
            ModelCmd::Remesh { .. } => "remesh",
            ModelCmd::Boolean { .. } => "boolean",
            ModelCmd::Uv { .. } => "uv",
            ModelCmd::Bake { .. } => "bake",
            ModelCmd::Lod { .. } => "lod",
            ModelCmd::Rig { .. } => "rig",
            ModelCmd::Describe { .. } => "describe",
            ModelCmd::Calibrate { .. } => "calibrate",
            ModelCmd::Fit { .. } => "fit",
            ModelCmd::Inspect { .. } => "inspect",
            ModelCmd::Measure { .. } => "measure",
            ModelCmd::Schema => "schema",
            ModelCmd::ValidateRecipe { .. } => "validate-recipe",
            ModelCmd::Explain { .. } => "explain",
            ModelCmd::Repair { .. } => "repair",
            ModelCmd::Diff { .. } => "diff",
            ModelCmd::Preview { .. } => "preview",
            ModelCmd::Check { .. } => "check",
            ModelCmd::Sheet { .. } => "sheet",
            ModelCmd::PbrSheet { .. } => "pbr-sheet",
            ModelCmd::Export { .. } => "export",
            ModelCmd::Pack { .. } => "pack",
            ModelCmd::Optimize { .. } => "optimize",
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::Cli;

    #[test]
    fn clap_grammar_is_valid() {
        Cli::command().debug_assert();
        let parsed = Cli::try_parse_from([
            "zengine",
            "--json",
            "asset",
            "import-settings",
            "set",
            "Assets/a.png",
            r#"{"maxSize":256}"#,
        ]);
        assert!(parsed.is_ok(), "{parsed:?}");
        for argv in [
            vec!["zengine", "--agent", "a1", "--if-match-rev", "4", "scene", "batch", "[]"],
            vec!["zengine", "scene", "shard", "--no-prune"],
            vec!["zengine", "scene", "merge-shards", "--dry-run", "--no-save"],
            vec!["zengine", "--agent", "a1", "agent", "register", "--role", "qa", "--scope", "scripts"],
            vec!["zengine", "--agent", "a1", "agent", "events", "--since", "10", "--exclude-self"],
            vec!["zengine", "--agent", "a1", "lease", "acquire", "scene:Main.scene", "--ttl", "120"],
            vec!["zengine", "--game", "--session", "s1", "profile", "memory"],
            vec!["zengine", "scripts", "compile", "--check-only"],
            vec!["zengine", "--agent", "a1", "editor", "undo", "--scene", "Assets/Scenes/Main.scene"],
        ] {
            assert!(Cli::try_parse_from(&argv).is_ok(), "failed to parse {argv:?}");
        }
    }
}
