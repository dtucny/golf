//! The document model: a GOLF file as parsed, before timing is resolved.
//!
//! Attributes are kept as the strings the author wrote, so that aspect
//! variants and per-language overrides can replace any of them. Typed readers
//! such as [`Document::frame_rate`] interpret them on demand.

use std::collections::BTreeMap;
use std::fmt;

use crate::diagnostic::Diagnostic;
use crate::time::{FrameRate, TimeError};

/// The namespace of GOLF 0.1 documents.
pub const NAMESPACE: &str = "urn:x-golf:0.1";

/// The namespace a document may use on inline `<svg>` content.
pub const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// A line and column in the source file, both counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

/// A conformance profile. Each one includes everything in the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Profile {
    Core,
    Vector,
    Full,
}

impl Profile {
    pub fn parse(s: &str) -> Option<Profile> {
        match s {
            "core" => Some(Profile::Core),
            "vector" => Some(Profile::Vector),
            "full" => Some(Profile::Full),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Core => "core",
            Profile::Vector => "vector",
            Profile::Full => "full",
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub type Attrs = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementKind {
    Canvas,
    Region,
    Font,
    Style,
    Layer,
    Group,
    Text,
    Svg,
    Image,
    Use,
    /// An element inside inline `<svg>`, such as `path` or `linearGradient`.
    SvgNode,
}

/// One element of the document, with its attributes as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub kind: ElementKind,
    /// The element's tag name.
    pub name: String,
    pub attrs: Attrs,
    /// Inline text of a `text` element, with runs of white space collapsed.
    pub text: Option<String>,
    pub children: Vec<Element>,
    pub animations: Vec<Animation>,
    pub pos: Pos,
}

impl Element {
    pub fn id(&self) -> Option<&str> {
        self.attr("id")
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    /// True for the kinds that sit on the timeline: layers and what they hold.
    pub fn is_timed(&self) -> bool {
        matches!(
            self.kind,
            ElementKind::Layer
                | ElementKind::Group
                | ElementKind::Text
                | ElementKind::Svg
                | ElementKind::Image
                | ElementKind::Use
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationKind {
    /// `<animate>`: a tween of one attribute between two values.
    Animate,
    /// `<keyframes>`: one attribute through several `<k>` points.
    Keyframes,
    /// `<track>`: a transform sampled at every frame, as a motion tracker
    /// writes it.
    Track,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    pub kind: AnimationKind,
    pub attrs: Attrs,
    /// The `<k>` children of a `<keyframes>` element.
    pub keys: Vec<Key>,
    pub pos: Pos,
}

impl Animation {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub attrs: Attrs,
    pub pos: Pos,
}

impl Key {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }
}

/// `<set ref attr value>`: replaces one attribute of the element with that id.
#[derive(Clone, Debug, PartialEq)]
pub struct SetOverride {
    pub target: Option<String>,
    pub attr: Option<String>,
    pub value: Option<String>,
    pub pos: Pos,
}

/// A `<strings>` table: the text for one language.
#[derive(Clone, Debug, PartialEq)]
pub struct StringTable {
    pub lang: Option<String>,
    pub entries: BTreeMap<String, String>,
    /// Layout overrides that apply when this language is selected.
    pub sets: Vec<SetOverride>,
    pub pos: Pos,
}

/// A `<variant>` block: overrides for another aspect ratio.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub aspect: Option<String>,
    pub sets: Vec<SetOverride>,
    pub pos: Pos,
}

impl Variant {
    /// The aspect as `(width, height)`, when it is written as `W:H`.
    pub fn ratio(&self) -> Option<(u64, u64)> {
        parse_aspect(self.aspect.as_deref()?)
    }
}

/// Parses `16:9` into `(16, 9)`. Both parts must be positive integers.
pub fn parse_aspect(s: &str) -> Option<(u64, u64)> {
    let (w, h) = s.trim().split_once(':')?;
    let w: u64 = w.parse().ok()?;
    let h: u64 = h.parse().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

/// A parsed GOLF document.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    /// Attributes of the root `<golf>` element.
    pub attrs: Attrs,
    pub pos: Pos,
    /// `<meta name content>` pairs, in document order.
    pub meta: Vec<(String, String)>,
    /// The `<canvas>` element; its children are the `<region>` elements.
    pub canvas: Option<Element>,
    pub fonts: Vec<Element>,
    pub styles: Vec<Element>,
    /// The children of `<defs>`.
    pub defs: Vec<Element>,
    pub strings: Vec<StringTable>,
    /// Strings a live update set for every language at once, by key. A
    /// document as written has none.
    pub shared: BTreeMap<String, String>,
    pub variants: Vec<Variant>,
    /// The `<layer>` elements of `<body>`, in document order.
    pub layers: Vec<Element>,
    /// Structural problems found while parsing. [`crate::check`] reports
    /// these together with its own findings.
    pub parse_diagnostics: Vec<Diagnostic>,
}

impl Document {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    pub fn version(&self) -> Option<&str> {
        self.attr("version")
    }

    pub fn profile(&self) -> Option<Profile> {
        self.attr("profile").and_then(Profile::parse)
    }

    /// The root `xml:lang`: the document's default language.
    pub fn lang(&self) -> Option<&str> {
        self.attr("xml:lang")
    }

    /// The declared frame rate. `None` when absent, `Some(Err)` when malformed.
    pub fn frame_rate(&self) -> Option<Result<FrameRate, TimeError>> {
        self.attr("frameRate").map(FrameRate::parse)
    }

    /// The canvas reference size in canvas units.
    pub fn canvas_size(&self) -> Option<(f64, f64)> {
        let canvas = self.canvas.as_ref()?;
        let w: f64 = canvas.attr("width")?.trim().parse().ok()?;
        let h: f64 = canvas.attr("height")?.trim().parse().ok()?;
        Some((w, h))
    }

    /// The `<region>` elements the document defines.
    pub fn regions(&self) -> &[Element] {
        self.canvas.as_ref().map_or(&[], |c| c.children.as_slice())
    }

    /// Finds an element by id among regions, fonts, styles, definitions and
    /// the body. Ids inside inline SVG are not searched.
    pub fn element(&self, id: &str) -> Option<&Element> {
        fn find<'a>(elements: &'a [Element], id: &str) -> Option<&'a Element> {
            elements.iter().find_map(|e| {
                if e.kind == ElementKind::SvgNode {
                    None
                } else if e.id() == Some(id) {
                    Some(e)
                } else {
                    find(&e.children, id)
                }
            })
        }
        find(self.regions(), id)
            .or_else(|| find(&self.fonts, id))
            .or_else(|| find(&self.styles, id))
            .or_else(|| find(&self.defs, id))
            .or_else(|| find(&self.layers, id))
    }

    /// The attributes of the element or animation with this id, to change.
    pub(crate) fn attrs_mut(&mut self, id: &str) -> Option<&mut Attrs> {
        fn find<'a>(elements: &'a mut [Element], id: &str) -> Option<&'a mut Attrs> {
            for e in elements.iter_mut() {
                if e.kind == ElementKind::SvgNode {
                    continue;
                }
                if let Some(a) = e.animations.iter_mut().find(|a| a.attr("id") == Some(id)) {
                    return Some(&mut a.attrs);
                }
                if let Some(found) = find(&mut e.children, id) {
                    return Some(found);
                }
            }
            None
        }
        if self.element(id).is_some() {
            return self.element_mut(id).map(|e| &mut e.attrs);
        }
        if let Some(found) = find(&mut self.defs, id) {
            return Some(found);
        }
        find(&mut self.layers, id)
    }

