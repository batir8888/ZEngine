//! Directed static assembly constraints. A mate moves only its designated
//! follower. Check all residuals after a pass to diagnose conflicting mates.
use super::{
    mount::{Frame, frame},
    parameters::{Environment, Expression},
};
use crate::{ModelDocument, ModelError, Result};
use serde::{Deserialize, Serialize};
use zengine_math::{Mat4, Quat, Vec3};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Point,
    Frame,
    Parallel,
    Coaxial,
    Plane,
    Gap,
    Tangent,
    SurfaceTangent,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mate {
    pub name: String,
    pub moving: String,
    pub target: String,
    pub kind: Kind,
    #[serde(default)]
    pub flip: bool,
    /// Signed offset in metres along the target Z axis.
    #[serde(default)]
    pub gap: Option<Expression>,
}

fn align(a: Frame, z: Vec3) -> Quat {
    let axis = a.z.cross(z);
    let dot = a.z.dot(z).clamp(-1., 1.);
    if axis.length() > 1e-7 {
        Quat::angle_axis(axis.length().atan2(dot).to_degrees(), axis)
    } else if dot < 0. {
        Quat::angle_axis(180., a.x)
    } else {
        Quat::IDENTITY
    }
}

struct Adjustment {
    pivot: Vec3,
    delta: Vec3,
    turn: Quat,
}
impl Adjustment {
    fn satisfied(&self) -> bool {
        self.delta.length() <= 1e-6 && Vec3::new(self.turn.x, self.turn.y, self.turn.z).length() <= 2e-6
    }
    fn apply(&self, doc: &mut ModelDocument, name: &str) -> Result<()> {
        let part = doc.part_or_default(Some(name))?;
        let (world, sign) = doc.world_transform(part);
        if sign == 0. {
            return Err(ModelError::invalid("cannot mate a singular transform"));
        }
        let (parent, rotation) = if let Some(p) = part.parent.as_deref() {
            let parent = doc.part_or_default(Some(p))?;
            if !parent.visible
                || !matches!(parent.role, crate::document::PartRole::Main | crate::document::PartRole::Lowpoly)
            {
                return Err(ModelError::invalid("mate needs a visible parent"));
            }
            let (m, s) = doc.world_transform(parent);
            let axes = [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD].map(|d| m.transform_dir(d));
            let [x, y, z] = axes.map(|a| a.normalize());
            let uniform = axes.iter().all(|d| (d.length() - axes[0].length()).abs() <= axes[0].length() * 1e-5);
            if s <= 0. || !uniform || (x.cross(y) - z).length() > 1e-5 {
                return Err(ModelError::invalid("mate requires a rigid or uniformly scaled parent"));
            }
            (m, Quat::from_basis(x, y, z))
        } else {
            (Mat4::IDENTITY, Quat::IDENTITY)
        };
        let origin = world.transform_point(Vec3::ZERO);
        let shifted = self.pivot + self.turn.rotate(origin - self.pivot) + self.delta;
        let next = parent.inverse().transform_point(shifted);
        if !next.length().is_finite() {
            return Err(ModelError::invalid("mate exceeded position range"));
        }
        let q = (rotation.inverse() * self.turn * rotation * part.rotation_quat()).normalized();
        let target = doc.part_or_default_mut(Some(name))?;
        target.position = next;
        if self.turn != Quat::IDENTITY {
            // Recover pitch using atan2 to retain precision around +/- 90 degrees.
            let forward = q.rotate(Vec3::FORWARD);
            let horizontal = forward.x.hypot(forward.z);
            let mut euler = q.to_euler();
            euler.x = (-forward.y).atan2(horizontal).to_degrees();
            if horizontal > 1e-5 {
                euler.y = forward.x.atan2(forward.z).to_degrees();
                euler.z = q.rotate(Vec3::RIGHT).y.atan2(q.rotate(Vec3::UP).y).to_degrees();
            }
            target.rotation_deg = euler;
        }
        Ok(())
    }
}

impl Mate {
    fn adjustment(&self, doc: &ModelDocument, name: &str, env: &Environment) -> Result<Adjustment> {
        let moving = frame(doc, &self.moving)?;
        let target = frame(doc, &self.target)?;
        let gap = self.gap.as_ref().map(|g| env.distance(g)).transpose()?;
        if self.kind == Kind::Parallel && gap.is_some() || self.kind == Kind::Gap && gap.is_none() {
            return Err(ModelError::invalid("parallel takes no gap, a gap mate needs a signed gap"));
        }
        if self.flip && matches!(self.kind, Kind::Point | Kind::Gap | Kind::Tangent | Kind::SurfaceTangent) {
            return Err(ModelError::invalid("flip requires an orientation constraint"));
        }
        let z = if self.flip { -target.z } else { target.z };
        let turn = match self.kind {
            Kind::Frame => target.rotation(self.flip) * moving.rotation(false).inverse(),
            Kind::Plane | Kind::Parallel | Kind::Coaxial => align(moving, z),
            _ => Quat::IDENTITY,
        };
        let d = target.origin + target.z * gap.unwrap_or(0.) - moving.origin;
        let delta = match self.kind {
            Kind::Point | Kind::Frame => d,
            Kind::Parallel => Vec3::ZERO,
            Kind::Coaxial if gap.is_none() => d - target.z * target.z.dot(d),
            Kind::Coaxial => d,
            Kind::Plane | Kind::Gap => target.z * target.z.dot(d),
            Kind::SurfaceTangent => {
                let tree = |id: &str| -> Result<_> {
                    let mesh = doc.world_mesh(doc.part_or_default(Some(id))?, true);
                    Ok(crate::bmesh_bvh::TriBvh::build(&mesh))
                };
                let base = &doc.designs.assembly.mounts[&self.target].part;
                let offset = crate::collision::surface_offset(&tree(name)?, &tree(base)?, target.z)?;
                target.z * (offset + gap.unwrap_or(0.))
            }
            Kind::Tangent => {
                // Support of the evaluated surface against the target's tangent plane.
                let mesh = doc.world_mesh(doc.part_or_default(Some(name))?, true);
                let min = mesh
                    .vert_ids()
                    .map(|id| (mesh.pos(id) - target.origin).dot(target.z))
                    .reduce(f32::min)
                    .ok_or_else(|| ModelError::selection("tangent mate needs a nonempty surface"))?;
                target.z * (gap.unwrap_or(0.) - min)
            }
        };
        Ok(Adjustment { pivot: moving.origin, delta, turn: turn.normalized() })
    }
}

pub(super) fn solve(doc: &mut ModelDocument, part: &str, mates: &[Mate], env: &Environment) -> Result<usize> {
    for _ in 0..24 {
        let mut moved = 0;
        for mate in mates {
            let change = mate.adjustment(doc, part, env)?;
            if !change.satisfied() {
                change.apply(doc, part)?;
                moved += 1;
            }
        }
        if moved == 0 {
            return Ok(mates.len());
        }
    }
    let names = mates.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ");
    Err(ModelError::selection(format!("conflicting or unconverged mates on '{part}': {names}")))
}
