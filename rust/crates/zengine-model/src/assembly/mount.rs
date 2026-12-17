//! Resolve named attachment frames from the live cage or the actual Boolean
//! cutter placement. All comparisons and displacements are in assembly space.
use crate::{
    ModelDocument, ModelError, Result,
    measure::AxisRef,
    ops::Axis,
    select::{self, DirSpec, EdgeQuery, FaceQuery, VertQuery},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zengine_math::{Quat, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub name: String,
    pub part: String,
    pub at: Location,
    /// Optional local direction for the frame's Y axis, projected onto its plane.
    #[serde(default)]
    pub up: Option<DirSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Location {
    Local {
        #[serde(default)]
        origin: [f32; 3],
        #[serde(default)]
        axis: Option<DirSpec>,
    },
    Face {
        faces: Box<FaceQuery>,
    },
    Edge {
        edges: Box<EdgeQuery>,
    },
    Vertex {
        verts: Box<VertQuery>,
        #[serde(default)]
        axis: Option<DirSpec>,
    },
    Rings {
        rings: [String; 2],
    },
    Cutter {
        cutter: usize,
        #[serde(default)]
        axis: Option<Axis>,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
}

impl Frame {
    pub fn describe(self) -> Value {
        json!({"origin":xyz(self.origin),"x":xyz(self.x),"y":xyz(self.y),"z":xyz(self.z)})
    }
    pub fn rotation(self, flip: bool) -> Quat {
        if flip { Quat::from_basis(-self.x, self.y, -self.z) } else { Quat::from_basis(self.x, self.y, self.z) }
    }
}

impl Mount {
    pub(crate) fn resolve(&self, doc: &ModelDocument) -> Result<Frame> {
        let part = doc.part_or_default(Some(&self.part))?;
        let (world, sign) = doc.world_transform(part);
        if sign == 0. {
            return Err(ModelError::invalid(format!("singular frame for mount '{}'", self.name)));
        }
        let mesh = &part.mesh;
        let normal = |d: Vec3| world.inverse().transposed().transform_dir(d);
        let one = |count: usize| {
            if count == 1 {
                Ok(())
            } else {
                Err(ModelError::selection(format!("mount '{}' expected one element, got {count}", self.name)))
            }
        };
        let (origin, z) = match &self.at {
            Location::Local { origin, axis } => {
                let d = axis.as_ref().map(DirSpec::to_vec3).transpose()?.unwrap_or(Vec3::FORWARD);
                (world.transform_point(v(*origin)), world.transform_dir(d))
            }
            Location::Face { faces } => {
                let ids = select::select_faces(mesh, faces)?;
                one(ids.len())?;
                (world.transform_point(mesh.face_center(ids[0])), normal(mesh.face_normal(ids[0])))
            }
            Location::Edge { edges } => {
                let ids = select::select_edges(mesh, edges)?;
                one(ids.len())?;
                let [a, b] = mesh.edge(ids[0]).unwrap().verts.map(|id| world.transform_point(mesh.pos(id)));
                ((a + b) * 0.5, b - a)
            }
            Location::Vertex { verts, axis } => {
                let ids = select::select_verts(mesh, verts)?;
                one(ids.len())?;
                let d = match axis {
                    Some(dir) => world.transform_dir(dir.to_vec3()?),
                    None => normal(mesh.vert_normal(ids[0])),
                };
                (world.transform_point(mesh.pos(ids[0])), d)
            }
            Location::Rings { rings } => {
                AxisRef::for_mount(&self.part, None, Some(rings.clone()), None).resolve(doc)?
            }
            Location::Cutter { cutter, axis } => {
                AxisRef::for_mount(&self.part, *axis, None, Some(*cutter)).resolve(doc)?
            }
        };
        if !origin.length().is_finite() || !z.length().is_finite() || z.length() < 1e-8 {
            return Err(ModelError::selection(format!("degenerate mount '{}'", self.name)));
        }
        let z = z.normalize();
        let up = match &self.up {
            Some(axis) => world.transform_dir(axis.to_vec3()?),
            None => {
                let d = world.transform_dir(Vec3::UP).normalize();
                if d.dot(z).abs() > 0.999 { world.transform_dir(Vec3::RIGHT) } else { d }
            }
        };
        let x = up.cross(z).normalize();
        if !x.length().is_finite() || x.length() < 0.5 {
            return Err(ModelError::invalid(format!("mount '{}' needs up distinct from its axis", self.name)));
        }
        Ok(Frame { origin, x, y: z.cross(x), z })
    }
}

pub(crate) fn frame(doc: &ModelDocument, name: &str) -> Result<Frame> {
    doc.designs
        .assembly
        .mounts
        .get(name)
        .ok_or_else(|| ModelError::not_found(format!("missing mount '{name}'")))?
        .resolve(doc)
}
