use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zengine_math::Vec2;
use zengine_platform::input::{GamepadSnapshot, PointerKind};
use zengine_platform::{
    DirectoryWatcher, FrameLimiter, InputEvent, InputState, JobSystem, Key, PointerSample, Profiler, TouchPhase, crash,
    http,
};

#[test]
fn keys_and_mouse_edges() {
    let mut s = InputState::default();
    s.on_event(&InputEvent::Key { key: Key::W, down: true });
    assert!(s.is_key_down(Key::W) && s.is_key_pressed(Key::W));
    assert!(s.key_down(b'W' as i32) && s.key_pressed(b'W' as i32));
    s.new_frame(None);
    assert!(s.is_key_down(Key::W) && !s.is_key_pressed(Key::W));
    s.on_event(&InputEvent::Key { key: Key::W, down: false });
    assert!(s.is_key_released(Key::W) && !s.is_key_down(Key::W));

    s.on_event(&InputEvent::MouseMove(Vec2::new(10.0, 10.0)));
    s.on_event(&InputEvent::MouseMove(Vec2::new(13.0, 6.0)));
    s.on_event(&InputEvent::RawMotion(Vec2::new(1.0, 1.0)));
    assert_eq!(s.mouse_delta(), Vec2::new(4.0, -3.0));
    s.on_event(&InputEvent::MouseButton { button: 1, down: true });
    s.on_event(&InputEvent::Wheel(2.0));
    s.on_event(&InputEvent::Char('я'));
    s.on_event(&InputEvent::Char('\u{8}')); // backspace is not text
    assert!(s.mouse_pressed(1) && s.wheel() == 2.0 && s.chars() == ['я']);
    s.on_event(&InputEvent::FocusLost);
    assert!(!s.mouse_down(1));
    s.new_frame(None);
    assert_eq!((s.mouse_delta(), s.wheel(), s.chars().len()), (Vec2::default(), 0.0, 0));
}

#[test]
fn gamepad_keys_alias_buttons() {
    let mut s = InputState::default();
    let mut pad = GamepadSnapshot { connected: true, ..Default::default() };
    pad.buttons[0] = true;
    pad.axes[4] = 0.5;
    s.new_frame(Some(pad));
    assert!(s.gamepad_connected() && s.gamepad_button_pressed(0) && s.key_pressed(330) && s.key_down(330));
    assert_eq!(s.gamepad_axis(4), 0.5);
    s.new_frame(Some(pad));
    assert!(s.key_down(330) && !s.key_pressed(330));
}

#[test]
fn touches_fingers_and_taps() {
    let mut s = InputState::default();
    let touch = |id: i32, x: f32, contact: bool| PointerSample {
        id,
        position: Vec2::new(x, 0.0),
        contact,
        ..Default::default()
    };
    s.on_pointer_at(&touch(7, 0.0, true), 1.0);
    s.on_pointer_at(&touch(9, 100.0, true), 1.0);
    assert_eq!(s.touches().iter().map(|t| t.finger_id).collect::<Vec<_>>(), [0, 1]);
    assert!(s.touches().iter().all(|t| t.phase == TouchPhase::Began));
    s.new_frame(None);
    s.on_pointer_at(&touch(7, 5.0, true), 1.05);
    assert_eq!((s.touches()[0].phase, s.touches()[0].delta), (TouchPhase::Moved, Vec2::new(5.0, 0.0)));
    s.on_pointer_at(&touch(7, 5.0, false), 1.1);
    assert_eq!(s.touches()[0].phase, TouchPhase::Ended);
    s.new_frame(None);
    assert_eq!(s.touches().len(), 1); // the ended touch was listed for one frame
    // A second tap close by, soon after: tap count 2, and finger 0 is free again.
    s.on_pointer_at(&touch(11, 8.0, true), 1.2);
    let t = s.touches().last().unwrap();
    assert_eq!((t.finger_id, t.tap_count), (0, 2));

    let pen =
        PointerSample { kind: PointerKind::Pen, position: Vec2::new(3.0, 4.0), pressure: 0.25, ..Default::default() };
    s.on_pointer_at(&pen, 2.0);
    assert!(s.pen().tip_pressed && s.pen().contact && s.pen().pressure == 0.25);
}

