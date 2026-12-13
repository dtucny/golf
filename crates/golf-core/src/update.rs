//! Live updates: small messages that set strings and attributes of a document
//! that was sent once, each from a time on.

use crate::check::{check, ResourceKind};
use crate::diagnostic::Diagnostic;
use crate::json;
use crate::model::{Document, Element, ElementKind, Pos, SetOverride, StringTable, NAMESPACE};
use crate::parse::set_override;
use crate::time::{FrameRate, Rational, TimeError, TimeValue};
use crate::timing::{element_interval, Interval};
use crate::tree::{self, Format, Node};

/// `<s key>` in an update: the text of one string key from the update's time
/// on.
#[derive(Clone, Debug, PartialEq)]
pub struct StringUpdate {
    pub key: String,
    /// The language whose text this is. `None` sets it for every language.
    pub lang: Option<String>,
    pub text: String,
    pub pos: Pos,
}

/// One `<update>`: what changes, and from when.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    /// `at` as written: the document time the update holds from. An update
    /// without one takes its time from what carries it.
    pub at: Option<String>,
    /// `reset="true"`: everything earlier updates set goes back to what the
    /// document says before this one applies.
    pub reset: bool,
    pub strings: Vec<StringUpdate>,
    pub sets: Vec<SetOverride>,
    pub pos: Pos,
}

/// Reads updates from their text, XML or JSON: one `<update>`, or an
/// `<updates>` element holding any number.
pub fn parse_updates(source: &str) -> Result<Vec<Update>, Diagnostic> {
    let root = match Format::detect(source) {
        Format::Xml => tree::from_xml(source, true)?,
        Format::Json => json::from_json(source)?,
    };
    if root.ns.as_deref() != Some(NAMESPACE) {
        return Err(Diagnostic::error(
            "namespace",
            root.pos,
            format!("the root is not in the GOLF namespace; expected xmlns=\"{NAMESPACE}\""),
        ));
    }
    match root.name.as_str() {
        "update" => Ok(vec![update(&root)?]),
        "updates" => {
            if let Some((name, _)) = root.attrs.first() {
                return Err(Diagnostic::error(
                    "structure",
                    root.pos,
                    format!("<updates> takes no attributes (found `{name}`)"),
                ));
            }
            root.children.iter().map(update).collect()
        }
        name => Err(Diagnostic::error(
            "root",
            root.pos,
            format!("the root element is <{name}>; expected <update> or <updates>"),
        )),
    }
}

fn update(node: &Node) -> Result<Update, Diagnostic> {
    let error = |node: &Node, message: String| Diagnostic::error("structure", node.pos, message);
    if node.name != "update" {
        return Err(error(
            node,
            format!("<{}> is not allowed inside <updates>", node.name),
        ));
    }
    let mut out = Update {
        at: None,
        reset: false,
        strings: Vec::new(),
        sets: Vec::new(),
        pos: node.pos,
    };
    for (name, value) in &node.attrs {
        match name.as_str() {
            "at" => out.at = Some(value.clone()),
            "reset" => {
                out.reset = match value.trim() {
                    "true" => true,
                    "false" => false,
                    other => {
                        return Err(Diagnostic::error(
                            "enum",
                            node.pos,
                            format!("`reset` is `{other}`; expected `true` or `false`"),
                        ))
                    }
                }
            }
            other => return Err(error(node, format!("<update> has no `{other}` attribute"))),
        }
    }
    for child in &node.children {
        match child.name.as_str() {
            "s" => {
                let mut key = None;
                let mut lang = None;
                for (name, value) in &child.attrs {
                    match name.as_str() {
                        "key" => key = Some(value.clone()),
                        "xml:lang" => lang = Some(value.clone()),
                        other => {
                            return Err(error(child, format!("<s> has no `{other}` attribute")))
                        }
                    }
                }
                if let Some(extra) = child.children.first() {
                    return Err(error(
                        extra,
                        format!("<{}> is not allowed inside <s>", extra.name),
                    ));
                }
                out.strings.push(StringUpdate {
                    key: key.ok_or_else(|| error(child, "<s> needs a `key`".to_string()))?,
                    lang,
                    text: child.text.clone(),
                    pos: child.pos,
                });
            }
            "set" => {
                let set = set_override(child);
                if set.target.is_none() || set.attr.is_none() || set.value.is_none() {
                    return Err(error(
                        child,
                        "<set> needs `ref`, `attr` and `value`".to_string(),
                    ));
                }
                out.sets.push(set);
            }
            other => {
                return Err(error(
                    child,
                    format!("<{other}> is not allowed inside <update>"),
                ))
            }
        }
    }
    Ok(out)
}

