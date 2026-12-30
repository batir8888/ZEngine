//! Navigation in the editor (C++ `NavigationWindow.cpp`): baking NavMeshSurfaces into `.navmesh` assets (a folder
//! named after the scene: `Assets/Scenes/Main/NavMesh-Floor.navmesh`), the surface inspector, the Navigation window
//! (its content is `build_navigation_ui` in `settings_uitk`) and the nav mesh / agent path overlay of the Scene
//! view. Automation: "nav-bake", `"nav-destination:<agent>|x y z"`.

use std::sync::Arc;

use zengine_core::{ObjectId, log_info};
use zengine_math::{Color, Vec2, Vec3};
use zengine_nav::NavMeshData;
use zengine_scene::components::{NavMeshAgent, NavMeshObstacle, NavMeshSurface};

use crate::app::EditorApp;
use crate::imtk::ui;
use crate::panels::settings_uitk::NavigationUiBinding;

pub struct State {
    pub show_nav_mesh: bool,
    pub show_nav_paths: bool,
    /// The report of the last bake.
    pub nav_report: String,
}

impl Default for State {
    fn default() -> Self {
        Self { show_nav_mesh: false, show_nav_paths: true, nav_report: String::new() }
    }
}

/// Where a surface's data goes: a folder named after the scene, or Assets/ for an unsaved scene.
pub fn nav_mesh_path_for(scene_path: &str, object_name: &str) -> String {
    let name: String = object_name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if !scene_path.is_empty() {
        let base = match scene_path.rfind('.') {
            Some(dot) => &scene_path[..dot],
            None => scene_path,
        };
        return format!("{base}/NavMesh-{name}.navmesh");
    }
    format!("Assets/NavMesh-{name}.navmesh")
}

impl EditorApp {
    /// The baked data of a NavMeshSurface component (loaded from its `.navmesh` asset the first time).
    pub fn nav_surface_data(&self, surface: ObjectId) -> Option<Arc<NavMeshData>> {
        let (data, asset) = {
            let scene = self.scene();
            let s = scene.get_as::<NavMeshSurface>(surface)?;
            (zengine_nav::surface_data(s), s.nav_mesh_data.clone())
        };
        if data.is_some() || asset.is_empty() {
            return data;
        }
        let file = {
            let db = self.db();
            let p = db.path_from_ref(&asset);
            if p.is_empty() {
                return None;
            }
            db.absolute_path(&p)
        };
        let data = zengine_nav::load(&file)?;
        if let Some(s) = self.scene_mut().get_as_mut::<NavMeshSurface>(surface) {
            zengine_nav::set_surface_data(s, Some(data.clone()));
        }
        Some(data)
    }

    /// The bindings of the Navigation window's content (`settings_uitk`).
    pub fn navigation_ui_binding() -> NavigationUiBinding {
        NavigationUiBinding {
            show_nav_mesh: |a| &mut a.views.navigation_window.show_nav_mesh,
            show_nav_paths: |a| &mut a.views.navigation_window.show_nav_paths,
            report: |a| a.views.navigation_window.nav_report.clone(),
        }
    }

    pub fn draw_navigation_window(&mut self) {
        self.dock_window(
            "Navigation",
            Vec2::new(520.0, 460.0),
            |a| &mut a.show.navigation,
            |app| {
                app.toolkit_window(
                    "Navigation",
                    |f, app| app.build_navigation_ui(f, EditorApp::navigation_ui_binding()),
                    None,
                    0.0,
                    0.0,
                )
            },
        );
    }

