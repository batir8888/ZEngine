//! Automated mesh quality inspector (`check`, `check_assembly`, `compare_snapshot`):
//! validates topology (manifoldness, holes, winding, degenerate faces, quad ratio, high-valence poles,
//! islands, triangle budget), BVH-accelerated spatial contacts (`self_intersect`, `intersect`, `zfight`,
//! `floating`), UV/skinning hygiene, and non-destructive edit comparison against a `Snapshot`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use zengine_math::{Aabb, Vec3};

use crate::bmesh::{BMesh, MeshSummary, Snapshot};
use crate::bmesh_bvh::{BvhTri, TriBvh};
use crate::document::{ModelDocument, PartRole};
use crate::select::{boundary_loops, chain_center, connected_face_islands};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Fail,
    Warn,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckIssue {
    pub severity: Severity,
    pub code: String,
    pub message: String,
    pub count: usize,
    /// Representative 3D problem locations so an agent can render close-up `focus` views.
    pub locations: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckOpts {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<crate::measure::Condition>,
    #[serde(default)]
    pub deviation: Option<crate::lod::Compare>,
    #[serde(default)]
    pub profile: Option<crate::profile::Profile>,
    #[serde(default)]
    pub motion: Option<crate::collision::Audit>,
    #[serde(default = "default_true")]
    pub evaluated: bool,
    #[serde(default = "default_true")]
    pub closed: bool,
    #[serde(default)]
    pub expected_holes: usize,
    #[serde(default = "default_some_one")]
    pub expected_islands: Option<usize>,
    #[serde(default)]
    pub max_tris: Option<usize>,
    #[serde(default)]
    pub require_quads: bool,
    #[serde(default = "default_true")]
    pub check_contacts: bool,
    #[serde(default = "default_gap")]
    pub floating_gap: f32,
}

impl Default for CheckOpts {
    fn default() -> Self {
        Self {
            conditions: vec![],
            motion: None,
            profile: None,
            deviation: None,
            evaluated: true,
            closed: true,
            expected_holes: 0,
            expected_islands: Some(1),
            max_tris: None,
            require_quads: false,
            check_contacts: true,
            floating_gap: 0.005,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_some_one() -> Option<usize> {
    Some(1)
}
fn default_gap() -> f32 {
    0.005
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deviation: Option<std::collections::BTreeMap<String, crate::lod::Deviation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::profile::Report>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contacts: Option<crate::collision::AuditReport>,
    pub passed: bool,
    pub summary: MeshSummary,
    pub issues: Vec<CheckIssue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompareReport {
    pub passed: bool,
    pub moved_verts: usize,
    pub max_displacement: f32,
    pub changed_bounds: Option<([f32; 3], [f32; 3])>,
    pub issues: Vec<CheckIssue>,
}

const MAX_CONTACT_CHECK_FACES: usize = 200_000;

/// Runs full topological and spatial quality inspection on a single `BMesh`.
pub fn check_mesh(mesh: &BMesh, opts: &CheckOpts) -> CheckReport {
    let summary = mesh.describe();
    let mut issues = Vec::new();
    if !opts.conditions.is_empty() {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "invalid_condition".into(),
            message: "measurement conditions require an assembly".into(),
            count: opts.conditions.len(),
            locations: vec![],
        });
    }

    if summary.faces == 0 {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "empty_mesh".into(),
            message: "mesh has no faces".into(),
            count: 0,
            locations: Vec::new(),
        });
        return CheckReport { passed: false, summary, issues, contacts: None, profile: None, deviation: None };
    }

    // 1. Non-manifold edges (> 2 incident faces)
    let mut nm_locs = Vec::new();
    let mut nm_count = 0usize;
    for eid in mesh.edge_ids() {
        if mesh.edge_faces(eid).len() > 2 {
            nm_count += 1;
            if nm_locs.len() < 8 {
                let c = mesh.edge_center(eid);
                nm_locs.push([c.x, c.y, c.z]);
            }
        }
    }
    if nm_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "non_manifold".into(),
            message: format!("{nm_count} non-manifold edge(s) shared by >2 faces"),
            count: nm_count,
            locations: nm_locs,
        });
    }

    // 2. Open boundary loops (holes)
    let loops = boundary_loops(mesh);
    if opts.closed && loops.len() != opts.expected_holes {
        let locs: Vec<[f32; 3]> = loops
            .iter()
            .take(8)
            .map(|lp| {
                let c = chain_center(mesh, lp);
                [c.x, c.y, c.z]
            })
            .collect();
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "holes".into(),
            message: format!("found {} open boundary loop(s), expected {}", loops.len(), opts.expected_holes),
            count: loops.len(),
            locations: locs,
        });
    }

    // 3. Connected islands
    let islands = connected_face_islands(mesh);
    if let Some(exp_isl) = opts.expected_islands
        && islands.len() != exp_isl
    {
        let locs: Vec<[f32; 3]> = islands
            .iter()
            .take(8)
            .map(|isl| {
                let c = mesh.face_center(isl[0]);
                [c.x, c.y, c.z]
            })
            .collect();
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "islands".into(),
            message: format!("found {} disconnected island(s), expected {exp_isl}", islands.len()),
            count: islands.len(),
            locations: locs,
        });
    }

    // 4. Degenerate / zero-area faces
    let mut degen_locs = Vec::new();
    let mut degen_count = 0usize;
    for fid in mesh.face_ids() {
        if mesh.face_area(fid) < 1e-10 {
            degen_count += 1;
            if degen_locs.len() < 8 {
                let c = mesh.face_center(fid);
                degen_locs.push([c.x, c.y, c.z]);
            }
        }
    }
    if degen_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "degenerate_faces".into(),
            message: format!("{degen_count} zero-area or degenerate face(s)"),
            count: degen_count,
            locations: degen_locs,
        });
    }

    // 5. Winding consistency & outward orientation check
    let mut twisted_locs = Vec::new();
    let mut twisted_count = 0usize;
    for eid in mesh.edge_ids() {
        let ef = mesh.edge_faces(eid);
        if ef.len() != 2 {
            continue;
        }
        let e = mesh.edge(eid).unwrap();
        let dir0 = directed_edge_sign(mesh, ef[0], e.verts[0], e.verts[1]);
        let dir1 = directed_edge_sign(mesh, ef[1], e.verts[0], e.verts[1]);
        if dir0 != 0 && dir0 == dir1 {
            twisted_count += 1;
            if twisted_locs.len() < 8 {
                let c = mesh.edge_center(eid);
                twisted_locs.push([c.x, c.y, c.z]);
            }
        }
    }
    if twisted_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "twisted".into(),
            message: format!("{twisted_count} edge(s) have inconsistent neighbor face winding"),
            count: twisted_count,
            locations: twisted_locs,
        });
    } else if opts.closed && opts.expected_holes == 0 && loops.is_empty() {
        // Check signed volume of closed mesh
        let mut vol6 = 0.0f32;
        let render = mesh.to_single_mesh("chk", 60.0);
        for tri in render.indices.as_chunks::<3>().0 {
            let a = render.vertices[tri[0] as usize].position;
            let b = render.vertices[tri[1] as usize].position;
            let c = render.vertices[tri[2] as usize].position;
            vol6 += a.dot((b - a).cross(c - a));
        }
        if vol6 < -1e-6 {
            let c = (mesh.bounds().min + mesh.bounds().max) * 0.5;
            issues.push(CheckIssue {
                severity: Severity::Fail,
                code: "inverted_normals".into(),
                message: "closed mesh has negative signed volume (normals point inward)".into(),
                count: 1,
                locations: vec![[c.x, c.y, c.z]],
            });
        }
    }

    // 6. Polygon composition (quads vs tris vs ngons) & high-valence poles
    if opts.require_quads && (summary.tris > 0 || summary.ngons > 0) {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "non_quads".into(),
            message: format!(
                "mesh contains {} triangle(s) and {} n-gon(s) under require_quads",
                summary.tris, summary.ngons
            ),
            count: summary.tris + summary.ngons,
            locations: Vec::new(),
        });
    }
    let mut pole_locs = Vec::new();
    let mut pole_count = 0usize;
    for vid in mesh.vert_ids() {
        if mesh.vert_edges(vid).len() > 6 {
            pole_count += 1;
            if pole_locs.len() < 8 {
                let p = mesh.pos(vid);
                pole_locs.push([p.x, p.y, p.z]);
            }
        }
    }
    if pole_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "high_valence_poles".into(),
            message: format!("{pole_count} vertex pole(s) with valence > 6"),
            count: pole_count,
            locations: pole_locs,
        });
    }

    // 7. Triangle budget
    if let Some(max_t) = opts.max_tris
        && summary.estimated_tris > max_t
    {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "max_tris".into(),
            message: format!("estimated triangle count {} exceeds budget {max_t}", summary.estimated_tris),
            count: summary.estimated_tris,
            locations: Vec::new(),
        });
    }

    // 8. BVH-accelerated spatial contacts: self-intersections, z-fighting, and floating islands
    if opts.check_contacts && summary.faces <= MAX_CONTACT_CHECK_FACES {
        let bvh = TriBvh::build(mesh);
        detect_self_contacts(mesh, &bvh, &mut issues);
        if islands.len() > 1 {
            detect_floating_islands(mesh, &islands, opts.floating_gap, &mut issues);
        }
    } else if opts.check_contacts && summary.faces > MAX_CONTACT_CHECK_FACES {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "contacts_skipped".into(),
            message: format!("contact check skipped: {} faces > {MAX_CONTACT_CHECK_FACES} limit", summary.faces),
            count: summary.faces,
            locations: Vec::new(),
        });
    }

    let passed = issues.iter().all(|i| i.severity != Severity::Fail);
    CheckReport { passed, summary, issues, contacts: None, profile: None, deviation: None }
}

