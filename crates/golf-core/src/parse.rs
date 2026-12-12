//! Reads the XML serialisation into a [`Document`].

use roxmltree::Node;

use crate::diagnostic::Diagnostic;
use crate::model::{
    Animation, AnimationKind, Attrs, Document, Element, ElementKind, Key, Pos, SetOverride,
    StringTable, Variant, NAMESPACE, SVG_NAMESPACE,
};

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// Parses a GOLF document from its XML text.
///
/// Returns `Err` only when the text is not a GOLF document at all: malformed
/// XML, or a root that is not `<golf>` in the GOLF namespace. Structural
/// problems inside a document (an unknown element, an element in the wrong
/// place) are recorded in [`Document::parse_diagnostics`] and the offending
/// element is left out of the model.
pub fn parse(source: &str) -> Result<Document, Diagnostic> {
    let xml = roxmltree::Document::parse(source).map_err(|e| {
        let p = e.pos();
        Diagnostic::error(
            "xml",
            Pos {
                line: p.row,
                col: p.col,
            },
            format!("not well-formed XML: {e}"),
        )
    })?;
    let root = xml.root_element();
    let mut p = Parser {
        xml: &xml,
        diagnostics: Vec::new(),
    };
    let pos = p.pos(root);
    if root.tag_name().name() != "golf" {
        return Err(Diagnostic::error(
            "root",
            pos,
            format!(
                "the root element is <{}>, but a GOLF document starts with <golf>",
                root.tag_name().name()
            ),
        ));
    }
    if root.tag_name().namespace() != Some(NAMESPACE) {
        return Err(Diagnostic::error(
            "namespace",
            pos,
            match root.tag_name().namespace() {
                Some(ns) => format!("the root is in namespace `{ns}`, expected `{NAMESPACE}`"),
                None => format!("the root has no namespace, expected xmlns=\"{NAMESPACE}\""),
            },
        ));
    }

    let mut doc = Document {
        attrs: p.attrs(root, false),
        pos,
        meta: Vec::new(),
        canvas: None,
        fonts: Vec::new(),
        styles: Vec::new(),
        defs: Vec::new(),
        strings: Vec::new(),
        variants: Vec::new(),
        layers: Vec::new(),
        parse_diagnostics: Vec::new(),
    };

    let (mut heads, mut bodies) = (0, 0);
    for child in p.golf_children(root) {
        match child.tag_name().name() {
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
                    if layer.tag_name().name() == "layer" {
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

struct Parser<'a, 'input> {
    xml: &'a roxmltree::Document<'input>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a, 'input> Parser<'a, 'input> {
    fn pos(&self, node: Node) -> Pos {
        let p = self.xml.text_pos_at(node.range().start);
        Pos {
            line: p.row,
            col: p.col,
        }
    }

    fn error(&mut self, node: Node, code: &'static str, message: impl Into<String>) {
        let pos = self.pos(node);
        self.diagnostics.push(Diagnostic::error(code, pos, message));
    }

    fn misplaced(&mut self, node: Node, parent: &str) {
        let name = node.tag_name().name().to_string();
        self.error(
            node,
            "structure",
            format!("<{name}> is not allowed inside <{parent}>"),
        );
    }

    /// The element children of `node` that are in the GOLF namespace. Elements
    /// in any other namespace are reported and skipped.
    fn golf_children(&mut self, node: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
        let mut out = Vec::new();
        for child in node.children().filter(Node::is_element) {
            if child.tag_name().namespace() == Some(NAMESPACE) {
                out.push(child);
            } else {
                let name = child.tag_name().name().to_string();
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
    fn attrs(&self, node: Node, svg_content: bool) -> Attrs {
        node.attributes()
            .map(|a| {
                let name = match a.namespace() {
                    Some(XML_NAMESPACE) => format!("xml:{}", a.name()),
                    Some(_) => match node.lookup_prefix(a.namespace().unwrap_or_default()) {
                        Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", a.name()),
                        _ => a.name().to_string(),
                    },
                    None => a.name().to_string(),
                };
                if svg_content {
                    (name, a.value().to_string())
                } else {
                    let name = english_name(&name);
                    let value = english_value(&name, a.value());
                    (name, value)
                }
            })
            .collect()
    }

    fn head(&mut self, head: Node<'a, 'input>, doc: &mut Document) {
        for child in self.golf_children(head) {
            let pos = self.pos(child);
            match child.tag_name().name() {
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
                        if region.tag_name().name() == "region" {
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
                        match item_kind(def.tag_name().name()) {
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
                        match entry.tag_name().name() {
                            "s" => match entry.attribute("key") {
                                Some(key) => {
                                    let text = collapse(&own_text(entry));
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
                        aspect: child.attribute("aspect").map(str::to_string),
                        sets: Vec::new(),
                        pos,
                    };
                    for set in self.golf_children(child) {
                        if set.tag_name().name() == "set" {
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

    fn set(&mut self, node: Node) -> SetOverride {
        let attr = node.attribute("attr").map(english_name);
        let value = node.attribute("value").map(|v| match &attr {
            Some(attr) => english_value(attr, v),
            None => v.to_string(),
        });
        SetOverride {
            target: node.attribute("ref").map(str::to_string),
            attr,
            value,
            pos: self.pos(node),
        }
    }

    /// An element with attributes only, such as `font` or `region`.
    fn plain(&mut self, node: Node, kind: ElementKind) -> Element {
        Element {
            kind,
            name: node.tag_name().name().to_string(),
            attrs: self.attrs(node, false),
            text: None,
            children: Vec::new(),
            animations: Vec::new(),
            pos: self.pos(node),
        }
    }

    /// A layer, group or item, with its children and animations.
    fn visual(&mut self, node: Node<'a, 'input>, kind: ElementKind) -> Element {
        let mut element = self.plain(node, kind);
        if kind == ElementKind::Svg {
            self.svg_children(node, &mut element);
            return element;
        }
        if kind == ElementKind::Text {
            let text = collapse(&own_text(node));
            element.text = (!text.is_empty()).then_some(text);
        }
        let container = matches!(kind, ElementKind::Layer | ElementKind::Group);
        for child in self.golf_children(node) {
            let name = child.tag_name().name();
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
    fn svg_children(&mut self, node: Node<'a, 'input>, parent: &mut Element) {
        for child in node.children().filter(Node::is_element) {
            let ns = child.tag_name().namespace();
            if ns != Some(NAMESPACE) && ns != Some(SVG_NAMESPACE) {
                let name = child.tag_name().name().to_string();
                self.error(
                    child,
                    "namespace",
                    format!("<{name}> is in neither the GOLF nor the SVG namespace"),
                );
                continue;
            }
            // SMIL's <animate> names its target with `attributeName`; GOLF's
            // uses `attr`. A SMIL one stays in the tree to be reported.
            if !child.has_attribute("attributeName") {
                if let Some(animation) = self.animation(child) {
                    parent.animations.push(animation);
                    continue;
                }
            }
            let mut element = Element {
                kind: ElementKind::SvgNode,
                name: child.tag_name().name().to_string(),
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

    fn animation(&mut self, node: Node<'a, 'input>) -> Option<Animation> {
        let kind = match node.tag_name().name() {
            "animate" => AnimationKind::Animate,
            "keyframes" => AnimationKind::Keyframes,
            _ => return None,
        };
        let mut animation = Animation {
            kind,
            attrs: self.attrs(node, false),
            keys: Vec::new(),
            pos: self.pos(node),
        };
        for child in node.children().filter(Node::is_element) {
            if kind == AnimationKind::Keyframes && child.tag_name().name() == "k" {
                animation.keys.push(Key {
                    attrs: self.attrs(child, false),
                    pos: self.pos(child),
                });
            } else {
                self.misplaced(child, node.tag_name().name());
            }
        }
        Some(animation)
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

/// The text directly inside an element, without the text of its children.
fn own_text(node: Node) -> String {
    node.children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

/// Collapses each run of white space to one space and trims the ends.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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

    #[test]
    fn collapses_white_space() {
        assert_eq!(
            collapse("  Rebuilding the\n   carburettor \n"),
            "Rebuilding the carburettor"
        );
    }
}
