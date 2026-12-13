//! String tables and aspect variants: choosing the text for a language, and
//! applying `<set>` overrides for a language or an aspect ratio.

use std::fmt;

use crate::model::{Attrs, Document, Element, SetOverride, StringTable, Variant};

/// A `<set>` that could not be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverrideError {
    /// No `<variant>` has this aspect.
    NoSuchVariant(String),
    /// A `<set>` is missing `ref`, `attr` or `value`.
    Incomplete,
    /// A `<set ref>` names no element in the document.
    UnknownTarget(String),
}

impl fmt::Display for OverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OverrideError::NoSuchVariant(a) => write!(f, "the document has no variant for {a}"),
            OverrideError::Incomplete => write!(f, "<set> needs `ref`, `attr` and `value`"),
            OverrideError::UnknownTarget(id) => write!(f, "<set ref=\"{id}\"> matches no element"),
        }
    }
}

impl std::error::Error for OverrideError {}

impl Document {
    /// The languages that have a string table, in document order.
    pub fn languages(&self) -> Vec<&str> {
        self.strings
            .iter()
            .filter_map(|t| t.lang.as_deref())
            .collect()
    }

    /// The table for a language. Tries the tag as given, then with subtags
    /// removed from the right (`fil-PH`, then `fil`), ignoring case.
    pub fn string_table(&self, lang: &str) -> Option<&StringTable> {
        let mut tag = lang.trim();
        loop {
            let found = self.strings.iter().find(|t| {
                t.lang
                    .as_deref()
                    .is_some_and(|l| l.eq_ignore_ascii_case(tag))
            });
            if found.is_some() {
                return found;
            }
            tag = &tag[..tag.rfind('-')?];
        }
    }

    /// Looks a key up for a language, falling back to the document's default
    /// language (the root `xml:lang`) when that table lacks the key, and then
    /// to what a live update set for every language.
    pub fn string(&self, key: &str, lang: &str) -> Option<&str> {
        [Some(lang), self.lang()]
            .into_iter()
            .flatten()
            .filter_map(|l| self.string_table(l))
            .find_map(|t| t.entries.get(key))
            .or_else(|| self.shared.get(key))
            .map(String::as_str)
    }

    /// The text a `text` element shows in a language: its keyed string if one
    /// is found, otherwise its inline text.
    pub fn text_of<'a>(&'a self, element: &'a Element, lang: &str) -> Option<&'a str> {
        element
            .attr("key")
            .and_then(|key| self.string(key, lang))
            .or(element.text.as_deref())
    }

    /// The variant written for exactly this aspect ratio, if any. `1920:1080`
    /// matches a variant declared as `16:9`.
    pub fn variant_for(&self, width: u64, height: u64) -> Option<&Variant> {
        self.variants.iter().find(|v| {
            v.ratio().is_some_and(|(w, h)| {
                u128::from(w) * u128::from(height) == u128::from(h) * u128::from(width)
            })
        })
    }

    /// A copy of the document with the overrides of the variant for this
    /// aspect applied. `aspect` is written as in the file, for example `9:16`.
    pub fn with_variant(&self, aspect: &str) -> Result<Document, OverrideError> {
        let variant = crate::model::parse_aspect(aspect)
            .and_then(|(w, h)| self.variant_for(w, h))
            .ok_or_else(|| OverrideError::NoSuchVariant(aspect.to_string()))?;
        let mut doc = self.clone();
        doc.apply(&variant.sets)?;
        Ok(doc)
    }

    /// A copy of the document with the layout overrides of this language's
    /// string table applied. Text lookup is unchanged; use [`Document::text_of`].
    pub fn with_language(&self, lang: &str) -> Result<Document, OverrideError> {
        let mut doc = self.clone();
        if let Some(table) = self.string_table(lang) {
            doc.apply(&table.sets)?;
        }
        Ok(doc)
    }

    fn apply(&mut self, sets: &[SetOverride]) -> Result<(), OverrideError> {
        for set in sets {
            let (Some(target), Some(attr), Some(value)) = (&set.target, &set.attr, &set.value)
            else {
                return Err(OverrideError::Incomplete);
            };
            let attrs = self
                .override_target_mut(target)
                .ok_or_else(|| OverrideError::UnknownTarget(target.clone()))?;
            attrs.insert(attr.clone(), value.clone());
        }
        Ok(())
    }

    /// True when `<set ref>` can address this name: the id of an element or
    /// of an animation, or `canvas` for the canvas itself.
    pub fn has_override_target(&self, target: &str) -> bool {
        self.element(target).is_some()
            || self.animation(target).is_some()
            || (target == "canvas" && self.canvas.is_some())
    }

    pub(crate) fn override_target_mut(&mut self, target: &str) -> Option<&mut Attrs> {
        if self.element(target).is_some() || self.animation(target).is_some() {
            self.attrs_mut(target)
        } else if target == "canvas" {
            self.canvas.as_mut().map(|c| &mut c.attrs)
        } else {
            None
        }
    }
}