/// Checks a multi-part `ModelDocument` assembly: checks each visible Main/Lowpoly part plus inter-part
/// intersections, z-fighting, and floating parts.
pub fn check_assembly(doc: &ModelDocument, opts: &CheckOpts) -> CheckReport {
    let mut combined = BMesh::new();
    let mut part_bvhs: Vec<(String, BMesh, TriBvh)> = Vec::new();
    let mut issues = Vec::new();

    for part in &doc.parts {
        if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
            continue;
        }
        let eval = doc.world_mesh(part, opts.evaluated);
        let sub_opts = CheckOpts { expected_islands: None, max_tris: None, conditions: vec![], ..opts.clone() };
        let rep = check_mesh(&eval, &sub_opts);
        for mut iss in rep.issues {
            iss.message = format!("[{}] {}", part.name, iss.message);
            issues.push(iss);
        }
        let bvh = TriBvh::build(&eval);
        combined.append(&eval, 0);
        part_bvhs.push((part.name.clone(), eval, bvh));
    }

    let summary = combined.describe();
    if let Some(max_t) = opts.max_tris
        && summary.estimated_tris > max_t
    {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "max_tris".into(),
            message: format!("assembly triangle count {} exceeds budget {max_t}", summary.estimated_tris),
            count: summary.estimated_tris,
            locations: Vec::new(),
        });
    }

    // Inter-part intersection, z-fighting, and floating detection
    if opts.check_contacts && part_bvhs.len() > 1 && summary.faces <= MAX_CONTACT_CHECK_FACES {
        let mut inter_locs = Vec::new();
        let mut inter_count = 0usize;
        let mut zf_locs = Vec::new();
        let mut zf_count = 0usize;
        let mut touches = vec![false; part_bvhs.len()];

        for i in 0..part_bvhs.len() {
            for j in i + 1..part_bvhs.len() {
                let (_, _, bvh_a) = &part_bvhs[i];
                let (_, _, bvh_b) = &part_bvhs[j];
                let mut pair_touches = false;
                for ta in &bvh_a.tris {
                    let expanded = Aabb {
                        min: ta.bounds.min - Vec3::ONE * opts.floating_gap,
                        max: ta.bounds.max + Vec3::ONE * opts.floating_gap,
                    };
                    bvh_b.query_aabb(&expanded, |jb| {
                        let tb = &bvh_b.tris[jb];
                        match classify_tri_pair(ta, tb) {
                            TriPairContact::ZFight(p) => {
                                zf_count += 1;
                                pair_touches = true;
                                if zf_locs.len() < 8 {
                                    zf_locs.push([p.x, p.y, p.z]);
                                }
                            }
                            TriPairContact::Intersect(p) => {
                                inter_count += 1;
                                pair_touches = true;
                                if inter_locs.len() < 8 {
                                    inter_locs.push([p.x, p.y, p.z]);
                                }
                            }
                            TriPairContact::None => {
                                // Check gap proximity for floating detection
                                if !pair_touches
                                    && let Some(hit) = bvh_b.closest_point_within(ta.centroid, opts.floating_gap)
                                    && hit.dist_sq <= opts.floating_gap * opts.floating_gap
                                {
                                    pair_touches = true;
                                }
                            }
                        }
                    });
                }
                if pair_touches {
                    touches[i] = true;
                    touches[j] = true;
                }
            }
        }
        if zf_count > 0 {
            issues.push(CheckIssue {
                severity: Severity::Warn,
                code: "zfight".into(),
                message: format!("{zf_count} coplanar overlapping face pair(s) between assembly parts"),
                count: zf_count,
                locations: zf_locs,
            });
        }
        if inter_count > 0 {
            issues.push(CheckIssue {
                severity: Severity::Warn,
                code: "intersect".into(),
                message: format!("{inter_count} intersecting triangle pair(s) between assembly parts"),
                count: inter_count,
                locations: inter_locs,
            });
        }
        for (idx, (name, mesh, _)) in part_bvhs.iter().enumerate() {
            if !touches[idx] {
                let bb = mesh.bounds();
                let c = (bb.min + bb.max) * 0.5;
                issues.push(CheckIssue {
                    severity: Severity::Warn,
                    code: "floating".into(),
                    message: format!(
                        "part '{name}' does not touch any other part within gap {:.4}m",
                        opts.floating_gap
                    ),
                    count: 1,
                    locations: vec![[c.x, c.y, c.z]],
                });
            }
        }
    }

    let contacts = opts.motion.as_ref().and_then(|audit| match audit.run(doc) {
        Ok(report) => {
            if report.total_events > 0 {
                issues.push(CheckIssue {
                    severity: Severity::Fail,
                    code: "motion_contact".into(),
                    count: report.total_events,
                    message: format!(
                        "{} contact interval(s), maximum depth {:.6} m",
                        report.total_events, report.deepest
                    ),
                    locations: report.events.iter().take(8).map(|e| e.location).collect(),
                });
            }
            Some(report)
        }
        Err(e) => {
            issues.push(CheckIssue {
                severity: Severity::Fail,
                code: "invalid_motion_check".into(),
                count: 1,
                message: e.message,
                locations: Vec::new(),
            });
            None
        }
    });
    let mut invalid = |e: crate::ModelError| {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "invalid_comparison".into(),
            count: 1,
            locations: Vec::new(),
            message: e.to_string(),
        })
    };
    let profile = opts.profile.as_ref().and_then(|p| p.measure(doc).map_err(&mut invalid).ok());
    let deviation = opts.deviation.as_ref().and_then(|c| c.run(doc).map_err(&mut invalid).ok());
    if let Some(results) = &deviation
        && let Some(max) = opts.deviation.as_ref().and_then(|c| c.max_error)
    {
        for (name, d) in results {
            if d.maximum > max {
                issues.push(CheckIssue {
                    severity: Severity::Fail,
                    code: "lod_error".into(),
                    count: 1,
                    locations: vec![d.location],
                    message: format!("LOD deviation in {name}: {:.6} m exceeds {max} m", d.maximum),
                });
            }
        }
    }
    issues.extend(opts.conditions.iter().filter_map(|c| c.check(doc, opts.evaluated)));
    let passed = issues.iter().all(|i| i.severity != Severity::Fail);
    CheckReport { passed, summary, issues, contacts, profile, deviation }
}

