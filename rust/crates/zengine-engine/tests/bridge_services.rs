//! C# scripts through the bridge (part of the port of tests/smoke_scripting.cpp, see `bridge_scripting`): the
//! script API of HTTP, playables, timelines, navigation, touch and pen, runtime services, cloth and audio.

mod bridge;
mod common;

use std::io::{Read, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bridge::{DT, add_script, find, host, rebuild};
use common::{has, named, names, tick, write};
use serde_json::json;
use zengine_engine::Engine;
use zengine_math::{Vec2, Vec3};
use zengine_platform::input::{self, InputEvent, PointerKind, PointerSample};
use zengine_scene::components::{AudioSource, PlayableDirector};

#[test]
fn scripts_through_the_bridge() {
    let Some((engine, _tmp, root)) = bridge::start() else { return };
    http(&engine, &root);
    playables(&engine, &root);
    timeline(&engine, &root);
    navigation(&engine, &root);
    touch_and_pen(&engine, &root);
    services(&engine, &root);
    cloth(&engine, &root);
    ui_rect_and_collider_layers(&engine, &root);
    audio(&engine, &root);

    engine.shutdown();
}

/// A local HTTP server: /hello, /echo (body + content type), 404 otherwise.
fn serve(listener: TcpListener, stop: Arc<AtomicBool>) {
    listener.set_nonblocking(true).unwrap();
    while !stop.load(Ordering::Relaxed) {
        let Ok((mut c, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        c.set_nonblocking(false).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        let mut need = usize::MAX;
        let mut header_end = None;
        loop {
            let n = c.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            req.extend_from_slice(&buf[..n]);
            if header_end.is_none()
                && let Some(he) = req.array_windows().position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(he);
                let head = String::from_utf8_lossy(&req[..he]).to_string();
                let cl = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: ").or_else(|| l.strip_prefix("content-length: ")))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                need = he + 4 + cl;
            }
            if header_end.is_some() && req.len() >= need {
                break;
            }
        }
        let text = String::from_utf8_lossy(&req).to_string();
        let path = text.split(' ').nth(1).unwrap_or("").to_owned();
        let body = header_end.map_or(String::new(), |he| String::from_utf8_lossy(&req[he + 4..]).to_string());
        let (status, out, extra) = match path.as_str() {
            "/hello" => ("200 OK", "hi there".to_owned(), "X-Test: yes\r\n"),
            "/echo" => {
                let ct = text
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Type: ").or_else(|| l.strip_prefix("content-type: ")))
                    .unwrap_or("");
                ("200 OK", format!("{body}|{ct}"), "")
            }
            _ => ("404 Not Found", "nope".to_owned(), ""),
        };
        let resp =
            format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{out}", out.len());
        let _ = c.write_all(resp.as_bytes());
        let _ = c.shutdown(std::net::Shutdown::Write);
    }
}

fn http(e: &Engine, root: &Path) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let stop = stop.clone();
        std::thread::spawn(move || serve(listener, stop))
    };
    // 2x2 image: top row red, bottom row green.
    let px = [255u8, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255];
    let png = root.join("Library/web-test.png");
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    assert!(zengine_assets::save_png(&png, 2, 2, &px));
    let base = format!("http://127.0.0.1:{port}");
    let png_url = format!("file:///{}", png.to_string_lossy().replace('\\', "/"));
    let src = r#"using System.Collections;
using ZEngine;
using ZEngine.Networking;

public class WebProbe : MonoBehaviour
{
    const string Base = "BASE_URL";
    const string Png = "PNG_URL";
    void Start() { StartCoroutine(Run()); Await(); }

    IEnumerator Run()
    {
        var get = WebRequest.Get(Base + "/hello");
        yield return get.SendWebRequest();
        new GameObject("GET:" + get.result + ":" + get.responseCode + ":" + get.downloadHandler.text + ":" + get.GetResponseHeader("x-test"));
        var post = WebRequest.Post(Base + "/echo", "{\"a\":1}", "application/json");
        yield return post.SendWebRequest();
        new GameObject("POST:" + post.downloadHandler.text);
        var form = new WWWForm();
        form.AddField("name", "Ada Lovelace");
        form.AddField("n", 3);
        var fp = WebRequest.Post(Base + "/echo", form);
        yield return fp.SendWebRequest();
        new GameObject("FORM:" + fp.downloadHandler.text);
        var nf = WebRequest.Get(Base + "/missing");
        yield return nf.SendWebRequest();
        new GameObject("404:" + nf.result + ":" + nf.responseCode + ":" + nf.downloadHandler.text);
        var tex = WebRequestTexture.GetTexture(Png);
        yield return tex.SendWebRequest();
        Texture2D t = DownloadHandlerTexture.GetContent(tex);
        new GameObject("TEX:" + tex.result + ":" + t.width + "x" + t.height + ":" + (t.GetPixel(0, 0).g > 0.9f ? "bottomGreen" : "?") + ":" + (t.GetPixel(0, 1).r > 0.9f ? "topRed" : "?"));
        var bad = WebRequest.Get("http://127.0.0.1:1/");
        bad.timeout = 5;
        yield return bad.SendWebRequest();
        new GameObject("CONN:" + bad.result);
        var notImage = WebRequestTexture.GetTexture(Base + "/hello");
        yield return notImage.SendWebRequest();
        new GameObject("DATA:" + notImage.result);
    }

    async void Await()
    {
        var r = WebRequest.Get(Base + "/hello");
        await r.SendWebRequest();
        new GameObject("AWAIT:" + r.downloadHandler.text);
    }
}
"#
    .replace("BASE_URL", &base)
    .replace("PNG_URL", &png_url);
    write(&root.join("Assets/Scripts/WebProbe.cs"), &src);
    rebuild(e);
    host(e, "WebHost", "WebProbe");
    assert!(e.enter_play());
    for _ in 0..2000 {
        if has(e, "DATA:DataProcessingError") || has(e, "DATA:Success") {
            break;
        }
        e.tick(DT);
        std::thread::sleep(Duration::from_millis(2));
    }
    tick(e, 20, DT);
    for n in [
        "GET:Success:200:hi there:yes",
        "POST:{\"a\":1}|application/json",
        "FORM:name=Ada%20Lovelace&n=3|application/x-www-form-urlencoded",
        "404:ProtocolError:404:nope",
        "TEX:Success:2x2:bottomGreen:topRed",
        "CONN:ConnectionError",
        "DATA:DataProcessingError",
        "AWAIT:hi there",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
}

fn playables(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Anim/MoveX.anim"),
        r#"{"format": "zengine.animation", "version": 1, "name": "MoveX", "loop": false,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.x", "keys": [[0, 0, 1], [1, 10, 1]]}]}"#,
    );
    write(
        &root.join("Assets/Anim/MoveY.anim"),
        r#"{"format": "zengine.animation", "version": 1, "name": "MoveY", "loop": true,
  "curves": [{"path": "", "component": "Transform", "property": "localPosition.y", "keys": [[0, 0, 1], [1, 4, 1]]}]}"#,
    );
    e.db().borrow_mut().refresh();
    write(
        &root.join("Assets/Scripts/PlayableProbe.cs"),
        r#"using ZEngine;
using ZEngine.Playables;
using ZEngine.Animations;

public class Counter : PlayableBehaviour
{
    public int plays, prepares, processes;
    public object data;
    public override void OnBehaviourPlay(Playable p, FrameData info) { plays++; }
    public override void PrepareFrame(Playable p, FrameData info) { prepares++; }
    public override void ProcessFrame(Playable p, FrameData info, object playerData) { processes++; data = playerData; }
}

public class PlayableProbe : MonoBehaviour
{
    PlayableGraph auto;
    AnimationClipPlayable autoClip;
    int frame;
    void Start()
    {
        var x = AnimationClip.Find("Assets/Anim/MoveX.anim");
        var y = AnimationClip.Find("Assets/Anim/MoveY.anim");
        new GameObject("Clips:" + x.length + ":" + x.isLooping + ":" + y.isLooping);
        var target = new GameObject("Puppet").AddComponent<Animator>();

        // Manual evaluation of a mixer: half of each clip at t = 0.5.
        var g = PlayableGraph.Create("Manual");
        g.SetTimeUpdateMode(DirectorUpdateMode.Manual);
        var mixer = AnimationMixerPlayable.Create(g, 2);
        var a = AnimationClipPlayable.Create(g, x);
        var b = AnimationClipPlayable.Create(g, y);
        g.Connect(a, 0, mixer, 0);
        g.Connect(b, 0, mixer, 1);
        mixer.SetInputWeight(0, 0.5f);
        mixer.SetInputWeight(1, 0.5f);
        a.SetTime(0.5);
        b.SetTime(0.5);
        var output = AnimationPlayableOutput.Create(g, "Anim", target);
        output.SetSourcePlayable(mixer);
        g.Evaluate();
        var p = target.transform.localPosition;
        new GameObject("Mix:" + (int)math.round(p.x * 10) + ":" + (int)math.round(p.y * 10));

        // Layer mixer: an additive layer adds MoveY on top of MoveX.
        target.transform.localPosition = float3.zero;
        var layers = AnimationLayerMixerPlayable.Create(g, 2);
        var a2 = AnimationClipPlayable.Create(g, x);
        var b2 = AnimationClipPlayable.Create(g, y);
        a2.SetTime(1.0);
        b2.SetTime(0.25);
        g.Connect(a2, 0, layers, 0);
        g.Connect(b2, 0, layers, 1);
        layers.SetInputWeight(0, 1f);
        layers.SetInputWeight(1, 1f);
        layers.SetLayerAdditive(1, true);
        output.SetSourcePlayable(layers);
        g.Evaluate();
        p = target.transform.localPosition;
        new GameObject("Layers:" + (int)math.round(p.x * 10) + ":" + (int)math.round(p.y * 10));

        // Script playable under a script output gets the output's user data.
        var script = ScriptPlayable<Counter>.Create(g);
        var so = ScriptPlayableOutput.Create(g, "Script");
        so.SetSourcePlayable(script);
        so.SetUserData("payload");
        g.Play();
        g.Evaluate(0.1f);
        g.Evaluate(0.1f);
        var c = script.GetBehaviour();
        new GameObject("Script:" + c.plays + ":" + c.prepares + ":" + c.processes + ":" + c.data);
        g.Destroy();
        new GameObject("Destroyed:" + g.IsValid());

        // Game-time graph: the clip plays by itself and stops at its end (non-looping).
        target.transform.localPosition = float3.zero;
        autoClip = AnimationPlayableUtilities.PlayClip(target, x, out auto);
    }

    void Update()
    {
        frame++;
        if (frame == 40)
        {
            var t = GameObject.Find("Puppet").transform.localPosition;
            new GameObject("Auto:" + (int)math.round(t.x) + ":" + autoClip.IsDone() + ":" + auto.IsDone());
            auto.Destroy();
        }
    }
}
"#,
    );
    rebuild(e);
    host(e, "PlayableHost", "PlayableProbe");
    assert!(e.enter_play());
    tick(e, 45, 1.0 / 30.0);
    for n in [
        "Clips:1:False:True",
        "Mix:25:10",
        "Layers:100:10",
        "Script:1:2:2:payload",
        "Destroyed:False",
        "Auto:10:True:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    let puppet = find(e, "Puppet");
    assert!(!e.animation().borrow().is_suspended(puppet)); // destroying the graph releases the Animator
    e.exit_play();
}

