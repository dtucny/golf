//! The validator: checks a parsed document against the GOLF 0.1 draft and
//! reports every problem it finds, including features the declared profile
//! does not allow.

use std::collections::{BTreeMap, BTreeSet};

use crate::diagnostic::Diagnostic;
use crate::filter::Filter;
use crate::link::Link;
use crate::model::{parse_aspect, Document, Element, ElementKind, Pos, Profile, SetOverride};
use crate::pin::{pin_box, pin_is_convex, pin_points};
use crate::time::{FrameRate, Rational};
use crate::timing::{element_interval, is_indefinite, resolve_animation, time_attr, Interval};

/// The version of the specification this validator implements.
const VERSION: &str = "0.1";

const PREDEFINED_REGIONS: [&str; 2] = ["action-safe", "title-safe"];
const ANCHOR_POINTS: [&str; 9] = [
    "top-left",
    "top",
    "top-right",
    "left",
    "centre",
    "right",
    "bottom-left",
    "bottom",
    "bottom-right",
];
const ROLES: [&str; 6] = [
    "title",
    "lower-third",
    "caption",
    "label",
    "credit",
    "decoration",
];
const BLEND_MODES: [&str; 7] = [
    "normal", "multiply", "screen", "overlay", "darken", "lighten", "add",
];
const CANVAS_FITS: [&str; 3] = ["contain", "cover", "stretch"];
const COLOUR_SPACES: [&str; 5] = ["srgb", "rec709", "rec2020", "rec2020-pq", "rec2020-hlg"];
const FONT_EXTENSIONS: [&str; 3] = ["otf", "ttf", "woff2"];

/// Elements allowed inside inline `<svg>`. The draft's list has no `stop`,
/// but its gradients cannot be written without one, so `stop` is accepted.
const SVG_ELEMENTS: [&str; 13] = [
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "g",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
];

/// A file the document refers to by relative path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub kind: ResourceKind,
    /// The path as written in `src`, relative to the document.
    pub src: String,
    pub pos: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Font,
    Image,
}

impl Document {
    /// The fonts and images the document refers to. Whether they exist is for
    /// the caller to check, since this crate does not touch the file system.
    pub fn resources(&self) -> Vec<Resource> {
        fn images(elements: &[Element], out: &mut Vec<Resource>) {
            for e in elements {
                if e.kind == ElementKind::Image {
                    if let Some(src) = e.attr("src") {
                        out.push(Resource {
                            kind: ResourceKind::Image,
                            src: src.to_string(),
                            pos: e.pos,
                        });
                    }
                }
                images(&e.children, out);
            }
        }
        let mut out: Vec<Resource> = self
            .fonts
            .iter()
            .filter_map(|f| {
                Some(Resource {
                    kind: ResourceKind::Font,
                    src: f.attr("src")?.to_string(),
                    pos: f.pos,
                })
            })
            .collect();
        images(&self.defs, &mut out);
        images(&self.layers, &mut out);
        out
    }
}

/// Validates a document. Returns every finding, in source order; the document
/// is valid when none of them is an error.
pub fn check(doc: &Document) -> Vec<Diagnostic> {
    let rate = match doc.frame_rate() {
        Some(Ok(rate)) => Some(rate),
        _ => None,
    };
    let mut c = Checker {
        doc,
        rate,
        times_checkable: !matches!(doc.frame_rate(), Some(Err(_))),
        out: doc.parse_diagnostics.clone(),
        needs: Vec::new(),
        links: 0,
        regions: PREDEFINED_REGIONS.iter().map(|s| s.to_string()).collect(),
        styles: doc.styles.iter().filter_map(|s| s.id()).collect(),
        fonts: doc.fonts.iter().filter_map(|f| f.id()).collect(),
        defs: doc.defs.iter().filter_map(|d| d.id()).collect(),
    };
    c.regions.extend(
        doc.regions()
            .iter()
            .filter_map(|r| r.id())
            .map(str::to_string),
    );

    c.root();
    c.ids();
    c.head();
    c.strings();
    c.variants();
    for def in &doc.defs {
        c.element(def, None);
    }
    let whole = Interval {
        begin: Rational::ZERO,
        end: None,
    };
    for layer in &doc.layers {
        c.element(layer, Some(whole));
    }
    c.profile();

    let mut out = c.out;
    out.sort_by_key(|d| d.pos);
    out
}