/// Compares a modified mesh against a pre-edit `Snapshot` to guarantee no silent loss of
/// skin weights, UVs, or morph targets (critical when editing rigged/morphed characters).
pub fn compare_snapshot(mesh: &BMesh, snap: &Snapshot, same_topology: bool) -> CompareReport {
    let mut issues = Vec::new();
    let mut moved_verts = 0usize;
    let mut max_disp = 0.0f32;
    let mut changed_bb: Option<Aabb> = None;

    if same_topology
        && (mesh.vert_count() != snap.vert_count
            || mesh.edge_count() != snap.edge_count
            || mesh.face_count() != snap.face_count)
    {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "topology_changed".into(),
            message: format!(
                "topology changed (verts {}->{}, edges {}->{}, faces {}->{})",
                snap.vert_count,
                mesh.vert_count(),
                snap.edge_count,
                mesh.edge_count(),
                snap.face_count,
                mesh.face_count()
            ),
            count: 1,
            locations: Vec::new(),
        });
    }

    // Check displaced vertices & preserved skin weights on surviving vertex IDs.
    let mut lost_weights = 0usize;
    let mut lost_weight_locs = Vec::new();
    for (&vid, &old_pos) in &snap.vert_positions {
        let Some(v) = mesh.vert(vid) else { continue };
        let disp = (v.pos - old_pos).length();
        if disp > 1e-5 {
            moved_verts += 1;
            max_disp = max_disp.max(disp);
            let bb = changed_bb.get_or_insert_with(Aabb::default);
            bb.encapsulate_point(v.pos);
        }
        if snap.vert_weights.contains_key(&vid) && v.weights.is_empty() {
            lost_weights += 1;
            if lost_weight_locs.len() < 8 {
                lost_weight_locs.push([v.pos.x, v.pos.y, v.pos.z]);
            }
        }
    }
    if lost_weights > 0 {
        issues.push(CheckIssue {
            severity: Severity::Fail,
            code: "lost_weights".into(),
            message: format!("{lost_weights} vertex(es) lost their skin weights"),
            count: lost_weights,
            locations: lost_weight_locs,
        });
    }

    // Check morph targets were not dropped or emptied.
    for old_m in &snap.morphs {
        match mesh.morphs.iter().find(|m| m.name == old_m.name) {
            None => issues.push(CheckIssue {
                severity: Severity::Fail,
                code: "lost_morph".into(),
                message: format!("morph target '{}' was lost", old_m.name),
                count: 1,
                locations: Vec::new(),
            }),
            Some(cur_m) if !old_m.deltas.is_empty() && cur_m.deltas.is_empty() => issues.push(CheckIssue {
                severity: Severity::Fail,
                code: "empty_morph".into(),
                message: format!("morph target '{}' lost all its deltas", old_m.name),
                count: old_m.deltas.len(),
                locations: Vec::new(),
            }),
            _ => {}
        }
    }

    // Check UV preservation on surviving faces.
    if !snap.face_uvs.is_empty() {
        let had_nonzero_uv = snap.face_uvs.values().any(|uvs| uvs.iter().any(|u| u.x.abs() > 1e-6 || u.y.abs() > 1e-6));
        let now_nonzero_uv = mesh
            .face_ids()
            .any(|f| mesh.face(f).unwrap().loops.iter().any(|l| l.uv.x.abs() > 1e-6 || l.uv.y.abs() > 1e-6));
        if had_nonzero_uv && !now_nonzero_uv {
            issues.push(CheckIssue {
                severity: Severity::Fail,
                code: "lost_uvs".into(),
                message: "all UV coordinates were wiped to zero".into(),
                count: mesh.face_count(),
                locations: Vec::new(),
            });
        }
    }

    let passed = issues.iter().all(|i| i.severity != Severity::Fail);
    CompareReport {
        passed,
        moved_verts,
        max_displacement: max_disp,
        changed_bounds: changed_bb.map(|b| ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z])),
        issues,
    }
}