fn timeline(e: &Engine, root: &Path) {
    let move_x = e.db().borrow().ref_from_path("Assets/Anim/MoveX.anim");
    assert!(!move_x.is_empty());
    let tl = json!({"format": "zengine.timeline", "version": 1, "frameRate": 60, "tracks": [
        {"id": 1, "type": "Animation", "name": "Move", "clips": [{"start": 0, "duration": 1, "asset": move_x}]},
        {"id": 2, "type": "Activation", "name": "Show", "postPlayback": "Inactive", "clips": [{"start": 0.5, "duration": 0.5}]},
        {"id": 3, "type": "Signal", "name": "Signals", "markers": [{"time": 0.75, "name": "Boom", "method": "OnBoom", "parameter": "bang"}]},
        {"id": 4, "type": "ScaleTrack", "name": "Scale", "clips": [{"start": 0, "duration": 2, "data": {"scale": 3}}]}
    ]});
    write(&root.join("Assets/Anim/Intro.timeline"), &serde_json::to_string_pretty(&tl).unwrap());
    e.db().borrow_mut().refresh();
    write(
        &root.join("Assets/Scripts/TimelineProbe.cs"),
        r#"using ZEngine;
using ZEngine.Playables;
using ZEngine.Timeline;

public class ScaleClip : PlayableAsset
{
    public float scale = 1;
    public override Playable CreatePlayable(PlayableGraph g, GameObject owner)
    {
        var p = ScriptPlayable<ScaleBehaviour>.Create(g);
        p.GetBehaviour().scale = scale;
        return p;
    }
}
public class ScaleBehaviour : PlayableBehaviour
{
    public float scale;
    public override void ProcessFrame(Playable p, FrameData info, object data)
    {
        if (data is Transform t && info.weight > 0) t.localScale = new float3(1f) * scale;
    }
}
[TrackClipType(typeof(ScaleClip))]
[TrackBindingType(typeof(Transform))]
public class ScaleTrack : TrackAsset { }

public class Receiver : MonoBehaviour
{
    void OnBoom(string p) { new GameObject("Boom:" + p + ":" + (int)math.round((float)GameObject.Find("Director").GetComponent<PlayableDirector>().time * 100)); }
}

public class TimelineProbe : MonoBehaviour
{
    int frame;
    GameObject flag, puppet;
    void Start() { flag = GameObject.Find("Flag"); puppet = GameObject.Find("Puppet2"); }
    void Update()
    {
        frame++;
        var d = GameObject.Find("Director").GetComponent<PlayableDirector>();
        if (frame == 20)
        {
            float x = puppet.transform.localPosition.x;   // the timeline is at about 0.63 s here (it updates after Update)
            new GameObject("T20:" + (x > 5.5f && x < 7.5f) + ":" + (flag != null && flag.activeSelf) + ":" + puppet.transform.localScale.x + ":" + d.state + ":" + d.duration);
        }
        if (frame == 70)
            new GameObject("T70:" + flag.activeSelf + ":" + d.state + ":" + d.time);
    }
}
"#,
    );
    rebuild(e);
    let timeline_ref = e.db().borrow().ref_from_path("Assets/Anim/Intro.timeline");
    let (puppet, flag, dir) = {
        let mut s = e.scene().borrow_mut();
        let puppet = s.create("Puppet2", None);
        s.add_component(puppet, "Animator");
        let flag = s.create("Flag", None);
        s.set_active(flag, false);
        let dir_go = s.create("Director", None);
        let dir = s.add_component(dir_go, "PlayableDirector").unwrap();
        let d = s.get_as_mut::<PlayableDirector>(dir).unwrap();
        d.timeline = timeline_ref;
        d.wrap_mode = 2; // None: stop at the end
        d.bindings = json!({"1": {"$ref": puppet}, "2": {"$ref": flag}, "3": {"$ref": dir_go}, "4": {"$ref": puppet}});
        add_script(&mut s, dir_go, "Receiver");
        let probe = s.create("TimelineHost", None);
        add_script(&mut s, probe, "TimelineProbe");
        (puppet, flag, dir)
    };
    // Edit-mode preview at t = 0.75: half way through the move, flag shown.
    e.scripts().call(&json!({"cmd": "timelinePreview", "director": dir, "time": 0.75}));
    {
        let s = e.scene().borrow();
        assert!((s.transform(puppet).local_position.x - 7.5).abs() < 0.01, "{:?}", s.transform(puppet).local_position);
        assert!(s.get(flag).unwrap().active_self());
        assert!((s.transform(puppet).local_scale.x - 3.0).abs() < 0.01);
    }
    e.scripts().call(&json!({"cmd": "timelinePreviewStop"}));
    {
        let mut s = e.scene().borrow_mut();
        let mut t = s.transform_mut(puppet);
        t.local_position = Vec3::ZERO;
        t.local_scale = Vec3::ONE;
        drop(t);
        s.set_active(flag, true); // the activation track hides it until its clip starts
    }
    assert!(e.enter_play());
    tick(e, 75, 1.0 / 30.0);
    for n in names(e) {
        if n.starts_with("T20:") || n.starts_with("T70:") || n.starts_with("Boom") {
            println!("timeline probe: {n}");
        }
    }
    assert!(has(e, "T20:True:True:3:Playing:2"), "{:?}", names(e));
    assert!(!named(e, "Boom:bang:").is_empty());
    assert!(has(e, "T70:False:Paused:0")); // stopped at the end; the activation track leaves Flag inactive
    e.exit_play();
}