#[test]
fn key_mapping_matches_platform_and_wire_codes() {
    use winit::keyboard::KeyCode;
    assert_eq!(Key::from_keycode(KeyCode::KeyA), Some(Key::A));
    assert_eq!(Key::from_keycode(KeyCode::Digit7), Some(Key::Digit7));
    assert_eq!(Key::from_keycode(KeyCode::F12), Some(Key::F12));
    assert_eq!(Key::from_keycode(KeyCode::ShiftRight), Some(Key::ShiftRight));
    assert_eq!(Key::ShiftRight.generic_modifier(), Some(Key::Shift));
    assert_eq!(Key::A.to_wire_code(), b'A');
    assert_eq!(Key::F12.to_wire_code(), 0x7B);
}

#[test]
fn parallel_for_visits_every_index_once() {
    let hits: Vec<AtomicUsize> = (0..10_000).map(|_| AtomicUsize::new(0)).collect();
    JobSystem::get().parallel_for(hits.len(), |i| {
        hits[i].fetch_add(1, Ordering::Relaxed);
    });
    assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));

    // Nested parallel_for from inside workers must not deadlock.
    let nested = AtomicUsize::new(0);
    JobSystem::get().parallel_for(32, |_| {
        JobSystem::get().parallel_for(16, |_| {
            nested.fetch_add(1, Ordering::Relaxed);
        });
    });
    assert_eq!(nested.load(Ordering::Relaxed), 32 * 16);

    let r = std::panic::catch_unwind(|| JobSystem::get().parallel_for(64, |i| assert!(i != 40, "boom")));
    assert!(r.is_err());
    // The pool still works after a panic.
    let n = AtomicUsize::new(0);
    JobSystem::get().parallel_for(100, |_| {
        n.fetch_add(1, Ordering::Relaxed);
    });
    assert_eq!(n.load(Ordering::Relaxed), 100);
}

#[test]
fn profiler_history() {
    let mut p = Profiler::default();
    p.add("Update", 2.0);
    p.add("Update", 1.0);
    p.add("Render", 4.0);
    p.next_frame();
    assert_eq!(p.tracks()[0].name, "Update");
    assert_eq!((p.tracks()[0].last, p.tracks()[1].peak), (3.0, 4.0));
    assert_eq!(p.write_index(), 1);
    {
        let _s = zengine_platform::profile!("ScopeTest");
    }
    assert!(Profiler::get().tracks().iter().any(|t| t.name == "ScopeTest"));
}

#[test]
fn profiler_nesting_calls_pause_and_csv() {
    let mut p = Profiler::default();
    p.add_in("Outer", None, 5.0);
    p.add_in("Inner", Some("Outer"), 1.0);
    p.add_in("Inner", Some("Outer"), 2.0);
    p.add("Frame", 6.0);
    p.next_frame();
    let inner = p.track("Inner").unwrap();
    assert_eq!((inner.parent, inner.last, inner.last_calls, inner.average), (Some("Outer"), 3.0, 2, 3.0));
    // A paused frame is dropped, not added to the next one.
    p.add("Frame", 100.0);
    p.discard_frame();
    p.add("Frame", 7.0);
    p.next_frame();
    let frame = p.track("Frame").unwrap();
    assert_eq!((frame.last, frame.history[p.slot(1)], p.recorded()), (7.0, 6.0, 2));
    let csv = p.to_csv();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines, ["frame,Outer,Inner,Frame", "0,5.0000,3.0000,6.0000", "1,0.0000,0.0000,7.0000"]);
    // Scopes nest through the thread's scope stack.
    {
        let _a = zengine_platform::profile!("NestOuter");
        let _b = zengine_platform::profile!("NestInner");
    }
    assert_eq!(Profiler::get().track("NestInner").and_then(|t| t.parent), Some("NestOuter"));
    assert_eq!(Profiler::get().track("NestOuter").and_then(|t| t.parent), None);
}

