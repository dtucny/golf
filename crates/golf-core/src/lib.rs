//! Core library for GOLF, the Graphics Overlaid Layer Format.
//!
//! It reads a GOLF 0.1 document in either serialisation, XML or JSON, converts
//! between the two, resolves its timing
//! in exact rational arithmetic, looks up localised text, applies aspect
//! variants, and validates a document against the specification. It does not
//! render.
//!
//! ```
//! use golf_core::{parse, Rational, Timeline};
//!
//! let doc = parse(r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
//!   <head><canvas width="1920" height="1080"/></head>
//!   <body><layer id="a" begin="50f" dur="2s"><text>Hello</text></layer></body>
//! </golf>"#)?;
//! let timeline = Timeline::build(&doc)?;
//! assert!(timeline.visible_at(Rational::from_int(1)).is_empty());
//! assert_eq!(timeline.visible_at(Rational::from_int(2)).len(), 2);
//! # Ok::<(), golf_core::Diagnostic>(())
//! ```

mod check;
mod diagnostic;
mod filter;
mod json;
mod link;
mod localise;
mod model;
mod parse;
mod pin;
mod time;
mod timing;
mod tree;
mod update;

pub use check::{check, Resource, ResourceKind};
pub use diagnostic::{Diagnostic, Severity};
pub use filter::{core_blur_cap, Filter};
pub use link::Link;
pub use localise::OverrideError;
pub use model::{
    parse_aspect, Animation, AnimationKind, Attrs, Document, Element, ElementKind, Key, Pos,
    Profile, SetOverride, StringTable, Variant, NAMESPACE, SVG_NAMESPACE,
};
pub use parse::{convert, parse, parse_json, parse_xml};
pub use pin::{pin_box, pin_is_convex, pin_points};
pub use time::{FrameRate, Rational, TimeError, TimeValue};
pub use timing::{Ease, Entry, Interval, Phase, Point, Repeat, ResolvedAnimation, Timeline};
pub use tree::Format;
pub use update::{parse_updates, Live, StringUpdate, Update};