fn navigation(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/NavProbe.cs"),
        r#"using ZEngine;
using ZEngine.AI;

public class NavProbe : MonoBehaviour
{
    NavMeshAgent agent;
    int frame;
    void Start()
    {
        var ground = GameObject.CreatePrimitive(PrimitiveType.Cube);
        ground.transform.position = new float3(0, -0.5f, 0);
        ground.transform.localScale = new float3(20, 1, 20);
        var wall = GameObject.CreatePrimitive(PrimitiveType.Cube);
        wall.transform.position = new float3(0, 1, 0);
        wall.transform.localScale = new float3(0.5f, 2, 12);
        var surface = gameObject.AddComponent<NavMeshSurface>();
        new GameObject("Built:" + surface.BuildNavMesh());
        var path = new NavMeshPath();
        bool ok = NavMesh.CalculatePath(new float3(-5, 0, 0), new float3(5, 0, 0), NavMesh.AllAreas, path);
        new GameObject("Path:" + ok + ":" + path.status + ":" + (path.corners.Length >= 3));
        NavMeshHit hit;
        new GameObject("Sample:" + NavMesh.SamplePosition(new float3(0, 0, 0), out hit, 2f, NavMesh.AllAreas) + ":" + (hit.distance > 0.5f));
        new GameObject("Ray:" + NavMesh.Raycast(new float3(-5, 0, 0), new float3(5, 0, 0), out hit, NavMesh.AllAreas));
        new GameObject("Area:" + NavMesh.GetAreaFromName("Jump"));
        var a = new GameObject("Walker");
        a.transform.position = new float3(-5, 0, 0);
        agent = a.AddComponent<NavMeshAgent>();
        agent.speed = 6;
        agent.acceleration = 30;
        new GameObject("Dest:" + agent.SetDestination(new float3(5, 0, 0)) + ":" + agent.hasPath);
    }
    void Update()
    {
        frame++;
        if (frame == 200)
            new GameObject("Arrived:" + (agent.remainingDistance < 0.3f) + ":" + (math.distance(agent.transform.position, new float3(5, 0, 0)) < 0.4f) +
                           ":" + agent.isOnNavMesh + ":" + agent.pathStatus);
    }
}
"#,
    );
    rebuild(e);
    host(e, "NavHost", "NavProbe");
    assert!(e.enter_play());
    tick(e, 210, 1.0 / 30.0);
    for n in [
        "Built:True",
        "Path:True:PathComplete:True",
        "Sample:True:True",
        "Ray:True",
        "Area:2",
        "Dest:True:True",
        "Arrived:True:True:True:PathComplete",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
}

