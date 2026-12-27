//! Dedicated server / batch player (port of tests/smoke_server.cpp, FR-NET-04): the player runs a project with
//! `--server` — no window, graphics or audio — ticks the game and stops on `--frames`, Application.Quit or a stop
//! request; plus the command line and the server-build switch (`boot.json`).
//!
//! The process tests run the `zengine-player` executable as the C++ test did. The script tests need .NET
//! (ZEngine.dll from `ZENGINE_MANAGED_DIR` or `dotnet build`; skipped without it). The C++ probe reads
//! Application.isBatchMode and Application.dataPath through the C# bridge.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use zengine_player::{Args, EXIT_GAME_FAILED, EXIT_OK, is_server_build, request_stop, run_server};

use crate::common::{managed_dir, scene_json, write};

fn server_project(root: &Path, scene: &str) {
    write(
        &root.join("ProjectSettings").join("ProjectSettings.json"),
        r#"{"startScene": "Assets/Scenes/Main.scene", "productName": "Server Smoke"}"#,
    );
    write(&root.join("Assets").join("Scenes").join("Main.scene"), scene);
}

fn player(args: &[&str], project: &Path) -> (Output, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zengine-player"));
    cmd.args(args).arg("--project").arg(project).current_dir(project);
    if let Some(dir) = managed_dir_if_scripts(args) {
        cmd.env("ZENGINE_MANAGED_DIR", dir);
    } else {
        cmd.env_remove("ZENGINE_MANAGED_DIR");
    }
    let out = cmd.output().expect("run zengine-player");
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out, text)
}

/// Scripts only for runs that compile them (keeps the plain runs free of .NET).
fn managed_dir_if_scripts(args: &[&str]) -> Option<std::path::PathBuf> {
    if args.contains(&"--compile") { managed_dir() } else { None }
}

#[test]
fn command_line() {
    let exe = Path::new("game");
    let a = Args::parse(["zengine_player"], exe);
    assert_eq!(a.project, exe);
    assert!(!a.server && !a.headless && !a.compile);
    assert_eq!((a.width, a.height, a.frames, a.warmup, a.tick_rate), (1280, 720, -1, 120, 0));

    let a = Args::parse(
        [
            "zengine_player",
            "--project",
            "p",
            "--scene",
            "Assets/Scenes/Level.scene",
            "--headless",
            "--frames",
            "12",
            "--screenshot",
            "out.png",
            "--width",
            "320",
            "--height",
            "200",
            "--bench",
            "b.json",
            "--warmup",
            "5",
            "--tickrate",
            "30",
            "--compile",
            "--unknown",
        ],
        exe,
    );
    assert_eq!(a.project, Path::new("p"));
    assert_eq!(a.scene, "Assets/Scenes/Level.scene");
    assert!(a.headless && a.compile && !a.server);
    assert_eq!((a.frames, a.width, a.height, a.warmup, a.tick_rate), (12, 320, 200, 5, 30));
    assert_eq!(a.screenshot, Path::new("out.png"));
    assert_eq!(a.bench, Path::new("b.json"));

    for flag in ["--server", "-batchmode", "-nographics"] {
        assert!(Args::parse(["x", flag], exe).server, "{flag}");
    }
    // A malformed number keeps the default; a missing value too.
    let a = Args::parse(["x", "--frames", "many", "--width"], exe);
    assert_eq!((a.frames, a.width), (-1, 1280));

    assert_eq!(Args::parse(["x"], exe).fps, None);
    assert_eq!(Args::parse(["x", "--fps", "-1"], exe).fps, Some(-1));
    assert_eq!(Args::parse(["x", "--fps", "240"], exe).fps, Some(240));
    let a = Args::parse(["x", "--show-fps", "--fullscreen"], exe);
    assert!(a.show_fps && a.fullscreen);
}

