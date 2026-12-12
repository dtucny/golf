//! Lists what a document uses that the renderer does not draw yet.

use std::collections::BTreeSet;

use golf_core::{Document, Element, ElementKind};

pub(crate) fn scan(doc: &Document) -> Vec<String> {
    let mut found = BTreeSet::new();
    match doc.attr("colourSpace") {
        None | Some("srgb") | Some("rec709") => {}
        Some(space) => {
            found.insert(format!(
                "colourSpace `{space}` (colours are treated as sRGB)"
            ));
        }
    }
    for e in doc.defs.iter().chain(&doc.layers) {
        element(e, &mut found);
    }
    for style in &doc.styles {
        blend(style, &mut found);
    }
    found.into_iter().collect()
}

fn blend(e: &Element, found: &mut BTreeSet<String>) {
    if let Some(mode) = e.attr("blend").filter(|m| m.trim() != "normal") {
        found.insert(format!("blend mode `{}` (drawn as `normal`)", mode.trim()));
    }
}

fn element(e: &Element, found: &mut BTreeSet<String>) {
    blend(e, found);
    match e.kind {
        ElementKind::Image => {
            found.insert("<image> (not drawn)".into());
        }
        ElementKind::SvgNode => {
            match e.name.as_str() {
                "linearGradient" | "radialGradient" => {
                    found.insert("gradients (shapes filled with one are not filled)".into());
                }
                "clipPath" => {
                    found.insert("clip paths (ignored)".into());
                }
                "mask" => {
                    found.insert("masks (ignored)".into());
                }
                _ => {}
            }
            if e.attr("stroke-dasharray").is_some() {
                found.insert("dashed strokes (drawn solid)".into());
            }
        }
        _ => {
            if e.kind != ElementKind::Layer && e.attr("anchor").is_some() {
                found.insert("`anchor` on an item (only layers are anchored)".into());
            }
            if e.attr("origin").is_some_and(|o| o.trim() == "centre") {
                found.insert("origin=\"centre\" (the origin stays at 0, 0)".into());
            }
        }
    }
    if e.animations.iter().any(|a| a.attr("repeat").is_some()) {
        found.insert("`repeat` on <animate> (plays once)".into());
    }
    for child in &e.children {
        element(child, found);
    }
}
