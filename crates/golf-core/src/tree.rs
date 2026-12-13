//! The element tree both serialisations share.
//!
//! A GOLF document is the same tree whether it is written as XML or as JSON:
//! elements with a name, attributes, text and children. The readers in this
//! module and in [`crate::json`] produce that tree, [`crate::parse`] builds
//! the document model from it, and the writers turn it back into either form.

use crate::diagnostic::Diagnostic;
use crate::model::{Pos, NAMESPACE, SVG_NAMESPACE};

const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// A serialisation of a GOLF document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The default: `.gol` and `.golx`.
    Xml,
    /// `.golj`.
    Json,
}

impl Format {
    /// Tells the serialisation of a document from its text. A JSON document
    /// starts with `{`, which no XML document does.
    pub fn detect(source: &str) -> Format {
        if source
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('{')
        {
            Format::Json
        } else {
            Format::Xml
        }
    }

    /// The serialisation a file extension names: `gol` and `golx` are XML,
    /// `golj` is JSON. The case of the letters does not matter.
    pub fn from_extension(extension: &str) -> Option<Format> {
        match extension.to_ascii_lowercase().as_str() {
            "gol" | "golx" => Some(Format::Xml),
            "golj" => Some(Format::Json),
            _ => None,
        }
    }
}

/// One element, as either serialisation carries it.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    /// The local name.
    pub name: String,
    /// The namespace. JSON has none, so every element read from JSON is in
    /// the namespace its root declares.
    pub ns: Option<String>,
    /// Attributes in the order written. A name in the XML namespace keeps its
    /// `xml:` prefix.
    pub attrs: Vec<(String, String)>,
    /// The character data directly inside the element, with white space
    /// collapsed. Empty when there is none.
    pub text: String,
    pub children: Vec<Node>,
    pub pos: Pos,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Collapses each run of white space to one space and trims the ends.
pub(crate) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads XML text into a tree.
///
/// With `strict` unset, elements and attributes in foreign namespaces stay in
/// the tree for the parser to report. With it set they are an error, because
/// the JSON serialisation cannot carry them.
pub(crate) fn from_xml(source: &str, strict: bool) -> Result<Node, Diagnostic> {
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
    xml_node(&xml, xml.root_element(), strict)
}

fn xml_node(
    xml: &roxmltree::Document,
    node: roxmltree::Node,
    strict: bool,
) -> Result<Node, Diagnostic> {
    let p = xml.text_pos_at(node.range().start);
    let pos = Pos {
        line: p.row,
        col: p.col,
    };
    let name = node.tag_name().name().to_string();
    let ns = node.tag_name().namespace();
    if strict && ns != Some(NAMESPACE) && ns != Some(SVG_NAMESPACE) {
        return Err(Diagnostic::error(
            "namespace",
            pos,
            format!(
                "<{name}> is in neither the GOLF nor the SVG namespace, so it has no JSON form"
            ),
        ));
    }
    let mut attrs = Vec::new();
    for a in node.attributes() {
        let attr_name = match a.namespace() {
            Some(XML_NAMESPACE) => format!("xml:{}", a.name()),
            Some(other) => {
                if strict {
                    return Err(Diagnostic::error(
                        "namespace",
                        pos,
                        format!(
                            "the attribute `{}` of <{name}> is in the namespace `{other}`, so it has no JSON form",
                            a.name()
                        ),
                    ));
                }
                match node.lookup_prefix(other) {
                    Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", a.name()),
                    _ => a.name().to_string(),
                }
            }
            None => a.name().to_string(),
        };
        attrs.push((attr_name, a.value().to_string()));
    }
    let text: String = node
        .children()
        .filter(roxmltree::Node::is_text)
        .filter_map(|n| n.text())
        .collect();
    let mut children = Vec::new();
    for child in node.children().filter(roxmltree::Node::is_element) {
        children.push(xml_node(xml, child, strict)?);
    }
    Ok(Node {
        name,
        ns: ns.map(str::to_string),
        attrs,
        text: collapse(&text),
        children,
        pos,
    })
}

