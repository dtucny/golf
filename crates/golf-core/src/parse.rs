//! Builds a [`Document`] from either serialisation.

use crate::diagnostic::Diagnostic;
use crate::json;
use crate::model::{
    Animation, AnimationKind, Attrs, Document, Element, ElementKind, Key, SetOverride, StringTable,
    Variant, NAMESPACE, SVG_NAMESPACE,
};
use crate::tree::{self, Format, Node};

/// Parses a GOLF document from its text, in either serialisation: XML
/// (`.gol`, `.golx`) or JSON (`.golj`). [`Format::detect`] tells which.
///
/// Returns `Err` only when the text is not a GOLF document at all: malformed
/// XML or JSON, or a root that is not `golf` in the GOLF namespace.
/// Structural problems inside a document (an unknown element, an element in
/// the wrong place) are recorded in [`Document::parse_diagnostics`] and the
/// offending element is left out of the model.
pub fn parse(source: &str) -> Result<Document, Diagnostic> {
    match Format::detect(source) {
        Format::Xml => parse_xml(source),
        Format::Json => parse_json(source),
    }
}

/// Parses a GOLF document from its XML text.
pub fn parse_xml(source: &str) -> Result<Document, Diagnostic> {
    document(&tree::from_xml(source, false)?)
}

/// Parses a GOLF document from its JSON text.
pub fn parse_json(source: &str) -> Result<Document, Diagnostic> {
    document(&json::from_json(source)?)
}

/// Converts a document's text to the serialisation `to`. The source may be in
/// either serialisation.
///
/// The result carries the whole document: every element, attribute and piece
/// of text, including any that a validator would reject. Comments and layout
/// are not part of a document and are not carried.
pub fn convert(source: &str, to: Format) -> Result<String, Diagnostic> {
    let root = match Format::detect(source) {
        Format::Xml => tree::from_xml(source, true)?,
        Format::Json => json::from_json(source)?,
    };
    check_root(&root)?;
    Ok(match to {
        Format::Xml => tree::to_xml(&root),
        Format::Json => json::to_json(&root),
    })
}

fn check_root(root: &Node) -> Result<(), Diagnostic> {
    if root.name != "golf" {
        return Err(Diagnostic::error(
            "root",
            root.pos,
            format!(
                "the root element is <{}>, but a GOLF document starts with <golf>",
                root.name
            ),
        ));
    }
    if root.ns.as_deref() != Some(NAMESPACE) {
        return Err(Diagnostic::error(
            "namespace",
            root.pos,
            match root.ns.as_deref() {
                Some(ns) => format!("the root is in namespace `{ns}`, expected `{NAMESPACE}`"),
                None => format!("the root has no namespace, expected xmlns=\"{NAMESPACE}\""),
            },
        ));
    }
    Ok(())
}

fn document(root: &Node) -> Result<Document, Diagnostic> {
    check_root(root)?;
    let mut p = Parser {
        diagnostics: Vec::new(),
    };
    let pos = root.pos;

    let mut doc = Document {
        attrs: p.attrs(root, false),
        pos,
        meta: Vec::new(),
        canvas: None,
        fonts: Vec::new(),
        styles: Vec::new(),
        defs: Vec::new(),
        strings: Vec::new(),
        shared: Default::default(),
        variants: Vec::new(),
        layers: Vec::new(),
        parse_diagnostics: Vec::new(),
    };

    let (mut heads, mut bodies) = (0, 0);
    for child in p.golf_children(root) {
        match child.name.as_str() {
            "head" => {
                heads += 1;
                if heads > 1 {
                    p.error(child, "structure", "a document has only one <head>");
                }
                p.head(child, &mut doc);
            }
            "body" => {
                bodies += 1;
                if bodies > 1 {
                    p.error(child, "structure", "a document has only one <body>");
                }
                for layer in p.golf_children(child) {
                    if layer.name.as_str() == "layer" {
                        doc.layers.push(p.visual(layer, ElementKind::Layer));
                    } else {
                        p.misplaced(layer, "body");
                    }
                }
            }
            _ => p.misplaced(child, "golf"),
        }
    }
    if heads == 0 {
        p.diagnostics.push(Diagnostic::error(
            "structure",
            pos,
            "the document has no <head>",
        ));
    }
    if bodies == 0 {
        p.diagnostics.push(Diagnostic::error(
            "structure",
            pos,
            "the document has no <body>",
        ));
    }
    doc.parse_diagnostics = p.diagnostics;
    Ok(doc)
}

struct Parser {
    diagnostics: Vec<Diagnostic>,
}

impl Parser {
    fn pos(&self, node: &Node) -> crate::model::Pos {
        node.pos
    }