struct Checker<'a> {
    doc: &'a Document,
    rate: Option<FrameRate>,
    /// False when `frameRate` is malformed: time values are then not checked,
    /// to avoid reporting the same mistake on every one of them.
    times_checkable: bool,
    out: Vec<Diagnostic>,
    /// Features in use, with the lowest profile that includes each.
    needs: Vec<(Profile, String, Pos)>,
    /// How many of the elements round the one being checked have a `link`.
    links: usize,
    regions: BTreeSet<String>,
    styles: BTreeSet<&'a str>,
    fonts: BTreeSet<&'a str>,
    defs: BTreeSet<&'a str>,
}

fn list(options: &[&str]) -> String {
    options
        .iter()
        .map(|o| format!("`{o}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_number(s: &str) -> bool {
    s.trim().parse::<f64>().is_ok_and(f64::is_finite)
}

impl<'a> Checker<'a> {
    fn error(&mut self, code: &'static str, pos: Pos, message: impl Into<String>) {
        self.out.push(Diagnostic::error(code, pos, message));
    }

    fn warning(&mut self, code: &'static str, pos: Pos, message: impl Into<String>) {
        self.out.push(Diagnostic::warning(code, pos, message));
    }

    fn need(&mut self, profile: Profile, feature: impl Into<String>, pos: Pos) {
        self.needs.push((profile, feature.into(), pos));
    }

    fn keyword(&mut self, e: &Element, attr: &str, options: &[&str]) {
        if let Some(value) = e.attr(attr) {
            if !options.contains(&value.trim()) {
                self.error(
                    "enum",
                    e.pos,
                    format!("`{attr}` is `{value}`; expected one of {}", list(options)),
                );
            }
        }
    }

    fn numbers(&mut self, e: &Element, attrs: &[&str]) {
        for attr in attrs {
            if let Some(value) = e.attr(attr) {
                if !is_number(value) {
                    self.error(
                        "number",
                        e.pos,
                        format!("`{attr}` is `{value}`, which is not a number"),
                    );
                }
            }
        }
    }

    fn require(&mut self, e: &Element, attrs: &[&str]) {
        for attr in attrs {
            if e.attr(attr).is_none() {
                self.error("structure", e.pos, format!("<{}> needs `{attr}`", e.name));
            }
        }
    }

    fn root(&mut self) {
        let doc = self.doc;
        let pos = doc.pos;
        match doc.version() {
            None => self.error("version", pos, "<golf> needs `version`"),
            Some(VERSION) => {}
            Some(v) => self.warning(
                "version",
                pos,
                format!("the document is version `{v}`; this checker implements {VERSION}"),
            ),
        }
        match doc.attr("profile") {
            None => self.error(
                "profile",
                pos,
                "<golf> needs `profile`: one of `core`, `vector`, `full`",
            ),
            Some(p) if Profile::parse(p).is_none() => self.error(
                "profile",
                pos,
                format!("`{p}` is not a profile; expected one of `core`, `vector`, `full`"),
            ),
            Some(_) => {}
        }
        if let Some(Err(e)) = doc.frame_rate() {
            self.error("frame-rate", pos, e.to_string());
        }
        if self.times_checkable {
            if let Err(d) = time_attr(&doc.attrs, "timeOffset", self.rate, pos) {
                self.out.push(d);
            }
        }
        if let Some(space) = doc.attr("colourSpace") {
            if !COLOUR_SPACES.contains(&space) {
                self.error(
                    "enum",
                    pos,
                    format!(
                        "`colourSpace` is `{space}`; expected one of {}",
                        list(&COLOUR_SPACES)
                    ),
                );
            } else if space.ends_with("-pq") || space.ends_with("-hlg") {
                self.need(
                    Profile::Full,
                    format!("the HDR colour space `{space}`"),
                    pos,
                );
            }
        }
        if let Some(white) = doc.attr("graphicsWhite") {
            if !is_number(white) {
                self.error(
                    "number",
                    pos,
                    format!("`graphicsWhite` is `{white}`, which is not a number"),
                );
            }
        }
    }

    fn ids(&mut self) {
        fn collect<'e>(elements: &'e [Element], seen: &mut Vec<(&'e str, Pos)>) {
            for e in elements {
                if e.kind == ElementKind::SvgNode {
                    continue;
                }
                if let Some(id) = e.id() {
                    seen.push((id, e.pos));
                }
                for a in &e.animations {
                    if let Some(id) = a.attr("id") {
                        seen.push((id, a.pos));
                    }
                }
                collect(&e.children, seen);
            }
        }
        let doc = self.doc;
        let mut seen = Vec::new();
        collect(doc.regions(), &mut seen);
        collect(&doc.fonts, &mut seen);
        collect(&doc.styles, &mut seen);
        collect(&doc.defs, &mut seen);
        collect(&doc.layers, &mut seen);
        let mut first: BTreeMap<&str, Pos> = BTreeMap::new();
        for (id, pos) in seen {
            if let Some(original) = first.get(id) {
                let message = format!("the id `{id}` is already used at line {}", original.line);
                self.error("id", pos, message);
            } else {
                first.insert(id, pos);
            }
        }
    }

    fn head(&mut self) {
        let doc = self.doc;
        match &doc.canvas {
            None => {
                if !doc
                    .parse_diagnostics
                    .iter()
                    .any(|d| d.message.contains("<head>"))
                {
                    self.error("structure", doc.pos, "<head> needs a <canvas>");
                }
            }
            Some(canvas) => {
                self.require(canvas, &["width", "height"]);
                for attr in ["width", "height"] {
                    if let Some(value) = canvas.attr(attr) {
                        if !value
                            .trim()
                            .parse::<f64>()
                            .is_ok_and(|n| n.is_finite() && n > 0.0)
                        {
                            self.error(
                                "number",
                                canvas.pos,
                                format!("canvas `{attr}` is `{value}`; expected a positive number"),
                            );
                        }
                    }
                }
                self.keyword(canvas, "fit", &CANVAS_FITS);
                for region in &canvas.children {
                    self.require(region, &["id", "x", "y", "width", "height"]);
                    self.numbers(region, &["x", "y", "width", "height"]);
                    if let Some(id) = region.id() {
                        if PREDEFINED_REGIONS.contains(&id) {
                            self.error(
                                "id",
                                region.pos,
                                format!("`{id}` is a predefined region and cannot be redefined"),
                            );
                        }
                    }
                }
            }
        }
        for font in &doc.fonts {
            self.require(font, &["id", "src"]);
            if let Some(src) = font.attr("src") {
                self.resource_path(font, src);
                let extension = src.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
                if !extension.is_some_and(|e| FONT_EXTENSIONS.contains(&e.as_str())) {
                    self.error(
                        "font",
                        font.pos,
                        format!("`{src}` is not an OpenType (.otf, .ttf) or WOFF2 (.woff2) font"),
                    );
                }
            }
        }
        for style in &doc.styles {
            self.require(style, &["id"]);
            if let Some(font) = style.attr("font") {
                if !self.fonts.contains(font) {
                    self.error(
                        "ref",
                        style.pos,
                        format!("style refers to font `{font}`, but no <font> has that id"),
                    );
                }
            }
            self.presentation(style);
            self.text_box(style);
            if style.attr("link").is_some() {
                self.warning(
                    "link",
                    style.pos,
                    "`link` on a <style> has no effect; put it on the item or group to follow",
                );
            }
            if let Some(hover) = style.attr("hoverStyle") {
                if !self.styles.contains(hover) {
                    self.error(
                        "ref",
                        style.pos,
                        format!("`hoverStyle` is `{hover}`, but no <style> has that id"),
                    );
                }
            }
        }
    }

    fn resource_path(&mut self, e: &Element, src: &str) {
        if src.contains("://") || src.starts_with('/') || src.starts_with("data:") {
            self.error(
                "resource",
                e.pos,
                format!("`{src}` must be a path relative to the document"),
            );
        }
    }

    /// One value of a `filter` attribute. A filter never makes a document
    /// need a higher profile: a player that cannot draw one as written draws
    /// its fallback, and the author is warned what that will be.
    fn filter(&mut self, text: &str, pos: Pos) {
        let filters = match Filter::parse_list(text) {
            Ok(filters) => filters,
            Err(why) => return self.error("filter", pos, format!("`filter` is `{text}`: {why}")),
        };
        let (Some(declared), Some((_, height))) = (self.doc.profile(), self.doc.canvas_size())
        else {
            return;
        };
        for filter in filters {
            if filter.profile(height) <= declared {
                continue;
            }
            let instead = match filter.fallback(declared, height) {
                Some(Filter::Shadow { blur, .. }) => format!(
                    "draws it with a blur of {blur}, the most a `{declared}` player must draw on this canvas"
                ),
                Some(Filter::Backdrop { .. }) => {
                    "draws the colour and leaves what is under it sharp".to_string()
                }
                _ => "draws the item without it".to_string(),
            };
            let written = match &filter {
                Filter::Shadow { blur, .. } => format!("a `shadow` with a blur of {blur}"),
                Filter::Blur { radius } => format!("`blur({radius})`"),
                Filter::Outline { .. } => "`outline`".to_string(),
                Filter::Backdrop { radius, .. } => format!("a `backdrop` with a blur of {radius}"),
            };
            self.warning(
                "filter-fallback",
                pos,
                format!(
                    "{written} is more than a `{declared}` player must draw; such a player {instead}"
                ),
            );
        }
    }

    /// Attributes that any GOLF element or style may carry.
    fn presentation(&mut self, e: &Element) {
        if let Some(filter) = e.attr("filter") {
            self.filter(filter, e.pos);
        }
        for animation in e
            .animations
            .iter()
            .filter(|a| a.attr("attr") == Some("filter"))
        {
            let keys = animation.keys.iter().filter_map(|k| k.attr("value"));
            let values: Vec<&str> = [animation.attr("from"), animation.attr("to")]
                .into_iter()
                .flatten()
                .chain(keys)
                .collect();
            for value in values {
                self.filter(value, animation.pos);
            }
        }
        self.pin(e);
        if let Some(blend) = e.attr("blend") {
            self.keyword(e, "blend", &BLEND_MODES);
            if blend.trim() != "normal" {
                self.need(
                    Profile::Full,
                    format!("the blend mode `{}`", blend.trim()),
                    e.pos,
                );
            }
        }
        if let Some(opacity) = e.attr("opacity") {
            if !opacity
                .trim()
                .parse::<f64>()
                .is_ok_and(|n| (0.0..=1.0).contains(&n))
            {
                self.error(
                    "number",
                    e.pos,
                    format!("`opacity` is `{opacity}`; expected a number from 0 to 1"),
                );
            }
        }
    }

    fn sets(&mut self, sets: &[SetOverride]) {
        for set in sets {
            if set.target.is_none() || set.attr.is_none() || set.value.is_none() {
                self.error(
                    "structure",
                    set.pos,
                    "<set> needs `ref`, `attr` and `value`",
                );
            }
            if let Some(target) = &set.target {
                if !self.doc.has_override_target(target) {
                    self.error(
                        "ref",
                        set.pos,
                        format!("<set ref=\"{target}\"> matches no element"),
                    );
                }
            }
            if set.attr.as_deref() == Some("id") {
                self.error("structure", set.pos, "<set> cannot change an `id`");
            }
        }
    }

    fn strings(&mut self) {
        let doc = self.doc;
        let mut seen: Vec<String> = Vec::new();
        for table in &doc.strings {
            match &table.lang {
                None => self.error("structure", table.pos, "<strings> needs `xml:lang`"),
                Some(lang) => {
                    let lower = lang.to_ascii_lowercase();
                    if seen.contains(&lower) {
                        self.error(
                            "string-table",
                            table.pos,
                            format!("there is already a <strings> table for `{lang}`"),
                        );
                    }
                    seen.push(lower);
                }
            }
            self.sets(&table.sets);
        }
        if !doc.strings.is_empty() {
            match doc.lang() {
                None => self.warning(
                    "string-table",
                    doc.pos,
                    "the root has no `xml:lang`, so string tables have no default language",
                ),
                Some(lang) if doc.string_table(lang).is_none() => self.warning(
                    "string-table",
                    doc.pos,
                    format!("the default language is `{lang}`, but no <strings> table matches it"),
                ),
                Some(_) => {}
            }
        }
    }

    fn variants(&mut self) {
        let doc = self.doc;
        let mut seen: Vec<Rational> = Vec::new();
        for variant in &doc.variants {
            match variant.aspect.as_deref() {
                None => self.error("structure", variant.pos, "<variant> needs `aspect`"),
                Some(aspect) => match parse_aspect(aspect) {
                    None => self.error(
                        "enum",
                        variant.pos,
                        format!("`aspect` is `{aspect}`; expected a ratio like `9:16`"),
                    ),
                    Some((w, h)) => {
                        let ratio = Rational::new(w.into(), h.into()).unwrap_or(Rational::ONE);
                        if seen.contains(&ratio) {
                            self.error(
                                "variant",
                                variant.pos,
                                format!("there is already a variant for the aspect {aspect}"),
                            );
                        }
                        seen.push(ratio);
                    }
                },
            }
            self.sets(&variant.sets);
        }
    }

    /// Checks a layer, group or item and everything inside it. `parent` is
    /// the enclosing interval, or `None` inside `<defs>`, which has no timeline.
    fn element(&mut self, e: &'a Element, parent: Option<Interval>) {
        let in_defs = parent.is_none();
        self.presentation(e);
        self.link(e, in_defs);
        self.numbers(e, &["x", "y", "width", "height"]);
        self.keyword(e, "role", &ROLES);
        if let Some(style) = e.attr("style") {
            if !self.styles.contains(style) {
                self.error(
                    "ref",
                    e.pos,
                    format!("`style` is `{style}`, but no <style> has that id"),
                );
            }
        }
        let linked = e.attr("link").is_some();
        if let Some(style) = e.attr("hoverStyle") {
            if !self.styles.contains(style) {
                self.error(
                    "ref",
                    e.pos,
                    format!("`hoverStyle` is `{style}`, but no <style> has that id"),
                );
            } else if in_defs {
                self.warning(
                    "link",
                    e.pos,
                    "`hoverStyle` inside <defs> has no effect; put it on the <use>",
                );
            } else if !linked && self.links == 0 {
                self.warning(
                    "link",
                    e.pos,
                    "`hoverStyle` has no effect: neither this element nor one it is inside has a `link`",
                );
            }
        }
        if let Some(anchor) = e.attr("anchor") {
            self.anchor(e, anchor);
        }

        let mut interval = parent;
        if self.times_checkable {
            if let Some(parent) = parent {
                match element_interval(e, parent, self.rate) {
                    Ok(resolved) => interval = Some(resolved),
                    Err(d) => self.out.push(d),
                }
            }
            let begin = interval.map_or(Rational::ZERO, |i| i.begin);
            for animation in &e.animations {
                // One that waits for a live update is checked as if it began
                // with its element.
                let mut started;
                let animation = if is_indefinite(&animation.attrs) {
                    started = animation.clone();
                    started.attrs.remove("begin");
                    &started
                } else {
                    animation
                };
                if let Err(d) = resolve_animation(animation, begin, self.rate) {
                    self.out.push(d);
                }
            }
        }

        match e.kind {
            ElementKind::Layer => {
                if let Some(z) = e.attr("z") {
                    if z.trim().parse::<i64>().is_err() {
                        self.error(
                            "number",
                            e.pos,
                            format!("`z` is `{z}`, which is not an integer"),
                        );
                    }
                }
            }
            ElementKind::Text => self.text(e),
            ElementKind::Image => {
                self.require(e, &["src"]);
                if let Some(src) = e.attr("src") {
                    self.resource_path(e, src);
                }
                self.alt(e, in_defs);
            }
            ElementKind::Svg => {
                self.need(Profile::Vector, "inline SVG", e.pos);
                self.alt(e, in_defs);
                for child in &e.children {
                    self.svg(child);
                }
                return;
            }
            ElementKind::Use => {
                self.need(Profile::Vector, "`use`", e.pos);
                match e.attr("href") {
                    None => self.error("structure", e.pos, "<use> needs `href`"),
                    Some(href) => match href.strip_prefix('#') {
                        Some(id) if self.defs.contains(id) => {}
                        Some(id) => self.error(
                            "ref",
                            e.pos,
                            format!("<use> refers to `#{id}`, but <defs> has nothing with that id"),
                        ),
                        None => self.error(
                            "ref",
                            e.pos,
                            format!("`href` is `{href}`; <use> can only refer to `#id` in <defs>"),
                        ),
                    },
                }
            }
            _ => {}
        }
        self.links += usize::from(linked);
        for child in &e.children {
            self.element(child, interval);
        }
        self.links -= usize::from(linked);
    }

    fn alt(&mut self, e: &Element, in_defs: bool) {
        if !in_defs && e.attr("alt").is_none() && e.attr("role") != Some("decoration") {
            self.warning(
                "alt",
                e.pos,
                format!(
                    "<{}> has no `alt`; describe it, or mark it role=\"decoration\"",
                    e.name
                ),
            );
        }
    }

    fn anchor(&mut self, e: &Element, anchor: &str) {
        // The draft says an anchor may carry an offset but not how it is
        // written. The reference tooling reads it as two numbers after the
        // `region:point`, in canvas units: `lower-band:top-left 40 -10`.
        let mut parts = anchor.split([' ', ',']).filter(|p| !p.is_empty());
        let head = parts.next().unwrap_or("");
        let offset: Vec<&str> = parts.collect();
        if !matches!(offset.len(), 0 | 2) || offset.iter().any(|v| v.parse::<f64>().is_err()) {
            self.error(
                "enum",
                e.pos,
                format!(
                    "`anchor` is `{anchor}`; an offset is two numbers after `region:point`, such as `{head} 40 -10`"
                ),
            );
        }
        match head.split_once(':') {
            None => self.error(
                "enum",
                e.pos,
                format!("`anchor` is `{anchor}`; expected `region:point`"),
            ),
            Some((region, point)) => {
                if !self.regions.contains(region) {
                    self.error(
                        "ref",
                        e.pos,
                        format!("`anchor` names the region `{region}`, which is not defined"),
                    );
                }
                if !ANCHOR_POINTS.contains(&point) {
                    self.error(
                        "enum",
                        e.pos,
                        format!(
                            "`anchor` point is `{point}`; expected one of {}",
                            list(&ANCHOR_POINTS)
                        ),
                    );
                }
            }
        }
    }

    /// An element's `link`: a web address, a time, or an element that is on
    /// the timeline.
    fn link(&mut self, e: &Element, in_defs: bool) {
        if e.animations.iter().any(|a| a.attr("attr") == Some("link")) {
            self.error("link", e.pos, "`link` cannot be animated");
        }
        if e.animations
            .iter()
            .any(|a| a.attr("attr") == Some("hoverStyle"))
        {
            self.error("link", e.pos, "`hoverStyle` cannot be animated");
        }
        let Some(text) = e.attr("link") else { return };
        if in_defs {
            self.warning(
                "link",
                e.pos,
                "`link` inside <defs> has no effect; put it on the <use>",
            );
        }
        match Link::parse(text) {
            Err(why) => self.error("link", e.pos, format!("`link` is `{text}`: {why}")),
            Ok(Link::Element(id)) if self.doc.timed_element(id).is_none() => self.error(
                "link",
                e.pos,
                format!("`link` is `{text}`, but no layer, group or item has the id `{id}`"),
            ),
            Ok(Link::Time(time)) if self.times_checkable => {
                if let Err(why) = time.resolve(self.rate) {
                    self.error("link", e.pos, format!("`link` is `{text}`: {why}"));
                }
            }
            Ok(_) => {}
        }
    }

    /// The corner pin, on an element or a `style`.
    fn pin(&mut self, e: &Element) {
        let animated = e.animations.iter().any(|a| {
            a.attr("attr") == Some("pin") || a.attr("kind").map(str::trim) == Some("corner-pin")
        });
        if e.attr("pin").is_some() || animated {
            self.need(Profile::Full, "a corner pin", e.pos);
            if let Some(other) = ["anchor", "transform", "origin"]
                .into_iter()
                .find(|a| e.attr(a).is_some())
            {
                self.warning(
                    "layout",
                    e.pos,
                    format!("`{other}` has no effect on an element with `pin`; the pin places it"),
                );
            }
        } else if e.attr("pinBox").is_some() {
            self.warning("layout", e.pos, "`pinBox` has no effect without `pin`");
        }
        let keys = e
            .animations
            .iter()
            .filter(|a| a.attr("attr") == Some("pin"))
            .flat_map(|a| {
                [a.attr("from"), a.attr("to")]
                    .into_iter()
                    .flatten()
                    .chain(a.keys.iter().filter_map(|k| k.attr("value")))
            });
        let values: Vec<&str> = e.attr("pin").into_iter().chain(keys).collect();
        for pin in values {
            match pin_points(pin) {
                None => self.error(
                    "number",
                    e.pos,
                    format!(
                        "`pin` is `{pin}`; expected eight numbers: the x and y of the top-left, top-right, bottom-right and bottom-left corners"
                    ),
                ),
                Some(points) if !pin_is_convex(&points) => self.warning(
                    "layout",
                    e.pos,
                    format!(
                        "`pin` is `{pin}`, whose corners are not those of a convex shape; nothing is drawn"
                    ),
                ),
                Some(_) => {}
            }
        }
        if let Some(text) = e.attr("pinBox") {
            if pin_box(text).is_none() {
                self.error(
                    "number",
                    e.pos,
                    format!(
                        "`pinBox` is `{text}`; expected `x y width height`, with a width and height above 0"
                    ),
                );
            }
        }
    }

    /// The attributes of the plate behind text, on a `text` or a `style`.
    fn text_box(&mut self, e: &Element) {
        self.keyword(e, "boxFit", &["block", "lines"]);
        if let Some(radius) = e.attr("boxRadius") {
            if !radius
                .trim()
                .parse::<f64>()
                .is_ok_and(|r| r.is_finite() && r >= 0.0)
            {
                self.error(
                    "number",
                    e.pos,
                    format!("`boxRadius` is `{radius}`, which is not a number of 0 or more"),
                );
            }
        }
        if let Some(padding) = e.attr("boxPadding") {
            let parts: Vec<&str> = padding
                .split([' ', ','])
                .filter(|p| !p.is_empty())
                .collect();
            let fine = matches!(parts.len(), 1 | 2)
                && parts
                    .iter()
                    .all(|p| p.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.0));
            if !fine {
                self.error(
                    "number",
                    e.pos,
                    format!(
                        "`boxPadding` is `{padding}`; expected one number of 0 or more, or two: down, then across"
                    ),
                );
            }
        }
    }

    fn text(&mut self, e: &Element) {
        let doc = self.doc;
        self.text_box(e);
        let styled = e
            .attr("style")
            .and_then(|id| doc.styles.iter().find(|s| s.id() == Some(id)))
            .is_some_and(|s| s.attr("box").is_some());
        if e.attr("box").is_none() && !styled {
            if let Some(attr) = ["boxPadding", "boxRadius", "boxFit"]
                .into_iter()
                .find(|a| e.attr(a).is_some())
            {
                self.warning(
                    "layout",
                    e.pos,
                    format!("`{attr}` has no effect without a `box` colour"),
                );
            }
        }
        self.keyword(e, "fit", &["shrink"]);
        if e.attr("fit").is_some() && e.attr("width").is_none() {
            self.warning(
                "layout",
                e.pos,
                "`fit` has no effect without a `width` to fit into",
            );
        }
        match e.attr("key") {
            None => {
                if e.text.is_none() {
                    self.warning(
                        "string-key",
                        e.pos,
                        "<text> has neither a `key` nor inline text",
                    );
                }
            }
            Some(key) => {
                let anywhere = doc.strings.iter().any(|t| t.entries.contains_key(key))
                    || doc.shared.contains_key(key);
                // With no default-language table there is nothing to be
                // missing from; `strings` already reports that once.
                let in_default = doc
                    .lang()
                    .and_then(|l| doc.string_table(l))
                    .is_none_or(|t| t.entries.contains_key(key));
                match (anywhere, in_default, e.text.is_some()) {
                    (false, _, false) => self.error(
                        "string-key",
                        e.pos,
                        format!("the key `{key}` is in no <strings> table and there is no inline text"),
                    ),
                    (false, _, true) => self.warning(
                        "string-key",
                        e.pos,
                        format!("the key `{key}` is in no <strings> table; the inline text is always shown"),
                    ),
                    (true, false, false) => self.warning(
                        "string-key",
                        e.pos,
                        format!(
                            "the key `{key}` is missing from the default language and there is \
                             no inline text, so some languages show nothing"
                        ),
                    ),
                    _ => {}
                }
            }
        }
    }

    /// An element inside inline `<svg>`.
    fn svg(&mut self, e: &Element) {
        let name = e.name.as_str();
        if !SVG_ELEMENTS.contains(&name) {
            let why = match name {
                "script" | "foreignObject" => "it is excluded from the SVG subset".to_string(),
                "style" => "CSS stylesheets are not allowed".to_string(),
                "animate" | "animateTransform" | "animateMotion" | "set" => {
                    "SMIL animation is not allowed; use GOLF's <animate attr=…>".to_string()
                }
                "filter" => "use GOLF's `filter` attribute instead".to_string(),
                "text" | "tspan" => "put text in a GOLF <text> element".to_string(),
                _ => format!("the subset allows {}", list(&SVG_ELEMENTS)),
            };
            self.error(
                "svg-subset",
                e.pos,
                format!("<{name}> is not allowed inside <svg>: {why}"),
            );
        }
        match name {
            "linearGradient" | "radialGradient" => self.need(Profile::Vector, "gradients", e.pos),
            "clipPath" => self.need(Profile::Full, "clip paths", e.pos),
            "mask" => self.need(Profile::Full, "masks", e.pos),
            _ => {}
        }
        for (attr, value) in &e.attrs {
            let attr = attr.as_str();
            if attr == "style" {
                self.error(
                    "svg-subset",
                    e.pos,
                    "CSS in a `style` attribute is not allowed inside <svg>",
                );
            } else if attr == "filter" {
                self.error(
                    "svg-subset",
                    e.pos,
                    "SVG filters are not allowed; use GOLF's `filter` on the <svg> element",
                );
            } else if attr == "href" || attr.ends_with(":href") {
                if !value.starts_with('#') {
                    self.error(
                        "svg-subset",
                        e.pos,
                        format!("`{attr}` is `{value}`; external references are not allowed"),
                    );
                }
            } else if value
                .split("url(")
                .skip(1)
                .any(|rest| !rest.trim_start_matches(['\'', '"', ' ']).starts_with('#'))
            {
                self.error(
                    "svg-subset",
                    e.pos,
                    format!(
                        "`{attr}` refers outside the document; external references are not allowed"
                    ),
                );
            }
        }
        for child in &e.children {
            self.svg(child);
        }
    }

    fn profile(&mut self) {
        let Some(declared) = self.doc.profile() else {
            return;
        };
        if let Some(first) = self.doc.defs.first() {
            self.need(Profile::Vector, "`defs`", first.pos);
        }
        let needs = std::mem::take(&mut self.needs);
        for (needed, feature, pos) in needs {
            if needed > declared {
                self.error(
                    "profile",
                    pos,
                    format!(
                        "{feature} needs profile `{needed}`, but the document declares `{declared}`"
                    ),
                );
            }
        }
    }
}
