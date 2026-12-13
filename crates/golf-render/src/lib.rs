//! The reference renderer for GOLF, the Graphics Overlaid Layer Format.
//!
//! [`Scene`] prepares a parsed document for one output size and language.
//! [`Scene::render`] draws the overlay for one frame onto a transparent
//! [`Surface`] in linear light, for the caller to composite over the video
//! or encode as an image. [`Scene::render_onto`] draws straight onto a
//! surface that already holds the video frame, which is what blend modes
//! need. [`LiveScene`] does the same for a document that takes live updates.
//! [`Scene::plan`] gives a frame as pieces for a graphics chip to composite,
//! which the `golf-gl` crate carries out.
//!
//! Output is encoded for the document's [`ColourSpace`]; see the `colour`
//! module's notes for how this renderer reads the draft on colour.

mod colour;
mod image;
mod live;
mod par;
mod project;
mod scene;
mod surface;
mod svg;
mod text;

pub use colour::{linear_to_srgb, srgb_to_linear, ColourSpace, Encoding};
pub use image::Image;
pub use live::LiveScene;
pub use scene::{
    blur_kernel, blur_passes, LinkArea, Node, Pixels, Plan, PlanFilter, PlanOptions, RenderError,
    Scene, SceneOptions, Tile,
};
pub use surface::{BlendMode, Bounds, Depth, Surface};

pub use par::{on_one_thread, threads};