    /// The animation with this id, and the element it animates.
    pub fn animation(&self, id: &str) -> Option<(&Element, &Animation)> {
        fn find<'a>(elements: &'a [Element], id: &str) -> Option<(&'a Element, &'a Animation)> {
            elements.iter().find_map(|e| {
                if e.kind == ElementKind::SvgNode {
                    return None;
                }
                e.animations
                    .iter()
                    .find(|a| a.attr("id") == Some(id))
                    .map(|a| (e, a))
                    .or_else(|| find(&e.children, id))
            })
        }
        find(&self.defs, id).or_else(|| find(&self.layers, id))
    }

    pub(crate) fn element_mut(&mut self, id: &str) -> Option<&mut Element> {
        fn find<'a>(elements: &'a mut [Element], id: &str) -> Option<&'a mut Element> {
            for e in elements.iter_mut() {
                if e.kind == ElementKind::SvgNode {
                    continue;
                }
                if e.id() == Some(id) {
                    return Some(e);
                }
                if let Some(found) = find(&mut e.children, id) {
                    return Some(found);
                }
            }
            None
        }
        if let Some(canvas) = self.canvas.as_mut() {
            if let Some(found) = find(&mut canvas.children, id) {
                return Some(found);
            }
        }
        if let Some(found) = find(&mut self.fonts, id) {
            return Some(found);
        }
        if let Some(found) = find(&mut self.styles, id) {
            return Some(found);
        }
        if let Some(found) = find(&mut self.defs, id) {
            return Some(found);
        }
        find(&mut self.layers, id)
    }
}
