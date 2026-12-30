//! Concrete non-generic JSON codecs for mesh and geometry recipe types.
//!
//! Monomorphizing `serde_json` once inside `zengine-model-mesh` prevents downstream crates
//! (especially `zengine-model`'s recipe codec) from re-monomorphizing `Deserialize`/`Serialize`
//! across crate boundaries.

use serde_json::Value;

pub type JsonResult<T> = std::result::Result<T, serde_json::Error>;

macro_rules! impl_json_codecs {
    ($(($de:ident, $ser:ident, $ty:ty)),* $(,)?) => {
        $(
            #[inline(never)]
            pub fn $de(v: Value) -> JsonResult<$ty> {
                serde_json::from_value(v)
            }

            #[inline(never)]
            pub fn $ser(v: &$ty) -> JsonResult<Vec<u8>> {
                serde_json::to_vec(v)
            }
        )*
    };
}

impl_json_codecs! {
    (de_part_role, ser_part_role, crate::types::PartRole),
    (de_modifier, ser_modifier, crate::types::Modifier),
    (de_primitive_spec, ser_primitive_spec, crate::primitives::PrimitiveSpec),
    (de_cap_mode, ser_cap_mode, crate::primitives::CapMode),
    (de_sculpt_op, ser_sculpt_op, crate::sculpt::SculptOp),
    (de_shrinkwrap_opts, ser_shrinkwrap_opts, crate::sculpt::ShrinkwrapOpts),
    (de_multires_edit, ser_multires_edit, crate::multires::Edit),
    (de_voxel_remesh_opts, ser_voxel_remesh_opts, crate::remesh::VoxelRemeshOpts),
    (de_quad_remesh_opts, ser_quad_remesh_opts, crate::quad_remesh::QuadRemeshOpts),
    (de_rig_template, ser_rig_template, crate::rig::RigTemplate),
    (de_auto_skin_opts, ser_auto_skin_opts, crate::rig::AutoSkinOpts),
    (de_arch_opts, ser_arch_opts, crate::arch::ArchOpts),
    (de_trim_strip_opts, ser_trim_strip_opts, crate::trim_sheet::TrimStripOpts),
    (de_face_query, ser_face_query, crate::select::FaceQuery),
    (de_edge_query, ser_edge_query, crate::select::EdgeQuery),
    (de_vert_query, ser_vert_query, crate::select::VertQuery),
    (de_axis, ser_axis, crate::ops::Axis),
    (de_extrude_opts, ser_extrude_opts, crate::ops::ExtrudeOpts),
    (de_extrude_along_opts, ser_extrude_along_opts, crate::ops::ExtrudeAlongOpts),
    (de_transform_opts, ser_transform_opts, crate::ops::TransformOpts),
    (de_bool_op, ser_bool_op, crate::boolean::BoolOp),
    (de_unwrap_method, ser_unwrap_method, crate::uv::UnwrapMethod),
}
