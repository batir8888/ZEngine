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
        (--format). Exit codes and every command are listed by `zengine commands --json`.",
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
    Commands,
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
    /// C# scripts of the project
    #[command(subcommand)]
    Scripts(ScriptsCmd),
    /// Run the game in the player (windowed, or headless with a screenshot)
    Run(RunArgs),
    /// Drive the editor
    #[command(subcommand)]
    Editor(EditorCmd),
}

impl Cmd {
    /// "project new", "build", "build report"...: the command's name in the envelope and the manifest.
    pub fn path(&self) -> String {
        let (group, sub): (&str, Option<&str>) = match self {
            Cmd::Version => ("version", None),
            Cmd::Commands => ("commands", None),
            Cmd::Doctor => ("doctor", None),
            Cmd::Completion { .. } => ("completion", None),
            Cmd::Project(p) => ("project", Some(p.name())),
            Cmd::Build(b) => ("build", b.sub.as_ref().map(BuildSub::name)),
            Cmd::Test(t) => ("test", Some(t.name())),
            Cmd::Scripts(s) => ("scripts", Some(s.name())),
            Cmd::Run(_) => ("run", None),
            Cmd::Editor(e) => ("editor", Some(e.name())),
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
    Get {
        key: Option<String>,
    },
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
    /// Output folder (default: the Build Settings folder, else Build/<ProductName>)
    #[arg(long, value_name = "DIR")]
    pub out: Option<PathBuf>,
    /// Development build, whatever the Build Settings say
    #[arg(long)]
    pub development: bool,
}

#[derive(Subcommand, Debug)]
pub enum BuildSub {
    /// The last build report (Library/LastBuildReport.json)
    Report,
    /// Build targets this machine can build
    Targets,
}

impl BuildSub {
    fn name(&self) -> &'static str {
        match self {
            BuildSub::Report => "report",
            BuildSub::Targets => "targets",
        }
    }
}

// ------------------------------------------------------------------------------------------------ test

#[derive(Subcommand, Debug)]
pub enum TestCmd {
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
    /// Run a static method of the project's editor code (Namespace.Class.Method)
    Exec {
        method: String,
    },
}

impl ScriptsCmd {
    fn name(&self) -> &'static str {
        match self {
            ScriptsCmd::Exec { .. } => "exec",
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
    /// Use the prebuilt Library/ScriptAssemblies instead of compiling the scripts first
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
}

// ------------------------------------------------------------------------------------------------ editor

#[derive(Subcommand, Debug)]
pub enum EditorCmd {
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
            EditorCmd::Script { .. } => "script",
        }
    }
}
