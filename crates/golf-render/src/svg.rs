//! Draws the inline SVG subset: shapes, groups, fills and strokes.

use std::str::FromStr;

use golf_core::Element;
use tiny_skia::{FillRule, LineCap, LineJoin, Path, PathBuilder, Rect, Stroke, Transform};

use crate::surface::{premultiplied_linear, Surface};

/// Presentation properties, inherited down the tree as SVG inherits them.
#[derive(Clone)]
struct Style {
    fill: Option<[u8; 4]>,
    stroke: Option<[u8; 4]>,
    stroke_width: f32,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f32,
    rule: FillRule,
    fill_opacity: f32,
    stroke_opacity: f32,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            fill: Some([0, 0, 0, 255]),
            stroke: None,
            stroke_width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 4.0,
            rule: FillRule::Winding,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
        }
    }
}

/// Parses a colour as SVG and CSS write them, including `#RRGGBBAA`.
pub(crate) fn colour(text: &str) -> Option<[u8; 4]> {
    let c = svgtypes::Color::from_str(text.trim()).ok()?;
    Some([c.red, c.green, c.blue, c.alpha])
}

fn number(e: &Element, name: &str) -> Option<f32> {
    e.attr(name)?.trim().parse().ok()
}

/// A paint: `none`, a colour, or `None` to leave the inherited value. Paint
/// servers (`url(#gradient)`) are not rendered yet and count as `none`.
fn paint(text: &str) -> Option<Option<[u8; 4]>> {
    let text = text.trim();
    if text == "none" || text.starts_with("url(") {
        Some(None)
    } else {
        colour(text).map(Some)
    }
}

impl Style {
    fn inherit(&self, e: &Element) -> Style {
        let mut s = self.clone();
        if let Some(p) = e.attr("fill").and_then(paint) {
            s.fill = p;
        }
        if let Some(p) = e.attr("stroke").and_then(paint) {
            s.stroke = p;
        }
        if let Some(v) = number(e, "stroke-width") {
            s.stroke_width = v;
        }
        if let Some(v) = number(e, "stroke-miterlimit") {
            s.miter_limit = v;
        }
        if let Some(v) = number(e, "fill-opacity") {
            s.fill_opacity = v.clamp(0.0, 1.0);
        }
        if let Some(v) = number(e, "stroke-opacity") {
            s.stroke_opacity = v.clamp(0.0, 1.0);
        }
        match e.attr("stroke-linecap") {
            Some("round") => s.cap = LineCap::Round,
            Some("square") => s.cap = LineCap::Square,
            Some("butt") => s.cap = LineCap::Butt,
            _ => {}
        }
        match e.attr("stroke-linejoin") {
            Some("round") => s.join = LineJoin::Round,
            Some("bevel") => s.join = LineJoin::Bevel,
            Some("miter") => s.join = LineJoin::Miter,
            _ => {}
        }
        match e.attr("fill-rule") {
            Some("evenodd") => s.rule = FillRule::EvenOdd,
            Some("nonzero") => s.rule = FillRule::Winding,
            _ => {}
        }
        s
    }
}

/// Parses a `transform` attribute into a matrix.
pub(crate) fn transform(text: &str) -> Option<Transform> {
    let t = svgtypes::Transform::from_str(text).ok()?;
    Some(Transform::from_row(
        t.a as f32, t.b as f32, t.c as f32, t.d as f32, t.e as f32, t.f as f32,
    ))
}

