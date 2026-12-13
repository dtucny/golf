//! The timing engine: resolves every interval to exact document time and
//! answers "what is visible at this frame, and how far through is each
//! animation?".
//!
//! Interpolating animated values is left to the renderer. This module reports
//! which animation applies and its eased progress.

use std::borrow::Cow;

use crate::diagnostic::Diagnostic;
use crate::model::{Animation, AnimationKind, Attrs, Document, Element, Pos};
use crate::time::{FrameRate, Rational, TimeValue};

/// A half-open interval `[begin, end)` in document time. `end` is `None` for
/// an interval that never ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub begin: Rational,
    pub end: Option<Rational>,
}

impl Interval {
    /// The spec's evaluation rule: `begin <= t < end`.
    pub fn contains(&self, t: Rational) -> bool {
        self.begin <= t && self.end.is_none_or(|end| t < end)
    }
}

/// An easing curve, as CSS defines it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ease {
    Linear,
    StepStart,
    StepEnd,
    CubicBezier(f64, f64, f64, f64),
}

impl Ease {
    pub fn parse(s: &str) -> Option<Ease> {
        match s.trim() {
            "linear" => Some(Ease::Linear),
            "in" => Some(Ease::CubicBezier(0.42, 0.0, 1.0, 1.0)),
            "out" => Some(Ease::CubicBezier(0.0, 0.0, 0.58, 1.0)),
            "in-out" => Some(Ease::CubicBezier(0.42, 0.0, 0.58, 1.0)),
            "step-start" => Some(Ease::StepStart),
            "step-end" => Some(Ease::StepEnd),
            other => {
                let args = other.strip_prefix("cubic-bezier(")?.strip_suffix(')')?;
                let v: Vec<f64> = args
                    .split(',')
                    .map(|a| a.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
                    .collect::<Option<_>>()?;
                match v.as_slice() {
                    [x1, y1, x2, y2] if (0.0..=1.0).contains(x1) && (0.0..=1.0).contains(x2) => {
                        Some(Ease::CubicBezier(*x1, *y1, *x2, *y2))
                    }
                    _ => None,
                }
            }
        }
    }

    /// Maps linear progress in `0..=1` to eased progress.
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::StepStart => 1.0,
            Ease::StepEnd => {
                if t >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Ease::CubicBezier(x1, y1, x2, y2) => {
                let curve = |a: f64, b: f64, s: f64| {
                    let inv = 1.0 - s;
                    3.0 * inv * inv * s * a + 3.0 * inv * s * s * b + s * s * s
                };
                // x(s) is monotonic for x1, x2 in 0..=1, so bisection finds s.
                let (mut lo, mut hi) = (0.0f64, 1.0f64);
                for _ in 0..60 {
                    let mid = (lo + hi) / 2.0;
                    if curve(x1, x2, mid) < t {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                curve(y1, y2, (lo + hi) / 2.0)
            }
        }
    }
}

/// Reads one time attribute and resolves it to seconds.
pub(crate) fn time_attr(
    attrs: &Attrs,
    name: &str,
    rate: Option<FrameRate>,
    pos: Pos,
) -> Result<Option<Rational>, Diagnostic> {
    let Some(text) = attrs.get(name) else {
        return Ok(None);
    };
    TimeValue::parse(text)
        .and_then(|v| v.resolve(rate))
        .map(Some)
        .map_err(|e| Diagnostic::error("time", pos, format!("`{name}`: {e}")))
}

/// Whether `begin` is `indefinite`: the element is never shown, or the
/// animation never runs, until a live update gives it a time.
pub(crate) fn is_indefinite(attrs: &Attrs) -> bool {
    attrs.get("begin").is_some_and(|b| b.trim() == "indefinite")
}

/// Works out an element's interval inside its parent's.
///
/// `begin` and `end` are relative to the parent's begin; `dur` is relative to
/// the element's own begin. With neither `end` nor `dur`, the element lasts
/// until its parent ends. An element never outlasts its parent.
pub(crate) fn element_interval(
    element: &Element,
    parent: Interval,
    rate: Option<FrameRate>,
) -> Result<Interval, Diagnostic> {
    let pos = element.pos;
    let waiting = is_indefinite(&element.attrs);
    let begin = match waiting {
        true => Rational::ZERO,
        false => time_attr(&element.attrs, "begin", rate, pos)?.unwrap_or(Rational::ZERO),
    };
    let end = time_attr(&element.attrs, "end", rate, pos)?;
    let dur = time_attr(&element.attrs, "dur", rate, pos)?;
    if end.is_some() && dur.is_some() {
        return Err(Diagnostic::error(
            "interval",
            pos,
            format!("<{}> has both `end` and `dur`; give one", element.name),
        ));
    }
    let begin = parent.begin + begin;
    let own_end = match (end, dur) {
        (Some(end), _) => Some(parent.begin + end),
        (_, Some(dur)) => Some(begin + dur),
        _ => None,
    };
    let end = match (own_end, parent.end) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if waiting {
        // Not on the timeline until a live update gives it a `begin`.
        return Ok(Interval {
            begin: parent.begin,
            end: Some(parent.begin),
        });
    }
    let interval = Interval { begin, end };
    if own_end.is_some_and(|e| e <= begin) {
        return Err(Diagnostic::error(
            "interval",
            pos,
            format!("<{}> ends at or before it begins", element.name),
        ));
    }
    Ok(interval)
}

/// One animation with its times resolved to document time.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedAnimation<'a> {
    pub source: &'a Animation,
    /// The animated attribute.
    pub attr: &'a str,
    /// The points the animation passes through, in time order. An `<animate>`
    /// has two: its `from` and its `to`.
    pub points: Vec<Point<'a>>,
    /// How many times the animation plays, from its `repeat` attribute.
    pub repeat: Repeat,
}

/// How many times an animation plays. Each repetition starts where the last
/// one ended, and the final value holds after the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    /// A whole number of plays; `1` is an animation without `repeat`.
    Count(u32),
    /// `repeat="indefinite"`: for as long as the element is active.
    Indefinite,
}