#[test]
fn boot_json_makes_a_server_build() {
    let dir = tempfile::tempdir().unwrap();
    let exe_dir = dir.path();
    assert!(!is_server_build(exe_dir));
    let mut a = Args::parse(["x", "--project", "relative"], exe_dir);
    a.resolve(exe_dir);
    assert!(a.project.is_absolute() && a.project.ends_with("relative"));
    assert!(!a.server);

    write(&exe_dir.join("boot.json"), r#"{"server": false}"#);
    assert!(!is_server_build(exe_dir));
    write(&exe_dir.join("boot.json"), r#"{"server": true}"#);
    assert!(is_server_build(exe_dir));
    let mut a = Args::parse(["x"], exe_dir);
    a.resolve(exe_dir);
    assert!(a.server);
}

#[test]
fn server_process_ticks_and_logs() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("server_smoke");
    server_project(&project, &scene_json(""));
    let (out, text) = player(&["--server", "--frames", "5"], &project);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Server running (Assets/Scenes/Main.scene)"), "{text}");
    assert!(text.contains("Server stopped after 5 ticks"), "{text}");
    let log = std::fs::read_to_string(project.join("Logs").join("server.log")).unwrap();
    assert!(log.contains("Server running"), "{log}");
    assert!(!project.join("Logs").join("player.log").exists());

    // -batchmode -nographics is the same; a missing scene fails with exit code 2.
    let (out, text) = player(&["-batchmode", "-nographics", "--scene", "Assets/Scenes/Missing.scene"], &project);
    assert_eq!(out.status.code(), Some(EXIT_GAME_FAILED), "{text}");
    assert!(text.contains("Start scene 'Assets/Scenes/Missing.scene' not found"), "{text}");
}

#[test]
fn server_in_process_stops_on_frames_and_stop_requests() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("p");
    server_project(&project, &scene_json(""));
    let mut args = Args::parse(["x", "--server", "--frames", "3"], dir.path());
    args.project = project.clone();
    assert_eq!(run_server(&args, dir.path()), EXIT_OK);

    // Unbounded run at 100 ticks per second, stopped from outside (Ctrl+C).
    args.frames = -1;
    args.tick_rate = 100;
    let worker = {
        let (args, exe) = (args.clone(), dir.path().to_path_buf());
        std::thread::spawn(move || run_server(&args, &exe))
    };
    std::thread::sleep(Duration::from_millis(500));
    request_stop();
    assert_eq!(worker.join().unwrap(), EXIT_OK);
}

const QUIT_PROBE: &str = r#"using ZEngine;

public class ServerProbe : MonoBehaviour
{
    int ticks;
    void Update()
    {
        ticks++;
        if (ticks == 10)
        {
            System.IO.File.WriteAllText("server-result.txt", "ticks=" + ticks);
            Application.Quit();
        }
    }
}
"#;

