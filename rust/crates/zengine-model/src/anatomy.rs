//! Parametric sculpt bases. The face uses an analytic surface with stable
//! vertex correspondence for expressions. The body, hand and creature use
//! blended signed fields for branching anatomy and editable attachments.
use crate::{
    BMesh, ModelDocument, ModelError, MorphTarget, Result,
    ops::Axis,
    primitives,
    surface_tools::{insert, v},
    uv,
    volume::{Combine, Form, Shape, Volume},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zengine_math::Vec3;
fn resolution() -> usize {
    80
}
fn unit() -> f32 {
    1.
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Template {
    Head,
    Body,
    Hand,
    Creature,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Base {
    pub name: String,
    pub template: Template,
    #[serde(default)]
    pub controls: BTreeMap<String, f32>,
    #[serde(default = "resolution")]
    pub resolution: usize,
    #[serde(default = "unit")]
    pub scale: f32,
    #[serde(default)]
    pub material: u16,
    /// Optional user-defined anatomy fields in template space.
    #[serde(default)]
    pub shapes: Vec<Shape>,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    pub part: String,
    #[serde(default)]
    pub controls: BTreeMap<String, f32>,
    #[serde(default)]
    pub shapes: Option<Vec<Shape>>,
    #[serde(default)]
    pub resolution: Option<usize>,
}
impl Edit {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut base =
            doc.designs.anatomy.get(&self.part).ok_or_else(|| ModelError::not_found("missing anatomy design"))?.clone();
        base.controls.extend(self.controls.clone());
        if let Some(shapes) = &self.shapes {
            base.shapes = shapes.clone();
        }
        if let Some(r) = self.resolution {
            base.resolution = r;
        }
        let old = doc.part_or_default(Some(&self.part))?;
        if !old.modifiers.is_empty() || old.mesh.vert_ids().any(|i| !old.mesh.vert(i).unwrap().weights.is_empty()) {
            return Err(ModelError::topology("edit anatomy controls before applying modifiers or skinning"));
        }
        let mesh = base.generate()?;
        let n = mesh.face_count();
        doc.part_or_default_mut(Some(&self.part))?.mesh = mesh;
        doc.designs.anatomy.insert(self.part.clone(), base);
        Ok(n)
    }
}
fn ball(tag: &str, c: [f32; 3], r: [f32; 3], blend: f32, pair: bool) -> Shape {
    Shape {
        tag: Some(tag.into()),
        mode: Combine::Union,
        material: 0,
        symmetry: pair.then_some(Axis::X),
        blend,
        form: Form::Ellipsoid { center: c, radii: r, rotation_deg: [0.; 3] },
    }
}
fn limb(tag: &str, points: &[[f32; 4]], blend: f32, pair: bool) -> Shape {
    Shape {
        tag: Some(tag.into()),
        mode: Combine::Union,
        material: 0,
        symmetry: pair.then_some(Axis::X),
        blend,
        form: Form::Limb { points: points.to_vec() },
    }
}

impl Base {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mesh = self.generate()?;
        let n = insert(doc, &self.name, mesh)?;
        let p = doc.parts.last_mut().unwrap();
        p.position = v(self.position);
        p.rotation_deg = v(self.rotation_deg);
        doc.designs.anatomy.insert(self.name.clone(), self.clone());
        Ok(n)
    }
    fn control(&self, n: &str) -> f32 {
        self.controls.get(n).copied().unwrap_or(1.)
    }
    fn generate(&self) -> Result<BMesh> {
        if !(24..=192).contains(&self.resolution) || !(0.001..=1000.).contains(&self.scale) || self.shapes.len() > 256 {
            return Err(ModelError::invalid(
                "use resolution 24..192, scale 0.001..1000 and up to 256 additional shapes",
            ));
        }
        let names: &[&str] = match self.template {
            Template::Head => &["width", "depth", "jaw", "eyes", "spacing", "nose", "mouth", "ears", "chin"],
            Template::Body => &["shoulders", "hips", "waist", "arms", "legs", "build", "head"],
            Template::Hand => &["palm", "thumb", "index", "middle", "ring", "little", "spread", "thickness"],
            Template::Creature => &["trunk", "snout", "tail", "horns", "legs", "ears", "build"],
        };
        for (key, value) in &self.controls {
            if !names.contains(&key.as_str()) || !(0.3..=1.8).contains(value) {
                return Err(ModelError::invalid(format!("invalid anatomy control '{key}' or factor outside 0.3..1.8")));
            }
        }
        let mut mesh = if self.template == Template::Head {
            if self.custom || !self.shapes.is_empty() {
                return Err(ModelError::invalid("attach extra fields to a body, hand or creature"));
            }
            self.head()?
        } else {
            let mut shapes = if self.custom {
                Vec::new()
            } else {
                match self.template {
                    Template::Body => self.body(),
                    Template::Hand => self.hand(),
                    Template::Creature => self.creature(),
                    _ => unreachable!(),
                }
            };
            for shape in &mut shapes {
                shape.material = self.material;
            }
            shapes.extend_from_slice(&self.shapes);
            let mut mesh = Volume { shapes, resolution: self.resolution, smooth_iterations: 2 }.build()?;
            uv::unwrap(&mut mesh, uv::UnwrapMethod::Box, 2, 2048)?;
            mesh
        };
        for id in mesh.vert_ids().collect::<Vec<_>>() {
            mesh.vert_mut(id).unwrap().pos *= self.scale;
        }
        for m in &mut mesh.morphs {
            for d in m.deltas.values_mut() {
                *d *= self.scale;
            }
        }
        for (tag, vert) in mesh.vert_tags.clone() {
            if self.template == Template::Hand {
                continue;
            }
            for (sign, name) in [(-1., "R"), (1., "L")] {
                let set = vert.iter().copied().filter(|&i| mesh.pos(i).x * sign > 0.).collect::<Vec<_>>();
                if !set.is_empty() {
                    mesh.tag_verts(&format!("{tag}.{name}"), &set);
                }
            }
        }
        Ok(mesh)
    }

    fn head(&self) -> Result<BMesh> {
        let res = self.resolution as u32;
        let mut mesh = primitives::uv_sphere(1., res * 2, res, Vec3::ZERO)?;
        let mut expressions =
            ["Blink", "Smile", "JawOpen"].map(|name| MorphTarget { name: name.into(), ..Default::default() });
        let bell = |v: f32, s: f32| (-(v / s).powi(2)).exp();
        let eyes = self.control("eyes");
        let spacing = self.control("spacing") * 0.42;
        let mouth = self.control("mouth");
        for i in mesh.vert_ids().collect::<Vec<_>>() {
            let p = mesh.pos(i);
            let (x, y, z) = (p.x, p.y, p.z);
            let a = x.abs();
            let front = (-z * 3.).clamp(0., 1.);
            let lower = ((0.09 - y) / 1.05).clamp(0., 1.);
            let lower = lower * lower * (3. - 2. * lower);
            let u = (a - spacing) / eyes;
            let lid = (y + 0.048 - u * 0.07) / eyes;
            let eye = bell(u, 0.225) * bell(lid, 0.125);
            let brow = bell(u, 0.29) * bell(lid - 0.155 + u * u * 1.1, 0.078);
            let cheek = bell(a - 0.55, 0.27) * bell(y + 0.255, 0.21);
            let nose = bell(x, 0.115) * bell(y + 0.14, 0.28) * 0.073
                + bell(x, 0.122) * bell(y + 0.305, 0.085) * 0.113
                + bell(a - 0.12, 0.072) * bell(y + 0.342, 0.062) * 0.052
                - bell(a - 0.085, 0.036) * bell(y + 0.36, 0.026) * 0.039;
            let lip_y = y + 0.543 - 0.026 * bell(a - 0.087, 0.065) - 0.07 * a * a;
            let lip = bell(x, 0.26 * mouth) * (0.085 * bell(lip_y, 0.078) - 0.056 * bell(lip_y, 0.021));
            let chin = bell(x, 0.295) * bell(y + 0.821, 0.135) * self.control("chin");
            let helix = ((z / 0.143).powi(2) + ((y + 0.129) / 0.207).powi(2)).sqrt();
            let ear = (1. - bell(helix, 0.52) * 0.55 + 0.25 * bell(helix - 0.78, 0.145))
                * bell(y + 0.137, 0.238)
                * bell(z, 0.146)
                * self.control("ears");
            let width = 1. + (self.control("jaw") - 1.) * lower * 0.75 - 0.15 * lower;
            let eye_rim = bell(((u / 0.22).powi(2) + (lid / 0.103).powi(2)).sqrt() - 1., 0.22);
            let face = front
                * (0.092 * eye
                    - 0.035 * eye_rim
                    - 0.043 * brow
                    - 0.048 * cheek
                    - nose * self.control("nose")
                    - lip
                    - 0.065 * chin);
            let profile = z * (0.90 - 0.079 * lower) * self.control("depth") - 0.434 * lower * lower;
            let q = Vec3::new(x * 0.735 * width * self.control("width") + x.signum() * 0.17 * ear, y, profile + face)
                * 0.117;
            mesh.vert_mut(i).unwrap().pos = q;
            let region = if ear > 0.15 {
                "ear"
            } else if y > 0.35 {
                "crown"
            } else if front < 0.5 {
                "skull"
            } else if eye > 0.06 {
                "eyelid"
            } else if brow > 0.15 {
                "brow"
            } else if nose > 0.025 {
                "nose"
            } else if lip_y.abs() < 0.11 && a < 0.32 * mouth {
                "lips"
            } else if y < -0.55 {
                "jaw"
            } else {
                "cheek"
            };
            mesh.tag_verts(region, &[i]);
            let support = bell(x, 0.36 * mouth) * bell(lip_y, 0.22) * front;
            // Close the entire opening, including its lateral corners. An
            // ordinary Gaussian leaves a strip of the iris exposed. The
            // support transitions to zero below the brow and over the cheek.
            let window = |p: f32, inner: f32, outer: f32| {
                let t = ((p.abs() - inner) / (outer - inner)).clamp(0., 1.);
                1. - t * t * (3. - 2. * t)
            };
            let closure = window(u, 0.155, 0.30) * window(lid, 0.104, 0.205);
            let blink = Vec3::new(
                (-u * 0.018) * closure,
                (-lid * 0.957 - 0.012 + u * u * 0.56) * eyes * closure,
                -0.081 * eye + 0.026 * eye_rim + 0.014 * closure,
            ) * front;
            let smile = Vec3::new(x * 0.27, 0.144 * a * a / (a * a + 0.065) - 0.005, 0.015) * support;
            let jaw = Vec3::new(0., -0.16, 0.08) * ((-lip_y + 0.018) * 12.).clamp(0., 1.) * front;
            for (layer, d) in expressions.iter_mut().zip([blink, smile, jaw]) {
                if d.length() > 1e-5 {
                    layer.deltas.insert(i, d * 0.117);
                }
            }
        }
        for f in mesh.face_ids().collect::<Vec<_>>() {
            mesh.face_mut(f).unwrap().material = self.material;
            let first = mesh.face(f).unwrap().verts[0];
            if let Some(tag) = mesh.vert_tags.iter().find(|(_, s)| s.contains(&first)).map(|(n, _)| n.clone()) {
                mesh.tag_faces(&tag, &[f]);
            }
        }
        mesh.morphs = expressions.into();
        Ok(mesh)
    }
    fn body(&self) -> Vec<Shape> {
        let build = self.control("build");
        let shoulders = 0.185 * self.control("shoulders");
        let hips = 0.091 * self.control("hips");
        let arms = self.control("arms");
        let legs = self.control("legs");
        let x = |t: f32| shoulders + t * arms;
        let mut shapes = vec![
            ball("pelvis", [0., 0.946, 0.008], [hips + 0.091 * build, 0.145, 0.121 * build], 0., false),
            ball("waist", [0., 1.104, 0.005], [0.137 * self.control("waist"), 0.188, 0.095 * build], 0.07, false),
            ball("chest", [0., 1.283, -0.009], [shoulders * 0.935, 0.20, 0.121 * build], 0.065, false),
            limb("neck", &[[0., 1.404, 0.016, 0.076], [0., 1.56, 0., 0.062]], 0.053, false),
            ball("head", [0., 1.634, -0.023], [0.092, 0.118, 0.101].map(|r| r * self.control("head")), 0.021, false),
            ball("chin", [0., 1.578, -0.055], [0.068, 0.066, 0.069], 0.022, false),
            limb("shoulder", &[[0.055, 1.416, 0., 0.057], [shoulders, 1.393, 0., 0.077 * build]], 0.055, true),
            limb(
                "arm",
                &[
                    [shoulders, 1.395, 0., 0.066 * build],
                    [x(0.135), 1.369, 0., 0.059 * build],
                    [x(0.278), 1.355, 0.009, 0.044 * build],
                ],
                0.018,
                true,
            ),
            limb(
                "forearm",
                &[
                    [x(0.278), 1.355, 0.009, 0.042 * build],
                    [x(0.342), 1.353, -0.006, 0.048 * build],
                    [x(0.533), 1.338, -0.044, 0.028 * build],
                ],
                0.016,
                true,
            ),
            ball("hand", [x(0.59), 1.333, -0.052], [0.085, 0.026 * build, 0.045 * build], 0.017, true),
            limb("thumb", &[[x(0.545), 1.33, -0.071, 0.023], [x(0.59), 1.306, -0.104, 0.015]], 0.01, true),
            limb(
                "thigh",
                &[
                    [hips, 0.94, 0., 0.094 * build],
                    [hips + 0.004, 0.785, 0., 0.091 * build],
                    [hips + 0.006, 0.532, -0.023, 0.058 * build],
                ],
                0.035,
                true,
            ),
            limb(
                "calf",
                &[
                    [hips + 0.006, 0.532, -0.023, 0.056 * build],
                    [hips + 0.015, 0.373, 0.011, 0.067 * build],
                    [hips + 0.02, 0.082, 0., 0.034 * build],
                ],
                0.014,
                true,
            ),
            ball("foot", [hips + 0.02, 0.054, -0.065], [0.055 * build, 0.054, 0.125], 0.021, true),
        ];
        let y = |h: f32| if h < 0.94 { h * legs } else { h + 0.94 * (legs - 1.) };
        for shape in &mut shapes {
            match &mut shape.form {
                Form::Ellipsoid { center, .. } => center[1] = y(center[1]),
                Form::Limb { points } => {
                    for p in points {
                        p[1] = y(p[1]);
                    }
                }
                _ => {}
            }
        }
        shapes
    }
    fn hand(&self) -> Vec<Shape> {
        let w = self.control("palm");
        let f = self.control("thickness");
        let s = self.control("spread");
        let thumb = self.control("thumb");
        let mut shapes = vec![
            ball("palm", [0., 0.056, 0.], [0.044 * w, 0.057, 0.018 * f], 0., false),
            ball("wrist", [0., 0.004, 0.003], [0.031 * w, 0.027, 0.017 * f], 0.012, false),
            ball("thenar", [-0.021 * w, 0.044, -0.007], [0.019 * w, 0.038, 0.015 * f], 0.009, false),
            limb(
                "thumb",
                &[
                    [-0.023 * w, 0.042, -0.005, 0.016 * f],
                    [-0.044 * w, 0.054, -0.011, 0.013 * f],
                    [-0.044 * w - 0.022 * thumb, 0.055 + 0.029 * thumb, -0.021, 0.009 * f],
                ],
                0.006,
                false,
            ),
        ];
        for (i, (tag, x, h, base)) in [
            ("index", -0.029, 0.086, 0.092),
            ("middle", -0.009, 0.096, 0.094),
            ("ring", 0.011, 0.089, 0.091),
            ("little", 0.030, 0.071, 0.082),
        ]
        .into_iter()
        .enumerate()
        {
            let x = x * w;
            let tip = x * (1. + 0.58 * s);
            let r = if i == 3 { 0.0082 * f } else { 0.0091 * f };
            let h = h * self.control(tag);
            shapes.push(limb(
                tag,
                &[
                    [x, base - 0.019, 0., r * 1.28],
                    [x, base, 0., r * 1.1],
                    [(x + tip) * 0.5, base + h * 0.46, -0.004, r],
                    [x + (tip - x) * 0.79, base + h * 0.76, -0.009, r * 0.86],
                    [tip, base + h, -0.016, r * 0.79],
                ],
                0.0035,
                false,
            ));
        }
        shapes
    }
    fn creature(&self) -> Vec<Shape> {
        let l = self.control("trunk");
        let m = self.control("snout");
        let t = self.control("tail");
        let r = self.control("build");
        let horn = self.control("horns");
        let ear = self.control("ears");
        let h = 0.53 * self.control("legs");
        let z = -0.4 * l;
        let mut s = vec![
            ball("trunk", [0., h, 0.], [0.205 * r, 0.223 * r, 0.452 * l], 0., false),
            limb("neck", &[[0., h + 0.018, z + 0.1, 0.17 * r], [0., h + 0.3, z - 0.05, 0.108 * r]], 0.07, false),
            ball("head", [0., h + 0.36, z - 0.065], [0.171, 0.16, 0.174], 0.042, false),
            ball("muzzle", [0., h + 0.315, z - 0.197], [0.113, 0.086, 0.141 * m], 0.033, false),
            limb(
                "horn",
                &[
                    [0.075, h + 0.477, z - 0.04, 0.046],
                    [0.09, h + 0.53 + 0.10 * horn, z + 0.035, 0.027],
                    [0.073, h + 0.55 + 0.154 * horn, z + 0.109, 0.009],
                ],
                0.012,
                true,
            ),
            limb(
                "ear",
                &[[0.119, h + 0.412, z, 0.052], [0.146 + ear * 0.121, h + 0.475, z + 0.066, 0.021]],
                0.014,
                true,
            ),
            limb(
                "tail",
                &[
                    [0., h, 0.355 * l, 0.087],
                    [0., h + 0.075, 0.44 * l + 0.11 * t, 0.06],
                    [0., h + 0.22, 0.44 * l + 0.255 * t, 0.036],
                    [0., h + 0.355, 0.44 * l + 0.29 * t, 0.019],
                ],
                0.024,
                false,
            ),
        ];
        for (tag, z) in [("foreleg", -0.25 * l), ("hindleg", 0.26 * l)] {
            s.push(limb(
                tag,
                &[
                    [0.11, h, z, 0.105 * r],
                    [0.138, h * 0.59, z - 0.036, 0.061 * r],
                    [0.14, h * 0.35, z + 0.05, 0.047 * r],
                    [0.14, 0.058, z, 0.038 * r],
                ],
                0.044,
                true,
            ));
            s.push(ball("paw", [0.14, 0.046, z - 0.038], [0.062 * r, 0.046, 0.088], 0.016, true));
        }
        s
    }
}
