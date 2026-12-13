//! The JSON serialisation against every document in the repository: it must
//! carry each one whole, and read back as the same document.

use std::path::{Path, PathBuf};

use golf_core::{check, convert, parse, Document, Element, Format, Pos};

fn documents() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for dir in ["examples", "demo"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "gol") {
                found.push(path);
            }
        }
    }
    assert!(found.len() >= 2, "expected the example documents");
    found
}

/// Positions differ between serialisations; nothing else may.
fn without_positions(mut doc: Document) -> Document {
    const ZERO: Pos = Pos { line: 0, col: 0 };
    fn strip(e: &mut Element) {
        e.pos = ZERO;
        for a in &mut e.animations {
            a.pos = ZERO;
            a.keys.iter_mut().for_each(|k| k.pos = ZERO);
        }
        e.children.iter_mut().for_each(strip);
    }
    doc.pos = ZERO;
    doc.canvas.iter_mut().for_each(strip);
    doc.fonts.iter_mut().for_each(strip);
    doc.styles.iter_mut().for_each(strip);
    doc.defs.iter_mut().for_each(strip);
    doc.layers.iter_mut().for_each(strip);
    for table in &mut doc.strings {
        table.pos = ZERO;
        table.sets.iter_mut().for_each(|s| s.pos = ZERO);
    }
    for variant in &mut doc.variants {
        variant.pos = ZERO;
        variant.sets.iter_mut().for_each(|s| s.pos = ZERO);
    }
    doc
}

#[test]
fn every_document_survives_the_round_trip() {
    for path in documents() {
        let xml = std::fs::read_to_string(&path).unwrap();
        let json = convert(&xml, Format::Json).unwrap();
        assert_eq!(Format::detect(&json), Format::Json);

        // The JSON reads as the same document, with the same findings.
        let from_xml = parse(&xml).unwrap();
        let from_json = parse(&json).unwrap();
        assert_eq!(check(&from_xml).len(), check(&from_json).len(), "{path:?}");
        assert_eq!(
            without_positions(from_xml.clone()),
            without_positions(from_json),
            "{path:?}"
        );

        // Back to XML and to JSON again: nothing is lost on the way.
        let xml_again = convert(&json, Format::Xml).unwrap();
        assert_eq!(convert(&xml_again, Format::Json).unwrap(), json, "{path:?}");
        assert_eq!(convert(&json, Format::Json).unwrap(), json, "{path:?}");
        assert_eq!(
            without_positions(parse(&xml_again).unwrap()),
            without_positions(from_xml),
            "{path:?}"
        );
    }
}

#[test]
fn the_json_example_is_the_xml_example() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let xml = std::fs::read_to_string(root.join("examples/workshop-vlog.gol")).unwrap();
    let json = std::fs::read_to_string(root.join("examples/workshop-vlog.golj")).unwrap();
    assert_eq!(
        convert(&xml, Format::Json).unwrap(),
        json,
        "regenerate with: golf convert examples/workshop-vlog.gol -o examples/workshop-vlog.golj"
    );
}

#[test]
fn mixed_content_keeps_text_and_children() {
    let xml = r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
  <head><canvas width="1920" height="1080"/></head>
  <body><layer begin="0s" dur="2s">
    <text>Fish &amp; "chips"
      <animate attr="opacity" from="0" to="1" dur="1s"/>
      twice
    </text>
  </layer></body>
</golf>"#;
    let json = convert(xml, Format::Json).unwrap();
    assert!(
        json.contains(r#""text": "Fish & \"chips\" twice""#),
        "{json}"
    );
    let doc = parse(&json).unwrap();
    let text = &doc.layers[0].children[0];
    assert_eq!(text.text.as_deref(), Some("Fish & \"chips\" twice"));
    assert_eq!(text.animations.len(), 1);
    let back = convert(&json, Format::Xml).unwrap();
    assert!(
        back.contains("<text>Fish &amp; \"chips\" twice\n"),
        "{back}"
    );
}

#[test]
fn foreign_namespaces_have_no_json_form() {
    let xml = r#"<golf xmlns="urn:x-golf:0.1" xmlns:x="urn:example" version="0.1">
  <head x:note="mine"/><body/>
</golf>"#;
    let error = convert(xml, Format::Json).unwrap_err();
    assert!(error.to_string().contains("has no JSON form"), "{error}");
}

#[test]
fn a_json_root_needs_the_namespace() {
    let error = parse(r#"{"element": "golf", "namespace": "urn:other"}"#).unwrap_err();
    assert!(
        error.to_string().contains("expected `urn:x-golf:0.1`"),
        "{error}"
    );
    let error = parse(r#"{"element": "svg", "namespace": "urn:x-golf:0.1"}"#).unwrap_err();
    assert!(error.to_string().contains("starts with <golf>"), "{error}");
}
