//! ZEngine — assets: meshes, textures, materials, the asset database, prefabs, builtin primitives and
//! CPU picking.
//!
//! Port of Assets, Primitives, Prefab, Picking and ImageIO. Models (glTF), animation clips and controllers,
//! audio settings and mixers, and shaders are loaded by the crates that own those types; they reach model
//! sub-assets (`"<guid>#..."`) through [`SubAssetProvider`].

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod bundles;
mod database;
pub mod import;
pub mod picking;
pub mod prefab;
pub mod primitives;
mod style;
mod types;
pub use style::{ArtStyle, Shading};
pub mod ui;

pub use database::{
    AssetDatabase, BUILTIN_MATERIALS, BUILTIN_TEXTURES, CACHE_ONLY_ASSETS, ChangedFn, DEFAULT_MESH_CACHE_BUDGET,
    DEFAULT_TEXTURE_CACHE_BUDGET, ImportFn, ImportHooks, SubAssetProvider, split_sub_ref,
};
pub use import::save_png;
pub use picking::{RaycastHit, hierarchy_bounds, object_bounds, raycast, raycast_terrain, screen_ray};
pub use primitives::{BUILTIN_MESHES, create_builtin_mesh};
pub use types::{
    AssetRecord, AssetType, BlendShape, Material, MemoryItem, Mesh, PackageItem, SkinWeight, SpriteMeta, SpriteMetrics,
    SpriteSubRegion, Texture, TextureFormat, TextureImportSettings, Vertex, resolve_sprite_metrics,
};
pub use ui::{UiBatch, UiDrawData, UiVertex, UiView};