fn path_data(d: &str) -> Option<Path> {
    let mut b = PathBuilder::new();
    for segment in svgtypes::SimplifyingPathParser::from(d) {
        use svgtypes::SimplePathSegment::*;
        // Like SVG, draw everything up to the first error.
        let Ok(segment) = segment else { break };
        match segment {
            MoveTo { x, y } => b.move_to(x as f32, y as f32),
            LineTo { x, y } => b.line_to(x as f32, y as f32),
            Quadratic { x1, y1, x, y } => b.quad_to(x1 as f32, y1 as f32, x as f32, y as f32),
            CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => b.cubic_to(
                x1 as f32, y1 as f32, x2 as f32, y2 as f32, x as f32, y as f32,
            ),
            ClosePath => b.close(),
        }
    }
    b.finish()
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Option<Path> {
    if rx <= 0.0 || ry <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    let (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
    // The control-point distance that makes a cubic approximate a quarter
    // of an ellipse.
    const K: f32 = 0.552_284_8;
    let (kx, ky) = (rx * K, ry * K);
    let mut b = PathBuilder::new();
    b.move_to(x + rx, y);
    b.line_to(x + w - rx, y);
    b.cubic_to(x + w - rx + kx, y, x + w, y + ry - ky, x + w, y + ry);
    b.line_to(x + w, y + h - ry);
    b.cubic_to(
        x + w,
        y + h - ry + ky,
        x + w - rx + kx,
        y + h,
        x + w - rx,
        y + h,
    );
    b.line_to(x + rx, y + h);
    b.cubic_to(x + rx - kx, y + h, x, y + h - ry + ky, x, y + h - ry);
    b.line_to(x, y + ry);
    b.cubic_to(x, y + ry - ky, x + rx - kx, y, x + rx, y);
    b.close();
    b.finish()
}

fn shape(e: &Element) -> Option<Path> {
    let n = |name| number(e, name).unwrap_or(0.0);
    match e.name.as_str() {
        "path" => path_data(e.attr("d")?),
        "rect" => {
            let (rx, ry) = match (number(e, "rx"), number(e, "ry")) {
                (Some(rx), Some(ry)) => (rx, ry),
                (Some(r), None) | (None, Some(r)) => (r, r),
                (None, None) => (0.0, 0.0),
            };
            rounded_rect(n("x"), n("y"), n("width"), n("height"), rx, ry)
        }
        "circle" => PathBuilder::from_circle(n("cx"), n("cy"), n("r")),
        "ellipse" => {
            let (rx, ry) = (n("rx"), n("ry"));
            Some(PathBuilder::from_oval(Rect::from_xywh(
                n("cx") - rx,
                n("cy") - ry,
                rx * 2.0,
                ry * 2.0,
            )?)?)
        }
        "line" => {
            let mut b = PathBuilder::new();
            b.move_to(n("x1"), n("y1"));
            b.line_to(n("x2"), n("y2"));
            b.finish()
        }
        "polyline" | "polygon" => {
            let mut b = PathBuilder::new();
            for (i, (x, y)) in svgtypes::PointsParser::from(e.attr("points")?).enumerate() {
                if i == 0 {
                    b.move_to(x as f32, y as f32);
                } else {
                    b.line_to(x as f32, y as f32);
                }
            }
            if e.name == "polygon" {
                b.close();
            }
            b.finish()
        }
        _ => None,
    }
}

fn with_alpha(c: [u8; 4], opacity: f32) -> [f32; 4] {
    let p = premultiplied_linear(c[0], c[1], c[2], c[3]);
    p.map(|v| v * opacity)
}

fn node(e: &Element, inherited: &Style, ts: Transform, target: &mut Surface) {
    let style = inherited.inherit(e);
    let ts = match e.attr("transform").and_then(transform) {
        Some(local) => ts.pre_concat(local),
        None => ts,
    };
    let opacity = number(e, "opacity").unwrap_or(1.0).clamp(0.0, 1.0);
    match e.name.as_str() {
        "g" => {
            if opacity < 1.0 {
                let mut group = Surface::new(target.width(), target.height());
                for child in &e.children {
                    node(child, &style, ts, &mut group);
                }
                target.draw(&group, opacity);
            } else {
                for child in &e.children {
                    node(child, &style, ts, target);
                }
            }
        }
        // Definitions are referenced, not drawn. Gradients, clip paths and
        // masks are not rendered yet.
        "linearGradient" | "radialGradient" | "stop" | "clipPath" | "mask" => {}
        _ => {
            let Some(path) = shape(e) else { return };
            // A shape's opacity scales its fill and stroke separately, which
            // differs from SVG only where a translucent stroke overlaps the fill.
            if let Some(fill) = style.fill {
                let c = with_alpha(fill, style.fill_opacity * opacity);
                target.fill_path(&path, ts, c, style.rule);
            }
            if let (Some(stroke), true) = (style.stroke, style.stroke_width > 0.0) {
                let pen = Stroke {
                    width: style.stroke_width,
                    miter_limit: style.miter_limit,
                    line_cap: style.cap,
                    line_join: style.join,
                    dash: None,
                };
                // Stroke in user space, at a tolerance fine enough for the
                // scale it will be drawn at.
                let (sx, sy) = ts.get_scale();
                if let Some(outline) = path.stroke(&pen, sx.max(sy).max(1.0)) {
                    let c = with_alpha(stroke, style.stroke_opacity * opacity);
                    target.fill_path(&outline, ts, c, FillRule::Winding);
                }
            }
        }
    }
}

/// Draws an `<svg>` item. `x`, `y`, `width` and `height` are its viewport in
/// the parent's coordinates; the `viewBox`, when present, is fitted into the
/// viewport, centred, keeping its aspect ratio.
pub(crate) fn draw(
    svg: &Element,
    x: f32,
    y: f32,
    size: Option<(f32, f32)>,
    ts: Transform,
    target: &mut Surface,
) {
    let view_box = svg
        .attr("viewBox")
        .and_then(|v| svgtypes::ViewBox::from_str(v).ok())
        .filter(|v| v.w > 0.0 && v.h > 0.0);
    let ts = match (view_box, size) {
        (Some(vb), Some((w, h))) => {
            let (vw, vh) = (vb.w as f32, vb.h as f32);
            let scale = (w / vw).min(h / vh);
            ts.pre_translate(x + (w - vw * scale) / 2.0, y + (h - vh * scale) / 2.0)
                .pre_scale(scale, scale)
                .pre_translate(-vb.x as f32, -vb.y as f32)
        }
        (Some(vb), None) => ts
            .pre_translate(x, y)
            .pre_translate(-vb.x as f32, -vb.y as f32),
        (None, _) => ts.pre_translate(x, y),
    };
    let style = Style::default().inherit(svg);
    for child in &svg.children {
        node(child, &style, ts, target);
    }
}