impl Repeat {
    /// Parses a `repeat` attribute: a whole number of at least 1, or
    /// `indefinite`.
    pub fn parse(s: &str) -> Option<Repeat> {
        match s.trim() {
            "indefinite" => Some(Repeat::Indefinite),
            n => n.parse().ok().filter(|n| *n >= 1).map(Repeat::Count),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Point<'a> {
    pub time: Rational,
    /// The attribute's value at this point. `None` for an `<animate>` with no
    /// `from`, which starts from the attribute's own value. Borrowed from the
    /// document, except for a `<track>`, whose values are built from its
    /// samples.
    pub value: Option<Cow<'a, str>>,
    /// The easing of the segment that starts at this point.
    pub ease: Ease,
}

/// Where an animation stands at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Before the first point: the animation has no effect yet.
    Before,
    /// Between `points[segment]` and `points[segment + 1]`.
    Active {
        segment: usize,
        /// Exact linear progress through the segment, from 0 up to but not
        /// including 1.
        linear: Rational,
        /// `linear` after the segment's easing curve.
        eased: f64,
    },
    /// At or after the last point: the attribute holds the final value.
    After,
}

impl<'a> ResolvedAnimation<'a> {
    pub fn phase(&self, t: Rational) -> Phase {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return Phase::Before;
        };
        if t < first.time {
            return Phase::Before;
        }
        let mut t = t;
        if t >= last.time {
            let span = last.time - first.time;
            let played = (t - first.time)
                .checked_div(span)
                .map_or(i128::MAX, Rational::floor);
            let more = match self.repeat {
                Repeat::Indefinite => true,
                Repeat::Count(count) => played < i128::from(count),
            };
            let Some(played) = Rational::new(played, 1).filter(|_| more) else {
                return Phase::After;
            };
            t = t - span * played;
        }
        let segment = self.points.partition_point(|p| p.time <= t) - 1;
        let (a, b) = (&self.points[segment], &self.points[segment + 1]);
        let linear = (t - a.time)
            .checked_div(b.time - a.time)
            .unwrap_or(Rational::ZERO);
        Phase::Active {
            segment,
            linear,
            eased: a.ease.apply(linear.to_f64()),
        }
    }
}