    fn error(&mut self, node: &Node, code: &'static str, message: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::error(code, node.pos, message));
    }

    fn misplaced(&mut self, node: &Node, parent: &str) {
        let name = node.name.clone();
        self.error(
            node,
            "structure",
            format!("<{name}> is not allowed inside <{parent}>"),
        );
    }

    /// The element children of `node` that are in the GOLF namespace. Elements
    /// in any other namespace are reported and skipped.
    fn golf_children<'a>(&mut self, node: &'a Node) -> Vec<&'a Node> {
        let mut out = Vec::new();
        for child in &node.children {
            if child.ns.as_deref() == Some(NAMESPACE) {
                out.push(child);
            } else {
                let name = child.name.clone();
                self.error(
                    child,
                    "namespace",
                    format!("<{name}> is not in the GOLF namespace"),
                );
            }
        }
        out
    }

    /// Reads attributes. Outside inline SVG content, American spellings are
    /// rewritten to the primary English ones, so the rest of the crate only
    /// ever sees `colourSpace` and `centre`.
    fn attrs(&self, node: &Node, svg_content: bool) -> Attrs {
        node.attrs
            .iter()
            .map(|(name, value)| {
                if svg_content {
                    (name.clone(), value.clone())
                } else {
                    let name = english_name(name);
                    let value = english_value(&name, value);
                    (name, value)
                }
            })
            .collect()
    }

    fn head(&mut self, head: &Node, doc: &mut Document) {
        for child in self.golf_children(head) {
            let pos = self.pos(child);
            match child.name.as_str() {
                "meta" => {
                    let attrs = self.attrs(child, false);
                    match (attrs.get("name"), attrs.get("content")) {
                        (Some(n), Some(c)) => doc.meta.push((n.clone(), c.clone())),
                        _ => self.error(child, "structure", "<meta> needs `name` and `content`"),
                    }
                }
                "canvas" => {
                    if doc.canvas.is_some() {
                        self.error(child, "structure", "a document has only one <canvas>");
                        continue;
                    }
                    let mut canvas = self.plain(child, ElementKind::Canvas);
                    for region in self.golf_children(child) {
                        if region.name.as_str() == "region" {
                            canvas
                                .children
                                .push(self.plain(region, ElementKind::Region));
                        } else {
                            self.misplaced(region, "canvas");
                        }
                    }
                    doc.canvas = Some(canvas);
                }
                "font" => doc.fonts.push(self.plain(child, ElementKind::Font)),
                "style" => doc.styles.push(self.plain(child, ElementKind::Style)),
                "defs" => {
                    for def in self.golf_children(child) {
                        match item_kind(def.name.as_str()) {
                            Some(kind) => doc.defs.push(self.visual(def, kind)),
                            None => self.misplaced(def, "defs"),
                        }
                    }
                }
                "strings" => {
                    let attrs = self.attrs(child, false);
                    let mut table = StringTable {
                        lang: attrs.get("xml:lang").cloned(),
                        entries: Default::default(),
                        sets: Vec::new(),
                        pos,
                    };
                    for entry in self.golf_children(child) {
                        match entry.name.as_str() {
                            "s" => match entry.attr("key") {
                                Some(key) => {
                                    let text = entry.text.clone();
                                    if table.entries.insert(key.to_string(), text).is_some() {
                                        self.error(
                                            entry,
                                            "string-key",
                                            format!("the key `{key}` appears twice in this table"),
                                        );
                                    }
                                }
                                None => self.error(entry, "structure", "<s> needs a `key`"),
                            },
                            "set" => table.sets.push(self.set(entry)),
                            _ => self.misplaced(entry, "strings"),
                        }
                    }
                    doc.strings.push(table);
                }
                "variant" => {
                    let mut variant = Variant {
                        aspect: child.attr("aspect").map(str::to_string),
                        sets: Vec::new(),
                        pos,
                    };
                    for set in self.golf_children(child) {
                        if set.name.as_str() == "set" {
                            variant.sets.push(self.set(set));
                        } else {
                            self.misplaced(set, "variant");
                        }
                    }
                    doc.variants.push(variant);
                }
                _ => self.misplaced(child, "head"),
            }
        }
    }

    fn set(&mut self, node: &Node) -> SetOverride {
        set_override(node)
    }

    /// An element with attributes only, such as `font` or `region`.
    fn plain(&mut self, node: &Node, kind: ElementKind) -> Element {
        Element {
            kind,
            name: node.name.clone(),
            attrs: self.attrs(node, false),
            text: None,
            children: Vec::new(),
            animations: Vec::new(),
            pos: self.pos(node),
        }
    }

    /// A layer, group or item, with its children and animations.
    fn visual(&mut self, node: &Node, kind: ElementKind) -> Element {
        let mut element = self.plain(node, kind);
        if kind == ElementKind::Svg {
            self.svg_children(node, &mut element);
            return element;
        }
        if kind == ElementKind::Text {
            let text = node.text.clone();
            element.text = (!text.is_empty()).then_some(text);
        }
        let container = matches!(kind, ElementKind::Layer | ElementKind::Group);
        for child in self.golf_children(node) {
            let name = child.name.as_str();
            if let Some(animation) = self.animation(child) {
                element.animations.push(animation);
            } else if let (true, Some(kind)) = (container, item_kind(name)) {
                element.children.push(self.visual(child, kind));
            } else {
                self.misplaced(child, &element.name);
            }
        }
        element
    }

    /// Children of inline `<svg>`, or of an element inside it. Everything is
    /// kept, so the validator can report what falls outside the SVG subset.
    fn svg_children(&mut self, node: &Node, parent: &mut Element) {
        for child in &node.children {
            let ns = child.ns.as_deref();
            if ns != Some(NAMESPACE) && ns != Some(SVG_NAMESPACE) {
                let name = child.name.clone();
                self.error(
                    child,
                    "namespace",
                    format!("<{name}> is in neither the GOLF nor the SVG namespace"),
                );
                continue;
            }
            // SMIL's <animate> names its target with `attributeName`; GOLF's
            // uses `attr`. A SMIL one stays in the tree to be reported.
            if !child.attr("attributeName").is_some() {
                if let Some(animation) = self.animation(child) {
                    parent.animations.push(animation);
                    continue;
                }
            }
            let mut element = Element {
                kind: ElementKind::SvgNode,
                name: child.name.clone(),
                attrs: self.attrs(child, true),
                text: None,
                children: Vec::new(),
                animations: Vec::new(),
                pos: self.pos(child),
            };
            self.svg_children(child, &mut element);
            parent.children.push(element);
        }
    }

    fn animation(&mut self, node: &Node) -> Option<Animation> {
        let kind = match node.name.as_str() {
            "animate" => AnimationKind::Animate,
            "keyframes" => AnimationKind::Keyframes,
            "track" => AnimationKind::Track,
            _ => return None,
        };
        let mut animation = Animation {
            kind,
            attrs: self.attrs(node, false),
            keys: Vec::new(),
            pos: self.pos(node),
        };
        for child in &node.children {
            if kind == AnimationKind::Keyframes && child.name.as_str() == "k" {
                animation.keys.push(Key {
                    attrs: self.attrs(child, false),
                    pos: self.pos(child),
                });
            } else {
                self.misplaced(child, node.name.as_str());
            }
        }
        Some(animation)
    }
}