/// True when `name` can be an element name in both serialisations.
pub(crate) fn is_element_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// True when `name` can be an attribute name in both serialisations: a plain
/// name, or one with the `xml:` prefix.
pub(crate) fn is_attribute_name(name: &str) -> bool {
    is_element_name(name.strip_prefix("xml:").unwrap_or(name))
}

/// The first character of `s` that XML 1.0 cannot carry, if any.
pub(crate) fn not_xml_char(s: &str) -> Option<char> {
    s.chars().find(|&c| {
        (c < '\u{20}' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
    })
}

/// Writes a tree as XML. The root declares the GOLF namespace, and every
/// element is written in it: inside `<svg>`, a reader treats the GOLF and SVG
/// namespaces alike.
pub(crate) fn to_xml(root: &Node) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    write_xml(root, 0, true, &mut out);
    out
}

fn write_xml(node: &Node, depth: usize, root: bool, out: &mut String) {
    let indent = "  ".repeat(depth);
    out.push_str(&indent);
    out.push('<');
    out.push_str(&node.name);
    if root {
        out.push_str(" xmlns=\"");
        escape_xml(node.ns.as_deref().unwrap_or(NAMESPACE), true, out);
        out.push('"');
    }
    for (name, value) in &node.attrs {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape_xml(value, true, out);
        out.push('"');
    }
    if node.text.is_empty() && node.children.is_empty() {
        out.push_str("/>\n");
        return;
    }
    out.push('>');
    escape_xml(&node.text, false, out);
    if !node.children.is_empty() {
        out.push('\n');
        for child in &node.children {
            write_xml(child, depth + 1, false, out);
        }
        out.push_str(&indent);
    }
    out.push_str("</");
    out.push_str(&node.name);
    out.push_str(">\n");
}

fn escape_xml(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            // Written as references, or a reader would turn them into spaces.
            '\t' | '\n' | '\r' if attribute => out.push_str(&format!("&#{};", c as u32)),
            _ => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_serialisation() {
        assert_eq!(Format::detect("<golf/>"), Format::Xml);
        assert_eq!(
            Format::detect("<?xml version=\"1.0\"?>\n<golf/>"),
            Format::Xml
        );
        assert_eq!(
            Format::detect("\u{feff} \n{\"element\": \"golf\"}"),
            Format::Json
        );
        assert_eq!(Format::detect(""), Format::Xml);
        assert_eq!(Format::from_extension("GOLJ"), Some(Format::Json));
        assert_eq!(Format::from_extension("golx"), Some(Format::Xml));
        assert_eq!(Format::from_extension("golz"), None);
    }

    #[test]
    fn collapses_white_space() {
        assert_eq!(
            collapse("  Rebuilding the\n   carburettor \n"),
            "Rebuilding the carburettor"
        );
    }

    #[test]
    fn names() {
        assert!(is_element_name("linearGradient"));
        assert!(is_element_name("_a-b.c"));
        assert!(!is_element_name(""));
        assert!(!is_element_name("1a"));
        assert!(!is_element_name("svg:path"));
        assert!(is_attribute_name("xml:lang"));
        assert!(is_attribute_name("stroke-width"));
        assert!(!is_attribute_name("xlink:href"));
        assert!(!is_attribute_name("a b"));
    }

    #[test]
    fn attribute_white_space_survives_xml() {
        let node = Node {
            name: "golf".into(),
            ns: Some(NAMESPACE.into()),
            attrs: vec![("a".into(), "one\ntwo\t<\"&".into())],
            text: String::new(),
            children: Vec::new(),
            pos: Pos { line: 1, col: 1 },
        };
        let back = from_xml(&to_xml(&node), true).unwrap();
        assert_eq!(back.attrs, node.attrs);
    }
}