pub(crate) fn resolve_animation<'a>(
    animation: &'a Animation,
    owner_begin: Rational,
    rate: Option<FrameRate>,
) -> Result<ResolvedAnimation<'a>, Diagnostic> {
    let pos = animation.pos;
    let tag = match animation.kind {
        AnimationKind::Animate => "animate",
        AnimationKind::Keyframes => "keyframes",
        AnimationKind::Track => "track",
    };
    let attr = match (animation.kind, animation.attr("attr")) {
        (_, Some(attr)) => attr,
        // A track's kind says what it drives, so it need not.
        (AnimationKind::Track, None) => match animation.attr("kind").and_then(TrackKind::parse) {
            Some(kind) => kind.attr(),
            None => "transform",
        },
        (_, None) => {
            return Err(Diagnostic::error(
                "animation",
                pos,
                format!("<{tag}> needs `attr`"),
            ))
        }
    };
    let ease_of = |text: Option<&str>, pos: Pos| -> Result<Option<Ease>, Diagnostic> {
        text.map(|s| {
            Ease::parse(s)
                .ok_or_else(|| Diagnostic::error("enum", pos, format!("`{s}` is not an easing")))
        })
        .transpose()
    };
    let default_ease = ease_of(animation.attr("ease"), pos)?.unwrap_or(Ease::Linear);

    let points = match animation.kind {
        AnimationKind::Animate => {
            let begin = time_attr(&animation.attrs, "begin", rate, pos)?.unwrap_or(Rational::ZERO);
            let dur = time_attr(&animation.attrs, "dur", rate, pos)?
                .ok_or_else(|| Diagnostic::error("animation", pos, "<animate> needs `dur`"))?;
            if dur == Rational::ZERO {
                return Err(Diagnostic::error(
                    "animation",
                    pos,
                    "<animate> has a `dur` of zero",
                ));
            }
            let to = animation
                .attr("to")
                .ok_or_else(|| Diagnostic::error("animation", pos, "<animate> needs `to`"))?;
            let start = owner_begin + begin;
            vec![
                Point {
                    time: start,
                    value: animation.attr("from").map(Cow::Borrowed),
                    ease: default_ease,
                },
                Point {
                    time: start + dur,
                    value: Some(Cow::Borrowed(to)),
                    ease: default_ease,
                },
            ]
        }
        AnimationKind::Keyframes => {
            if animation.keys.len() < 2 {
                return Err(Diagnostic::error(
                    "animation",
                    pos,
                    "<keyframes> needs at least two <k> points",
                ));
            }
            let mut points: Vec<Point> = Vec::with_capacity(animation.keys.len());
            for key in &animation.keys {
                let t = time_attr(&key.attrs, "t", rate, key.pos)?
                    .ok_or_else(|| Diagnostic::error("animation", key.pos, "<k> needs `t`"))?;
                let value = key
                    .attr("value")
                    .ok_or_else(|| Diagnostic::error("animation", key.pos, "<k> needs `value`"))?;
                let time = owner_begin + t;
                if points.last().is_some_and(|prev| time <= prev.time) {
                    return Err(Diagnostic::error(
                        "animation",
                        key.pos,
                        "<k> points must be in increasing time order",
                    ));
                }
                points.push(Point {
                    time,
                    value: Some(Cow::Borrowed(value)),
                    ease: ease_of(key.attr("ease"), key.pos)?.unwrap_or(default_ease),
                });
            }
            points
        }
        AnimationKind::Track => track_points(animation, attr, owner_begin, rate)?,
    };
    let repeat = match animation.attr("repeat") {
        None => Repeat::Count(1),
        Some(text) => Repeat::parse(text).ok_or_else(|| {
            Diagnostic::error(
                "animation",
                pos,
                format!(
                    "`repeat` is `{text}`; expected a whole number of at least 1, or `indefinite`"
                ),
            )
        })?,
    };
    Ok(ResolvedAnimation {
        repeat,
        source: animation,
        attr,
        points,
    })
}

/// How a `<track>` turns the numbers of one sample into a transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackKind {
    Translate,
    TranslateScaleRotate,
    Matrix,
    CornerPin,
}

impl TrackKind {
    fn parse(s: &str) -> Option<TrackKind> {
        match s.trim() {
            "translate" => Some(TrackKind::Translate),
            "translate-scale-rotate" => Some(TrackKind::TranslateScaleRotate),
            "matrix" => Some(TrackKind::Matrix),
            "corner-pin" => Some(TrackKind::CornerPin),
            _ => None,
        }
    }

    /// How many numbers one sample holds.
    fn numbers(self) -> usize {
        match self {
            TrackKind::Translate => 2,
            TrackKind::TranslateScaleRotate => 4,
            TrackKind::Matrix => 6,
            TrackKind::CornerPin => 8,
        }
    }