/// Reads a `<set>`, in a document or in a live update.
pub(crate) fn set_override(node: &Node) -> SetOverride {
    let attr = node.attr("attr").map(english_name);
    let value = node.attr("value").map(|v| match &attr {
        Some(attr) => english_value(attr, v),
        None => v.to_string(),
    });
    SetOverride {
        target: node.attr("ref").map(str::to_string),
        attr,
        value,
        pos: node.pos,
    }
}

fn item_kind(name: &str) -> Option<ElementKind> {
    match name {
        "group" => Some(ElementKind::Group),
        "text" => Some(ElementKind::Text),
        "svg" => Some(ElementKind::Svg),
        "image" => Some(ElementKind::Image),
        "use" => Some(ElementKind::Use),
        _ => None,
    }
}

/// Rewrites an American attribute name to its primary English spelling.
fn english_name(name: &str) -> String {
    name.replace("color", "colour")
        .replace("Color", "Colour")
        .replace("center", "centre")
        .replace("Center", "Centre")
}

/// Rewrites the keyword `center` to `centre` in the attributes that take it.
fn english_value(name: &str, value: &str) -> String {
    match name {
        "align" | "origin" if value.trim() == "center" => "centre".to_string(),
        "anchor" => match value.split_once(':') {
            Some((region, rest)) if rest == "center" || rest.starts_with("center ") => {
                format!("{region}:centre{}", &rest["center".len()..])
            }
            _ => value.to_string(),
        },
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn american_spellings_become_english() {
        assert_eq!(english_name("colorSpace"), "colourSpace");
        assert_eq!(english_name("colourSpace"), "colourSpace");
        assert_eq!(english_value("align", "center"), "centre");
        assert_eq!(
            english_value("anchor", "title-safe:center"),
            "title-safe:centre"
        );
        assert_eq!(english_value("anchor", "title-safe:top"), "title-safe:top");
        assert_eq!(english_value("fill", "center"), "center");
    }
}
