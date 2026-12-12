//! Core library for GOLF, the Graphics Overlaid Layer Format.
//!
//! It reads the XML serialisation of a GOLF 0.1 document, resolves its timing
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
mod localise;
mod model;
mod parse;
mod time;
mod timing;

pub use check::{check, Resource, ResourceKind};
pub use diagnostic::{Diagnostic, Severity};
pub use localise::OverrideError;
pub use model::{
    parse_aspect, Animation, AnimationKind, Attrs, Document, Element, ElementKind, Key, Pos,
    Profile, SetOverride, StringTable, Variant, NAMESPACE, SVG_NAMESPACE,
};
pub use parse::parse;
pub use time::{FrameRate, Rational, TimeError, TimeValue};
pub use timing::{Ease, Entry, Interval, Phase, Point, Repeat, ResolvedAnimation, Timeline};