// ------------------------------------------------------------------ internal contact helpers

fn directed_edge_sign(mesh: &BMesh, fid: crate::bmesh::FaceId, a: crate::bmesh::VertId, b: crate::bmesh::VertId) -> i8 {
    let Some(face) = mesh.face(fid) else { return 0 };
    let n = face.verts.len();
    for i in 0..n {
        let u = face.verts[i];
        let v = face.verts[(i + 1) % n];
        if u == a && v == b {
            return 1;
        }
        if u == b && v == a {
            return -1;
        }
    }
    0
}

enum TriPairContact {
    None,
    Intersect(Vec3),
    ZFight(Vec3),
}

fn detect_self_contacts(mesh: &BMesh, bvh: &TriBvh, issues: &mut Vec<CheckIssue>) {
    let mut si_locs = Vec::new();
    let mut si_count = 0usize;
    let mut zf_locs = Vec::new();
    let mut zf_count = 0usize;

    // Precompute face vertex sets for O(1) shared-vertex rejection (adjacent faces touch at edges/verts legally).
    for i in 0..bvh.tris.len() {
        let ta = &bvh.tris[i];
        bvh.query_aabb(&ta.bounds, |j| {
            if j <= i {
                return;
            }
            let tb = &bvh.tris[j];
            if ta.face == tb.face {
                return;
            }
            // Reject pairs whose parent faces share any vertex.
            let fa = mesh.face(ta.face).unwrap();
            let fb = mesh.face(tb.face).unwrap();
            if fa.verts.iter().any(|v| fb.verts.contains(v)) {
                return;
            }
            match classify_tri_pair(ta, tb) {
                TriPairContact::None => {}
                TriPairContact::ZFight(p) => {
                    zf_count += 1;
                    if zf_locs.len() < 8 {
                        zf_locs.push([p.x, p.y, p.z]);
                    }
                }
                TriPairContact::Intersect(p) => {
                    si_count += 1;
                    if si_locs.len() < 8 {
                        si_locs.push([p.x, p.y, p.z]);
                    }
                }
            }
        });
    }

    if zf_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "zfight".into(),
            message: format!("{zf_count} coplanar overlapping face pair(s) (z-fighting)"),
            count: zf_count,
            locations: zf_locs,
        });
    }
    if si_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "self_intersect".into(),
            message: format!("{si_count} self-intersecting triangle pair(s)"),
            count: si_count,
            locations: si_locs,
        });
    }
}