/// A time as an attribute holds it, in exact seconds.
fn time_text(t: Rational) -> String {
    if t.denom() == 1 {
        format!("{}s", t.numer())
    } else {
        format!("{}/{}s", t.numer(), t.denom())
    }
}

impl Update {
    /// The time the update holds from, when it names one.
    pub fn time(&self, rate: Option<FrameRate>) -> Result<Option<Rational>, Diagnostic> {
        self.at
            .as_deref()
            .map(|text| {
                TimeValue::parse(text)
                    .and_then(|v| v.resolve(rate))
                    .map_err(|e| Diagnostic::error("time", self.pos, format!("`at`: {e}")))
            })
            .transpose()
    }
}

impl Document {
    /// The time an element's `begin` and `end`, or an animation's `begin`,
    /// count from: when what it is inside, or what it animates, begins.
    fn origin(&self, id: &str) -> Result<Option<Rational>, Diagnostic> {
        fn walk(
            e: &Element,
            parent: Interval,
            id: &str,
            rate: Option<FrameRate>,
        ) -> Result<Option<Rational>, Diagnostic> {
            if e.id() == Some(id) {
                return Ok(Some(parent.begin));
            }
            let own = element_interval(e, parent, rate)?;
            if e.animations.iter().any(|a| a.attr("id") == Some(id)) {
                return Ok(Some(own.begin));
            }
            for child in e.children.iter().filter(|c| c.is_timed()) {
                if let Some(found) = walk(child, own, id, rate)? {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        }
        let rate = self.frame_rate().and_then(Result::ok);
        let whole = Interval {
            begin: Rational::ZERO,
            end: None,
        };
        for layer in &self.layers {
            if let Some(found) = walk(layer, whole, id, rate)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Works out what one `<set>` of an update writes, or why it cannot.
    fn live_value(&self, set: &SetOverride, at: Rational) -> Result<String, Diagnostic> {
        let error = |code, message: String| Diagnostic::error(code, set.pos, message);
        let (Some(target), Some(attr), Some(value)) = (&set.target, &set.attr, &set.value) else {
            return Err(error(
                "structure",
                "<set> needs `ref`, `attr` and `value`".to_string(),
            ));
        };
        let element = self.element(target);
        if element.is_none() && self.animation(target).is_none() {
            return Err(error(
                "ref",
                format!("<set ref=\"{target}\"> matches no element"),
            ));
        }
        if let Some(e) = element {
            if matches!(e.kind, ElementKind::Region | ElementKind::Font) {
                return Err(error(
                    "live",
                    format!("an update cannot change <{}>", e.name),
                ));
            }
            if e.kind == ElementKind::Image && attr == "src" {
                let known = self
                    .resources()
                    .iter()
                    .any(|r| r.kind == ResourceKind::Image && r.src == *value);
                if !known {
                    return Err(error(
                        "live",
                        format!(
                            "`{value}` is not an image the document already uses; an update cannot bring in a new one"
                        ),
                    ));
                }
            }
        }
        if attr == "id" {
            return Err(error(
                "structure",
                "<set> cannot change an `id`".to_string(),
            ));
        }
        let Some(rest) = value.trim().strip_prefix("now") else {
            return Ok(value.clone());
        };
        if !matches!(attr.as_str(), "begin" | "end") {
            return Err(error(
                "time",
                format!("`now` is a value for `begin` and `end`, not `{attr}`"),
            ));
        }
        let rate = self.frame_rate().and_then(Result::ok);
        let after = match rest.trim() {
            "" => Rational::ZERO,
            more => more
                .strip_prefix('+')
                .ok_or_else(|| TimeError::Syntax(value.clone()))
                .and_then(TimeValue::parse)
                .and_then(|v| v.resolve(rate))
                .map_err(|e| error("time", format!("`{attr}`: {e}")))?,
        };
        let origin = self.origin(target)?.ok_or_else(|| {
            error(
                "time",
                format!("`{target}` is not on the timeline, so `now` means nothing for it"),
            )
        })?;
        let time = at + after - origin;
        if time < Rational::ZERO {
            return Err(error(
                "time",
                format!("`{target}` is inside something that has not begun yet"),
            ));
        }
        Ok(time_text(time))
    }

    /// Applies an update in place. Either all of it applies or none of it.
    /// The result is not validated; [`Document::updated`] does that.
    fn apply_update(&mut self, update: &Update, at: Rational) -> Result<(), Diagnostic> {
        // Every `now` is read against the document as it was before this
        // update, so the order of the sets does not matter.
        let values = update
            .sets
            .iter()
            .map(|set| self.live_value(set, at))
            .collect::<Result<Vec<_>, _>>()?;
        for (set, value) in update.sets.iter().zip(values) {
            let (Some(target), Some(attr)) = (&set.target, &set.attr) else {
                continue;
            };
            if let Some(attrs) = self.attrs_mut(target) {
                attrs.insert(attr.clone(), value);
            }
        }
        for s in &update.strings {
            match &s.lang {
                None => {
                    for table in &mut self.strings {
                        table.entries.insert(s.key.clone(), s.text.clone());
                    }
                    self.shared.insert(s.key.clone(), s.text.clone());
                }
                Some(lang) => {
                    let found = self.strings.iter().position(|t| {
                        t.lang
                            .as_deref()
                            .is_some_and(|l| l.eq_ignore_ascii_case(lang.trim()))
                    });
                    let index = found.unwrap_or_else(|| {
                        self.strings.push(StringTable {
                            lang: Some(lang.trim().to_string()),
                            entries: Default::default(),
                            sets: Vec::new(),
                            pos: s.pos,
                        });
                        self.strings.len() - 1
                    });
                    self.strings[index]
                        .entries
                        .insert(s.key.clone(), s.text.clone());
                }
            }
        }
        Ok(())
    }

    /// A copy of the document with one live update applied, as it stands from
    /// document time `at` on. Fails, changing nothing, when the update names
    /// something the document lacks, changes what an update may not, or
    /// leaves a document that `check` finds an error in.
    pub fn updated(&self, update: &Update, at: Rational) -> Result<Document, Diagnostic> {
        let mut doc = self.clone();
        doc.apply_update(update, at)?;
        match check(&doc).into_iter().find(Diagnostic::is_error) {
            Some(mut found) => {
                found.message =
                    format!("the update leaves the document invalid: {}", found.message);
                found.pos = Some(update.pos);
                Err(found)
            }
            None => Ok(doc),
        }
    }
}

/// A document and the live updates received for it: what the document is at
/// any time.
#[derive(Clone, Debug)]
pub struct Live {
    template: Document,
    /// In the order they apply: by time, and for one time by arrival.
    updates: Vec<(Rational, Update)>,
    /// For each update, its place in the order they arrived.
    arrived: Vec<u64>,
    /// For each update, the latest arrival among it and those before it.
    newest: Vec<u64>,
}

impl Live {
    /// Starts from a document with no updates yet.
    pub fn new(template: Document) -> Live {
        Live {
            template,
            updates: Vec::new(),
            arrived: Vec::new(),
            newest: Vec::new(),
        }
    }

    /// The document as it was sent.
    pub fn template(&self) -> &Document {
        &self.template
    }

    /// How many updates are held.
    pub fn len(&self) -> usize {
        self.updates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.updates.is_empty()
    }

    /// Takes an update. `now` is the document time it holds from when it
    /// names none itself: the time of the sample that carried it, or of the
    /// frame on screen when a host pushed it. An update that cannot be
    /// applied is refused whole.
    pub fn push(&mut self, update: Update, now: Rational) -> Result<(), Diagnostic> {
        let rate = self.template.frame_rate().and_then(Result::ok);
        let at = update.time(rate)?.unwrap_or(now);
        let index = self.updates.partition_point(|(t, _)| *t <= at);
        let before = self.state(index);
        before.updated(&update, at)?;
        self.updates.insert(index, (at, update));
        self.arrived.insert(index, self.updates.len() as u64);
        let mut latest = 0;
        self.newest = self
            .arrived
            .iter()
            .map(|a| {
                latest = latest.max(*a);
                latest
            })
            .collect();
        Ok(())
    }

    /// Changes whenever [`Live::document_at`] for this time may have.
    pub fn revision(&self, time: Rational) -> (u64, usize) {
        let count = self.updates.partition_point(|(t, _)| *t <= time);
        let newest = count.checked_sub(1).map_or(0, |last| self.newest[last]);
        (newest, count)
    }

    /// The document at a document time: the template with every update up to
    /// then applied, from the last one that resets.
    pub fn document_at(&self, time: Rational) -> Document {
        self.state(self.updates.partition_point(|(t, _)| *t <= time))
    }

    /// The document with the first `count` updates applied.
    fn state(&self, count: usize) -> Document {
        let held = &self.updates[..count];
        let from = held.iter().rposition(|(_, u)| u.reset).unwrap_or(0);
        let mut doc = self.template.clone();
        for (at, update) in &held[from..] {
            // Each was valid when it came. One that no longer applies, because
            // an update for an earlier time arrived after it, is passed over.
            let _ = doc.apply_update(update, *at);
        }
        if held.len() > from && check(&doc).iter().any(Diagnostic::is_error) {
            doc = self.template.clone();
            for (at, update) in &held[from..] {
                if let Ok(next) = doc.updated(update, *at) {
                    doc = next;
                }
            }
        }
        doc
    }
}
