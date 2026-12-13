//! The spec's example overlay, `examples/workshop-vlog.gol`, as the first
//! end-to-end test of parsing, timing, string tables, variants and checking.

use golf_core::{
    check, parse, Document, ElementKind, FrameRate, Phase, Profile, Rational, ResourceKind,
    Severity, Timeline,
};

const EXAMPLE: &str = include_str!("../../../examples/workshop-vlog.gol");

fn example() -> Document {
    parse(EXAMPLE).expect("the example parses")
}

fn r(n: i128, d: i128) -> Rational {
    Rational::new(n, d).unwrap()
}

/// The presentation time of frame `n` at the example's 24000/1001.
fn frame(n: u64) -> Rational {
    FrameRate::parse("24000/1001").unwrap().frame_time(n)
}

#[test]
fn parses_the_head() {
    let doc = example();
    assert!(
        doc.parse_diagnostics.is_empty(),
        "{:?}",
        doc.parse_diagnostics
    );
    assert_eq!(doc.version(), Some("0.1"));
    assert_eq!(doc.profile(), Some(Profile::Vector));
    assert_eq!(doc.lang(), Some("en"));
    assert_eq!(doc.attr("colourSpace"), Some("rec709"));
    assert_eq!(doc.frame_rate().unwrap().unwrap().to_string(), "24000/1001");
    assert_eq!(
        doc.meta,
        [("title".to_string(), "Workshop vlog, episode 12".to_string())]
    );
    assert_eq!(doc.canvas_size(), Some((1920.0, 1080.0)));
    assert_eq!(doc.regions().len(), 1);
    assert_eq!(doc.regions()[0].id(), Some("lower-band"));
    assert_eq!(doc.fonts.len(), 2);
    assert_eq!(doc.styles.len(), 4);
    assert_eq!(doc.defs.len(), 1);
    assert_eq!(doc.defs[0].kind, ElementKind::Svg);
    assert_eq!(doc.defs[0].children.len(), 2);
    assert_eq!(doc.languages(), ["en", "fil"]);
    assert_eq!(doc.variants.len(), 1);
    assert_eq!(doc.variants[0].ratio(), Some((9, 16)));
    assert_eq!(doc.variants[0].sets.len(), 9);
}

#[test]
fn parses_the_body() {
    let doc = example();
    let ids: Vec<_> = doc.layers.iter().map(|l| l.id().unwrap()).collect();
    assert_eq!(ids, ["title-card", "lower-third", "callout"]);

    let title = doc.element("t-title").unwrap();
    assert_eq!(title.kind, ElementKind::Text);
    assert_eq!(title.text.as_deref(), Some("Rebuilding the carburettor"));
    assert_eq!(title.attr("align"), Some("centre"));
    assert_eq!(title.animations.len(), 2);

    let group = doc.element("lt").unwrap();
    let kinds: Vec<_> = group.children.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [ElementKind::Use, ElementKind::Text, ElementKind::Text]
    );
    assert_eq!(group.animations.len(), 1);
    assert_eq!(group.animations[0].keys.len(), 4);

    let callout = doc.element("callout").unwrap();
    let svg = &callout.children[0];
    assert_eq!(svg.kind, ElementKind::Svg);
    assert_eq!(svg.attr("alt"), Some("Arrow pointing to the float bowl"));
    assert_eq!(
        svg.children.len(),
        2,
        "two paths; the animate is not a child"
    );
    assert_eq!(svg.animations.len(), 1);
}

#[test]
fn resolves_layer_intervals_exactly() {
    let doc = example();
    let timeline = Timeline::build(&doc).unwrap();
    let interval = |id: &str| timeline.entry(id).unwrap().interval;

    // 00:00:01:00 at 23.976 is frame 24, which is 1.001 s, not 1 s.
    assert_eq!(interval("title-card").begin, r(1001, 1000));
    assert_eq!(interval("title-card").end, Some(r(5001, 1000)));
    assert_eq!(interval("title-card").begin, frame(24));

    assert_eq!(interval("lower-third").begin, frame(144));
    assert_eq!(interval("lower-third").end, Some(frame(144) + r(6, 1)));

    assert_eq!(interval("callout").begin, frame(14 * 24));
    assert_eq!(interval("callout").end, Some(frame(18 * 24)));

    // Children without their own times last as long as their parent.
    assert_eq!(interval("t-title"), interval("title-card"));
    assert_eq!(interval("lt"), interval("lower-third"));
}

