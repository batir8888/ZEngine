//! Scene view collider gizmos and Physics Debugger panel.

use super::*;

// ------------------------------------------------------------------ physics debugger

impl EditorApp {
    /// The collider shapes of one object in a colour (physics debugger).
    pub(super) fn draw_collider_shapes(&self, r: &mut Renderer, go: ObjectId, gc: Color) {
        let comps: Vec<ObjectId> = self.scene().get(go).map(|g| g.components().to_vec()).unwrap_or_default();
        for cid in comps {
            let is_mesh = self.scene().component(cid).is_some_and(|e| e.data.downcast_ref::<MeshCollider>().is_some());
            if is_mesh {
                // Mesh colliders: the renderer bounds (their computation needs the scene mutably).
                if let Some(b) = self.object_bounds(go) {
                    r.draw_box(&b, gc, true);
                }
                continue;
            }
            let scene = self.scene();
            let (world, ls) = (scene.local_to_world(go), scene.lossy_scale(go));
            let Some(e) = scene.component(cid) else { continue };
            let c = &e.data;
            if let Some(b) = c.downcast_ref::<BoxCollider>() {
                r.draw_oriented_box(&world, b.base.center, b.size * 0.5, gc, true);
            } else if let Some(s) = c.downcast_ref::<SphereCollider>() {
                let center = world.transform_point(s.base.center);
                draw_sphere(r, center, s.radius * ls.x.abs().max(ls.y.abs()).max(ls.z.abs()), gc, 32);
            } else if let Some(cp) = c.downcast_ref::<CapsuleCollider>() {
                let rad = cp.radius * ls.x.abs().max(ls.z.abs());
                let half = (cp.height * ls.y.abs() * 0.5 - rad).max(0.0);
                draw_capsule(r, world.transform_point(cp.base.center), rad, half, gc);
            } else if let Some(cc) = c.downcast_ref::<CharacterController>() {
                let rad = cc.radius * ls.x.abs().max(ls.z.abs());
                let half = (cc.height * ls.y.abs() * 0.5 - rad).max(0.0);
                draw_capsule(r, world.transform_point(cc.center), rad, half, gc);
            } else {
                draw_collider_2d(r, &world, ls, c, gc);
            }
        }
    }

    /// Colliders of every object coloured by body state (static, dynamic awake / sleeping, kinematic, trigger) and
    /// the contacts of the last physics step.
    pub(super) fn draw_physics_debug(&mut self, r: &mut Renderer) {
        let (bodies, contacts): (Vec<DebugBody>, Vec<DebugContact>) = self.engine.physics().borrow().debug_state();
        let by_go: HashMap<ObjectId, DebugBody> = bodies.iter().map(|b| (b.go, *b)).collect();
        let mut stats = PhysicsDebugStats::default();
        let opts = self.views.scene_view.phys_debug;
        if opts.colliders {
            let objects: Vec<ObjectId> = self.scene().objects().to_vec();
            for go in objects {
                let (has_collider, trigger) = {
                    let scene = self.scene();
                    if !scene.active_in_hierarchy(go) || !self.is_scene_visible(&scene, go) {
                        continue;
                    }
                    let mut has = false;
                    let mut trig = false;
                    for &cid in scene.get(go).map(|g| g.components()).unwrap_or(&[]) {
                        let Some(e) = scene.component(cid) else { continue };
                        if let Some(t) = collider_trigger(&e.data) {
                            has = true;
                            trig |= t;
                        } else if e.data.downcast_ref::<CharacterController>().is_some() {
                            has = true;
                        }
                    }
                    (has, trig)
                };
                if !has_collider || (opts.selected_only && !self.is_selected(go)) {
                    continue;
                }
                let mut c = Color::rgba(0.55, 0.6, 0.55, 0.8); // static
                if let Some(b) = by_go.get(&go) {
                    if b.sensor || trigger {
                        c = Color::rgba(1.0, 0.85, 0.25, 0.9);
                    } else if b.kinematic {
                        c = Color::rgba(0.75, 0.45, 1.0, 0.95);
                    } else if b.dynamic {
                        c = if b.awake { Color::rgba(0.3, 1.0, 0.4, 1.0) } else { Color::rgba(0.35, 0.55, 1.0, 0.9) };
                    }
                    if b.dynamic && !b.kinematic {
                        if b.awake {
                            stats.awake += 1;
                        } else {
                            stats.sleeping += 1;
                        }
                    }
                } else if trigger {
                    c = Color::rgba(1.0, 0.85, 0.25, 0.9);
                }
                stats.colliders += 1;
                self.draw_collider_shapes(r, go, c);
            }
        }
        if opts.contacts {
            let cc = Color::rgba(1.0, 0.25, 0.2, 1.0);
            for c in &contacts {
                let s = (self.gizmo_size(c.point) * 0.03).max(0.02);
                r.draw_line(c.point - Vec3::new(s, 0.0, 0.0), c.point + Vec3::new(s, 0.0, 0.0), cc, false);
                r.draw_line(c.point - Vec3::new(0.0, s, 0.0), c.point + Vec3::new(0.0, s, 0.0), cc, false);
                r.draw_line(c.point - Vec3::new(0.0, 0.0, s), c.point + Vec3::new(0.0, 0.0, s), cc, false);
                r.draw_line(c.point, c.point + c.normal * (s * 8.0), Color::rgba(1.0, 0.6, 0.2, 1.0), false);
            }
            stats.contacts = contacts.len() as i32;
        }
        self.views.scene_view.phys_debug_stats = stats;
    }

    /// The bindings of the Physics Debugger's content (`settings_uitk`).
    pub fn physics_debugger_binding() -> PhysicsDebuggerBinding {
        PhysicsDebuggerBinding {
            colliders: |a| &mut a.views.scene_view.phys_debug.colliders,
            contacts: |a| &mut a.views.scene_view.phys_debug.contacts,
            selected_only: |a| &mut a.views.scene_view.phys_debug.selected_only,
            stats: |a| {
                let s = a.views.scene_view.phys_debug_stats;
                [s.colliders, s.awake, s.sleeping, s.contacts]
            },
        }
    }

    pub fn draw_physics_debugger(&mut self) {
        self.dock_window(
            "Physics Debugger",
            Vec2::new(300.0, 260.0),
            |a| &mut a.show.physics_debugger,
            |app| {
                app.toolkit_window(
                    "Physics Debugger",
                    |f, app| app.build_physics_debugger_ui(f, EditorApp::physics_debugger_binding()),
                    None,
                    0.0,
                    0.0,
                )
            },
        );
    }
}
