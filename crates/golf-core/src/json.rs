//! The JSON serialisation (`.golj`): reads it into the shared element tree
//! and writes the tree back out.
//!
//! Each element is an object with up to four members: `element` (its name),
//! `attrs` (its attributes, every value a string), `text` (its character
//! data) and `children` (its child elements, in order). The root also carries
//! `namespace`.

use crate::diagnostic::Diagnostic;
use crate::model::{Pos, NAMESPACE};
use crate::tree::{collapse, is_attribute_name, is_element_name, not_xml_char, Node};

/// Elements nested deeper than this are refused, so a hostile file cannot
/// exhaust the stack.
const MAX_DEPTH: usize = 128;

/// Reads JSON text into a tree.
pub(crate) fn from_json(source: &str) -> Result<Node, Diagnostic> {
    let mut reader = Reader {
        chars: source.chars().peekable(),
        pos: Pos { line: 1, col: 1 },
    };
    if reader.chars.peek() == Some(&'\u{feff}') {
        reader.chars.next();
    }
    reader.skip_white_space();
    let (value, pos) = reader.value(0)?;
    reader.skip_white_space();
    if reader.chars.peek().is_some() {
        return Err(reader.error("there is text after the end of the JSON document"));
    }
    let Value::Object(members) = value else {
        return Err(Diagnostic::error(
            "json",
            pos,
            "a GOLF document in JSON is an object",
        ));
    };
    element(members, pos, None)
}

enum Value {
    Null,
    Bool,
    Number,
    String(String),
    Array(Vec<(Value, Pos)>),
    /// Members in the order written, each with the position of its name.
    Object(Vec<(String, Pos, Value)>),
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool => "a boolean",
            Value::Number => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "an array",
            Value::Object(_) => "an object",
        }
    }
}

struct Reader<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    pos: Pos,
}