fn pointer(s: &PointerSample) {
    input::input().on_event(&InputEvent::Pointer(s.clone()));
}

fn touch_and_pen(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/TouchProbe.cs"),
        r#"using ZEngine;
using ZEngine.InputSystem;

public class TouchProbe : MonoBehaviour
{
    InputAction press;
    void Start() { press = new InputAction("Press", InputActionType.Button, "<Touchscreen>/primaryTouch/press"); press.Enable(); }
    void Update()
    {
        for (int i = 0; i < Input.touchCount; i++)
        {
            Touch t = Input.GetTouch(i);
            new GameObject("T" + t.fingerId + ":" + t.phase + ":" + (int)math.round(t.position.x) + "," + (int)math.round(t.position.y) +
                           ":d" + (int)math.round(t.deltaPosition.x) + ":tap" + t.tapCount);
        }
        if (press.WasPressedThisFrame()) new GameObject("ActionPressed");
        Pen p = Pen.current;
        if (p != null && p.tipPressedThisFrame) new GameObject("PenDown:" + (int)math.round(p.pressure * 100) + ":" + (int)math.round(p.tilt.x) + (p.barrelButton ? ":barrel" : ""));
        if (p != null && p.tipReleasedThisFrame) new GameObject("PenUp");
    }
}
"#,
    );
    rebuild(e);
    host(e, "TouchHost", "TouchProbe");
    e.screen_width.set(800);
    e.screen_height.set(600);
    e.input_origin.set(Vec2::new(0.0, 0.0));
    e.input_scale.set(1.0);
    e.input_enabled.set(true);
    assert!(e.enter_play());
    let step = || {
        e.tick(DT);
        input::new_frame();
    };
    step();
    // Two fingers down, one moves, both lift.
    let mut a = PointerSample { id: 11, position: Vec2::new(100.0, 500.0), ..Default::default() };
    pointer(&a);
    let mut b = PointerSample { id: 12, position: Vec2::new(300.0, 100.0), ..a.clone() };
    pointer(&b);
    step();
    a.position = Vec2::new(130.0, 500.0);
    pointer(&a);
    step();
    a.contact = false;
    b.contact = false;
    pointer(&a);
    pointer(&b);
    step();
    e.tick(DT);
    assert!(input::input().touches().is_empty());
    for n in [
        "T0:Began:100,100:d0:tap1", // y flipped: bottom-left origin
        "T1:Began:300,500:d0:tap1",
        "T0:Moved:130,100:d30:tap1",
        "T1:Stationary:300,500:d0:tap1",
        "T0:Ended:130,100:d0:tap1",
        "ActionPressed",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    // A quick second tap where the last finger lifted counts as a double tap.
    a.contact = true;
    a.id = 13;
    a.position = b.position;
    pointer(&a);
    step();
    assert!(has(e, "T0:Began:300,500:d0:tap2"), "{:?}", names(e));
    a.contact = false;
    pointer(&a);
    step();
    // Pen: hover, touch down with pressure and tilt, lift.
    let mut pen = PointerSample {
        kind: PointerKind::Pen,
        id: 20,
        position: Vec2::new(50.0, 50.0),
        contact: false,
        in_range: true,
        ..Default::default()
    };
    pointer(&pen);
    step();
    pen.contact = true;
    pen.pressure = 0.4;
    pen.tilt_x = 30.0;
    pen.barrel = true;
    pointer(&pen);
    step();
    pen.contact = false;
    pointer(&pen);
    step();
    assert!(has(e, "PenDown:40:30:barrel") && has(e, "PenUp"), "{:?}", names(e));
    pen.in_range = false;
    pointer(&pen);
    e.exit_play();
}