fn detect_floating_islands(
    mesh: &BMesh,
    islands: &[Vec<crate::bmesh::FaceId>],
    gap: f32,
    issues: &mut Vec<CheckIssue>,
) {
    // Build mini-BVHs per island and check if each island comes within `gap` of any other island.
    let mut island_bvhs = Vec::with_capacity(islands.len());
    for isl in islands {
        let set: BTreeSet<_> = isl.iter().copied().collect();
        let mut sub = BMesh::new();
        let mut vmap = zengine_core::FastMap::default();
        for &fid in &set {
            let f = mesh.face(fid).unwrap();
            let mut vs = Vec::with_capacity(f.verts.len());
            for &v in &f.verts {
                let nv = *vmap.entry(v).or_insert_with(|| sub.add_vert(mesh.pos(v)));
                vs.push(nv);
            }
            let _ = sub.add_face(&vs, None, f.material, f.smooth);
        }
        island_bvhs.push((sub.bounds(), TriBvh::build(&sub)));
    }

    let mut float_locs = Vec::new();
    let mut float_count = 0usize;
    for i in 0..island_bvhs.len() {
        let mut touches = false;
        'outer: for j in 0..island_bvhs.len() {
            if i == j {
                continue;
            }
            let (bb_a, bvh_a) = &island_bvhs[i];
            let (bb_b, bvh_b) = &island_bvhs[j];
            let exp_a = Aabb { min: bb_a.min - Vec3::ONE * gap, max: bb_a.max + Vec3::ONE * gap };
            if !crate::bmesh_bvh::aabb_overlaps(&exp_a, bb_b) {
                continue;
            }
            for ta in &bvh_a.tris {
                if bvh_b.closest_point_within(ta.centroid, gap).is_some() {
                    touches = true;
                    break 'outer;
                }
            }
        }
        if !touches {
            float_count += 1;
            if float_locs.len() < 8 {
                let c = (island_bvhs[i].0.min + island_bvhs[i].0.max) * 0.5;
                float_locs.push([c.x, c.y, c.z]);
            }
        }
    }
    if float_count > 0 {
        issues.push(CheckIssue {
            severity: Severity::Warn,
            code: "floating".into(),
            message: format!("{float_count} floating island(s) not touching any other island within gap {gap:.4}m"),
            count: float_count,
            locations: float_locs,
        });
    }
}

