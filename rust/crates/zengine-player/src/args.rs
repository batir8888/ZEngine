//! The player's command line (C++ `Args` / `Parse` in player/main.cpp).
//!
//! ```text
//! zengine_player [--project <dir>] [--scene <path>] [--compile]
//!              [--headless] [--frames N] [--screenshot out.png] [--width W] [--height H]
//!              [--record <dir> [--record-fps N]]   (every frame as <dir>/frame_000001.png..., game time at N fps)
//!              [--server | -batchmode -nographics] [--tickrate N]
//!              [--bench out.json [--warmup N]]   (uncapped; --frames N measured frames, default 600)
//!              [--render-off bloom,shadows,...]   (profiling: these passes are not drawn, zengine_render::PASS_NAMES)
//!              [--fps N]   (0 VSync, N > 0 FPS cap, -1 unlimited; default: unlimited)
//!              [--show-fps] [--fullscreen]
//!              [--no-audio] [--log-file <path>]
//!              [--remote [--remote-port N]]   (control server for agents: `zengine run --remote`)
//! ```

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use zengine_core::{Json, files, log_warn};

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    /// The project (or built game) folder; defaults to the executable's folder.
    pub project: PathBuf,
    /// Scene to open instead of the first build scene.
    pub scene: String,
    /// Render offscreen without a window (needs `--frames`).
    pub headless: bool,
    /// Dedicated server: no window, renderer or audio; fixed tick rate.
    pub server: bool,
    /// Server ticks per second (0: Application.targetFrameRate, else 60).
    pub tick_rate: i32,
    /// Compile the project's scripts instead of loading the prebuilt Assembly-CSharp.
    pub compile: bool,
    /// Frames to run (-1: until the window closes or the game quits).
    pub frames: i32,
    /// PNG written after the last frame (with `--frames`).
    pub screenshot: PathBuf,
    /// Folder for a recording: every rendered frame as a numbered PNG; empty = no recording.
    pub record: PathBuf,
    /// Frames per second of the recording: game time advances 1 / N per frame (Time.captureFramerate).
    pub record_fps: i32,
    pub width: i32,
    pub height: i32,
    /// Benchmark result file (JSON); empty = no benchmark.
    pub bench: PathBuf,
    /// Benchmark frames run before measuring.
    pub warmup: i32,
    /// Passes not drawn, comma-separated (profiling: a pass's cost as the frame time without it).
    pub render_off: String,
    /// Initial frame pacing as the editor's "FPS limit" preference: 0 VSync, > 0 FPS cap, -1 unlimited.
    /// `None`: the editor's preference when run as `zengine-player` (development), else VSync.
    pub fps: Option<i32>,
    /// The measured frame rate in the window title and the log, once a second (always on in development builds).
    pub show_fps: bool,
    /// Start in (borderless) fullscreen.
    pub fullscreen: bool,
    /// Optional explicit startup window mode (`0` exclusive, `1` borderless, `2` maximized, `3` windowed).
    pub fullscreen_mode: Option<i32>,
    /// No audio device (silent automated runs).
    pub no_audio: bool,
    /// Log file instead of `<project>/Logs/player.log` (`server.log`).
    pub log_file: PathBuf,
    /// Run the control server for agents (`zengine player ...`, `--game`); `remote_port` 0: any free port.
    pub remote: bool,
    pub remote_port: u16,
    /// Optional multi-agent session name (`Temp/ZEngineRemote.player.<session>.json`).
    pub session: String,
}

impl Args {
    /// The defaults for a player in `exe_dir`.
    pub fn new(exe_dir: &Path) -> Self {
        Args {
            project: exe_dir.to_path_buf(),
            scene: String::new(),
            headless: false,
            server: false,
            tick_rate: 0,
            compile: false,
            frames: -1,
            screenshot: PathBuf::new(),
            record: PathBuf::new(),
            record_fps: 30,
            width: 1280,
            height: 720,
            bench: PathBuf::new(),
            warmup: 120,
            render_off: String::new(),
            fps: None,
            show_fps: false,
            fullscreen: false,
            fullscreen_mode: None,
            no_audio: false,
            log_file: PathBuf::new(),
            remote: false,
            remote_port: 0,
            session: String::new(),
        }
    }