static TRACE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn profiler_frame_correlation_recording_compare_and_exports() {
    let _guard = TRACE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_trace = zengine_platform::profiler::trace_enabled();
    zengine_platform::profiler::set_trace_enabled(true);
    let mut p = Profiler::default();
    p.add("Frame", 10.0);
    p.next_frame();
    // Correlate GPU spans to frame 0 even after frame 1 has started.
    p.add_gpu_span_for_frame(0, "GPU.Main", None, 4.0, 100.0, 4000.0, 0);
    p.add_gpu_span_for_frame(0, "GPU.Opaque", Some("GPU.Main"), 2.5, 120.0, 2500.0, 1);
    // Root sum must NOT double-count GPU.Opaque inside GPU.Main.
    assert!((p.gpu_root_sum_for_slot(p.slot(0)) - 4.0).abs() < 1e-4);
    assert_eq!(p.counters(0).unwrap().gpu_ms, 4.0);
    assert_eq!(p.last_gpu_root_ms, 4.0);
    assert_eq!(p.frame_spans(0).len(), 2);

    let trace = p.to_chrome_trace_json();
    assert!(trace.contains("\"traceEvents\"") && trace.contains("GPU.Main") && trace.contains("GPU.Opaque"));

    let folded = p.to_folded_stacks();
    assert!(folded.contains("GPU;GPU.Main;GPU.Opaque"), "{folded}");

    let rec_a =
        p.snapshot_recording(zengine_platform::profiler::RecordingMeta { target: "Test".into(), ..Default::default() });
    p.add("Frame", 15.0);
    p.add_explicit("Render.Scene", None, 8.0);
    p.next_frame();
    // Advancing to a new frame whose GPU timestamps have not harvested yet must keep last_gpu_root_ms.
    assert_eq!(p.last_gpu_root_ms, 4.0);
    let rec_b = p.snapshot_recording(zengine_platform::profiler::RecordingMeta::default());
    let diff = zengine_platform::profiler::compare_recordings(&rec_a, &rec_b);
    assert!(diff.new_avg_ms > diff.base_avg_ms);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cap.zprof.json");
    zengine_platform::profiler::save_recording(&rec_a, &path).unwrap();
    let loaded = zengine_platform::profiler::load_recording(&path).unwrap();
    assert_eq!(loaded.meta.target, "Test");
    assert_eq!(loaded.counters.len(), 1);
    zengine_platform::profiler::set_trace_enabled(prev_trace);
}

#[test]
fn profiler_tracing_disabled_by_default() {
    let _guard = TRACE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Unless enabled explicitly or via `start_recording`, span recording skips per-scope allocations.
    assert!(!zengine_platform::profiler::trace_enabled());
    let mut p = Profiler::default();
    p.add("Frame", 4.0);
    p.next_frame();
    p.add_gpu_span_for_frame(0, "GPU.Main", None, 2.0, 0.0, 2000.0, 0);
    assert!((p.gpu_root_sum_for_slot(p.slot(0)) - 2.0).abs() < 1e-4);
    assert!(p.frame_spans(0).is_empty());
}

#[test]
fn frame_limiter_caps_rate() {
    let mut f = FrameLimiter::new();
    let start = Instant::now();
    for _ in 0..6 {
        f.wait(200.0);
    }
    assert!(start.elapsed() >= Duration::from_millis(28));
}

#[test]
fn watcher_reports_new_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = DirectoryWatcher::default();
    assert!(w.watch(&[dir.path().to_path_buf()]));
    std::fs::write(dir.path().join("new.txt"), "x").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while Instant::now() < deadline && !seen.iter().any(|p: &std::path::PathBuf| p.ends_with("new.txt")) {
        seen.extend(w.take_changes().unwrap_or_default());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(seen.iter().any(|p| p.ends_with("new.txt")), "{seen:?}");
    assert!(!w.watch(&[dir.path().join("missing")]));
}

#[test]
fn crash_reports_are_pending_until_acknowledged() {
    let dir = tempfile::tempdir().unwrap();
    zengine_core::log::info("before the crash");
    let r = crash::write_crash_report(dir.path(), "TestApp", "manual report");
    assert!(r.summary.starts_with("TestApp crash report\n") && r.summary.contains("Reason: manual report"));
    let pending = crash::pending_crash_reports(dir.path());
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].summary.trim_end(), r.summary.trim_end());
    let text = std::fs::read_to_string(r.folder.join("crash.txt")).unwrap();
    assert!(text.contains("before the crash"));
    #[cfg(windows)]
    {
        let dump = std::fs::read(r.folder.join("crash.dmp")).unwrap();
        assert!(dump.starts_with(b"MDMP") && dump.len() > 4096, "{} bytes", dump.len());
    }
    crash::acknowledge_crash_reports(dir.path());
    assert!(crash::pending_crash_reports(dir.path()).is_empty());
}

/// Set in a test `run_alone` runs again. The panic hook and the crash handler belong to the process, so a panic of
/// another test would count in these, and a dump that hangs stops any watcher in the process with it.
const ALONE: &str = "ZENGINE_TEST_ALONE";