/// Tests two non-adjacent triangles for z-fighting (coplanar overlap) or proper 3D intersection.
fn classify_tri_pair(a: &BvhTri, b: &BvhTri) -> TriPairContact {
    let eps = 1e-5f32;
    let na = a.face_normal;
    let nb = b.face_normal;
    if na.length() < 1e-6 || nb.length() < 1e-6 {
        return TriPairContact::None;
    }

    // Signed distances of B's vertices to A's plane.
    let db = [(b.p0 - a.p0).dot(na), (b.p1 - a.p0).dot(na), (b.p2 - a.p0).dot(na)];
    if (db[0] > eps && db[1] > eps && db[2] > eps) || (db[0] < -eps && db[1] < -eps && db[2] < -eps) {
        return TriPairContact::None;
    }

    // Coplanar check -> potential z-fighting
    if db[0].abs() <= eps && db[1].abs() <= eps && db[2].abs() <= eps && na.dot(nb).abs() > 0.999 {
        if coplanar_tris_overlap(a, b, na) {
            return TriPairContact::ZFight((a.centroid + b.centroid) * 0.5);
        }
        return TriPairContact::None;
    }

    // Signed distances of A's vertices to B's plane.
    let da = [(a.p0 - b.p0).dot(nb), (a.p1 - b.p0).dot(nb), (a.p2 - b.p0).dot(nb)];
    if (da[0] > eps && da[1] > eps && da[2] > eps) || (da[0] < -eps && da[1] < -eps && da[2] < -eps) {
        return TriPairContact::None;
    }

    // Compute intersection line `D = na x nb` and compare 1D intervals of A and B along `D`.
    let d_dir = na.cross(nb);
    if d_dir.length() < 1e-6 {
        return TriPairContact::None;
    }
    let Some((a0, a1, pa0, pa1)) = tri_plane_interval([a.p0, a.p1, a.p2], da, d_dir) else {
        return TriPairContact::None;
    };
    let Some((b0, b1, pb0, pb1)) = tri_plane_interval([b.p0, b.p1, b.p2], db, d_dir) else {
        return TriPairContact::None;
    };
    let lo = a0.max(b0);
    let hi = a1.min(b1);
    if hi > lo + 1e-5 {
        let p = (pa0 + pa1 + pb0 + pb1) * 0.25;
        TriPairContact::Intersect(p)
    } else {
        TriPairContact::None
    }
}

