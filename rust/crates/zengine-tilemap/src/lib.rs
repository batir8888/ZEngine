//! Tilemaps (port of Tilemap.h / Tilemap.cpp, FR-2D-02): tile assets (simple, rule, animated), palettes, the tile
//! library, rule / animation resolution of cells, and TilemapCollider2D shapes.
//!
//! The components (Grid, Tilemap, TilemapRenderer, TilemapCollider2D) live in zengine-scene. The 2D physics world
//! reads a TilemapCollider2D's shapes from the component: [`update_tilemap_colliders`] fills them before each step.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod asset;
mod collider;
pub mod library;
mod resolve;

pub use asset::{
    Neighbor, PaletteCell, RuleOutput, RuleTransform, TileAsset, TileCollider, TileKind, TilePaletteAsset, TileRule,
};
pub use collider::{
    build_polygons, build_polygons_for_tilemap, build_polygons_from_cells, shape_key, update_tilemap_colliders,
};
pub use resolve::{Resolved, cached_cells, frame_at, resolve, resolved_cells};