fn services(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/ServiceProbe.cs"),
        r#"using ZEngine;

[RequireComponent(typeof(Rigidbody))]
public class ServiceProbe : MonoBehaviour
{
    void Start()
    {
        PlayerPrefs.DeleteAll();
        PlayerPrefs.SetInt("score", 42);
        PlayerPrefs.SetString("name", "Ada Lovelace");
        PlayerPrefs.SetFloat("vol", 0.25f);
        PlayerPrefs.Save();
        Debug.DrawLine(float3.zero, new float3(1, 2, 3), Color.red, 5f);
        Application.targetFrameRate = 144;
        bool defaultCurVis = Cursor.visible;
        CursorLockMode defaultCurLock = Cursor.lockState;
        new GameObject("CursorDefault:" + defaultCurVis + ":" + defaultCurLock);
        var curRes = Screen.currentResolution;
        var allRes = Screen.resolutions;
        new GameObject("ScreenRes:" + curRes.width + "x" + curRes.height + "@" + curRes.refreshRate + ":" + allRes.Length + ":" + Screen.fullScreenMode);
        Screen.SetResolution(1920, 1080, FullScreenMode.ExclusiveFullScreen, 144);
        Cursor.visible = false;
        Cursor.lockState = CursorLockMode.Locked;
        new GameObject("Prefs:" + PlayerPrefs.GetInt("score") + ":" + PlayerPrefs.GetString("name") + ":" + PlayerPrefs.GetFloat("vol")
                       + ":" + PlayerPrefs.HasKey("nope") + ":" + PlayerPrefs.GetInt("nope", 7));
        new GameObject("Required:" + (GetComponent<Rigidbody>() != null));
        new GameObject("Product:" + Application.productName + ":" + (Application.persistentDataPath.Length > 0));
        var pad = Gamepad.isConnected;   // must not throw without a controller
        QualitySettings.streamingMipmapsActive = true;
        QualitySettings.streamingMipmapsMemoryBudget = 128f;
        QualitySettings.streamingMipmapsMaxLevelReduction = 3;
        new GameObject("Streaming:" + QualitySettings.streamingMipmapsActive + ":" + QualitySettings.streamingMipmapsMemoryBudget
                       + ":" + QualitySettings.streamingMipmapsMaxLevelReduction + ":" + Texture.currentTextureMemory
                       + ":" + Texture.streamingTextureCount);
        var smooth = new GameObject("Smooth camera").AddComponent<Camera>();
        var before = smooth.antiAliasing;
        smooth.antiAliasing = AntiAliasingMode.SMAA;
        QualitySettings.antiAliasing = AntiAliasingMode.TAA;
        new GameObject("AntiAliasing:" + before + ":" + smooth.antiAliasing + ":" + QualitySettings.antiAliasing);

        // Runtime GPU Mesh + Shader.SetGlobalTexture + Dropdown + FastTAA verification.
        var mesh = new Mesh { name = "ProcTri" };
        mesh.vertices = new[] { new float3(0, 0, 0), new float3(1, 0, 0), new float3(0, 1, 0) };
        mesh.uv = new[] { new float2(0, 0), new float2(1, 0), new float2(0, 1) };
        mesh.triangles = new[] { 0, 1, 2 };
        string mref = mesh.UploadMeshData();
        var procGo = new GameObject("ProcMeshHost");
        var pmr = procGo.AddComponent<MeshRenderer>();
        pmr.sharedMesh = mesh;
        Shader.SetGlobalTexture("_GlobalTestTex", "builtin:White");
        var ddCanvas = new GameObject("DdCanvas").AddComponent<ZEngine.UI.Canvas>();
        var dd = ZEngine.UI.Dropdown.Create(ddCanvas.transform, "ModeDd", float2.zero, float2.zero, new float2(0.5f, 0.5f), float2.zero, new float2(140f, 30f), new[] { "A", "B", "C" }, 1);
        dd.value = 2;
        smooth.antiAliasing = AntiAliasingMode.FastTAA;
        new GameObject("Upgrades:" + mref.StartsWith("mesh:") + ":" + (pmr.mesh == mref) + ":" + dd.value + ":" + smooth.antiAliasing);
    }
}
"#,
    );
    rebuild(e);
    assert!(e.scripts().has_type("ServiceProbe"));
    host(e, "ServiceHost", "ServiceProbe");
    e.current_resolution.set([1920, 1080, 144]);
    *e.available_resolutions.borrow_mut() = vec![[1280, 720, 60], [1920, 1080, 144]];
    e.fullscreen_mode.set(3);
    assert!(e.enter_play());
    tick(e, 3, DT);
    // No renderer lent here: the texture memory counters read 0.
    let streaming = "Streaming:True:128:3:0:0";
    let smoothing = "AntiAliasing:Default:SMAA:TAA";
    for n in [
        "Prefs:42:Ada Lovelace:0.25:False:7",
        "Required:True",
        "Product:SmokeProject:True",
        "CursorDefault:False:Locked",
        "ScreenRes:1920x1080@144:2:Windowed",
        "Upgrades:True:True:2:FastTAA",
        streaming,
        smoothing,
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    assert_eq!(
        zengine_render::shader::shader_globals().textures.get("_GlobalTestTex").map(String::as_str),
        Some("builtin:White")
    );
    zengine_render::shader::shader_globals().textures.clear();
    assert!(!e.debug_lines().is_empty());
    assert_eq!(e.target_frame_rate.get(), 144.0);
    assert_eq!(e.resolution_request.get(), [1920, 1080]);
    assert_eq!(e.fullscreen_mode_request.get(), 0);
    assert_eq!(e.refresh_rate_request.get(), 144);
    assert!(e.cursor_visible.get() == 0 && e.cursor_lock.get() == 1);
    {
        let p = e.active_pipeline();
        let ts = p.texture_streaming().expect("streaming on");
        assert_eq!((ts.budget_mb, ts.max_level_reduction), (128.0, 3));
        assert_eq!(p.antialiasing, 4);
    }
    let prefs_file = e.persistent_data_path().join("prefs.json");
    assert!(prefs_file.exists());
    e.exit_play();
    // Runtime pipeline mutations reset when leaving Play mode.
    assert!(!e.active_pipeline().texture_streaming);
    assert_eq!(e.active_pipeline().antialiasing, 0);
    assert!(e.cursor_visible.get() == 1 && e.cursor_lock.get() == 0); // reset when play stops
    assert!(e.debug_lines().is_empty());
    let _ = std::fs::remove_dir_all(e.persistent_data_path());
    e.target_frame_rate.set(-1.0);
}