    /// The attribute a track of this kind animates.
    fn attr(self) -> &'static str {
        match self {
            TrackKind::CornerPin => "pin",
            _ => "transform",
        }
    }

    /// The value one sample stands for: a transform, or the points of a
    /// pin. The numbers are written as the author wrote them.
    fn value(self, n: &[&str]) -> String {
        match self {
            TrackKind::Translate => format!("translate({}, {})", n[0], n[1]),
            TrackKind::TranslateScaleRotate => {
                format!(
                    "translate({}, {}) rotate({}) scale({})",
                    n[0], n[1], n[3], n[2]
                )
            }
            TrackKind::Matrix => format!("matrix({})", n.join(", ")),
            TrackKind::CornerPin => n.join(" "),
        }
    }
}

/// The points of a `<track>`: one for each sample, a frame apart, with linear
/// easing between them. This is the whole meaning of a track: it is a
/// `<keyframes>` element written compactly.
fn track_points<'a>(
    animation: &'a Animation,
    attr: &str,
    owner_begin: Rational,
    rate: Option<FrameRate>,
) -> Result<Vec<Point<'a>>, Diagnostic> {
    let pos = animation.pos;
    let error = |message: String| Diagnostic::error("animation", pos, message);
    if let Some(ease) = animation.attr("ease") {
        return Err(error(format!(
            "<track> takes no `ease` (found `{ease}`); its samples are joined by straight lines"
        )));
    }
    let kind = match animation.attr("kind") {
        None => TrackKind::Translate,
        Some(text) => TrackKind::parse(text).ok_or_else(|| {
            Diagnostic::error(
                "enum",
                pos,
                format!(
                    "`kind` is `{text}`; expected `translate`, `translate-scale-rotate`, `matrix` or `corner-pin`"
                ),
            )
        })?,
    };
    if attr != kind.attr() {
        return Err(error(format!(
            "this <track> animates `{}` only, not `{attr}`",
            kind.attr()
        )));
    }
    // `begin` counts frames at the document's rate, like every other time;
    // only the spacing of the samples follows the track's own `rate`.
    let begin = time_attr(&animation.attrs, "begin", rate, pos)?.unwrap_or(Rational::ZERO);
    let rate = match animation.attr("rate") {
        Some(text) => FrameRate::parse(text)
            .map_err(|e| Diagnostic::error("time", pos, format!("`rate` is `{text}`: {e}")))?,
        None => rate.ok_or_else(|| {
            error(
                "<track> has one sample for each frame, so it needs `rate` or the document's `frameRate`"
                    .to_string(),
            )
        })?,
    };
    let values = animation
        .attr("values")
        .ok_or_else(|| error("<track> needs `values`".to_string()))?;
    let start = owner_begin + begin;
    let mut points = Vec::new();
    for (index, sample) in values.split_whitespace().enumerate() {
        let numbers: Vec<&str> = sample.split(',').collect();
        let well_formed = numbers.len() == kind.numbers()
            && numbers
                .iter()
                .all(|n| n.parse::<f64>().is_ok_and(f64::is_finite));
        if !well_formed {
            return Err(error(format!(
                "sample {} of <track> is `{sample}`; expected {} numbers separated by commas",
                index + 1,
                kind.numbers()
            )));
        }
        points.push(Point {
            time: start + rate.frame_time(index as u64),
            value: Some(Cow::Owned(kind.value(&numbers))),
            ease: Ease::Linear,
        });
    }
    if points.len() < 2 {
        return Err(error("<track> needs at least two samples".to_string()));
    }
    Ok(points)
}

/// A layer, group or item placed on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<'a> {
    pub element: &'a Element,
    /// Index of the enclosing layer in [`Document::layers`].
    pub layer: usize,
    /// Nesting depth: 0 for a layer, 1 for its children, and so on.
    pub depth: usize,
    /// When the element is visible, in document time.
    pub interval: Interval,
    pub animations: Vec<ResolvedAnimation<'a>>,
}

/// A document with every interval resolved.
#[derive(Clone, Debug)]
pub struct Timeline<'a> {
    frame_rate: Option<FrameRate>,
    offset: Rational,
    /// Paint order: layers by ascending `z` (ties in document order), each
    /// followed by its descendants in document order.
    entries: Vec<Entry<'a>>,
}