fn run_alone(test: &str, value: &std::path::Path) -> std::process::ExitStatus {
    let mut alone = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(ALONE, value)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = alone.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            alone.kill().unwrap();
            panic!("{test} froze");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_panic_the_code_catches_is_no_crash() {
    if std::env::var_os(ALONE).is_none() {
        let status = run_alone("platform::a_panic_the_code_catches_is_no_crash", std::path::Path::new("1"));
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    crash::install_crash_handler(dir.path(), "TestApp", None);
    let caught = zengine_core::panics::catch(|| panic!("the device was lost"));
    assert_eq!(caught, Err::<(), _>("the device was lost".to_string()));
    assert!(crash::pending_crash_reports(dir.path()).is_empty());
    assert!(!zengine_core::panics::caught_here());
    // Anything else is reported.
    let _ = std::panic::catch_unwind(|| panic!("a crash"));
    assert_eq!(crash::pending_crash_reports(dir.path()).len(), 1);
}

#[cfg(windows)]
#[test]
fn an_access_violation_leaves_a_dump_with_the_exception() {
    if let Some(dir) = std::env::var_os(ALONE) {
        crash::install_crash_handler(std::path::Path::new(&dir), "TestApp", None);
        // SAFETY: not safe at all, that is the point.
        unsafe { std::ptr::null::<u8>().read_volatile() };
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    assert!(!run_alone("platform::an_access_violation_leaves_a_dump_with_the_exception", dir.path()).success());
    let pending = crash::pending_crash_reports(dir.path());
    assert_eq!(pending.len(), 1);
    assert!(pending[0].summary.contains("EXCEPTION_ACCESS_VIOLATION"), "{}", pending[0].summary);
    let dump = std::fs::read(pending[0].folder.join("crash.dmp")).unwrap();
    let u32_at = |at: usize| u32::from_le_bytes(dump[at..at + 4].try_into().unwrap()) as usize;
    assert!(dump.starts_with(b"MDMP"));
    const EXCEPTION_STREAM: usize = 6;
    assert!((0..u32_at(8)).any(|i| u32_at(u32_at(12) + 12 * i) == EXCEPTION_STREAM));
}

#[test]
fn reports_written_at_once_do_not_freeze_each_other() {
    if std::env::var_os(ALONE).is_none() {
        let status = run_alone("platform::reports_written_at_once_do_not_freeze_each_other", std::path::Path::new("1"));
        assert!(status.success());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..8 {
                    crash::write_crash_report(dir.path(), "TestApp", "at once");
                }
            });
        }
    });
    assert!(!crash::pending_crash_reports(dir.path()).is_empty());
}

#[test]
fn http_file_urls_and_images() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a b.png");
    image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255])).save(&p).unwrap();
    let url = format!("file:///{}", p.to_string_lossy().replace('\\', "/").trim_start_matches('/').replace(' ', "%20"));
    let id = http::begin(http::HttpRequestSpec { url, ..Default::default() });
    let deadline = Instant::now() + Duration::from_secs(5);
    while http::poll(id).0 == http::PollState::Running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let res = http::result(id).expect("finished");
    assert_eq!(res.kind, http::HttpResultKind::Success, "{}", res.error);
    let (w, h, px) = http::decode_image(&res.body).unwrap();
    assert_eq!((w, h, &px[..4]), (3, 2, &[1u8, 2, 3, 255][..]));
    http::release(id);
    assert_eq!(http::poll(id).0, http::PollState::UnknownId);

    let bad = http::fetch(http::HttpRequestSpec { url: "gopher://x".into(), ..Default::default() });
    assert_eq!(bad.kind, http::HttpResultKind::ConnectionError);
    let post = http::fetch(http::HttpRequestSpec {
        method: "POST".into(),
        url: "file:///nowhere".into(),
        ..Default::default()
    });
    assert!(post.error.contains("Only GET"));
}

#[test]
fn gamepad_type_classification() {
    use zengine_platform::input::{GamepadType, classify_gamepad};
    assert_eq!(classify_gamepad(0x054C, 0x09CC, "Wireless Controller"), GamepadType::DualShock);
    assert_eq!(classify_gamepad(0x054C, 0x0CE6, "DualSense Wireless Controller"), GamepadType::DualSense);
    assert_eq!(classify_gamepad(0x045E, 0x02EA, "Xbox One S Controller"), GamepadType::Xbox);
    assert_eq!(classify_gamepad(0x057E, 0x2009, "Pro Controller"), GamepadType::Switch);
    assert_eq!(classify_gamepad(0, 0, "PS5 Controller"), GamepadType::DualSense);
    assert_eq!(classify_gamepad(0, 0, "XInput Controller #1"), GamepadType::Xbox);
    assert_eq!(classify_gamepad(0x1234, 0x5678, "Arcade Stick"), GamepadType::Generic);
}
