//! Topology edits that stage the affected part before replacing its mesh.
mod grid;
mod knife;
mod slide;

pub use grid::GridFill;
pub use knife::KnifeProject;
pub use slide::Slide;