impl<'a> Timeline<'a> {
    /// Resolves the document's timing. Fails on the first invalid time value
    /// or interval; [`crate::check`] reports all of them.
    pub fn build(doc: &'a Document) -> Result<Timeline<'a>, Diagnostic> {
        let frame_rate = match doc.frame_rate() {
            Some(Ok(rate)) => Some(rate),
            Some(Err(e)) => return Err(Diagnostic::error("frame-rate", doc.pos, e.to_string())),
            None => None,
        };
        let offset =
            time_attr(&doc.attrs, "timeOffset", frame_rate, doc.pos)?.unwrap_or(Rational::ZERO);

        let mut order: Vec<(i64, usize)> = Vec::with_capacity(doc.layers.len());
        for (index, layer) in doc.layers.iter().enumerate() {
            let z = match layer.attr("z") {
                None => 0,
                Some(z) => z.trim().parse::<i64>().map_err(|_| {
                    Diagnostic::error("number", layer.pos, format!("`z`: `{z}` is not an integer"))
                })?,
            };
            order.push((z, index));
        }
        order.sort();

        let whole = Interval {
            begin: Rational::ZERO,
            end: None,
        };
        let mut entries = Vec::new();
        for (_, index) in order {
            place(
                &doc.layers[index],
                whole,
                index,
                0,
                frame_rate,
                &mut entries,
            )?;
        }
        Ok(Timeline {
            frame_rate,
            offset,
            entries,
        })
    }

    pub fn frame_rate(&self) -> Option<FrameRate> {
        self.frame_rate
    }

    /// The root `timeOffset`: document time is media time plus this.
    pub fn offset(&self) -> Rational {
        self.offset
    }

    /// Every timed element, in paint order.
    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }

    /// The entry for the element with this id.
    pub fn entry(&self, id: &str) -> Option<&Entry<'a>> {
        self.entries.iter().find(|e| e.element.id() == Some(id))
    }

    /// Converts a presentation timestamp, in seconds of media time, to
    /// document time.
    pub fn document_time(&self, pts: Rational) -> Rational {
        pts + self.offset
    }

    /// The presentation timestamp of frame `n` at the declared frame rate.
    pub fn frame_pts(&self, n: u64) -> Option<Rational> {
        self.frame_rate.map(|rate| rate.frame_time(n))
    }

    /// The elements visible on the frame with this presentation timestamp, in
    /// paint order. An element is visible only while all its ancestors are.
    pub fn visible_at(&self, pts: Rational) -> Vec<&Entry<'a>> {
        let t = self.document_time(pts);
        self.entries
            .iter()
            .filter(|e| e.interval.contains(t))
            .collect()
    }
}

fn place<'a>(
    element: &'a Element,
    parent: Interval,
    layer: usize,
    depth: usize,
    rate: Option<FrameRate>,
    out: &mut Vec<Entry<'a>>,
) -> Result<(), Diagnostic> {
    let interval = element_interval(element, parent, rate)?;
    let animations = element
        .animations
        .iter()
        .filter(|a| !is_indefinite(&a.attrs))
        .map(|a| resolve_animation(a, interval.begin, rate))
        .collect::<Result<_, _>>()?;
    out.push(Entry {
        element,
        layer,
        depth,
        interval,
        animations,
    });
    // An element that begins after its parent has ended has an empty interval:
    // it and its children are listed but never visible.
    for child in element.children.iter().filter(|c| c.is_timed()) {
        place(child, interval, layer, depth + 1, rate, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_keywords_match_css() {
        assert_eq!(Ease::parse("linear"), Some(Ease::Linear));
        assert_eq!(
            Ease::parse("out"),
            Some(Ease::CubicBezier(0.0, 0.0, 0.58, 1.0))
        );
        assert_eq!(
            Ease::parse("cubic-bezier(0.2, 0, 0.8, 1.5)"),
            Some(Ease::CubicBezier(0.2, 0.0, 0.8, 1.5))
        );
        for bad in [
            "ease",
            "cubic-bezier(1,2,3)",
            "cubic-bezier(2,0,1,1)",
            "cubic-bezier(a,b,c,d)",
        ] {
            assert_eq!(Ease::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn easing_curves_hit_their_ends_and_bend_the_right_way() {
        for ease in ["linear", "in", "out", "in-out"].map(|s| Ease::parse(s).unwrap()) {
            assert!(ease.apply(0.0).abs() < 1e-9);
            assert!((ease.apply(1.0) - 1.0).abs() < 1e-9);
        }
        assert!(Ease::parse("in").unwrap().apply(0.5) < 0.5);
        assert!(Ease::parse("out").unwrap().apply(0.5) > 0.5);
        assert!((Ease::parse("in-out").unwrap().apply(0.5) - 0.5).abs() < 1e-9);
        assert_eq!(Ease::StepEnd.apply(0.99), 0.0);
        assert_eq!(Ease::StepStart.apply(0.0), 1.0);
    }
}
