//! The `link` attribute: where following an item takes the viewer.

use crate::model::{Document, Element, ElementKind};
use crate::time::{Rational, TimeValue};
use crate::timing::Timeline;

/// What a `link` points at.
#[derive(Clone, Debug, PartialEq)]
pub enum Link<'a> {
    /// A web address: `https://…` or `http://…`.
    Web(&'a str),
    /// `#t=TIME`: a time in the document, in any of the four time forms.
    Time(TimeValue),
    /// `#id`: the moment the element with that id begins.
    Element(&'a str),
}

impl<'a> Link<'a> {
    /// Parses a `link` attribute. The error says what is wrong, for a
    /// diagnostic.
    pub fn parse(text: &'a str) -> Result<Link<'a>, String> {
        let text = text.trim();
        if let Some(fragment) = text.strip_prefix('#') {
            if let Some(time) = fragment.strip_prefix("t=") {
                return TimeValue::parse(time)
                    .map(Link::Time)
                    .map_err(|e| format!("`{time}` is not a time: {e}"));
            }
            if fragment.is_empty() {
                return Err("`#` names nothing; write `#t=TIME` or `#id`".to_string());
            }
            return Ok(Link::Element(fragment));
        }
        let lower = text.to_ascii_lowercase();
        let rest = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"));
        match rest {
            Some("") => Err("the web address has no host".to_string()),
            Some(_) if text.chars().any(|c| c.is_whitespace() || c.is_control()) => {
                Err("a web address cannot contain white space".to_string())
            }
            Some(_) => Ok(Link::Web(text)),
            None => Err(
                "expected a web address starting `https://` or `http://`, a time as `#t=TIME`, \
                 or an element as `#id`"
                    .to_string(),
            ),
        }
    }
}

impl Document {
    /// The layer, group or item with this id: what a `#id` link may name.
    /// Definitions, styles, fonts and regions are not on the timeline, and
    /// nor is anything inside inline SVG.
    pub fn timed_element(&self, id: &str) -> Option<&Element> {
        fn find<'a>(elements: &'a [Element], id: &str) -> Option<&'a Element> {
            elements.iter().find_map(|e| {
                if e.kind == ElementKind::SvgNode
                    || e.kind == ElementKind::Svg && e.id() != Some(id)
                {
                    None
                } else if e.id() == Some(id) {
                    Some(e)
                } else {
                    find(&e.children, id)
                }
            })
        }
        find(&self.layers, id)
    }
}

impl Timeline<'_> {
    /// The presentation timestamp, in seconds of media time, that a link
    /// seeks to. `None` for a web address, for a time that needs a frame
    /// rate the document does not declare, and for an id that is not on the
    /// timeline.
    pub fn link_pts(&self, link: &Link) -> Option<Rational> {
        let document_time = match link {
            Link::Web(_) => return None,
            Link::Time(time) => time.resolve(self.frame_rate()).ok()?,
            Link::Element(id) => self.entry(id)?.interval.begin,
        };
        // The inverse of `document_time`.
        Some(document_time - (self.document_time(Rational::ZERO)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    #[test]
    fn parses_the_three_kinds() {
        assert_eq!(
            Link::parse(" https://example.org/a?b=c#d "),
            Ok(Link::Web("https://example.org/a?b=c#d"))
        );
        assert_eq!(
            Link::parse("HTTP://example.org"),
            Ok(Link::Web("HTTP://example.org"))
        );
        assert_eq!(
            Link::parse("#t=90s"),
            Ok(Link::Time(TimeValue::parse("90s").unwrap()))
        );
        assert_eq!(
            Link::parse("#t=00:01:30:00"),
            Ok(Link::Time(TimeValue::parse("00:01:30:00").unwrap()))
        );
        assert_eq!(Link::parse("#chapter-2"), Ok(Link::Element("chapter-2")));
    }

    #[test]
    fn rejects_other_schemes_and_malformed_targets() {
        for (text, needle) in [
            ("javascript:alert(1)", "expected a web address"),
            ("mailto:a@example.org", "expected a web address"),
            ("example.org", "expected a web address"),
            ("https://", "no host"),
            ("https://exa mple.org", "white space"),
            ("#", "names nothing"),
            ("#t=soon", "is not a time"),
        ] {
            let error = Link::parse(text).unwrap_err();
            assert!(error.contains(needle), "{text}: {error}");
        }
    }

    #[test]
    fn links_resolve_to_media_time() {
        let doc = parse(
            r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25" timeOffset="10s">
  <head><canvas width="1920" height="1080"/></head>
  <body><layer id="intro" begin="12s" dur="4s"><group id="part" begin="1s"><text id="t">Hi</text></group></layer></body>
</golf>"#,
        )
        .unwrap();
        let timeline = Timeline::build(&doc).unwrap();
        let pts = |text: &str| timeline.link_pts(&Link::parse(text).unwrap());
        // The document runs 10s ahead of the video, so document time 12s is
        // 2s into the video.
        assert_eq!(pts("#intro"), Some(Rational::from_int(2)));
        assert_eq!(pts("#part"), Some(Rational::from_int(3)));
        assert_eq!(pts("#t=15s"), Some(Rational::from_int(5)));
        assert_eq!(pts("#t=375f"), Some(Rational::from_int(5)));
        assert_eq!(pts("#nowhere"), None);
        assert_eq!(pts("https://example.org"), None);
        assert!(doc.timed_element("part").is_some());
        assert!(doc.timed_element("nowhere").is_none());
    }
}