    /// Automation: "nav-bake" (bakes every surface), `"nav-destination:<agent object>|x y z"`.
    pub fn navigation_test_command(&mut self, c: &str) -> bool {
        if c == "nav-bake" {
            self.show.navigation = true;
            let surfaces: Vec<ObjectId> = self.scene().view::<NavMeshSurface>().to_vec();
            for s in surfaces {
                self.bake_nav_surface(s);
            }
            return true;
        }
        if let Some(a) = c.strip_prefix("nav-destination:") {
            if let Some((name, rest)) = a.split_once('|') {
                let p: Vec<f32> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                let e = self.engine.clone();
                let agent = {
                    let scene = e.scene().borrow();
                    scene.find_by_name(name).and_then(|go| scene.find_component::<NavMeshAgent>(go))
                };
                if p.len() == 3
                    && let Some(agent) = agent
                {
                    let areas = e.settings().nav_areas.clone();
                    e.navigation().borrow_mut().set_destination(
                        &mut e.scene().borrow_mut(),
                        agent,
                        Vec3::new(p[0], p[1], p[2]),
                        &areas,
                    );
                }
            }
            return true;
        }
        false
    }
}

/// Entry points other modules call (Inspector, Scene view, Navigation window).
impl EditorApp {
    /// The NavMeshSurface component's inspector (immediate-mode items of an Inspector pass).
    pub fn draw_nav_surface_inspector(&mut self, surface: ObjectId) {
        let data = self.nav_surface_data(surface);
        match &data {
            Some(d) => ui::text_disabled(&format!(
                "{} walkable cells, {}x{} grid, {:.2} m",
                d.spans.len(),
                d.width,
                d.depth,
                d.cell
            )),
            None => ui::text_disabled("Not baked"),
        }
        if ui::button("Bake") {
            self.bake_nav_surface(surface);
        }
        ui::same_line();
        let asset_empty = self.scene().get_as::<NavMeshSurface>(surface).is_none_or(|s| s.nav_mesh_data.is_empty());
        ui::begin_disabled(data.is_none() && asset_empty);
        if ui::button("Clear") {
            self.clear_nav_surface(surface);
        }
        ui::end_disabled();
        ui::same_line();
        ui::checkbox("Show NavMesh", &mut self.views.navigation_window.show_nav_mesh);
    }

    /// Bakes one NavMeshSurface component (`surface`: the component id): true on success. In edit mode the data is
    /// saved as a `.navmesh` asset referenced by the surface; while playing the navigation system is rebuilt.
    pub fn bake_nav_surface(&mut self, surface: ObjectId) -> bool {
        let e = self.engine.clone();
        let mut report = String::new();
        let data = zengine_nav::bake(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut(), surface, Some(&mut report));
        let (name, scene_path) = {
            let scene = e.scene().borrow();
            let go = scene.component_owner(surface);
            (go.and_then(|g| scene.get(g)).map(|g| g.name.clone()).unwrap_or_default(), scene.path.clone())
        };
        self.views.navigation_window.nav_report = format!("{name}: {report}");
        log_info!("NavMesh bake {}", self.views.navigation_window.nav_report);
        let Some(data) = data else { return false };
        if let Some(s) = e.scene().borrow_mut().get_as_mut::<NavMeshSurface>(surface) {
            zengine_nav::set_surface_data(s, Some(data.clone()));
        }
        if self.editing() {
            let rel = nav_mesh_path_for(&scene_path, &name);
            let abs = self.db().absolute_path(&rel);
            if !zengine_nav::save(&data, &abs) {
                self.set_status(&format!("Could not write {rel}"), 2);
                return false;
            }
            let r = {
                let mut db = self.db();
                db.refresh();
                db.ref_from_path(&rel)
            };
            if let Some(s) = e.scene().borrow_mut().get_as_mut::<NavMeshSurface>(surface) {
                s.nav_mesh_data = r;
            }
            self.mark_changed("Bake NavMesh");
        } else {
            // While playing: a dynamic rebuild.
            e.navigation().borrow_mut().attach(&mut e.db().borrow_mut(), &mut e.scene().borrow_mut());
        }
        self.views.navigation_window.show_nav_mesh = true;
        true
    }

    pub fn clear_nav_surface(&mut self, surface: ObjectId) {
        if let Some(s) = self.scene_mut().get_as_mut::<NavMeshSurface>(surface) {
            zengine_nav::set_surface_data(s, None);
            s.nav_mesh_data.clear();
        }
        self.mark_changed("Clear NavMesh");
    }