/// The Cloth API: a chain made by a script drops onto a plane collider, and scripts see the animated bones.
fn cloth(e: &Engine, root: &Path) {
    write(
        &root.join("Assets/Scripts/ClothProbe.cs"),
        r#"using ZEngine;

public class ClothProbe : MonoBehaviour
{
    Cloth cloth;
    Transform tip;
    int frame;

    void Start()
    {
        var hair = new GameObject("HairRoot").transform;
        hair.position = new float3(0, 3, 0);
        tip = hair;
        for (int i = 1; i < 4; i++)
        {
            var bone = new GameObject("HairBone" + i).transform;
            bone.SetParent(tip, false);
            bone.localPosition = new float3(0.2f, 0, 0);
            tip = bone;
        }
        var floor = new GameObject("ClothFloor").AddComponent<ClothPlaneCollider>();
        floor.transform.position = new float3(0, 2.8f, 0);
        var ball = new GameObject("ClothBall").AddComponent<ClothSphereCollider>();
        ball.radius = 0.25f;
        var leg = new GameObject("ClothLeg").AddComponent<ClothCapsuleCollider>();
        leg.endRadius = 0.05f;
        cloth = gameObject.AddComponent<Cloth>();
        cloth.rootBones = new[] { hair };
        cloth.colliders = new[] { floor.gameObject };
        bool applied = cloth.ApplyPreset(ClothPreset.Skirt);
        cloth.restoration = 0f;
        cloth.collisionMode = ClothCollisionMode.Point;
        cloth.radius = 0.01f;
        cloth.springAxis = new float3(0, 1, 0);
        cloth.teleportMode = ClothTeleportMode.Keep;
        bool selfBefore = cloth.selfCollision;
        cloth.selfCollision = true;
        cloth.thickness = 0.02f;
        new GameObject("Self:" + selfBefore + ":" + cloth.selfCollision + ":" + cloth.thickness);
        new GameObject("Cloth:" + applied + ":" + (cloth.rootBones.Length == 1 && cloth.rootBones[0] == hair) + ":"
                       + (cloth.colliders.Length == 1 && cloth.colliders[0] == floor.gameObject) + ":" + cloth.clothType + ":"
                       + cloth.angleLimit + ":" + cloth.collisionMode + ":" + cloth.springAxis.y + ":" + cloth.teleportMode + ":"
                       + (GetComponent<Cloth>() == cloth) + ":" + cloth.fixedBones.Length + ":" + (cloth.targetRenderer == null));
        new GameObject("Colliders:" + ball.radius + ":" + leg.endRadius + ":" + leg.height + ":" + leg.direction);
        new GameObject("Early:" + cloth.GetParticlePositions(new float3[8]));
        var collar = new GameObject("Collar").AddComponent<SkinnedMeshRenderer>();
        var cuff = new GameObject("Cuff").AddComponent<SkinnedMeshRenderer>();
        var garment = new GameObject("Garment").AddComponent<Cloth>();
        garment.enabled = false;
        garment.clothType = ClothType.MeshCloth;
        bool soft = garment.ApplyPreset(ClothPreset.SoftBody) && garment.volumeStiffness == 0.9f
                    && garment.collisionMode == ClothCollisionMode.Edge;
        garment.volumeStiffness = 0.75f;
        garment.contactIterations = 5;
        garment.contactRelaxation = 0.95f;
        new GameObject("SoftBody:" + soft + ":" + garment.volumeStiffness + ":"
                       + garment.contactIterations + ":" + garment.contactRelaxation);
        int before = garment.additionalRenderers.Length;
        garment.additionalRenderers = new[] { cuff, collar };
        var parts = garment.additionalRenderers;
        new GameObject("Parts:" + before + ":" + parts.Length + ":" + (parts[0] == cuff) + ":" + (parts[1] == collar));
        bool running = !garment.paused;
        garment.paused = true;
        new GameObject("Paused:" + running + ":" + garment.paused);
    }

    void Update()
    {
        frame++;
        // A bone read in Update has its own pose again, not the simulated one.
        if (frame == 90) new GameObject("Pose:" + (math.abs(tip.position.y - 3f) < 0.001f) + ":" + cloth.particleCount);
        if (frame == 90)
        {
            var shown = new float3[8];
            var posed = new float3[8];
            int n = cloth.GetParticlePositions(shown), m = cloth.GetPosePositions(posed);
            // The root is pinned to the pose; the tip lies on the plane while the pose holds it level.
            bool root = math.distance(shown[0], new float3(0, 3, 0)) < 1e-4f && math.distance(posed[0], shown[0]) < 1e-5f;
            bool tips = shown[4].y < 2.86f && math.distance(posed[4], new float3(0.8f, 3, 0)) < 1e-4f;
            cloth.blendWeight = 0.5f;
            var half = new float3[2];
            int rest = cloth.GetParticlePositions(half, 4), past = cloth.GetParticlePositions(half, 5);
            bool between = math.distance(half[0], (shown[4] + posed[4]) * 0.5f) < 1e-4f;
            cloth.blendWeight = 1f;
            new GameObject("Particles:" + n + ":" + m + ":" + root + ":" + tips + ":" + rest + ":" + past + ":" + between);
        }
        if (frame == 91) cloth.AddVelocity(new float3(0, 0, 3.5f));
        if (frame == 130) cloth.ResetCloth();
    }
}
"#,
    );
    rebuild(e);
    host(e, "ClothHost", "ClothProbe");
    assert!(e.enter_play());
    tick(e, 89, DT);
    let tip_at = |e: &Engine| {
        let s = e.scene().borrow();
        s.position(find(e, "HairBone3"))
    };
    let resting = tip_at(e);
    assert!(resting.y > 2.8 && resting.y < 2.86, "the chain lies on the plane: {resting:?}");
    tick(e, 6, DT);
    let pushed = tip_at(e);
    assert!(pushed.z > resting.z + 0.02, "pushed: {resting:?} -> {pushed:?}");
    for n in [
        "Self:False:True:0.02",
        "Cloth:True:True:True:BoneCloth:90:Point:1:Keep:True:0:True",
        "Colliders:0.25:0.05:0.4:1",
        "Parts:0:2:True:True",
        "SoftBody:True:0.75:5:0.95",
        "Paused:True:True",
        "Pose:True:5",
        "Early:0",
        "Particles:5:5:True:True:1:0:True",
    ] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    tick(e, 35, DT);
    assert!((tip_at(e) - Vec3::new(0.6, 3.0, 0.0)).length() < 0.05, "reset: {:?}", tip_at(e));
    e.exit_play();
}

