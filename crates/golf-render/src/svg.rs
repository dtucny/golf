//! Draws the inline SVG subset: shapes and groups, fills and strokes in
//! solid colours and gradients, clip paths and masks.

use std::cell::RefCell;
use std::str::FromStr;

use golf_core::Element;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Path, PathBuilder, Point, Rect, Stroke, StrokeDash, Transform,
};

use crate::colour::ColourSpace;
use crate::surface::{MaskKind, Paint, Surface};

/// What drawing an `<svg>` needs to know about its surroundings.
pub(crate) struct Context<'a> {
    pub space: ColourSpace,
    /// The `<svg>` being drawn: where `url(#id)` references are looked up
    /// first.
    pub root: &'a Element,
    /// The document's `<defs>`, searched next.
    pub defs: &'a [Element],
    /// Surfaces of the target's size that are free to draw on, kept from
    /// frame to frame so that clips, masks and groups need not make new ones.
    pub pool: &'a RefCell<Vec<Surface>>,
}

impl Context<'_> {
    /// An empty surface the size of `like`.
    fn scratch(&self, like: &Surface) -> Surface {
        let kept = self.pool.borrow_mut().pop();
        kept.filter(|s| (s.width(), s.height()) == (like.width(), like.height()))
            .unwrap_or_else(|| Surface::new(like.width(), like.height()))
    }

    fn recycle(&self, mut surface: Surface) {
        surface.clear();
        self.pool.borrow_mut().push(surface);
    }
}

fn find<'a>(e: &'a Element, id: &str) -> Option<&'a Element> {
    if e.id() == Some(id) {
        return Some(e);
    }
    e.children.iter().find_map(|c| find(c, id))
}

impl<'a> Context<'a> {
    /// The element a `url(#id)` or `#id` reference names.
    fn resolve(&self, reference: &str) -> Option<&'a Element> {
        let r = reference.trim();
        let r = r
            .strip_prefix("url(")
            .and_then(|r| r.strip_suffix(')'))
            .unwrap_or(r);
        let id = r.trim().trim_matches(['"', '\'']).strip_prefix('#')?;
        find(self.root, id).or_else(|| self.defs.iter().find_map(|d| find(d, id)))
    }
}

/// A fill or stroke: nothing, a colour, or a reference to a gradient.
#[derive(Clone)]
enum PaintRef {
    None,
    Colour([u8; 4]),
    Url(String),
}

/// Presentation properties, inherited down the tree as SVG inherits them.
#[derive(Clone)]
struct Style {
    fill: PaintRef,
    stroke: PaintRef,
    dashes: Option<Vec<f32>>,
    dash_offset: f32,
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
            fill: PaintRef::Colour([0, 0, 0, 255]),
            stroke: PaintRef::None,
            dashes: None,
            dash_offset: 0.0,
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

/// A number, or a percentage as a fraction.
fn fraction(text: &str) -> Option<f32> {
    let text = text.trim();
    match text.strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f32>().ok().map(|v| v / 100.0),
        None => text.parse().ok(),
    }
}

