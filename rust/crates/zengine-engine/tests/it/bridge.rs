//! The native function table called directly (no .NET needed): marshalling and return conventions of the object,
//! component, property and transform functions, edit-mode picking, `service_k` services (UI Toolkit elements,
//! tilemaps, layers, scenes), owned-buffer `alloc_reply` / `free_buf`, and panics stopped at the boundary.

use std::ffi::{CStr, CString, c_char};
use std::path::Path;
use std::rc::Rc;

use zengine_engine::{Engine, EngineConfig, create_project_on_disk, native_api};
use zengine_math::Vec3;
use zengine_scene::components::{MeshRenderer, ParticleSystem, ScriptComponent, Tilemap};
use zengine_script::NativeApi;

fn engine(root: &Path) -> Rc<Engine> {
    let e = Engine::new();
    assert!(e.initialize(EngineConfig {
        project_root: root.to_path_buf(),
        audio: false,
        graphics: false,
        ..Default::default()
    }));
    e
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

/// `service_key` + `service_k` with a 4 KiB string buffer: (return value, number result, string result).
fn call(api: &NativeApi, service: &str, a1: &str, a2: &str, f: f32) -> (i32, f32, String) {
    let mut result = -12345.0f32;
    let mut buf = vec![0 as c_char; 4096];
    let (s, k, v) = (c(service), c(a1), c(a2));
    // SAFETY: NUL-terminated strings and a buffer of the given size.
    let key = unsafe { api.service_key.unwrap()(s.as_ptr()) };
    let n = unsafe {
        api.service_k.unwrap()(key, k.as_ptr(), v.as_ptr(), f, &mut result, buf.as_mut_ptr(), buf.len() as i32)
    };
    // SAFETY: the bridge terminates the string.
    let text = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned();
    (n, result, text)
}

fn string(f: unsafe extern "C" fn(u32, *mut c_char, i32) -> i32, id: u32, cap: i32) -> (i32, String) {
    let mut buf = vec![0 as c_char; cap.max(1) as usize];
    // SAFETY: `cap` bytes.
    let n = unsafe { f(id, buf.as_mut_ptr(), cap) };
    // SAFETY: terminated by the bridge.
    (n, unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned())
}

#[test]
fn native_table_without_managed_code() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("BridgeProject");
    assert!(create_project_on_disk(&root, "BridgeProject"));
    let e = engine(&root);
    let api = native_api();

    // ---- objects ----
    let name = c("Probe");
    // SAFETY (whole test): the arguments follow the NativeApi conventions.
    let go = unsafe { api.go_create.unwrap()(name.as_ptr(), 0) };
    assert_ne!(go, 0);
    let child = unsafe { api.go_create.unwrap()(std::ptr::null(), go) };
    assert_eq!(e.scene().borrow().transform(child).parent(), Some(go));
    assert_eq!(string(api.go_get_name.unwrap(), child, 64).1, "GameObject");
    // Truncated copies report the full length.
    assert_eq!(string(api.go_get_name.unwrap(), go, 3), (5, "Pr".into()));
    assert_eq!(string(api.go_get_tag.unwrap(), go, 64).1, "Untagged");
    let cube = unsafe { api.go_create_primitive.unwrap()(0) };
    assert_eq!(unsafe { api.go_create_primitive.unwrap()(6) }, 0);
    {
        let s = e.scene().borrow();
        assert_eq!(s.get(cube).unwrap().name, "Cube");
        assert_eq!(s.get_component::<MeshRenderer>(cube).unwrap().mesh, "builtin:Cube");
        assert!(s.find_component_by_name(cube, "BoxCollider").is_some());
    }
    // The Transform is component 0.
    assert_eq!(unsafe { api.go_component_count.unwrap()(cube) }, 3);
    let tf = unsafe { api.go_component_at.unwrap()(cube, 0) };
    assert_eq!(tf, e.scene().borrow().transform(cube).id);
    assert_eq!(string(api.comp_get_type.unwrap(), tf, 64).1, "Transform");
    assert_eq!(
        string(api.comp_get_type.unwrap(), unsafe { api.go_component_at.unwrap()(cube, 1) }, 64).1,
        "MeshRenderer"
    );
    assert_eq!(unsafe { api.comp_get_game_object.unwrap()(tf) }, cube);
    assert_eq!(unsafe { api.comp_get_enabled.unwrap()(tf) }, 1);
    let tag = c("Player");
    unsafe { api.go_set_tag.unwrap()(cube, tag.as_ptr()) };
    assert_eq!(unsafe { api.go_find_with_tag.unwrap()(tag.as_ptr()) }, cube);

    // ---- properties (through `prop_key` / `prop_get_k` / `prop_set_k`) ----
    let light = unsafe { api.go_add_component.unwrap()(go, c("Light").as_ptr()) };
    assert_ne!(light, 0);
    let pk = |name: &str| unsafe { api.prop_key.unwrap()(c(name).as_ptr()) };
    let pget = api.prop_get_k.unwrap();
    let pset = api.prop_set_k.unwrap();
    let k_int = pk("intensity");
    let v_int = 2.5f32;
    assert_eq!(unsafe { pset(light, k_int, 0, &v_int, 0, std::ptr::null()) }, 1);
    let mut f = 0.0;
    assert_eq!(unsafe { pget(light, k_int, 0, &mut f, std::ptr::null_mut(), std::ptr::null_mut(), 0) }, 1);
    assert_eq!(f, 2.5);
    assert_eq!(unsafe { pget(light, pk("nope"), 0, &mut f, std::ptr::null_mut(), std::ptr::null_mut(), 0) }, 0);
    let mut col = [0.0f32; 4];
    let k_col = pk("color");
    assert_eq!(unsafe { pset(light, k_col, 4, [1.0, 0.5, 0.25, 1.0].as_ptr(), 0, std::ptr::null()) }, 1);
    assert_eq!(unsafe { pget(light, k_col, 4, col.as_mut_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), 0) }, 1);
    assert_eq!(col, [1.0, 0.5, 0.25, 1.0]);
    // Transform properties; strings return -1 when missing.
    assert_eq!(unsafe { pset(tf, pk("position"), 3, [1.0, 2.0, 3.0].as_ptr(), 0, std::ptr::null()) }, 1);
    assert_eq!(e.scene().borrow().position(cube), Vec3::new(1.0, 2.0, 3.0));
    let mut buf = [0 as c_char; 8];
    assert_eq!(
        unsafe { pget(light, pk("nope"), 5, std::ptr::null_mut(), std::ptr::null_mut(), buf.as_mut_ptr(), 8) },
        -1
    );
    let mesh = unsafe { api.go_component_at.unwrap()(cube, 1) };
    let mut mbuf = [0 as c_char; 64];
    let n = unsafe { pget(mesh, pk("mesh"), 5, std::ptr::null_mut(), std::ptr::null_mut(), mbuf.as_mut_ptr(), 64) };
    assert_eq!(n, "builtin:Cube".len() as i32);

    // ---- transforms ----
    unsafe { api.tf_set_parent.unwrap()(cube, go, 1) };
    unsafe { api.tf_set_position.unwrap()(go, [10.0, 0.0, 0.0].as_ptr()) };
    let mut p = [0.0f32; 3];
    unsafe { api.tf_get_position.unwrap()(cube, p.as_mut_ptr()) };
    assert_eq!(p, [11.0, 2.0, 3.0]);
    unsafe { api.tf_get_local_position.unwrap()(cube, p.as_mut_ptr()) };
    assert_eq!(p, [1.0, 2.0, 3.0]);
    assert_eq!(unsafe { api.tf_child_count.unwrap()(go) }, 2);
    assert_eq!(unsafe { api.tf_get_child.unwrap()(go, 1) }, cube);
    assert_eq!(unsafe { api.tf_sibling_index.unwrap()(cube) }, 1);
    let (n, ..) = call(&api, "tf.setSibling", &cube.to_string(), "", 0.0);
    assert_eq!(n, 1);
    assert_eq!(unsafe { api.tf_sibling_index.unwrap()(cube) }, 0);
    // Unknown objects are ignored.
    unsafe { api.tf_get_position.unwrap()(99999, p.as_mut_ptr()) };
    assert_eq!(unsafe { api.go_exists.unwrap()(99999) }, 0);

    // ---- edit-mode picking (no physics world) ----
    let mut hit = [0.0f32; 7];
    let mut obj = 0u32;
    let r = unsafe {
        api.phys_raycast.unwrap()(
            [11.0, 20.0, 3.0].as_ptr(),
            [0.0, -1.0, 0.0].as_ptr(),
            0.0,
            hit.as_mut_ptr(),
            &mut obj,
        )
    };
    assert!(r == 1 && obj == cube && (hit[0] - 17.5).abs() < 1e-3, "{hit:?}");

    // ---- particles through comp_call ----
    let ps = unsafe { api.go_add_component.unwrap()(go, c("ParticleSystem").as_ptr()) };
    let mut res = 0.0;
    let empty = c("");
    assert_eq!(unsafe { api.comp_call.unwrap()(ps, c("Emit").as_ptr(), empty.as_ptr(), 5.0, &mut res) }, 1);
    assert_eq!(unsafe { api.comp_call.unwrap()(ps, c("ParticleCount").as_ptr(), empty.as_ptr(), 0.0, &mut res) }, 1);
    assert_eq!(res, 5.0);
    assert_eq!(e.scene().borrow().get_as::<ParticleSystem>(ps).unwrap().particles.len(), 5);
    assert_eq!(unsafe { api.comp_call.unwrap()(ps, c("Nope").as_ptr(), empty.as_ptr(), 0.0, &mut res) }, 0);

    // ---- direct time, app, audio and nav FFI ----
    assert_eq!(unsafe { api.app_flags.unwrap()() } & 1, 0);
    unsafe { api.time_extra.unwrap()(4, 0.02) };
    assert!((unsafe { api.time_extra.unwrap()(3, 0.0) } - 0.02).abs() < 1e-6);
    let mut vol = 0.0f32;
    assert_eq!(unsafe { api.audio_mixer.unwrap()(1, std::ptr::null(), 0.5, std::ptr::null_mut()) }, 1);
    assert_eq!(unsafe { api.audio_mixer.unwrap()(0, std::ptr::null(), 0.0, &mut vol) }, 1);
    assert!((vol - 0.5).abs() < 1e-6);
    assert_eq!(unsafe { api.nav_area.unwrap()(0, 0, c("Walkable").as_ptr(), std::ptr::null_mut()) }, 0);
    let mut cost = 2.5f32;
    assert_eq!(unsafe { api.nav_area.unwrap()(2, 0, std::ptr::null(), &mut cost) }, 1);
    cost = 0.0;
    assert_eq!(unsafe { api.nav_area.unwrap()(1, 0, std::ptr::null(), &mut cost) }, 1);
    assert!((cost - 2.5).abs() < 1e-6);

    // ---- engine services ----
    assert_eq!(call(&api, "layer.nameToLayer", "Water", "", 0.0).1, 4.0);
    assert_eq!(call(&api, "layer.layerToName", "5", "", 0.0).2, "UI");
    assert_eq!(call(&api, "no.such.service", "", "", 0.0).0, 0);
    let script = e.scene().borrow_mut().add_component(go, "Script").unwrap();
    let (n, _, _) = call(&api, "script.setFields", &script.to_string(), r#"{"speed": 3}"#, 0.0);
    assert_eq!(n, 1);
    assert!(e.scene_dirty());
    assert_eq!(e.scene().borrow().get_as::<ScriptComponent>(script).unwrap().fields["speed"], 3);
    let (n, _, text) = call(&api, "script.getFields", &script.to_string(), "", 0.0);
    assert_eq!((n, text.as_str()), (12, r#"{"speed":3}"#)); // long replies: length + 1

    // Tilemaps.
    let map = {
        let mut s = e.scene().borrow_mut();
        let grid = s.create("Grid", None);
        s.add_component(grid, "Grid");
        let m = s.create("Map", Some(grid));
        s.add_component(m, "Tilemap").unwrap()
    };
    let k = map.to_string();
    assert_eq!(call(&api, "tile.box", &k, "0 0 2 1 0 builtin:white", 0.0).0, 1);
    assert_eq!(call(&api, "tile.count", &k, "", 0.0).1, 6.0);
    assert_eq!(call(&api, "tile.get", &k, "1 1", 0.0).2, "builtin:white");
    assert_eq!(call(&api, "tile.bounds", &k, "", 0.0).2, "0 0 2 1");
    assert_eq!(call(&api, "tile.toWorld", &k, "2 1", 0.0).2, "2.5 1.5 0");
    assert_eq!(call(&api, "tile.toCell", &k, "-0.5 3.25 0", 0.0).2, "-1 3");
    call(&api, "tile.set", &k, "1 1 0 -", 0.0);
    assert_eq!(e.scene().borrow().get_as::<Tilemap>(map).unwrap().cell_count(), 5);

    // UI Toolkit elements created, attached, styled, queried and released by handle.
    let h = |s: &str, k: &str, v: &str| call(&api, s, k, v, 0.0);
    let parent = h("uitk.create", "VisualElement", "").1 as u32;
    let label = h("uitk.create", "Label", "").1 as u32;
    assert!(parent != 0 && label != 0);
    assert_eq!(h("uitk.type", &label.to_string(), "").2, "Label");
    assert_eq!(h("uitk.add", &parent.to_string(), &label.to_string()).1, 1.0);
    assert_eq!(h("uitk.add", &label.to_string(), &parent.to_string()).1, 0.0); // no cycles
    assert_eq!(h("uitk.set", &label.to_string(), r#"{"k":"text","v":"Hello"}"#).1, 1.0);
    assert_eq!(h("uitk.set", &label.to_string(), r#"{"k":"name","v":"title"}"#).1, 1.0);
    assert_eq!(h("uitk.get", &label.to_string(), "text").2, r#""Hello""#);
    assert_eq!(h("uitk.class", &label.to_string(), "+big").1, 1.0);
    assert_eq!(h("uitk.query", &parent.to_string(), r#"{"class":"big"}"#).2, format!(r#"[[{label},"Label"]]"#));
    assert_eq!(h("uitk.parent", &label.to_string(), "").2, format!(r#"[{parent},"VisualElement"]"#));
    assert_eq!(h("uitk.get", &parent.to_string(), "text").2, "null"); // not a text element
    assert_eq!(h("uitk.set", &parent.to_string(), r#"{"k":"no-such-attribute","v":1}"#).1, 0.0);
    assert_eq!(h("uitk.on", &label.to_string(), "Click").1, 1.0);
    assert_eq!(h("uitk.on", &label.to_string(), "Nope").1, 0.0);
    assert_eq!(h("uitk.remove", &label.to_string(), "").1, 1.0); // detached, still alive for the script
    assert_eq!(h("uitk.type", &label.to_string(), "").2, "Label");
    // Play mode ending releases what scripts created and never attached.
    assert!(e.enter_play());
    e.exit_play();
    assert_eq!(h("uitk.type", &label.to_string(), "").0, 0);

    // ---- panics stop at the boundary ----
    {
        let _held = e.scene().borrow_mut(); // a bridge call cannot borrow the scene now
        assert_eq!(unsafe { api.go_create.unwrap()(name.as_ptr(), 0) }, 0);
        assert_eq!(unsafe { api.go_exists.unwrap()(go) }, 0);
    }
    assert_eq!(unsafe { api.go_exists.unwrap()(go) }, 1);
    let errors =
        zengine_core::log::snapshot().iter().filter(|l| l.message.contains("Native bridge: go_create")).count();
    assert_eq!(errors, 1);
}

/// Every literal `Native.Service*("name", ...)` called from `managed/ZEngine` must match a handler in the Rust
/// bridge (`bridge/*.rs`) or editor scripting bridge (`editor_scripting.rs`), catching service name typos at test time.
#[test]
fn managed_service_names_have_rust_handlers() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let managed = manifest.join("../../../managed/ZEngine");
    if !managed.is_dir() {
        eprintln!("skipped: {} not found", managed.display());
        return;
    }

    fn collect_cs(dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                if !matches!(p.file_name().and_then(|s| s.to_str()), Some("bin" | "obj")) {
                    collect_cs(&p, out);
                }
            } else if p.extension().is_some_and(|e| e == "cs") {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                let mut rest = text.as_str();
                while let Some(pos) = rest.find("Native.Service") {
                    rest = &rest[pos + "Native.Service".len()..];
                    let Some(open) = rest.find('(') else { break };
                    let ident = &rest[..open];
                    if !ident.chars().all(|c| c.is_ascii_alphanumeric()) {
                        continue;
                    }
                    let args = rest[open + 1..].trim_start();
                    if let Some(after_q) = args.strip_prefix('"')
                        && let Some(end_q) = after_q.find('"')
                    {
                        out.push(after_q[..end_q].to_owned());
                    }
                }
            }
        }
    }

    let mut services = Vec::new();
    collect_cs(&managed, &mut services);
    services.sort();
    services.dedup();
    assert!(services.len() >= 100, "expected >= 100 Native.Service* names, found {}", services.len());

    let mut rust_src = String::new();
    for entry in std::fs::read_dir(manifest.join("src/bridge")).unwrap().flatten() {
        if entry.path().extension().is_some_and(|e| e == "rs") {
            rust_src.push_str(&std::fs::read_to_string(entry.path()).unwrap());
            rust_src.push('\n');
        }
    }
    let ed_script = manifest.join("../zengine-editor-scripting/src/editor_scripting.rs");
    if ed_script.is_file() {
        rust_src.push_str(&std::fs::read_to_string(ed_script).unwrap());
    }

    let mut missing = Vec::new();
    for s in &services {
        let quoted = format!("\"{s}\"");
        let found = if let Some((_, op)) = s.split_once('.')
            && matches!(s.split('.').next(), Some("prefs" | "uitk" | "p2d" | "tile" | "nav" | "editor" | "profiler"))
        {
            rust_src.contains(&quoted) || rust_src.contains(&format!("\"{op}\""))
        } else {
            rust_src.contains(&quoted)
        };
        if !found {
            missing.push(s.as_str());
        }
    }
    assert!(missing.is_empty(), "C# Native.Service* names without Rust handlers: {missing:#?}");
}

#[test]
fn camera_command_buffer_bridge_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("CmdBuf");
    assert!(create_project_on_disk(&root, "CmdBuf"));
    let e = engine(&root);
    e.new_scene("CmdBuf");
    let cam_id = {
        let mut s = e.scene().borrow_mut();
        let go = s.create("Main Camera", None);
        s.add_component(go, "Camera").unwrap()
    };
    let api = native_api();

    let mut cb = zengine_render::CommandBuffer::new("CustomPass");
    cb.clear_render_target(false, true, zengine_math::Color::rgba(1.0, 0.0, 0.0, 1.0), 1.0);
    let json = serde_json::to_string(&cb.to_json()).unwrap();

    let (n, v, _) = call(
        &api,
        "render.camAddCmdBuf",
        &format!("{cam_id} {}", zengine_render::CameraEvent::AfterImageEffects as i32),
        &json,
        0.0,
    );
    assert_eq!((n, v), (1, 1.0));

    let (_, total, _) = call(&api, "render.camCmdBufCount", &cam_id.to_string(), "", 0.0);
    assert_eq!(total, 1.0);
    let (_, at_event, _) = call(
        &api,
        "render.camCmdBufCount",
        &format!("{cam_id} {}", zengine_render::CameraEvent::AfterImageEffects as i32),
        "",
        0.0,
    );
    assert_eq!(at_event, 1.0);

    let passes = zengine_engine::camera_passes(&e, 64, 32, 0, &zengine_render::ViewParams::default());
    assert_eq!(passes.len(), 1);
    assert_eq!(passes[0].command_buffers.len(), 1);
    assert_eq!(passes[0].command_buffers[0].0, zengine_render::CameraEvent::AfterImageEffects);

    let (_, removed, _) = call(
        &api,
        "render.camRemoveCmdBuf",
        &format!("{cam_id} {}", zengine_render::CameraEvent::AfterImageEffects as i32),
        "CustomPass",
        0.0,
    );
    assert_eq!(removed, 1.0);
    let (_, after_rem, _) = call(&api, "render.camCmdBufCount", &cam_id.to_string(), "", 0.0);
    assert_eq!(after_rem, 0.0);
}

#[test]
fn lend_renderer_lazy_only_acquires_on_demand() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("LazyRend");
    assert!(create_project_on_disk(&root, "LazyRend"));
    let _e = engine(&root);
    let api = native_api();
    let mut renderer = zengine_render::Renderer::headless().expect("headless renderer");

    // Scope 1: scripts do not query renderer -> acquire callback is never called.
    let mut acquires = 0usize;
    zengine_engine::bridge::lend_renderer_lazy(
        || {
            acquires += 1;
            Some(std::ptr::NonNull::from(&mut renderer))
        },
        || {},
    );
    assert_eq!(acquires, 0);

    // Scope 2: multiple with_renderer calls acquire at most once per lend scope.
    let mut acquires = 0usize;
    zengine_engine::bridge::lend_renderer_lazy(
        || {
            acquires += 1;
            Some(std::ptr::NonNull::from(&mut renderer))
        },
        || {
            let empty_cb = r#"{"name":"LazyTest","commands":[]}"#;
            assert_eq!(call(&api, "render.execCmdBuf", "", empty_cb, 0.0).1, 1.0);
            assert_eq!(call(&api, "render.execCmdBuf", "", empty_cb, 0.0).1, 1.0);
        },
    );
    assert_eq!(acquires, 1);
}

#[test]
fn keyed_properties_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("KeyedPropProject");
    assert!(create_project_on_disk(&root, "KeyedPropProject"));
    let e = engine(&root);
    let api = native_api();
    let prop_key = api.prop_key.unwrap();
    let prop_get_k = api.prop_get_k.unwrap();
    let prop_set_k = api.prop_set_k.unwrap();

    // Stability and invalid names.
    // SAFETY: NUL-terminated C strings.
    unsafe {
        assert_eq!(prop_key(std::ptr::null()), -1);
        assert_eq!(prop_key(c("").as_ptr()), -1);
        let k1 = prop_key(c("intensity").as_ptr());
        let k2 = prop_key(c("intensity").as_ptr());
        assert!(k1 >= 0);
        assert_eq!(k1, k2);
    }

    let cube = unsafe { api.go_create_primitive.unwrap()(0) };
    let tf = unsafe { api.go_component_at.unwrap()(cube, 0) };
    let mesh = unsafe { api.go_component_at.unwrap()(cube, 1) };
    let light = unsafe { api.go_add_component.unwrap()(cube, c("Light").as_ptr()) };

    unsafe {
        // Float
        let k_int = prop_key(c("intensity").as_ptr());
        let val = 3.75f32;
        assert_eq!(prop_set_k(light, k_int, 0, &val, 0, std::ptr::null()), 1);
        let mut fk = 0.0f32;
        assert_eq!(prop_get_k(light, k_int, 0, &mut fk, std::ptr::null_mut(), std::ptr::null_mut(), 0), 1);
        assert_eq!(fk, 3.75);
        assert_eq!(e.scene().borrow().get_as::<zengine_scene::components::Light>(light).unwrap().intensity, 3.75);

        // Int (choice)
        let k_type = prop_key(c("type").as_ptr());
        assert_eq!(prop_set_k(light, k_type, 1, std::ptr::null(), 1, std::ptr::null()), 1);
        let mut ik = 0i32;
        assert_eq!(prop_get_k(light, k_type, 1, std::ptr::null_mut(), &mut ik, std::ptr::null_mut(), 0), 1);
        assert_eq!(ik, 1);
        assert_eq!(e.scene().borrow().get_as::<zengine_scene::components::Light>(light).unwrap().light_type, 1);

        // Bool
        let k_shad = prop_key(c("shadows").as_ptr());
        assert_eq!(prop_set_k(light, k_shad, 2, std::ptr::null(), 0, std::ptr::null()), 1);
        let mut bk = 1i32;
        assert_eq!(prop_get_k(light, k_shad, 2, std::ptr::null_mut(), &mut bk, std::ptr::null_mut(), 0), 1);
        assert_eq!(bk, 0);
        assert!(!e.scene().borrow().get_as::<zengine_scene::components::Light>(light).unwrap().shadows);

        // Vec3 (through Transform fallback)
        let k_pos = prop_key(c("position").as_ptr());
        let pos_in = [4.0f32, 5.0, 6.0];
        assert_eq!(prop_set_k(tf, k_pos, 3, pos_in.as_ptr(), 0, std::ptr::null()), 1);
        let mut pos_out = [0.0f32; 3];
        assert_eq!(prop_get_k(tf, k_pos, 3, pos_out.as_mut_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), 0), 1);
        assert_eq!(pos_out, pos_in);
        assert_eq!(e.scene().borrow().position(cube), Vec3::new(4.0, 5.0, 6.0));

        // Color
        let k_col = prop_key(c("color").as_ptr());
        let col_in = [0.2f32, 0.4, 0.6, 0.8];
        assert_eq!(prop_set_k(light, k_col, 4, col_in.as_ptr(), 0, std::ptr::null()), 1);
        let mut col_out = [0.0f32; 4];
        assert_eq!(prop_get_k(light, k_col, 4, col_out.as_mut_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), 0), 1);
        assert_eq!(col_out, col_in);

        // String
        let k_mesh = prop_key(c("mesh").as_ptr());
        assert_eq!(prop_set_k(mesh, k_mesh, 5, std::ptr::null(), 0, c("builtin:Sphere").as_ptr()), 1);
        let mut sbuf = [0 as c_char; 64];
        let slen = prop_get_k(mesh, k_mesh, 5, std::ptr::null_mut(), std::ptr::null_mut(), sbuf.as_mut_ptr(), 64);
        assert_eq!(slen, "builtin:Sphere".len() as i32);
        assert_eq!(CStr::from_ptr(sbuf.as_ptr()).to_str().unwrap(), "builtin:Sphere");

        // Custom fast_props handler (Camera::useSkybox)
        let cam = api.go_add_component.unwrap()(cube, c("Camera").as_ptr());
        let k_sky = prop_key(c("useSkybox").as_ptr());
        assert_eq!(prop_set_k(cam, k_sky, 2, std::ptr::null(), 0, std::ptr::null()), 1);
        let mut sky = 1i32;
        assert_eq!(prop_get_k(cam, k_sky, 2, std::ptr::null_mut(), &mut sky, std::ptr::null_mut(), 0), 1);
        assert_eq!(sky, 0);

        // Unknown property / invalid key -> 0 (or -1 for string)
        let k_nope = prop_key(c("nonexistentProp").as_ptr());
        assert_eq!(prop_get_k(light, k_nope, 0, &mut fk, std::ptr::null_mut(), std::ptr::null_mut(), 0), 0);
        assert_eq!(prop_get_k(light, k_nope, 5, std::ptr::null_mut(), std::ptr::null_mut(), sbuf.as_mut_ptr(), 64), -1);
        assert_eq!(prop_get_k(light, -1, 0, &mut fk, std::ptr::null_mut(), std::ptr::null_mut(), 0), 0);
        assert_eq!(
            prop_get_k(light, 999_999, 5, std::ptr::null_mut(), std::ptr::null_mut(), sbuf.as_mut_ptr(), 64),
            -1
        );
    }

    e.shutdown();
}

#[test]
fn keyed_services_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("KeyedSvcProject");
    assert!(create_project_on_disk(&root, "KeyedSvcProject"));
    let e = engine(&root);
    let api = native_api();
    let svc_key = api.service_key.unwrap();
    let svc_k = api.service_k.unwrap();

    unsafe {
        assert_eq!(svc_key(std::ptr::null()), -1);
        assert_eq!(svc_key(c("").as_ptr()), -1);
        let k1 = svc_key(c("scene.count").as_ptr());
        let k2 = svc_key(c("scene.count").as_ptr());
        assert!(k1 >= 0);
        assert_eq!(k1, k2);

        // scene.count
        let mut r = -1.0f32;
        assert_eq!(svc_k(k1, c("").as_ptr(), c("").as_ptr(), 0.0, &mut r, std::ptr::null_mut(), 0), 1);
        assert!(r >= 0.0);

        // layer.nameToLayer ("Default" -> 0)
        let k_layer = svc_key(c("layer.nameToLayer").as_ptr());
        let mut layer_r = -99.0f32;
        assert_eq!(
            svc_k(k_layer, c("Default").as_ptr(), c("").as_ptr(), 0.0, &mut layer_r, std::ptr::null_mut(), 0),
            1
        );
        assert_eq!(layer_r, 0.0);

        // prefs.setFloat / prefs.getFloat
        let k_set = svc_key(c("prefs.setFloat").as_ptr());
        let k_get = svc_key(c("prefs.getFloat").as_ptr());
        assert_eq!(
            svc_k(k_set, c("vol").as_ptr(), c("").as_ptr(), 0.65, std::ptr::null_mut(), std::ptr::null_mut(), 0),
            1
        );
        let mut pref_r = 0.0f32;
        assert_eq!(svc_k(k_get, c("vol").as_ptr(), c("").as_ptr(), -1.0, &mut pref_r, std::ptr::null_mut(), 0), 1);
        assert!((pref_r - 0.65).abs() < 1e-6);

        // scene.activeName (string)
        let k_name = svc_key(c("scene.activeName").as_ptr());
        let mut buf = [0 as c_char; 256];
        assert_eq!(svc_k(k_name, c("").as_ptr(), c("").as_ptr(), 0.0, std::ptr::null_mut(), buf.as_mut_ptr(), 256), 1);
        let name_k = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
        assert_eq!(name_k, call(&api, "scene.activeName", "", "", 0.0).2);

        // Unknown key -> 0
        assert_eq!(svc_k(-1, c("").as_ptr(), c("").as_ptr(), 0.0, std::ptr::null_mut(), std::ptr::null_mut(), 0), 0);
        assert_eq!(
            svc_k(999_999, c("").as_ptr(), c("").as_ptr(), 0.0, std::ptr::null_mut(), std::ptr::null_mut(), 0),
            0
        );
    }

    e.shutdown();
}

#[test]
fn alloc_reply_editor_once_and_vfs_bytes() {
    use std::cell::Cell;
    use zengine_engine::bridge::{EditorHooks, set_editor_hooks};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AllocReplyProject");
    assert!(create_project_on_disk(&root, "AllocReplyProject"));
    let e = engine(&root);
    let api = native_api();
    let alloc_reply = api.alloc_reply.unwrap();
    let free_buf = api.free_buf.unwrap();

    // op 1: VFS binary read — large payload (> 4 KiB), empty file, and missing file.
    let big_file = root.join("Assets").join("big.bin");
    let expected: Vec<u8> = (0..12_345).map(|i| (i % 251) as u8).collect();
    std::fs::write(&big_file, &expected).unwrap();
    let empty_file = root.join("Assets").join("empty.bin");
    std::fs::write(&empty_file, []).unwrap();

    unsafe {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut cap = 0i32;
        let len = alloc_reply(
            1,
            c(big_file.to_str().unwrap()).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            &mut ptr,
            &mut cap,
        );
        assert_eq!(len, expected.len() as i32);
        assert!(!ptr.is_null() && cap >= len);
        assert_eq!(std::slice::from_raw_parts(ptr, len as usize), expected.as_slice());
        free_buf(ptr, len, cap);

        // Empty file returns 0 with null pointer.
        ptr = std::ptr::dangling_mut();
        cap = 99;
        let len = alloc_reply(
            1,
            c(empty_file.to_str().unwrap()).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            &mut ptr,
            &mut cap,
        );
        assert_eq!((len, ptr.is_null(), cap), (0, true, 0));

        // Missing file returns -1.
        assert_eq!(
            alloc_reply(
                1,
                c("Assets/does_not_exist.bin").as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                &mut ptr,
                &mut cap
            ),
            -1
        );
    }

    // op 0: single-execution editor service returning an oversized (> 4 KiB) UTF-8 reply.
    let calls = Rc::new(Cell::new(0usize));
    let calls_hook = Rc::clone(&calls);
    let large_json = "x".repeat(10_000);
    let large_hook = large_json.clone();
    set_editor_hooks(EditorHooks {
        gui: None,
        service: Some(Rc::new(move |svc, a1, a2, _f, _num, out| {
            calls_hook.set(calls_hook.get() + 1);
            if svc == "editor.test.once" {
                *out = format!("{a1}:{a2}:{large_hook}");
                true
            } else {
                false
            }
        })),
    });
    let _reset = std::mem::DropGuard::new((), |_| set_editor_hooks(EditorHooks::default()));

    unsafe {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut cap = 0i32;
        let len = alloc_reply(0, c("editor.test.once").as_ptr(), c("k").as_ptr(), c("v").as_ptr(), &mut ptr, &mut cap);
        assert_eq!(calls.get(), 1, "editor service must execute exactly once");
        assert_eq!(len as usize, large_json.len() + 4);
        assert!(!ptr.is_null() && cap >= len);
        let reply = std::str::from_utf8(std::slice::from_raw_parts(ptr, len as usize)).unwrap();
        assert_eq!(reply, format!("k:v:{large_json}"));
        free_buf(ptr, len, cap);

        // Non-editor prefix rejected without calling hook.
        assert_eq!(alloc_reply(0, c("fs.exists").as_ptr(), c("x").as_ptr(), std::ptr::null(), &mut ptr, &mut cap), -1);
        assert_eq!(calls.get(), 1);
    }

    e.shutdown();
}

#[test]
fn shader_and_scene_ops() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ShaderSceneOps");
    assert!(create_project_on_disk(&root, "ShaderSceneOps"));
    let e = engine(&root);
    let api = native_api();
    let shader_op = api.shader_op.unwrap();
    let scene_op = api.scene_op.unwrap();

    unsafe {
        // scene_op 0/1/2/4/12 match engine_call
        assert_eq!(
            scene_op(0, 0, std::ptr::null(), std::ptr::null_mut(), 0),
            call(&api, "scene.count", "", "", 0.0).1 as i32
        );
        assert_eq!(
            scene_op(1, 0, std::ptr::null(), std::ptr::null_mut(), 0),
            call(&api, "scene.loadedCount", "", "", 0.0).1 as i32
        );
        assert_eq!(
            scene_op(2, 0, std::ptr::null(), std::ptr::null_mut(), 0),
            call(&api, "scene.activeHandle", "", "", 0.0).1 as i32
        );
        assert_eq!(
            scene_op(4, 0, c("Assets/Scenes/Missing.scene").as_ptr(), std::ptr::null_mut(), 0),
            call(&api, "scene.indexOfPath", "Assets/Scenes/Missing.scene", "", 0.0).1 as i32
        );
        let mut pbuf = [0 as c_char; 256];
        let plen = scene_op(12, 0, std::ptr::null(), pbuf.as_mut_ptr(), 256);
        let active_path =
            if plen > 0 { CStr::from_ptr(pbuf.as_ptr()).to_string_lossy().into_owned() } else { String::new() };
        assert_eq!(active_path, call(&api, "scene.activePath", "", "", 0.0).2);

        // shader_op keywords: enable (4) -> isEnabled (6) == 1, disable (5) -> isEnabled (6) == 0
        let kw = c("ZENGINE_TEST_SHADER_OP_KW");
        assert_eq!(shader_op(4, kw.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 1);
        assert_eq!(shader_op(6, kw.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 1);
        assert_eq!(shader_op(5, kw.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 1);
        assert_eq!(shader_op(6, kw.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut()), 0);

        // shader_op setGlobalFloat (0) matches engine_call behavior without graphics
        let val = 2.25f32;
        assert_eq!(shader_op(0, c("_TestOpFloat").as_ptr(), &val, std::ptr::null(), std::ptr::null_mut()), 1);
        assert_eq!(call(&api, "shader.setGlobal", "_TestOpFloat", "2.25 0 0 0", 0.0).0, 1);
    }

    e.shutdown();
}