fn audio(e: &Engine, root: &Path) {
    // 1 s, 440 Hz, 16-bit mono WAV.
    let rate = 22050u32;
    let samples = rate;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    for i in 0..samples {
        let v = ((std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 8000.0) as i16;
        wav.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::create_dir_all(root.join("Assets/Audio")).unwrap();
    std::fs::write(root.join("Assets/Audio/tone.wav"), &wav).unwrap();
    e.db().borrow_mut().refresh();
    let clip = e.db().borrow().ref_from_path("Assets/Audio/tone.wav");
    assert!(!clip.is_empty());
    {
        let mut s = e.scene().borrow_mut();
        let speaker = s.create("Speaker", None);
        let src = s.add_component(speaker, "AudioSource").unwrap();
        let a = s.get_as_mut::<AudioSource>(src).unwrap();
        a.clip = clip;
        a.looping = true;
    }
    if !e.audio().borrow_mut().ensure_started() {
        println!("audio: no device available, skipped");
        return;
    }
    assert!(e.enter_play());
    tick(e, 10, DT);
    let src = {
        let s = e.scene().borrow();
        s.find_component::<AudioSource>(s.find_by_name("Speaker").unwrap()).unwrap()
    };
    assert!(e.audio().borrow().is_playing(src));
    e.exit_play();
}

fn ui_rect_and_collider_layers(e: &Engine, root: &Path) {
    let script = r#"
using ZEngine;
using ZEngine.UI;
using System;

public class UiRectAndLayersProbe : MonoBehaviour
{
    void Start()
    {
        var canvasGo = new GameObject("Canvas");
        var canvas = canvasGo.AddComponent<Canvas>();
        canvas.scaleMode = CanvasScaleMode.ScaleWithScreenSize;
        canvas.referenceResolution = new float2(1920f, 1080f);
        canvas.matchWidthOrHeight = 0.5f;
        var canvasRt = canvasGo.AddComponent<RectTransform>();

        var panelGo = new GameObject("Panel");
        panelGo.transform.SetParent(canvasGo.transform, false);
        var panelRt = panelGo.AddComponent<RectTransform>();
        panelRt.anchorMin = new float2(0f, 0f);
        panelRt.anchorMax = new float2(1f, 1f);
        panelRt.sizeDelta = float2.zero;
        panelRt.pivot = new float2(0.5f, 0.5f);

        Rect pr = panelRt.rect;
        bool rectOk = MathF.Abs(pr.width - 1920f) < 1f && MathF.Abs(pr.height - 1080f) < 1f
            && MathF.Abs(pr.x + 960f) < 1f && MathF.Abs(pr.y + 540f) < 1f;
        new GameObject($"Rect:{rectOk}");

        bool okCenter = RectTransformUtility.ScreenPointToLocalPointInRectangle(
            panelRt, new float2(Screen.width * 0.5f, Screen.height * 0.5f), null, out float2 lc);
        bool okTopRight = RectTransformUtility.ScreenPointToLocalPointInRectangle(
            panelRt, new float2(Screen.width, Screen.height), null, out float2 ltr);
        bool utilOk = okCenter && okTopRight
            && MathF.Abs(lc.x) < 1f && MathF.Abs(lc.y) < 1f
            && MathF.Abs(ltr.x - 960f) < 1f && MathF.Abs(ltr.y - 540f) < 1f
            && RectTransformUtility.RectangleContainsScreenPoint(panelRt, new float2(Screen.width * 0.5f, Screen.height * 0.5f));
        new GameObject($"Util:{utilOk}");

        var camGo = new GameObject("Cam");
        var cam = camGo.AddComponent<Camera>();
        cam.pixelRect = new Rect(0f, 0f, Screen.width * 0.5f, Screen.height * 0.5f);
        Rect cpr = cam.pixelRect;
        bool camOk = MathF.Abs(cpr.width - Screen.width * 0.5f) <= 1f && MathF.Abs(cpr.height - Screen.height * 0.5f) <= 1f;
        new GameObject($"CamPixelRect:{camOk}");

        var boxGo = new GameObject("Box2D");
        var col = boxGo.AddComponent<BoxCollider2D>();
        col.includeLayers = 1 << 3;
        col.excludeLayers = 1 << 5;
        bool maskOk = col.includeLayers.value == (1 << 3) && col.excludeLayers.value == (1 << 5);
        new GameObject($"ColLayers:{maskOk}");
    }
}
"#;
    write(&root.join("Assets/Scripts/UiRectAndLayersProbe.cs"), script);
    rebuild(e);
    host(e, "UiRectHost", "UiRectAndLayersProbe");
    e.screen_width.set(960);
    e.screen_height.set(540);
    assert!(e.enter_play());
    tick(e, 2, DT);
    for n in ["Rect:True", "Util:True", "CamPixelRect:True", "ColLayers:True"] {
        assert!(has(e, n), "{n} missing: {:?}", names(e));
    }
    e.exit_play();
}
