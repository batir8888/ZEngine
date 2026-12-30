//! Concrete non-generic JSON codecs for texture and UV recipe types.
//!
//! Monomorphizing `serde_json` once inside `zengine-model-tex` avoids re-monomorphizing these
//! `Deserialize`/`Serialize` implementations inside `zengine-model`.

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
    (de_proc_tex_opts, ser_proc_tex_opts, crate::proc_tex::ProcTexOpts),
    (de_projection_opts, ser_projection_opts, crate::projection::ProjectionOpts),
    (de_uv_op_step, ser_uv_op_step, crate::uv_ops::UvOpStep),
    (de_photo_normal_opts, ser_photo_normal_opts, crate::photo_normal::PhotoNormalOpts),
    (de_brush_builder_spec, ser_brush_builder_spec, crate::brush_builder::BrushBuilderSpec),
}
