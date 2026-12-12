//! The reference renderer for GOLF, the Graphics Overlaid Layer Format.
//!
//! [`Scene`] prepares a parsed document for one output size and language;
//! [`Scene::render`] draws the overlay for one frame onto a transparent
//! [`Surface`] in linear light. The caller composites that over the decoded
//! video frame, or encodes it as an image.
//!
//! This is a first cut. [`Scene::unsupported`] lists what a given document
//! uses that is not drawn yet.

mod scene;
mod surface;
mod svg;
mod text;
mod unsupported;

pub use scene::{RenderError, Scene, SceneOptions};
pub use surface::{linear_to_srgb, premultiplied_linear, srgb_to_linear, Bounds, Surface};