#[test]
fn visibility_follows_begin_inclusive_end_exclusive() {
    let doc = example();
    let timeline = Timeline::build(&doc).unwrap();
    let visible = |pts: Rational| -> Vec<&str> {
        timeline
            .visible_at(pts)
            .iter()
            .filter_map(|e| e.element.id())
            .collect()
    };

    assert!(visible(Rational::ZERO).is_empty());
    assert!(visible(frame(23)).is_empty());
    assert_eq!(visible(frame(24)), ["title-card", "t-title"]);

    // The title card lasts 4 s from 1.001 s: frame 119 is its last frame.
    assert_eq!(visible(frame(119)), ["title-card", "t-title"]);
    assert!(visible(frame(120)).is_empty());

    assert_eq!(visible(frame(200)), ["lower-third", "lt"]);
    assert_eq!(
        timeline.visible_at(frame(200)).len(),
        5,
        "layer, group, use, two texts"
    );

    // 00:00:18:00 is the callout's end, so that frame no longer shows it.
    assert_eq!(visible(frame(18 * 24 - 1)), ["callout"]);
    assert!(visible(frame(18 * 24)).is_empty());
}

#[test]
fn layers_paint_in_z_order() {
    let mut doc = example();
    // Give the first layer the highest z: it should move to the end.
    doc.layers[0].attrs.insert("z".into(), "99".into());
    let timeline = Timeline::build(&doc).unwrap();
    let layers: Vec<_> = timeline
        .entries()
        .iter()
        .filter(|e| e.depth == 0)
        .map(|e| e.element.id().unwrap())
        .collect();
    assert_eq!(layers, ["lower-third", "callout", "title-card"]);
}

#[test]
fn samples_the_title_fades() {
    let doc = example();
    let timeline = Timeline::build(&doc).unwrap();
    let title = timeline.entry("t-title").unwrap();
    let begin = title.interval.begin;
    let (fade_in, fade_out) = (&title.animations[0], &title.animations[1]);

    assert_eq!(fade_in.attr, "opacity");
    assert_eq!(fade_in.points[0].value.as_deref(), Some("0"));
    assert_eq!(fade_in.points[1].value.as_deref(), Some("1"));
    assert_eq!(fade_in.points[1].time, begin + frame(12));

    // Six frames into a twelve-frame fade is exactly half way; `out` easing
    // puts the eased value past half.
    match fade_in.phase(begin + frame(6)) {
        Phase::Active {
            segment: 0,
            linear,
            eased,
        } => {
            assert_eq!(linear, r(1, 2));
            assert!(eased > 0.5 && eased < 1.0);
        }
        other => panic!("expected an active fade, got {other:?}"),
    }
    assert_eq!(fade_in.phase(begin + frame(12)), Phase::After);

    // The fade-out starts 3.5 s into the layer and has not begun before that.
    assert_eq!(fade_out.points[0].time, begin + r(7, 2));
    assert_eq!(fade_out.phase(begin + r(3, 1)), Phase::Before);
    assert!(matches!(
        fade_out.phase(begin + r(7, 2)),
        Phase::Active { .. }
    ));
}