    /// Nav mesh outline (bright) and cell connections (faint) in the Scene view; agents' paths on top. Shown with
    /// Show NavMesh / Show Agent Paths, or while a navigation object is selected.
    pub fn draw_nav_mesh_overlay(&mut self) {
        if self.renderer.is_none() {
            return;
        }
        let selected_nav = self.selected_object().is_some_and(|go| {
            let scene = self.scene();
            scene.find_component::<NavMeshSurface>(go).is_some()
                || scene.find_component::<NavMeshAgent>(go).is_some()
                || scene.find_component::<NavMeshObstacle>(go).is_some()
        });
        let st = &self.views.navigation_window;
        let (show_mesh, show_paths) = (st.show_nav_mesh || selected_nav, st.show_nav_paths || selected_nav);
        let mut lines: Vec<(Vec3, Vec3, Color, bool)> = Vec::new();
        if show_mesh {
            let surfaces: Vec<ObjectId> = self.scene().view::<NavMeshSurface>().to_vec();
            for s in surfaces {
                let Some(d) = self.nav_surface_data(s) else { continue };
                let (lift, c) = (0.03, d.cell);
                let fill = d.spans.len() < 60000;
                let edge = Color::rgba(0.2, 0.85, 1.0, 1.0);
                let inner = Color::rgba(0.25, 0.6, 1.0, 0.35);
                let is_2d = d.is_2d();
                let at = |i: i32| {
                    let mut p = d.span_position(i);
                    if is_2d {
                        p.z -= lift;
                    } else {
                        p.y += lift;
                    }
                    p
                };
                for i in 0..d.spans.len() {
                    let p = at(i as i32);
                    let link = |k: usize| d.links.get(i * 8 + k).copied().unwrap_or(-1);
                    if is_2d {
                        let (x0, x1, y0, y1) = (p.x - c * 0.5, p.x + c * 0.5, p.y - c * 0.5, p.y + c * 0.5);
                        if link(0) < 0 {
                            lines.push((Vec3::new(x1, y0, p.z), Vec3::new(x1, y1, p.z), edge, true));
                        }
                        if link(4) < 0 {
                            lines.push((Vec3::new(x0, y0, p.z), Vec3::new(x0, y1, p.z), edge, true));
                        }
                        if link(2) < 0 {
                            lines.push((Vec3::new(x0, y1, p.z), Vec3::new(x1, y1, p.z), edge, true));
                        }
                        if link(6) < 0 {
                            lines.push((Vec3::new(x0, y0, p.z), Vec3::new(x1, y0, p.z), edge, true));
                        }
                    } else {
                        let (x0, x1, z0, z1) = (p.x - c * 0.5, p.x + c * 0.5, p.z - c * 0.5, p.z + c * 0.5);
                        if link(0) < 0 {
                            lines.push((Vec3::new(x1, p.y, z0), Vec3::new(x1, p.y, z1), edge, true));
                        }
                        if link(4) < 0 {
                            lines.push((Vec3::new(x0, p.y, z0), Vec3::new(x0, p.y, z1), edge, true));
                        }
                        if link(2) < 0 {
                            lines.push((Vec3::new(x0, p.y, z1), Vec3::new(x1, p.y, z1), edge, true));
                        }
                        if link(6) < 0 {
                            lines.push((Vec3::new(x0, p.y, z0), Vec3::new(x1, p.y, z0), edge, true));
                        }
                    }
                    if fill {
                        for k in [0, 2] {
                            let n = link(k);
                            if n >= 0 {
                                lines.push((p, at(n), inner, true));
                            }
                        }
                    }
                }
            }
        }
        if show_paths {
            let scene = self.scene();
            let up = Vec3::new(0.0, 0.1, 0.0);
            lines.extend(scene.iter::<NavMeshAgent>().flat_map(|(_, a)| {
                a.corners.array_windows().map(move |&[p, q]| (p + up, q + up, Color::rgba(1.0, 0.85, 0.2, 1.0), false))
            }));
        }
        if let Some(r) = self.renderer.as_mut() {
            for (a, b, c, depth) in lines {
                r.draw_line(a, b, c, depth);
            }
        }
    }
}