/// A paint, or `None` to leave the inherited value.
fn paint(text: &str) -> Option<PaintRef> {
    let text = text.trim();
    if text == "none" {
        Some(PaintRef::None)
    } else if text.starts_with("url(") {
        Some(PaintRef::Url(text.to_string()))
    } else {
        colour(text).map(PaintRef::Colour)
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
        if let Some(v) = number(e, "stroke-dashoffset") {
            s.dash_offset = v;
        }
        match e.attr("stroke-dasharray").map(str::trim) {
            None => {}
            Some("none") => s.dashes = None,
            Some(list) => {
                let lengths: Option<Vec<f32>> = list
                    .split([',', ' '])
                    .filter(|l| !l.is_empty())
                    .map(|l| l.parse().ok().filter(|v: &f32| *v >= 0.0))
                    .collect();
                if let Some(mut lengths) = lengths.filter(|l| l.iter().sum::<f32>() > 0.0) {
                    // An odd list repeats to make an even one.
                    if lengths.len() % 2 == 1 {
                        lengths.extend_from_within(..);
                    }
                    s.dashes = Some(lengths);
                }
            }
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

/// How a gradient continues outside its ends.
#[derive(Clone, Copy)]
enum Spread {
    Pad,
    Reflect,
    Repeat,
}

#[derive(Clone, Copy)]
enum Geometry {
    Linear {
        from: Point,
        to: Point,
    },
    /// A circle, with the focal point the gradient radiates from.
    Radial {
        centre: Point,
        radius: f32,
        focus: Point,
    },
}

/// A gradient ready to evaluate at a device pixel.
struct Gradient {
    geometry: Geometry,
    /// Offsets in increasing order with straight colours as written.
    stops: Vec<(f32, [f32; 4])>,
    spread: Spread,
    /// Device space to gradient space.
    inverse: Transform,
    space: ColourSpace,
    opacity: f32,
}

/// An attribute of a gradient, looked up along its `href` chain.
fn inherited<'a>(ctx: &Context<'a>, e: &'a Element, name: &str) -> Option<&'a str> {
    let mut current = Some(e);
    for _ in 0..8 {
        let e = current?;
        if let Some(value) = e.attr(name) {
            return Some(value);
        }
        current = template(ctx, e);
    }
    None
}

/// The gradient that this one's `href` names.
fn template<'a>(ctx: &Context<'a>, e: &'a Element) -> Option<&'a Element> {
    let href = e.attr("href").or_else(|| e.attr("xlink:href"))?;
    ctx.resolve(href)
        .filter(|t| matches!(t.name.as_str(), "linearGradient" | "radialGradient"))
}

fn stops<'a>(ctx: &Context<'a>, e: &'a Element) -> Vec<(f32, [f32; 4])> {
    let mut current = Some(e);
    for _ in 0..8 {
        let Some(e) = current else { break };
        let mut out: Vec<(f32, [f32; 4])> = Vec::new();
        for stop in e.children.iter().filter(|c| c.name == "stop") {
            let offset = stop.attr("offset").and_then(fraction).unwrap_or(0.0);
            // Offsets never decrease.
            let offset = offset.clamp(out.last().map_or(0.0, |s| s.0), 1.0);
            let c = stop
                .attr("stop-color")
                .and_then(colour)
                .unwrap_or([0, 0, 0, 255])
                .map(|v| f32::from(v) / 255.0);
            let opacity = number(stop, "stop-opacity").unwrap_or(1.0).clamp(0.0, 1.0);
            out.push((offset, [c[0], c[1], c[2], c[3] * opacity]));
        }
        if !out.is_empty() {
            return out;
        }
        current = template(ctx, e);
    }
    Vec::new()
}

impl Gradient {
    /// Builds the gradient `e` for a shape with bounding box `bbox`, drawn
    /// through `ts`. `None` when it paints nothing.
    fn new(ctx: &Context, e: &Element, bbox: Rect, ts: Transform, opacity: f32) -> Option<Self> {
        let stops = stops(ctx, e);
        if stops.is_empty() {
            return None;
        }
        let get = |name: &str, default: f32| {
            inherited(ctx, e, name)
                .and_then(fraction)
                .unwrap_or(default)
        };
        let geometry = match e.name.as_str() {
            "linearGradient" => Geometry::Linear {
                from: Point::from_xy(get("x1", 0.0), get("y1", 0.0)),
                to: Point::from_xy(get("x2", 1.0), get("y2", 0.0)),
            },
            "radialGradient" => {
                let (cx, cy) = (get("cx", 0.5), get("cy", 0.5));
                Geometry::Radial {
                    centre: Point::from_xy(cx, cy),
                    radius: get("r", 0.5),
                    focus: Point::from_xy(get("fx", cx), get("fy", cy)),
                }
            }
            _ => return None,
        };
        let mut to_user = Transform::identity();
        if inherited(ctx, e, "gradientUnits") != Some("userSpaceOnUse") {
            // A box with no area has no bounding-box space to paint in.
            if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
                return None;
            }
            to_user = Transform::from_row(
                bbox.width(),
                0.0,
                0.0,
                bbox.height(),
                bbox.left(),
                bbox.top(),
            );
        }
        if let Some(local) = inherited(ctx, e, "gradientTransform").and_then(transform) {
            to_user = to_user.pre_concat(local);
        }
        Some(Gradient {
            geometry,
            stops,
            spread: match inherited(ctx, e, "spreadMethod") {
                Some("reflect") => Spread::Reflect,
                Some("repeat") => Spread::Repeat,
                _ => Spread::Pad,
            },
            inverse: ts.pre_concat(to_user).invert()?,
            space: ctx.space,
            opacity,
        })
    }

    /// Where along the gradient a point in gradient space falls.
    fn position(&self, p: Point) -> f32 {
        match self.geometry {
            Geometry::Linear { from, to } => {
                let (dx, dy) = (to.x - from.x, to.y - from.y);
                let length = dx * dx + dy * dy;
                if length <= 0.0 {
                    return 1.0;
                }
                ((p.x - from.x) * dx + (p.y - from.y) * dy) / length
            }
            Geometry::Radial {
                centre,
                radius,
                focus,
            } => {
                if radius <= 0.0 {
                    return 1.0;
                }
                // The focus must lie inside the circle; pull it in if not.
                let (mut ex, mut ey) = (centre.x - focus.x, centre.y - focus.y);
                let distance = (ex * ex + ey * ey).sqrt();
                let limit = radius * 0.999;
                if distance > limit {
                    (ex, ey) = (ex * limit / distance, ey * limit / distance);
                }
                let (dx, dy) = (p.x - (centre.x - ex), p.y - (centre.y - ey));
                // Solve |d - t e| = t r for t: the ray from the focus
                // through the point meets the circle at t = 1.
                let a = radius * radius - (ex * ex + ey * ey);
                let de = dx * ex + dy * ey;
                let dd = dx * dx + dy * dy;
                if dd <= 0.0 {
                    return 0.0;
                }
                dd / (de + (de * de + a * dd).sqrt())
            }
        }
    }

    /// The premultiplied linear colour at a device pixel.
    fn colour(&self, x: f32, y: f32) -> [f32; 4] {
        let mut p = Point::from_xy(x, y);
        self.inverse.map_point(&mut p);
        let t = self.position(p);
        let t = match self.spread {
            Spread::Pad => t.clamp(0.0, 1.0),
            Spread::Repeat => t.rem_euclid(1.0),
            Spread::Reflect => {
                let u = t.rem_euclid(2.0);
                if u > 1.0 {
                    2.0 - u
                } else {
                    u
                }
            }
        };
        let after = self.stops.partition_point(|s| s.0 <= t);
        let straight = if after == 0 {
            self.stops[0].1
        } else if after == self.stops.len() {
            self.stops[after - 1].1
        } else {
            let (a, b) = (self.stops[after - 1], self.stops[after]);
            let k = if b.0 > a.0 {
                (t - a.0) / (b.0 - a.0)
            } else {
                1.0
            };
            [0, 1, 2, 3].map(|i| a.1[i] + (b.1[i] - a.1[i]) * k)
        };
        self.space.graphics(straight).map(|v| v * self.opacity)
    }
}

/// The bounding box of what an element draws, in its parent's coordinates,
/// ignoring strokes.
fn bounding_box(e: &Element) -> Option<Rect> {
    let own = match e.name.as_str() {
        "g" | "svg" => e.children.iter().filter_map(bounding_box).reduce(|a, b| {
            Rect::from_ltrb(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .unwrap_or(a)
        })?,
        _ => shape(e)?.bounds(),
    };
    match e.attr("transform").and_then(transform) {
        Some(local) if e.name != "svg" => own.transform(local),
        _ => Some(own),
    }
}

/// Maps the unit square onto a bounding box.
fn box_transform(bbox: Option<Rect>) -> Option<Transform> {
    let b = bbox?;
    Some(Transform::from_row(
        b.width(),
        0.0,
        0.0,
        b.height(),
        b.left(),
        b.top(),
    ))
}

/// Fills a path with a paint.
#[allow(clippy::too_many_arguments)]
fn fill(
    ctx: &Context,
    paint: &PaintRef,
    opacity: f32,
    path: &Path,
    bbox: Rect,
    ts: Transform,
    rule: FillRule,
    target: &mut Surface,
) {
    match paint {
        PaintRef::None => {}
        PaintRef::Colour(c) => {
            let c = ctx.space.graphics8(*c).map(|v| v * opacity);
            target.fill_path(path, ts, &Paint::Solid(c), rule);
        }
        PaintRef::Url(reference) => {
            let gradient = ctx
                .resolve(reference)
                .and_then(|e| Gradient::new(ctx, e, bbox, ts, opacity));
            if let Some(gradient) = gradient {
                let shader = |x: f32, y: f32| gradient.colour(x, y);
                target.fill_path(path, ts, &Paint::Shader(&shader), rule);
            }
        }
    }
}

/// Draws a shape's fill and stroke.
fn draw_shape(
    ctx: &Context,
    e: &Element,
    style: &Style,
    ts: Transform,
    opacity: f32,
    target: &mut Surface,
) {
    let Some(path) = shape(e) else { return };
    let bbox = path.bounds();
    // A shape's opacity scales its fill and stroke separately, which
    // differs from SVG only where a translucent stroke overlaps the fill.
    fill(
        ctx,
        &style.fill,
        style.fill_opacity * opacity,
        &path,
        bbox,
        ts,
        style.rule,
        target,
    );
    if matches!(style.stroke, PaintRef::None) || style.stroke_width <= 0.0 {
        return;
    }
    let pen = Stroke {
        width: style.stroke_width,
        miter_limit: style.miter_limit,
        line_cap: style.cap,
        line_join: style.join,
        dash: None,
    };
    // Stroke in user space, at a tolerance fine enough for the scale it
    // will be drawn at.
    let (sx, sy) = ts.get_scale();
    let resolution = sx.max(sy).max(1.0);
    // Dashing cuts the path into pieces, which are then stroked.
    let dashed = style
        .dashes
        .clone()
        .and_then(|d| StrokeDash::new(d, style.dash_offset))
        .and_then(|dash| path.dash(&dash, resolution));
    let path = dashed.as_ref().unwrap_or(&path);
    if let Some(outline) = path.stroke(&pen, resolution) {
        fill(
            ctx,
            &style.stroke,
            style.stroke_opacity * opacity,
            &outline,
            bbox,
            ts,
            FillRule::Winding,
            target,
        );
    }
}

/// How deep clip paths and masks may nest before a reference is ignored.
const MAX_DEPTH: u32 = 8;

/// Keeps only the part of `own` inside the clip path `clip`.
fn apply_clip(
    ctx: &Context,
    clip: &Element,
    subject: &Element,
    ts: Transform,
    own: &mut Surface,
    depth: u32,
) {
    let mut ts = match clip.attr("transform").and_then(transform) {
        Some(local) => ts.pre_concat(local),
        None => ts,
    };
    if clip.attr("clipPathUnits") == Some("objectBoundingBox") {
        match box_transform(bounding_box_content(subject)) {
            Some(b) => ts = ts.pre_concat(b),
            None => ts = Transform::from_scale(0.0, 0.0),
        }
    }
    let mut coverage = ctx.scratch(own);
    let white = Paint::Solid([1.0; 4]);
    for child in &clip.children {
        let Some(path) = shape(child) else { continue };
        let child_ts = match child.attr("transform").and_then(transform) {
            Some(local) => ts.pre_concat(local),
            None => ts,
        };
        let rule = match child.attr("clip-rule").or_else(|| clip.attr("clip-rule")) {
            Some("evenodd") => FillRule::EvenOdd,
            _ => FillRule::Winding,
        };
        coverage.fill_path(&path, child_ts, &white, rule);
    }
    // A clip path may itself be clipped.
    if let Some(outer) = reference(ctx, clip, "clip-path", "clipPath", depth) {
        apply_clip(ctx, outer, subject, ts, &mut coverage, depth + 1);
    }
    own.mask_by(&coverage, MaskKind::Alpha);
    ctx.recycle(coverage);
}

/// Scales `own` by the mask `mask`.
fn apply_mask(
    ctx: &Context,
    mask: &Element,
    subject: &Element,
    ts: Transform,
    own: &mut Surface,
    depth: u32,
) {
    let bbox = bounding_box_content(subject);
    let mut coverage = ctx.scratch(own);
    let content_ts = if mask.attr("maskContentUnits") == Some("objectBoundingBox") {
        box_transform(bbox).map(|b| ts.pre_concat(b))
    } else {
        Some(ts)
    };
    if let Some(content_ts) = content_ts {
        let style = Style::default().inherit(mask);
        for child in &mask.children {
            node(ctx, child, &style, content_ts, &mut coverage, depth + 1);
        }
    }
    // The mask's own rectangle: by default the bounding box grown by a
    // tenth on every side.
    let get = |name: &str, default: f32| mask.attr(name).and_then(fraction).unwrap_or(default);
    let (x, y) = (get("x", -0.1), get("y", -0.1));
    let (w, h) = (get("width", 1.2), get("height", 1.2));
    let region_ts = if mask.attr("maskUnits") == Some("userSpaceOnUse") {
        Some(ts)
    } else {
        box_transform(bbox).map(|b| ts.pre_concat(b))
    };
    let mut region = ctx.scratch(own);
    if let (Some(region_ts), Some(rect)) = (region_ts, Rect::from_xywh(x, y, w, h)) {
        region.fill_path(
            &PathBuilder::from_rect(rect),
            region_ts,
            &Paint::Solid([1.0; 4]),
            FillRule::Winding,
        );
    }
    let kind = match mask.attr("mask-type") {
        Some("alpha") => MaskKind::Alpha,
        _ => MaskKind::Luminance(ctx.space),
    };
    own.mask_by(&coverage, kind);
    own.mask_by(&region, MaskKind::Alpha);
    ctx.recycle(coverage);
    ctx.recycle(region);
}

/// The bounding box of an element's content in its own coordinates: for the
/// root `<svg>` and groups, of the children.
fn bounding_box_content(e: &Element) -> Option<Rect> {
    match e.name.as_str() {
        "g" | "svg" => e.children.iter().filter_map(bounding_box).reduce(|a, b| {
            Rect::from_ltrb(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .unwrap_or(a)
        }),
        _ => shape(e).map(|p| p.bounds()),
    }
}

/// The element of kind `name` that `e`'s attribute `attr` refers to.
fn reference<'a>(
    ctx: &Context<'a>,
    e: &Element,
    attr: &str,
    name: &str,
    depth: u32,
) -> Option<&'a Element> {
    if depth >= MAX_DEPTH {
        return None;
    }
    ctx.resolve(e.attr(attr).filter(|v| v.trim() != "none")?)
        .filter(|target| target.name == name)
}

/// Draws `e` through `draw`, then applies its clip path, mask and, for a
/// group, its opacity. `ts` is the element's own coordinate system.
fn with_effects(
    ctx: &Context,
    e: &Element,
    ts: Transform,
    group_opacity: f32,
    target: &mut Surface,
    depth: u32,
    draw: &dyn Fn(&mut Surface),
) {
    let clip = reference(ctx, e, "clip-path", "clipPath", depth);
    let mask = reference(ctx, e, "mask", "mask", depth);
    if clip.is_none() && mask.is_none() && group_opacity >= 1.0 {
        return draw(target);
    }
    let mut own = ctx.scratch(target);
    draw(&mut own);
    if let Some(clip) = clip {
        apply_clip(ctx, clip, e, ts, &mut own, depth);
    }
    if let Some(mask) = mask {
        apply_mask(ctx, mask, e, ts, &mut own, depth);
    }
    target.draw(&own, group_opacity);
    ctx.recycle(own);
}

fn node(
    ctx: &Context,
    e: &Element,
    inherited: &Style,
    ts: Transform,
    target: &mut Surface,
    depth: u32,
) {
    // Definitions are referenced, not drawn.
    if matches!(
        e.name.as_str(),
        "linearGradient" | "radialGradient" | "stop" | "clipPath" | "mask"
    ) {
        return;
    }
    let style = inherited.inherit(e);
    let ts = match e.attr("transform").and_then(transform) {
        Some(local) => ts.pre_concat(local),
        None => ts,
    };
    let opacity = number(e, "opacity").unwrap_or(1.0).clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    if e.name == "g" {
        with_effects(ctx, e, ts, opacity, target, depth, &|surface| {
            for child in &e.children {
                node(ctx, child, &style, ts, surface, depth);
            }
        });
    } else {
        with_effects(ctx, e, ts, 1.0, target, depth, &|surface| {
            draw_shape(ctx, e, &style, ts, opacity, surface);
        });
    }
}

/// Draws an `<svg>` item. `x`, `y`, `width` and `height` are its viewport in
/// the parent's coordinates; the `viewBox`, when present, is fitted into the
/// viewport, centred, keeping its aspect ratio.
pub(crate) fn draw(
    ctx: &Context,
    x: f32,
    y: f32,
    size: Option<(f32, f32)>,
    ts: Transform,
    target: &mut Surface,
) {
    let svg = ctx.root;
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
    with_effects(ctx, svg, ts, 1.0, target, 0, &|surface| {
        for child in &svg.children {
            node(ctx, child, &style, ts, surface, 0);
        }
    });
}