#[test]
fn samples_the_lower_third_keyframes() {
    let doc = example();
    let timeline = Timeline::build(&doc).unwrap();
    let group = timeline.entry("lt").unwrap();
    let begin = group.interval.begin;
    let slide = &group.animations[0];

    assert_eq!(slide.attr, "transform");
    let values: Vec<_> = slide
        .points
        .iter()
        .map(|p| p.value.as_deref().unwrap())
        .collect();
    assert_eq!(
        values,
        [
            "translate(-1000, 0)",
            "translate(0, 0)",
            "translate(0, 0)",
            "translate(-1000, 0)"
        ]
    );

    assert!(matches!(
        slide.phase(begin),
        Phase::Active { segment: 0, .. }
    ));
    assert!(matches!(
        slide.phase(begin + frame(15)),
        Phase::Active { segment: 1, .. }
    ));
    match slide.phase(begin + r(23, 4)) {
        Phase::Active {
            segment: 2, linear, ..
        } => assert_eq!(linear, r(1, 2)),
        other => panic!("expected the slide-out, got {other:?}"),
    }
    assert_eq!(slide.phase(begin + r(6, 1)), Phase::After);
}

#[test]
fn time_offset_shifts_the_document_against_the_video() {
    let mut doc = example();
    // Authored against a one-hour edit timecode: every time moves up an hour.
    doc.attrs.insert("timeOffset".into(), "01:00:00:00".into());
    doc.layers[0]
        .attrs
        .insert("begin".into(), "01:00:01:00".into());
    let timeline = Timeline::build(&doc).unwrap();
    assert_eq!(timeline.offset(), frame(3600 * 24));
    let ids = |pts| -> Vec<&str> {
        timeline
            .visible_at(pts)
            .iter()
            .filter_map(|e| e.element.id())
            .collect()
    };
    assert!(ids(frame(23)).is_empty());
    assert_eq!(ids(frame(24)), ["title-card", "t-title"]);
}

#[test]
fn string_tables_fall_back_to_the_default_language() {
    let doc = example();
    assert_eq!(
        doc.string("title", "en"),
        Some("Rebuilding the carburettor")
    );
    assert_eq!(doc.string("title", "fil"), Some("Pag-aayos ng carburettor"));
    assert_eq!(doc.string("lt.role", "fil"), Some("Host ng workshop"));
    // The Filipino table omits lt.name, so the English name is used.
    assert_eq!(doc.string("lt.name", "fil"), Some("Alex Rivera"));
    // A regional tag matches its language; an unknown language gets English.
    assert_eq!(
        doc.string("title", "fil-PH"),
        Some("Pag-aayos ng carburettor")
    );
    assert_eq!(doc.string("title", "FIL"), Some("Pag-aayos ng carburettor"));
    assert_eq!(
        doc.string("title", "de"),
        Some("Rebuilding the carburettor")
    );
    assert_eq!(doc.string("no.such.key", "en"), None);

    let title = doc.element("t-title").unwrap();
    assert_eq!(doc.text_of(title, "fil"), Some("Pag-aayos ng carburettor"));
}

#[test]
fn inline_text_is_the_final_fallback() {
    let mut doc = example();
    doc.strings.clear();
    let title = doc.element("t-title").unwrap();
    assert_eq!(
        doc.text_of(title, "fil"),
        Some("Rebuilding the carburettor")
    );
}

#[test]
fn the_vertical_variant_moves_the_region_not_the_layer() {
    let doc = example();
    assert!(doc.variant_for(1080, 1920).is_some());
    assert!(doc.variant_for(1, 1).is_none());

    let vertical = doc.with_variant("9:16").unwrap();
    assert_eq!(vertical.canvas_size(), Some((1080.0, 1920.0)));
    let band = vertical.element("lower-band").unwrap();
    assert_eq!(
        (
            band.attr("x"),
            band.attr("y"),
            band.attr("width"),
            band.attr("height")
        ),
        (Some("60"), Some("1480"), Some("960"), Some("200"))
    );
    let title = vertical.element("t-title").unwrap();
    assert_eq!(
        (title.attr("x"), title.attr("y")),
        (Some("540"), Some("960"))
    );
    assert_eq!(
        vertical.element("callout").unwrap().attr("transform"),
        Some("translate(-640, 500)")
    );
    // The lower third itself is untouched: it follows its region.
    assert_eq!(vertical.element("lower-third"), doc.element("lower-third"));
    // The original document is unchanged.
    assert_eq!(doc.canvas_size(), Some((1920.0, 1080.0)));
    assert!(doc.with_variant("1:1").is_err());
}

