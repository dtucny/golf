//! The validator on small documents, one rule at a time.

use golf_core::{check, parse, Diagnostic, Severity};

/// Wraps head and body content in a minimal valid document.
fn doc(root_attrs: &str, head: &str, body: &str) -> String {
    format!(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" {root_attrs}>
  <head><canvas width="1920" height="1080"/>{head}</head>
  <body>{body}</body>
</golf>"#
    )
}

fn findings(root_attrs: &str, head: &str, body: &str) -> Vec<Diagnostic> {
    check(&parse(&doc(root_attrs, head, body)).expect("parses"))
}

/// Asserts there is exactly one finding, with this code, whose message
/// contains `needle`.
#[track_caller]
fn only(found: &[Diagnostic], code: &str, needle: &str) {
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, code, "{found:#?}");
    assert!(found[0].message.contains(needle), "{found:#?}");
}

const CORE: &str = r#"profile="core" frameRate="25""#;

#[test]
fn a_minimal_document_is_valid() {
    let found = findings(
        CORE,
        "",
        r#"<layer begin="0s" dur="2s"><text>Hi</text></layer>"#,
    );
    assert_eq!(found, []);
}

#[test]
fn not_xml_and_not_golf_are_fatal() {
    assert_eq!(parse("<golf").unwrap_err().code, "xml");
    assert_eq!(parse("<svg/>").unwrap_err().code, "root");
    assert_eq!(parse("<golf/>").unwrap_err().code, "namespace");
    assert_eq!(
        parse(r#"<golf xmlns="urn:other"/>"#).unwrap_err().code,
        "namespace"
    );
}

#[test]
fn missing_and_unknown_profiles() {
    only(
        &findings(r#"frameRate="25""#, "", ""),
        "profile",
        "needs `profile`",
    );
    only(
        &findings(r#"profile="pro""#, "", ""),
        "profile",
        "`pro` is not a profile",
    );
}

#[test]
fn profile_violations_name_the_feature_and_both_profiles() {
    let svg = r#"<layer><svg alt="a"><rect width="1" height="1"/></svg></layer>"#;
    only(
        &findings(CORE, "", svg),
        "profile",
        "inline SVG needs profile `vector`, but the document declares `core`",
    );
    assert_eq!(findings(r#"profile="vector""#, "", svg), []);

    let mask =
        r#"<layer><svg alt="a"><mask id="m"><rect width="1" height="1"/></mask></svg></layer>"#;
    only(
        &findings(r#"profile="vector""#, "", mask),
        "profile",
        "masks needs profile `full`",
    );

    let blend = r#"<layer blend="multiply"><text>Hi</text></layer>"#;
    only(
        &findings(CORE, "", blend),
        "profile",
        "the blend mode `multiply`",
    );
    assert_eq!(
        findings(CORE, "", r#"<layer blend="normal"><text>Hi</text></layer>"#),
        []
    );

    only(
        &findings(r#"profile="vector" colourSpace="rec2020-pq""#, "", ""),
        "profile",
        "the HDR colour space `rec2020-pq` needs profile `full`",
    );
}

#[test]
fn american_spelling_is_accepted() {
    let found = findings(
        r#"profile="full" colorSpace="rec2020-hlg""#,
        "",
        r#"<layer anchor="title-safe:center"><text align="center" origin="center">Hi</text></layer>"#,
    );
    assert_eq!(found, []);
    let parsed = parse(&doc(r#"profile="core" colorSpace="rec709""#, "", "")).unwrap();
    assert_eq!(parsed.attr("colourSpace"), Some("rec709"));
}

#[test]
fn time_values_are_checked() {
    only(
        &findings(CORE, "", r#"<layer begin="soon"><text>Hi</text></layer>"#),
        "time",
        "`begin`: `soon` is not a time value",
    );
    only(
        &findings(
            r#"profile="core""#,
            "",
            r#"<layer begin="12f"><text>Hi</text></layer>"#,
        ),
        "time",
        "need a `frameRate`",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer begin="00:00:01:25"><text>Hi</text></layer>"#,
        ),
        "time",
        "timecode frames is 25, but must be below 25",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer begin="1s" end="3s" dur="2s"><text>Hi</text></layer>"#,
        ),
        "interval",
        "both `end` and `dur`",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer begin="3s" end="1s"><text>Hi</text></layer>"#,
        ),
        "interval",
        "ends at or before it begins",
    );
}

#[test]
fn a_bad_frame_rate_is_reported_once() {
    let found = findings(
        r#"profile="core" frameRate="23.976""#,
        "",
        r#"<layer begin="12f"><text>Hi<animate attr="opacity" to="1" dur="6f"/></text></layer>"#,
    );
    only(&found, "frame-rate", "`23.976` is not a frame rate");
}

#[test]
fn animations_are_checked() {
    let layer = |inner: &str| format!(r#"<layer><text>Hi{inner}</text></layer>"#);
    only(
        &findings(CORE, "", &layer(r#"<animate attr="opacity" to="1"/>"#)),
        "animation",
        "needs `dur`",
    );
    only(
        &findings(
            CORE,
            "",
            &layer(r#"<animate attr="opacity" to="1" dur="1s" ease="bouncy"/>"#),
        ),
        "enum",
        "`bouncy` is not an easing",
    );
    only(
        &findings(
            CORE,
            "",
            &layer(r#"<keyframes attr="x"><k t="0s" value="0"/></keyframes>"#),
        ),
        "animation",
        "at least two",
    );
    only(
        &findings(
            CORE,
            "",
            &layer(r#"<keyframes attr="x"><k t="2s" value="0"/><k t="1s" value="9"/></keyframes>"#),
        ),
        "animation",
        "increasing time order",
    );
}

#[test]
fn references_must_resolve() {
    only(
        &findings(CORE, "", r#"<layer><text style="big">Hi</text></layer>"#),
        "ref",
        "no <style> has that id",
    );
    only(
        &findings(CORE, r#"<style id="big" font="inter"/>"#, ""),
        "ref",
        "no <font> has that id",
    );
    only(
        &findings(
            r#"profile="vector""#,
            "",
            r##"<layer><use href="#bar"/></layer>"##,
        ),
        "ref",
        "<defs> has nothing with that id",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer anchor="nowhere:top"><text>Hi</text></layer>"#,
        ),
        "ref",
        "the region `nowhere`",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer anchor="title-safe:middle"><text>Hi</text></layer>"#,
        ),
        "enum",
        "`anchor` point is `middle`",
    );
    only(
        &findings(
            CORE,
            r#"<variant aspect="9:16"><set ref="ghost" attr="x" value="1"/></variant>"#,
            "",
        ),
        "ref",
        "matches no element",
    );
}

#[test]
fn duplicate_ids_are_errors() {
    let found = findings(CORE, "", r#"<layer id="a"><text id="a">Hi</text></layer>"#);
    only(&found, "id", "the id `a` is already used");
}

#[test]
fn string_keys_are_checked() {
    only(
        &findings(CORE, "", r#"<layer><text key="title"/></layer>"#),
        "string-key",
        "in no <strings> table and there is no inline text",
    );
    let found = findings(
        CORE,
        "",
        r#"<layer><text key="title">Fallback</text></layer>"#,
    );
    only(&found, "string-key", "the inline text is always shown");
    assert_eq!(found[0].severity, Severity::Warning);

    let table = r#"<strings xml:lang="en"><s key="title">Title</s></strings>"#;
    let keyed = r#"<layer><text key="title"/></layer>"#;
    assert_eq!(
        findings(r#"profile="core" xml:lang="en""#, table, keyed),
        []
    );
    only(
        &findings(CORE, table, keyed),
        "string-table",
        "no default language",
    );
}

#[test]
fn the_svg_subset_is_enforced() {
    let svg = |inner: &str| format!(r#"<layer><svg alt="a">{inner}</svg></layer>"#);
    let vector = r#"profile="vector""#;
    only(
        &findings(vector, "", &svg("<script/>")),
        "svg-subset",
        "<script> is not allowed",
    );
    only(
        &findings(
            vector,
            "",
            &svg(r#"<rect><animate attributeName="x" to="1"/></rect>"#),
        ),
        "svg-subset",
        "SMIL animation is not allowed",
    );
    only(
        &findings(
            vector,
            "",
            &svg(r#"<rect fill="url(http://example.com/a.svg#g)"/>"#),
        ),
        "svg-subset",
        "external references",
    );
    only(
        &findings(vector, "", &svg(r#"<rect style="fill:red"/>"#)),
        "svg-subset",
        "CSS in a `style` attribute",
    );
    let gradient =
        r##"<linearGradient id="g"><stop offset="0"/></linearGradient><rect fill="url(#g)"/>"##;
    assert_eq!(findings(vector, "", &svg(gradient)), []);
}

#[test]
fn meaningful_graphics_should_have_alt_text() {
    let found = findings(CORE, "", r#"<layer><image src="logo.png"/></layer>"#);
    only(&found, "alt", "<image> has no `alt`");
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        findings(
            CORE,
            "",
            r#"<layer><image src="logo.png" role="decoration"/></layer>"#
        ),
        []
    );
}

#[test]
fn unknown_and_misplaced_elements_are_reported() {
    only(
        &findings(CORE, "", r#"<layer><video src="a.mp4"/></layer>"#),
        "structure",
        "<video> is not allowed inside <layer>",
    );
    only(
        &findings(CORE, "<layer/>", ""),
        "structure",
        "<layer> is not allowed inside <head>",
    );
    only(
        &findings(
            CORE,
            "",
            r#"<layer><text>Hi<text>Nested</text></text></layer>"#,
        ),
        "structure",
        "<text> is not allowed inside <text>",
    );
}

#[test]
fn findings_carry_a_line_and_column() {
    let found = findings(CORE, "", "\n<layer begin=\"soon\"><text>Hi</text></layer>");
    assert_eq!(found[0].pos.map(|p| (p.line, p.col)), Some((4, 1)));
    assert_eq!(found[0].to_string().split(": ").next(), Some("4:1"));
}

#[test]
fn repeat_plays_an_animation_again() {
    use golf_core::{Phase, Rational, Timeline};
    let doc = golf_core::parse(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/></head>
  <body><layer begin="1s" dur="20s"><text id="t">Hi
    <animate attr="opacity" from="0" to="1" dur="2s" repeat="3"/>
    <animate attr="x" from="0" to="1" dur="2s" repeat="indefinite"/>
  </text></layer></body>
</golf>"#,
    )
    .unwrap();
    assert!(golf_core::check(&doc).iter().all(|d| !d.is_error()));
    let timeline = Timeline::build(&doc).unwrap();
    let entry = timeline
        .entries()
        .iter()
        .find(|e| e.element.id() == Some("t"))
        .unwrap();
    let linear = |index: usize, seconds: i64| match entry.animations[index]
        .phase(Rational::from_int(seconds))
    {
        Phase::Active { linear, .. } => Some(linear.to_f64()),
        Phase::After => None,
        Phase::Before => panic!("already begun"),
    };
    // Begins at 1 s; plays over 1-3, 3-5 and 5-7 s, then holds.
    assert_eq!(linear(0, 2), Some(0.5));
    assert_eq!(linear(0, 3), Some(0.0));
    assert_eq!(linear(0, 6), Some(0.5));
    assert_eq!(linear(0, 7), None);
    assert_eq!(linear(1, 18), Some(0.5));

    let bad = golf_core::parse(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/></head>
  <body><layer begin="0s" dur="2s"><text>Hi
    <animate attr="opacity" from="0" to="1" dur="1s" repeat="0"/>
  </text></layer></body>
</golf>"#,
    )
    .unwrap();
    assert!(golf_core::check(&bad).iter().any(|d| d.is_error()));
}

#[test]
fn an_anchor_offset_is_two_numbers() {
    let doc = |anchor: &str| {
        golf_core::parse(&format!(
            r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/></head>
  <body><layer begin="0s" dur="2s" anchor="{anchor}"><text>Hi</text></layer></body>
</golf>"#
        ))
        .unwrap()
    };
    let errors = |anchor: &str| {
        golf_core::check(&doc(anchor))
            .iter()
            .filter(|d| d.is_error())
            .count()
    };
    assert_eq!(errors("title-safe:top-left"), 0);
    assert_eq!(errors("title-safe:top-left 40 -10"), 0);
    assert_eq!(errors("title-safe:top-left 40,-10"), 0);
    assert_eq!(errors("title-safe:top-left 40"), 1);
    assert_eq!(errors("title-safe:top-left left 10"), 1);
}

#[test]
fn tracks_are_checked() {
    let layer = |inner: &str| format!(r#"<layer><text>Hi{inner}</text></layer>"#);
    let track = |attrs: &str| findings(CORE, "", &layer(&format!("<track {attrs}/>")));
    assert_eq!(track(r#"values="0,0 1,1""#), []);
    assert_eq!(
        track(
            r#"attr="transform" begin="10f" rate="50" kind="matrix" values="1,0,0,1,0,0 1,0,0,1,5,5""#
        ),
        []
    );
    assert_eq!(
        track(r#"kind="translate-scale-rotate" values="0,0,1,0 4,4,1.5,-90""#),
        []
    );
    only(&track(""), "animation", "needs `values`");
    only(
        &track(r#"values="0,0""#),
        "animation",
        "at least two samples",
    );
    only(
        &track(r#"values="0,0 1,1,1""#),
        "animation",
        "sample 2 of <track> is `1,1,1`; expected 2 numbers",
    );
    only(
        &track(r#"values="0,0 1,x""#),
        "animation",
        "expected 2 numbers",
    );
    only(
        &track(r#"kind="perspective" values="0,0 1,1""#),
        "enum",
        "`kind` is `perspective`",
    );
    only(
        &track(r#"attr="opacity" values="0,0 1,1""#),
        "animation",
        "animates `transform` only",
    );
    only(
        &track(r#"ease="out" values="0,0 1,1""#),
        "animation",
        "takes no `ease`",
    );
    only(
        &track(r#"rate="0" values="0,0 1,1""#),
        "time",
        "`rate` is `0`",
    );
    // With no frame rate anywhere, the samples have no times.
    only(
        &findings(
            r#"profile="core""#,
            "",
            &layer(r#"<track values="0,0 1,1"/>"#),
        ),
        "animation",
        "needs `rate` or the document's `frameRate`",
    );
    only(
        &findings(
            CORE,
            "",
            &layer(r#"<track values="0,0 1,1"><k t="0s" value="0"/></track>"#),
        ),
        "structure",
        "<k> is not allowed inside <track>",
    );
}

#[test]
fn filters_never_need_a_profile_but_warn_of_their_fallback() {
    let text = |filter: &str| format!(r##"<layer><text filter="{filter}">Hi</text></layer>"##);
    // On a 1080-unit canvas a `core` player draws a shadow blur up to 12.
    for fine in [
        "shadow(0, 4, 0, #000000)",
        "shadow(0, 4, 12, #00000099)",
        "outline(3, #000000)",
        "outline(3, #000000) shadow(0, 4, 12, rgb(0, 0, 0))",
        "none",
    ] {
        assert_eq!(findings(CORE, "", &text(fine)), [], "{fine}");
    }
    let found = findings(
        CORE,
        "",
        &text("outline(3, #000000) shadow(0, 4, 30, #000000)"),
    );
    only(
        &found,
        "filter-fallback",
        "a `shadow` with a blur of 30 is more than a `core` player must draw; \
         such a player draws it with a blur of 12",
    );
    assert_eq!(found[0].severity, Severity::Warning);
    only(
        &findings(CORE, "", &text("blur(8)")),
        "filter-fallback",
        "`blur(8)` is more than a `core` player must draw; such a player draws the item without it",
    );
    for profile in ["vector", "full"] {
        let root = format!(r#"profile="{profile}""#);
        assert_eq!(
            findings(&root, "", &text("shadow(0, 4, 30, #000000) blur(8)")),
            []
        );
    }

    only(
        &findings(CORE, "", &text("glow(3)")),
        "filter",
        "`glow` is not a filter",
    );
    only(
        &findings(CORE, "", &text("shadow(0, 4, #000000)")),
        "filter",
        "too few arguments",
    );

    // An animated filter counts at every value it takes.
    let animated = r##"<layer><text filter="shadow(0, 4, 2, #000000)">Hi
        <animate attr="filter" to="shadow(0, 4, 40, #000000)" dur="1s"/></text></layer>"##;
    only(
        &findings(CORE, "", animated),
        "filter-fallback",
        "a blur of 40",
    );
}

#[test]
fn a_backdrop_warns_below_the_full_profile() {
    let plate = r##"<layer><image src="a.png" alt="a" filter="backdrop(20, #1E293B99)"/></layer>"##;
    for profile in ["core", "vector"] {
        let root = format!(r#"profile="{profile}""#);
        let found = findings(&root, "", plate);
        only(
            &found,
            "filter-fallback",
            "a `backdrop` with a blur of 20 is more than a",
        );
        assert!(
            found[0]
                .message
                .ends_with("draws the colour and leaves what is under it sharp"),
            "{found:#?}"
        );
    }
    assert_eq!(findings(r#"profile="full""#, "", plate), []);
    // With no blur it is a colour in a shape, which every player draws.
    let flat = r##"<layer><image src="a.png" alt="a" filter="backdrop(0, #1E293B99)"/></layer>"##;
    assert_eq!(findings(CORE, "", flat), []);
}

#[test]
fn the_box_behind_text_is_checked() {
    let text = |attrs: &str| format!(r##"<layer><text {attrs}>Hi</text></layer>"##);
    for fine in [
        r##"box="#000000CC""##,
        r##"box="#000000CC" boxPadding="8" boxRadius="6" boxFit="lines""##,
        r##"box="#000000CC" boxPadding="4 12" boxFit="block""##,
    ] {
        assert_eq!(findings(CORE, "", &text(fine)), [], "{fine}");
    }
    only(
        &findings(CORE, "", &text(r##"box="#000" boxFit="words""##)),
        "enum",
        "`boxFit` is `words`",
    );
    only(
        &findings(CORE, "", &text(r##"box="#000" boxPadding="1 2 3""##)),
        "number",
        "`boxPadding` is `1 2 3`",
    );
    only(
        &findings(CORE, "", &text(r##"box="#000" boxRadius="-2""##)),
        "number",
        "`boxRadius` is `-2`",
    );
    only(
        &findings(CORE, "", &text(r#"boxPadding="8""#)),
        "layout",
        "`boxPadding` has no effect without a `box` colour",
    );
    // The colour may come from the style.
    let styled = findings(
        CORE,
        r##"<style id="caption" box="#000000CC"/>"##,
        r#"<layer><text style="caption" boxPadding="8">Hi</text></layer>"#,
    );
    assert_eq!(styled, []);
    only(
        &findings(CORE, r#"<style id="caption" boxFit="word"/>"#, &text("")),
        "enum",
        "`boxFit` is `word`",
    );
}

#[test]
fn links_are_checked() {
    let body = |attrs: &str| {
        format!(
            r##"<layer id="intro" begin="0s" dur="2s"><text {attrs}>Hi</text></layer>
               <layer id="part-2" begin="2s" dur="2s"><group id="inner"><text>There</text></group></layer>"##
        )
    };
    for fine in [
        r##"link="https://example.org/watch?v=1""##,
        r##"link="#t=90s""##,
        r##"link="#t=00:01:30:00""##,
        r##"link="#part-2""##,
        r##"link="#inner""##,
        r##"link="#intro""##,
    ] {
        assert_eq!(findings(CORE, "", &body(fine)), [], "{fine}");
    }
    only(
        &findings(CORE, "", &body(r##"link="javascript:alert(1)""##)),
        "link",
        "expected a web address starting `https://` or `http://`",
    );
    only(
        &findings(CORE, "", &body(r##"link="#part-3""##)),
        "link",
        "no layer, group or item has the id `part-3`",
    );
    only(
        &findings(CORE, "", &body(r##"link="#t=later""##)),
        "link",
        "`later` is not a time",
    );
    // A style is not on the timeline, so it cannot be a target.
    only(
        &findings(
            CORE,
            r##"<style id="look" size="10"/>"##,
            &body(r##"link="#look""##),
        ),
        "link",
        "no layer, group or item has the id `look`",
    );
    // A frame count needs the document's frame rate.
    only(
        &findings(r##"profile="core""##, "", &body(r##"link="#t=90f""##)),
        "link",
        "`link` is `#t=90f`",
    );
    only(
        &findings(CORE, r##"<style id="look" link="#intro"/>"##, &body("")),
        "link",
        "`link` on a <style> has no effect",
    );
    let animated = r##"<layer><text link="#t=1s">Hi<animate attr="link" to="#t=2s" dur="1s"/></text></layer>"##;
    only(&findings(CORE, "", animated), "link", "cannot be animated");
}

#[test]
fn hover_styles_are_checked() {
    let head = r##"<style id="hot" fill="#FF0000"/><style id="button" hoverStyle="hot"/>"##;
    for fine in [
        r##"<layer><text link="#t=1s" hoverStyle="hot">Hi</text></layer>"##,
        r##"<layer><group link="#t=1s"><text hoverStyle="hot">Hi</text></group></layer>"##,
        r##"<layer link="#t=1s"><group><text hoverStyle="hot">Hi</text></group></layer>"##,
        r##"<layer><text link="#t=1s" style="button">Hi</text></layer>"##,
    ] {
        assert_eq!(findings(CORE, head, fine), [], "{fine}");
    }
    only(
        &findings(
            CORE,
            head,
            r##"<layer><text link="#t=1s" hoverStyle="warm">Hi</text></layer>"##,
        ),
        "ref",
        "`hoverStyle` is `warm`, but no <style> has that id",
    );
    only(
        &findings(
            CORE,
            r##"<style id="button" hoverStyle="warm"/>"##,
            r##"<layer><text link="#t=1s" style="button">Hi</text></layer>"##,
        ),
        "ref",
        "`hoverStyle` is `warm`",
    );
    // Without a link there is nothing to point at.
    only(
        &findings(
            CORE,
            head,
            r##"<layer><group link="#t=1s"><text>Hi</text></group><text hoverStyle="hot">There</text></layer>"##,
        ),
        "link",
        "`hoverStyle` has no effect",
    );
    let animated = r##"<layer><text link="#t=1s" hoverStyle="hot">Hi<animate attr="hoverStyle" to="button" dur="1s"/></text></layer>"##;
    only(
        &findings(CORE, head, animated),
        "link",
        "cannot be animated",
    );
}

#[test]
fn corner_pins_are_checked() {
    const FULL: &str = r#"profile="full" frameRate="25""#;
    let item =
        |attrs: &str, inner: &str| format!(r#"<layer><text {attrs}>Hi{inner}</text></layer>"#);
    for (attrs, inner) in [
        (r#"pin="0 0 10 0 10 5 0 5""#, ""),
        (r#"pin="0,0 10,0 10,5 0,5" pinBox="0 0 100 50""#, ""),
        // Seen from behind.
        (r#"pin="10 0 0 0 0 5 10 5""#, ""),
        (
            "",
            r#"<animate attr="pin" from="0 0 10 0 10 5 0 5" to="0 0 20 0 20 9 0 5" dur="1s"/>"#,
        ),
        (
            "",
            r#"<track kind="corner-pin" values="0,0,10,0,10,5,0,5 0,0,20,0,20,9,0,5"/>"#,
        ),
        (
            "",
            r#"<track attr="pin" kind="corner-pin" values="0,0,10,0,10,5,0,5 0,0,20,0,20,9,0,5"/>"#,
        ),
    ] {
        assert_eq!(
            findings(FULL, "", &item(attrs, inner)),
            [],
            "{attrs} {inner}"
        );
    }
    // A pin needs the full profile, however it is written.
    only(
        &findings(CORE, "", &item(r#"pin="0 0 10 0 10 5 0 5""#, "")),
        "profile",
        "a corner pin needs profile `full`",
    );
    only(
        &findings(
            CORE,
            "",
            &item(
                "",
                r#"<track kind="corner-pin" values="0,0,10,0,10,5,0,5 0,0,20,0,20,9,0,5"/>"#,
            ),
        ),
        "profile",
        "a corner pin needs profile `full`",
    );
    only(
        &findings(FULL, "", &item(r#"pin="0 0 10 0 10 5 0""#, "")),
        "number",
        "expected eight numbers",
    );
    only(
        &findings(FULL, "", &item(r#"pin="0 0 10 0 0 5 10 5""#, "")),
        "layout",
        "not those of a convex shape",
    );
    only(
        &findings(
            FULL,
            "",
            &item(
                "",
                r#"<animate attr="pin" to="0 0 10 0 10 five 0 5" dur="1s"/>"#,
            ),
        ),
        "number",
        "expected eight numbers",
    );
    only(
        &findings(
            FULL,
            "",
            &item(r#"pin="0 0 10 0 10 5 0 5" pinBox="0 0 0 5""#, ""),
        ),
        "number",
        "`pinBox` is `0 0 0 5`",
    );
    only(
        &findings(FULL, "", &item(r#"pinBox="0 0 10 5""#, "")),
        "layout",
        "`pinBox` has no effect without `pin`",
    );
    only(
        &findings(
            FULL,
            "",
            &item(r#"pin="0 0 10 0 10 5 0 5" transform="scale(2)""#, ""),
        ),
        "layout",
        "`transform` has no effect on an element with `pin`",
    );
    // A track of each kind animates its own attribute and no other.
    only(
        &findings(
            FULL,
            "",
            &item(
                "",
                r#"<track attr="transform" kind="corner-pin" values="0,0,10,0,10,5,0,5 0,0,20,0,20,9,0,5"/>"#,
            ),
        ),
        "animation",
        "animates `pin` only, not `transform`",
    );
    only(
        &findings(
            FULL,
            "",
            &item(
                "",
                r#"<track kind="corner-pin" values="0,0,10,0,10,5,0 0,0,20,0,20,9,0,5"/>"#,
            ),
        ),
        "animation",
        "expected 8 numbers",
    );
}