fn tri_plane_interval(pts: [Vec3; 3], d: [f32; 3], line_dir: Vec3) -> Option<(f32, f32, Vec3, Vec3)> {
    let mut hits: [Vec3; 3] = [Vec3::ZERO; 3];
    let mut n = 0usize;
    for i in 0..3 {
        let j = (i + 1) % 3;
        if d[i].abs() <= 1e-6 {
            if n < 3 {
                hits[n] = pts[i];
                n += 1;
            }
        } else if (d[i] > 0.0 && d[j] < 0.0) || (d[i] < 0.0 && d[j] > 0.0) {
            let t = d[i] / (d[i] - d[j]);
            if n < 3 {
                hits[n] = pts[i] + (pts[j] - pts[i]) * t;
                n += 1;
            }
        }
    }
    if n < 2 {
        return None;
    }
    let mut min_t = f32::INFINITY;
    let mut max_t = f32::NEG_INFINITY;
    let mut p_min = hits[0];
    let mut p_max = hits[0];
    for &h in &hits[..n] {
        let proj = h.dot(line_dir);
        if proj < min_t {
            min_t = proj;
            p_min = h;
        }
        if proj > max_t {
            max_t = proj;
            p_max = h;
        }
    }
    Some((min_t, max_t, p_min, p_max))
}

fn coplanar_tris_overlap(a: &BvhTri, b: &BvhTri, n: Vec3) -> bool {
    let ref_v = if n.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let u = ref_v.cross(n).normalize();
    let v = n.cross(u).normalize();
    let proj = |p: Vec3| [p.dot(u), p.dot(v)];
    let pa = [proj(a.p0), proj(a.p1), proj(a.p2)];
    let pb = [proj(b.p0), proj(b.p1), proj(b.p2)];
    // Separating Axis Theorem in 2D for two triangles
    for poly in [&pa, &pb] {
        for i in 0..3 {
            let p0 = poly[i];
            let p1 = poly[(i + 1) % 3];
            let ax = [-(p1[1] - p0[1]), p1[0] - p0[0]];
            let (mut min_a, mut max_a) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in &pa {
                let d = p[0] * ax[0] + p[1] * ax[1];
                min_a = min_a.min(d);
                max_a = max_a.max(d);
            }
            let (mut min_b, mut max_b) = (f32::INFINITY, f32::NEG_INFINITY);
            for p in &pb {
                let d = p[0] * ax[0] + p[1] * ax[1];
                min_b = min_b.min(d);
                max_b = max_b.max(d);
            }
            if max_a <= min_b + 1e-6 || max_b <= min_a + 1e-6 {
                return false;
            }
        }
    }
    true
}