#[test]
fn lists_the_fonts_as_resources() {
    let resources = example().resources();
    let fonts: Vec<_> = resources.iter().map(|r| (r.kind, r.src.as_str())).collect();
    assert_eq!(
        fonts,
        [
            (ResourceKind::Font, "fonts/Inter-Regular.woff2"),
            (ResourceKind::Font, "fonts/Inter-Bold.woff2"),
        ]
    );
}

/// The example uses inline SVG, `use` and a `shadow(...)` filter, all of which
/// its declared `vector` profile includes.
#[test]
fn the_example_is_valid() {
    assert_eq!(check(&example()), []);
}

#[test]
fn the_example_is_also_valid_under_the_full_profile() {
    let mut doc = example();
    doc.attrs.insert("profile".into(), "full".into());
    assert_eq!(check(&doc), []);
}

#[test]
fn the_example_breaks_the_core_profile_in_five_places() {
    let mut doc = example();
    doc.attrs.insert("profile".into(), "core".into());
    let findings = check(&doc);
    assert!(
        findings
            .iter()
            .all(|d| d.code == "profile" && d.severity == Severity::Error),
        "{findings:#?}"
    );
    assert_eq!(findings[0].pos.unwrap().line, 11);
    assert_eq!(
        findings[0].message,
        "the `filter` attribute needs profile `vector`, but the document declares `core`"
    );
    let features: Vec<_> = findings
        .iter()
        .map(|d| d.message.split(" needs ").next().unwrap())
        .collect();
    assert_eq!(
        features,
        [
            "the `filter` attribute",
            "inline SVG",
            "`defs`",
            "`use`",
            "inline SVG"
        ]
    );
}

#[test]
fn a_track_is_keyframes_written_compactly() {
    let document = |animation: &str| {
        format!(
            r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core" frameRate="25">
  <head><canvas width="1920" height="1080"/></head>
  <body><layer id="a" begin="1s" dur="10s"><text id="t">Hi{animation}</text></layer></body>
</golf>"#
        )
    };
    let track = parse(&document(
        r#"<track begin="50f" kind="translate-scale-rotate" values="0,0,1,0 10,5,2,45 20,10,3,90"/>"#,
    ))
    .unwrap();
    let keyframes = parse(&document(
        r#"<keyframes attr="transform">
             <k t="50f" value="translate(0, 0) rotate(0) scale(1)"/>
             <k t="51f" value="translate(10, 5) rotate(45) scale(2)"/>
             <k t="52f" value="translate(20, 10) rotate(90) scale(3)"/>
           </keyframes>"#,
    ))
    .unwrap();
    let (track, keyframes) = (
        Timeline::build(&track).unwrap(),
        Timeline::build(&keyframes).unwrap(),
    );
    let (a, b) = (
        &track.entry("t").unwrap().animations[0],
        &keyframes.entry("t").unwrap().animations[0],
    );
    assert_eq!(a.attr, "transform");
    assert_eq!(a.points, b.points);
    // The layer begins at 1s and the track 50 frames into it: 3s.
    assert_eq!(a.points[0].time, r(3, 1));
    assert_eq!(a.points[2].time, r(77, 25));
    assert_eq!(a.phase(r(2, 1)), Phase::Before);
    assert_eq!(a.phase(r(4, 1)), Phase::After);

    // A track's own rate spaces its samples; `begin` stays in document frames.
    let doubled = parse(&document(
        r#"<track begin="50f" rate="50" values="0,0 10,5 20,10"/>"#,
    ))
    .unwrap();
    let doubled = Timeline::build(&doubled).unwrap();
    let points = &doubled.entry("t").unwrap().animations[0].points;
    assert_eq!(points[0].time, r(3, 1));
    assert_eq!(points[1].time, r(151, 50));
    assert_eq!(points[1].value.as_deref(), Some("translate(10, 5)"));
}