/// Scripts run on the server and Application.Quit ends it (needs only logging and quit from the native API).
#[test]
fn server_runs_scripts_until_quit() {
    if managed_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("server_smoke");
    server_project(&project, &scene_json(r#", {"type": "Script", "props": {"scriptType": "ServerProbe"}}"#));
    write(&project.join("Assets").join("Scripts").join("ServerProbe.cs"), QUIT_PROBE);
    let (out, text) = player(&["--server", "--compile", "--frames", "200"], &project);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Server running"), "{text}");
    assert_eq!(std::fs::read_to_string(project.join("server-result.txt")).unwrap_or_default(), "ticks=10", "{text}");
    assert!(text.contains("Server stopped after 9 ticks"), "{text}");
    assert!(project.join("Logs").join("server.log").exists());
}

/// Run a real network round trip through the native ECS bridge. Build just the server despite broken client code,
/// then use its cached assemblies with no source compilation. No graphics device is needed.
#[test]
fn server_replicates_native_entities_from_an_independent_assembly() {
    let Some(managed) = managed_dir() else { return };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    server_project(root, &scene_json(""));
    write(&root.join("Assets/Client/View.asmdef"), r#"{"name":"View","role":"client"}"#);
    write(&root.join("Assets/Client/View.cs"), "#error client must not compile");
    write(&root.join("Assets/Server/Game.asmdef"), r#"{"name":"Game","role":"server"}"#);
    write(
        &root.join("Assets/Server/Game.cs"),
        r#"
#if !ZENGINE_SERVER || ZENGINE_CLIENT || ZENGINE_EDITOR
#error wrong role
#endif
using System;
using System.Net;
using ZEngine;
using ZEngine.Entities;
using ZEngine.Transforms;
using ZEngine.Networking;

public sealed class Probe : SystemBase
{
    protected override void OnUpdate()
    {
        var key = System.Security.Cryptography.RandomNumberGenerator.GetBytes(32);
        using var server = new NetworkServer(new IPEndPoint(IPAddress.Loopback, 0), key);
        using var client = new NetworkClient(server.LocalEndPoint, key);
        using var mirror = new World("Mirror");
        var schema = new ReplicationSchema(1).RegisterTransform(1);
        using var send = new ReplicationServer(server, World, schema);
        using var receive = new ReplicationClient(client, mirror, schema);
        var source = EntityManager.CreateEntity(typeof(LocalTransform));
        EntityManager.SetComponentData(source, LocalTransform.FromPosition(1,2,3));
        uint id = send.Spawn(source);
        server.OnRpc(1, (peer, data) =>
        {
            if (send.IsOwner(peer, id) && data.Length == 1 && data.Span[0] == 4)
                EntityManager.SetComponentData(source, LocalTransform.FromPosition(5,2,3));
        }, 1);
        server.Connected += peer => send.TransferOwnership(id, peer);
        bool moved = false;
        for (ulong tick = 1; tick < 2000; tick++)
        {
            server.Update();
            send.Publish(tick);
            client.Update();
            if (!receive.TryGetEntity(id, out var copy)) continue;
            float x = mirror.EntityManager.GetComponentData<LocalTransform>(copy).Position.x;
            if (!moved && x == 1) moved = client.SendRpc(1, new byte[] { 4 });
            else if (moved && x == 5)
            {
                System.IO.File.WriteAllText("result.txt", "replicated");
                break;
            }
        }
        Application.Quit();
    }
}
"#,
    );
    for compile in [true, false] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zengine-player"));
        cmd.current_dir(root)
            .env("ZENGINE_MANAGED_DIR", &managed)
            .args(["--server", "--frames", "3", "--project"])
            .arg(root);
        if compile {
            cmd.arg("--compile");
        } else {
            write(&root.join("Assets/Server/Game.cs"), "#error must reuse the prebuilt DLL");
        }
        let output = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}");
        let assemblies = zengine_script::player_script_dir(root, true);
        assert!(assemblies.join("Game.dll").is_file() && !assemblies.join("View.dll").exists(), "{text}");
        let result = root.join("result.txt");
        assert_eq!(std::fs::read_to_string(&result).unwrap_or_default(), "replicated", "{text}");
        std::fs::remove_file(result).unwrap();
    }
}

const BATCH_PROBE: &str = r#"using ZEngine;

public class ServerProbe : MonoBehaviour
{
    int ticks;
    void Update()
    {
        ticks++;
        if (ticks == 10)
        {
            System.IO.File.WriteAllText(System.IO.Path.Combine(Application.dataPath, "..", "server-result.txt"),
                "batch=" + Application.isBatchMode + " ticks=" + ticks);
            Application.Quit();
        }
    }
}
"#;

/// The C++ smoke test as is: Application.isBatchMode and Application.dataPath come from the C# bridge.
#[test]
fn server_reports_batch_mode() {
    if managed_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("server_smoke");
    server_project(&project, &scene_json(r#", {"type": "Script", "props": {"scriptType": "ServerProbe"}}"#));
    write(&project.join("Assets").join("Scripts").join("ServerProbe.cs"), BATCH_PROBE);
    let (out, text) = player(&["--server", "--compile", "--frames", "200"], &project);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Server running"), "{text}");
    assert_eq!(
        std::fs::read_to_string(project.join("server-result.txt")).unwrap_or_default(),
        "batch=True ticks=10",
        "{text}"
    );
    assert!(project.join("Logs").join("server.log").exists());
}

#[test]
fn first_scene_observes_requested_screen_size_during_startup() {
    if managed_dir().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("screen");
    server_project(&project, &scene_json(r#", {"type": "Script", "props": {"scriptType": "ScreenProbe"}}"#));
    write(
        &project.join("Assets/Scripts/ScreenProbe.cs"),
        r#"using ZEngine;

public class ScreenProbe : MonoBehaviour
{
    void LogSize() => System.IO.File.AppendAllText("screen.txt", $"{Screen.width}x{Screen.height} ");
    void Awake() => LogSize();
    void Start() => LogSize();
}
"#,
    );
    let (out, text) = player(
        &["--headless", "--no-audio", "--compile", "--frames", "2", "--width", "800", "--height", "600"],
        &project,
    );
    if !out.status.success() && std::env::var_os("CI").is_some() && text.contains("Renderer initialization failed") {
        eprintln!("skipped: {text}");
        return;
    }
    assert!(out.status.success(), "{text}");
    assert_eq!(std::fs::read_to_string(project.join("screen.txt")).unwrap_or_default(), "800x600 800x600 ", "{text}");
}