    /// Parses `argv` (the first item is the program and is skipped). Unknown options are ignored; a malformed number
    /// keeps the default (C++ threw from `std::stoi`).
    pub fn parse<I, S>(argv: I, exe_dir: &Path) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        fn next(it: &mut impl Iterator<Item = OsString>) -> OsString {
            it.next().unwrap_or_default()
        }
        fn int(option: &str, it: &mut impl Iterator<Item = OsString>, out: &mut i32) {
            let v = next(it);
            match v.to_string_lossy().trim().parse::<i32>() {
                Ok(n) => *out = n,
                Err(_) => log_warn!("{option}: '{}' is not a number", v.to_string_lossy()),
            }
        }
        let mut a = Args::new(exe_dir);
        let mut it = argv.into_iter().map(Into::into).skip(1);
        while let Some(s) = it.next() {
            let Some(s) = s.to_str() else { continue };
            let int = |it: &mut _, out: &mut i32| int(s, it, out);
            match s {
                "--project" => a.project = next(&mut it).into(),
                "--scene" => a.scene = next(&mut it).to_string_lossy().into_owned(),
                "--headless" => a.headless = true,
                "--server" | "-batchmode" | "-nographics" => a.server = true,
                "--tickrate" => int(&mut it, &mut a.tick_rate),
                "--compile" => a.compile = true,
                "--frames" => int(&mut it, &mut a.frames),
                "--screenshot" => a.screenshot = next(&mut it).into(),
                "--record" => a.record = next(&mut it).into(),
                "--record-fps" => int(&mut it, &mut a.record_fps),
                "--width" => int(&mut it, &mut a.width),
                "--height" => int(&mut it, &mut a.height),
                "--bench" => a.bench = next(&mut it).into(),
                "--warmup" => int(&mut it, &mut a.warmup),
                "--render-off" => a.render_off = next(&mut it).to_string_lossy().into_owned(),
                "--show-fps" => a.show_fps = true,
                "--fullscreen" => a.fullscreen = true,
                "--fullscreen-mode" => {
                    let mode_str = next(&mut it).to_string_lossy().to_ascii_lowercase();
                    a.fullscreen_mode = match mode_str.as_str() {
                        "exclusive" | "0" => Some(0),
                        "borderless" | "fullscreen" | "fullscreenwindow" | "1" => Some(1),
                        "maximized" | "maximizedwindow" | "2" => Some(2),
                        "windowed" | "3" => Some(3),
                        _ => {
                            log_warn!("--fullscreen-mode: unknown mode '{mode_str}'");
                            None
                        }
                    };
                }
                "--no-audio" => a.no_audio = true,
                "--log-file" | "-logFile" => a.log_file = next(&mut it).into(),
                "--remote" => a.remote = true,
                "--remote-port" => {
                    a.remote = true;
                    let mut n = 0;
                    int(&mut it, &mut n);
                    a.remote_port = n.clamp(0, u16::MAX as i32) as u16;
                }
                "--session" => {
                    a.session = next(&mut it).to_string_lossy().into_owned();
                }
                "--fps" => {
                    let mut n = a.fps.unwrap_or(0);
                    int(&mut it, &mut n);
                    a.fps = Some(n);
                }
                _ => {}
            }
        }
        a
    }

    /// What `PlayerMain` does after parsing: makes the project absolute, and a dedicated server build
    /// (`boot.json` with `{"server": true}` next to the executable) always runs as a server.
    pub fn resolve(&mut self, exe_dir: &Path) {
        if !self.project.is_absolute() {
            self.project = std::path::absolute(&self.project).unwrap_or_else(|_| self.project.clone());
        }
        if is_server_build(exe_dir) {
            self.server = true;
        }
    }
}

/// True when `exe_dir/boot.json` says `{"server": true}`.
pub fn is_server_build(exe_dir: &Path) -> bool {
    let Ok(text) = files::read_text_file(exe_dir.join("boot.json")) else { return false };
    serde_json::from_str::<Json>(&text).ok().and_then(|b| b.get("server").and_then(Json::as_bool)).unwrap_or(false)
}