impl Reader<'_> {
    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::error(
            "json",
            self.pos,
            format!("not well-formed JSON: {}", message.into()),
        )
    }

    fn next(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        Some(c)
    }

    fn skip_white_space(&mut self) {
        while matches!(self.chars.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.next();
        }
    }

    fn expect(&mut self, wanted: char) -> Result<(), Diagnostic> {
        match self.chars.peek() {
            Some(&c) if c == wanted => {
                self.next();
                Ok(())
            }
            Some(&c) => Err(self.error(format!("expected `{wanted}`, found `{c}`"))),
            None => Err(self.error(format!("expected `{wanted}`, found the end of the file"))),
        }
    }

    fn value(&mut self, depth: usize) -> Result<(Value, Pos), Diagnostic> {
        let pos = self.pos;
        if depth > MAX_DEPTH {
            return Err(self.error("the document is nested too deeply"));
        }
        let value = match self.chars.peek().copied() {
            Some('{') => {
                self.next();
                let mut members: Vec<(String, Pos, Value)> = Vec::new();
                self.skip_white_space();
                if self.chars.peek() == Some(&'}') {
                    self.next();
                } else {
                    loop {
                        self.skip_white_space();
                        let name_pos = self.pos;
                        if self.chars.peek() != Some(&'"') {
                            return Err(self.error("expected a member name in double quotes"));
                        }
                        let name = self.string()?;
                        if members.iter().any(|(n, _, _)| *n == name) {
                            return Err(Diagnostic::error(
                                "json",
                                name_pos,
                                format!("the member `{name}` appears twice in this object"),
                            ));
                        }
                        self.skip_white_space();
                        self.expect(':')?;
                        self.skip_white_space();
                        let (value, _) = self.value(depth + 1)?;
                        members.push((name, name_pos, value));
                        self.skip_white_space();
                        if self.chars.peek() == Some(&',') {
                            self.next();
                        } else {
                            self.expect('}')?;
                            break;
                        }
                    }
                }
                Value::Object(members)
            }
            Some('[') => {
                self.next();
                let mut items = Vec::new();
                self.skip_white_space();
                if self.chars.peek() == Some(&']') {
                    self.next();
                } else {
                    loop {
                        self.skip_white_space();
                        items.push(self.value(depth + 1)?);
                        self.skip_white_space();
                        if self.chars.peek() == Some(&',') {
                            self.next();
                        } else {
                            self.expect(']')?;
                            break;
                        }
                    }
                }
                Value::Array(items)
            }
            Some('"') => Value::String(self.string()?),
            Some('t') => self.literal("true", Value::Bool)?,
            Some('f') => self.literal("false", Value::Bool)?,
            Some('n') => self.literal("null", Value::Null)?,
            Some(c) if c == '-' || c.is_ascii_digit() => {
                self.number()?;
                Value::Number
            }
            Some(c) => return Err(self.error(format!("unexpected `{c}`"))),
            None => return Err(self.error("the file ends where a value should be")),
        };
        Ok((value, pos))
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, Diagnostic> {
        for wanted in word.chars() {
            if self.chars.peek() != Some(&wanted) {
                return Err(self.error(format!("expected `{word}`")));
            }
            self.next();
        }
        Ok(value)
    }

    /// Skips a number. No GOLF value is a JSON number, so only its extent
    /// matters.
    fn number(&mut self) -> Result<(), Diagnostic> {
        if self.chars.peek() == Some(&'-') {
            self.next();
        }
        let digits = |reader: &mut Self| {
            let mut count = 0;
            while matches!(reader.chars.peek(), Some(c) if c.is_ascii_digit()) {
                reader.next();
                count += 1;
            }
            count
        };
        if digits(self) == 0 {
            return Err(self.error("a number needs a digit"));
        }
        if self.chars.peek() == Some(&'.') {
            self.next();
            if digits(self) == 0 {
                return Err(self.error("a number needs a digit after its decimal point"));
            }
        }
        if matches!(self.chars.peek(), Some('e' | 'E')) {
            self.next();
            if matches!(self.chars.peek(), Some('+' | '-')) {
                self.next();
            }
            if digits(self) == 0 {
                return Err(self.error("a number needs a digit in its exponent"));
            }
        }
        Ok(())
    }

    fn string(&mut self) -> Result<String, Diagnostic> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.next() {
                None => return Err(self.error("the file ends inside a string")),
                Some('"') => return Ok(out),
                Some('\\') => match self.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('/') => out.push('/'),
                    Some('b') => out.push('\u{8}'),
                    Some('f') => out.push('\u{c}'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('u') => {
                        let first = self.hex4()?;
                        let code = if (0xD800..0xDC00).contains(&first) {
                            // The first half of a surrogate pair.
                            if self.next() != Some('\\') || self.next() != Some('u') {
                                return Err(self.error("a `\\u` surrogate has no second half"));
                            }
                            let second = self.hex4()?;
                            if !(0xDC00..0xE000).contains(&second) {
                                return Err(self.error("a `\\u` surrogate has no second half"));
                            }
                            0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                        } else {
                            first
                        };
                        match char::from_u32(code) {
                            Some(c) => out.push(c),
                            None => return Err(self.error("a `\\u` escape is not a character")),
                        }
                    }
                    _ => return Err(self.error("unknown escape in a string")),
                },
                Some(c) if c < '\u{20}' => {
                    return Err(self.error("a control character in a string must be escaped"))
                }
                Some(c) => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, Diagnostic> {
        let mut code = 0;
        for _ in 0..4 {
            match self.next().and_then(|c| c.to_digit(16)) {
                Some(digit) => code = code * 16 + digit,
                None => return Err(self.error("`\\u` needs four hexadecimal digits")),
            }
        }
        Ok(code)
    }
}

fn mapping_error(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::error("json", pos, message)
}

/// Turns one JSON object into an element. `namespace` is `None` for the
/// root, which declares it, and the root's namespace for every other element.
fn element(
    members: Vec<(String, Pos, Value)>,
    pos: Pos,
    namespace: Option<&str>,
) -> Result<Node, Diagnostic> {
    let mut name = None;
    let mut declared = None;
    let mut attrs = Vec::new();
    let mut text = String::new();
    let mut child_values = Vec::new();
    for (member, member_pos, value) in members {
        match (member.as_str(), value) {
            ("element", Value::String(s)) => {
                if !is_element_name(&s) {
                    return Err(mapping_error(
                        member_pos,
                        format!("`{s}` is not an element name"),
                    ));
                }
                name = Some(s);
            }
            ("namespace", Value::String(s)) => {
                if namespace.is_some() {
                    return Err(mapping_error(
                        member_pos,
                        "only the root element has a `namespace`",
                    ));
                }
                declared = Some(s);
            }
            ("attrs", Value::Object(pairs)) => {
                for (attr, attr_pos, value) in pairs {
                    let Value::String(value) = value else {
                        return Err(mapping_error(
                            attr_pos,
                            format!(
                                "the attribute `{attr}` is {}; every attribute value is a string",
                                value.kind()
                            ),
                        ));
                    };
                    if !is_attribute_name(&attr) {
                        return Err(mapping_error(
                            attr_pos,
                            format!("`{attr}` is not an attribute name"),
                        ));
                    }
                    if let Some(c) = not_xml_char(&value) {
                        return Err(mapping_error(
                            attr_pos,
                            format!(
                                "the attribute `{attr}` contains the character U+{:04X}, which XML cannot carry",
                                c as u32
                            ),
                        ));
                    }
                    attrs.push((attr, value));
                }
            }
            ("text", Value::String(s)) => {
                if let Some(c) = not_xml_char(&s) {
                    return Err(mapping_error(
                        member_pos,
                        format!(
                            "`text` contains the character U+{:04X}, which XML cannot carry",
                            c as u32
                        ),
                    ));
                }
                text = collapse(&s);
            }
            ("children", Value::Array(items)) => child_values = items,
            ("element" | "namespace" | "text", other) => {
                return Err(mapping_error(
                    member_pos,
                    format!("`{member}` is {}, expected a string", other.kind()),
                ))
            }
            ("attrs", other) => {
                return Err(mapping_error(
                    member_pos,
                    format!("`attrs` is {}, expected an object", other.kind()),
                ))
            }
            ("children", other) => {
                return Err(mapping_error(
                    member_pos,
                    format!("`children` is {}, expected an array", other.kind()),
                ))
            }
            _ => {
                return Err(mapping_error(
                    member_pos,
                    format!(
                        "unknown member `{member}`; an element has `element`, `attrs`, `text` and `children`"
                    ),
                ))
            }
        }
    }
    let Some(name) = name else {
        return Err(mapping_error(
            pos,
            "this object has no `element` member to name the element",
        ));
    };
    let ns = match namespace {
        Some(ns) => ns.to_string(),
        None => match declared {
            Some(ns) => ns,
            None if name == "golf" => {
                return Err(Diagnostic::error(
                    "namespace",
                    pos,
                    format!("the root has no namespace, expected \"namespace\": \"{NAMESPACE}\""),
                ))
            }
            // The parser reports a root that is not `golf`.
            None => String::new(),
        },
    };
    let mut children = Vec::new();
    for (value, child_pos) in child_values {
        match value {
            Value::Object(members) => children.push(element(members, child_pos, Some(&ns))?),
            other => {
                return Err(mapping_error(
                    child_pos,
                    format!(
                        "a child is {}; every child is an element object",
                        other.kind()
                    ),
                ))
            }
        }
    }
    Ok(Node {
        name,
        ns: Some(ns),
        attrs,
        text,
        children,
        pos,
    })
}

/// Writes a tree as JSON, one element to a line where it has no children.
pub(crate) fn to_json(root: &Node) -> String {
    let mut out = String::new();
    write_json(root, 0, true, &mut out);
    out.push('\n');
    out
}

fn write_json(node: &Node, depth: usize, root: bool, out: &mut String) {
    let indent = "  ".repeat(depth);
    let leaf = node.children.is_empty() && !root;
    // A leaf goes on one line; anything else gets a line for each member.
    let separator = if leaf {
        ", ".to_string()
    } else {
        format!(",\n{indent}  ")
    };
    out.push('{');
    out.push_str(if leaf { " " } else { "\n" });
    if !leaf {
        out.push_str(&indent);
        out.push_str("  ");
    }
    out.push_str("\"element\": ");
    string(&node.name, out);
    if root {
        out.push_str(&separator);
        out.push_str("\"namespace\": ");
        string(node.ns.as_deref().unwrap_or(NAMESPACE), out);
    }
    if !node.attrs.is_empty() {
        out.push_str(&separator);
        out.push_str("\"attrs\": { ");
        for (i, (name, value)) in node.attrs.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            string(name, out);
            out.push_str(": ");
            string(value, out);
        }
        out.push_str(" }");
    }
    if !node.text.is_empty() {
        out.push_str(&separator);
        out.push_str("\"text\": ");
        string(&node.text, out);
    }
    if !node.children.is_empty() {
        out.push_str(&separator);
        out.push_str("\"children\": [\n");
        for (i, child) in node.children.iter().enumerate() {
            out.push_str(&indent);
            out.push_str("    ");
            write_json(child, depth + 2, false, out);
            if i + 1 < node.children.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str(&indent);
        out.push_str("  ]");
    }
    if leaf {
        out.push_str(" }");
    } else {
        out.push('\n');
        out.push_str(&indent);
        out.push('}');
    }
}

fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> Node {
        from_json(source).unwrap()
    }

    fn fails(source: &str) -> String {
        from_json(source).unwrap_err().to_string()
    }

    #[test]
    fn reads_an_element() {
        let node = read(
            r#"{"element": "golf", "namespace": "urn:x-golf:0.1",
                "attrs": {"version": "0.1", "xml:lang": "en"},
                "children": [{"element": "text", "text": "  Café 😀\n ok ",
                              "children": [{"element": "animate"}]}]}"#,
        );
        assert_eq!(node.name, "golf");
        assert_eq!(node.attr("xml:lang"), Some("en"));
        let text = &node.children[0];
        assert_eq!(text.text, "Café 😀 ok");
        assert_eq!(text.ns.as_deref(), Some(NAMESPACE));
        assert_eq!(text.pos, Pos { line: 3, col: 30 });
        assert_eq!(text.children[0].name, "animate");
    }

    #[test]
    fn rejects_what_xml_cannot_carry() {
        assert!(fails(r#"{"element": "a b", "namespace": "n"}"#).contains("not an element name"));
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "attrs": {"x:y": "1"}}"#)
                .contains("not an attribute name")
        );
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "attrs": {"a": "\u0001"}}"#)
                .contains("U+0001")
        );
    }

    #[test]
    fn rejects_a_loose_mapping() {
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "attrs": {"z": 1}}"#)
                .contains("every attribute value is a string")
        );
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "extra": 1}"#)
                .contains("unknown member `extra`")
        );
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "element": "x"}"#)
                .contains("appears twice")
        );
        assert!(
            fails(r#"{"element": "golf", "namespace": "n", "children": ["x"]}"#)
                .contains("every child is an element object")
        );
        assert!(fails(r#"{"namespace": "n"}"#).contains("no `element` member"));
        assert!(fails(r#"{"element": "golf"}"#).contains("the root has no namespace"));
        assert!(fails(
            r#"{"element": "golf", "namespace": "n", "children": [{"element": "a", "namespace": "n"}]}"#
        )
        .contains("only the root"));
        assert!(fails("[]").contains("is an object"));
    }

    #[test]
    fn rejects_malformed_json() {
        for bad in [
            "{",
            "{\"element\": \"golf\",}",
            "{\"element\": \"golf\"} x",
            "{\"element\": \"go\\qlf\"}",
            "{\"element\": 01x}",
            "{'element': 1}",
        ] {
            assert!(fails(bad).contains("not well-formed JSON"), "{bad}");
        }
        let deep = "[".repeat(MAX_DEPTH + 2);
        assert!(fails(&deep).contains("nested too deeply"));
    }

    #[test]
    fn writes_what_it_reads() {
        let source = r#"{
  "element": "golf",
  "namespace": "urn:x-golf:0.1",
  "attrs": { "version": "0.1" },
  "children": [
    {
      "element": "text",
      "attrs": { "id": "a" },
      "text": "A \"quoted\" \\ line",
      "children": [
        { "element": "animate", "attrs": { "attr": "opacity" } }
      ]
    },
    { "element": "s", "text": "Hi" }
  ]
}
"#;
        assert_eq!(to_json(&read(source)), source);
    }
}
