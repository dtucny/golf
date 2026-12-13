//! One small document per feature, checked by pixel.

use std::path::Path;

use golf_core::Rational;
use golf_render::{ColourSpace, Depth, Scene, SceneOptions, Surface};

/// A 100x100 document of the `full` profile with `body` inside one layer.
fn document(root_attrs: &str, layer_attrs: &str, body: &str) -> String {
    format!(
        r#"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="full" {root_attrs}>
  <head><canvas width="100" height="100">
    <region id="box" x="20" y="40" width="60" height="40"/>
  </canvas></head>
  <body><layer begin="0s" {layer_attrs}>{body}</layer></body>
</golf>"#
    )
}

fn scene(source: &str) -> Scene {
    let doc = golf_core::parse(source).unwrap();
    let errors: Vec<_> = golf_core::check(&doc)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.to_string())
        .collect();
    assert_eq!(errors, Vec::<String>::new());
    let options = SceneOptions {
        width: 100,
        height: 100,
        lang: None,
    };
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    Scene::new(&doc, &options, &|src| std::fs::read(examples.join(src))).unwrap()
}

fn render_at(source: &str, time: Rational) -> Surface {
    scene(source).render(time).unwrap()
}

fn render(source: &str) -> Surface {
    render_at(source, Rational::ZERO)
}

fn svg(body: &str) -> String {
    document(
        "",
        "",
        &format!(
            r#"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">{body}</svg>"#
        ),
    )
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn a_linear_gradient_runs_across_the_bounding_box() {
    let s = render(&svg(
        r##"<linearGradient id="g"><stop offset="0" stop-color="#000000"/><stop offset="1" stop-color="#FFFFFF"/></linearGradient>
            <rect x="10" y="10" width="80" height="80" fill="url(#g)"/>"##,
    ));
    let (left, middle, right) = (s.pixel(11, 50)[0], s.pixel(50, 50)[0], s.pixel(88, 50)[0]);
    assert!(left < 0.01 && right > 0.9, "{left} {right}");
    // Stops are interpolated as encoded values: halfway is #808080, not
    // half the light.
    assert!(close(middle, golf_render::srgb_to_linear(0.5)), "{middle}");
    assert_eq!(s.pixel(50, 5)[3], 0.0);
}

#[test]
fn gradients_inherit_stops_and_take_user_space_units() {
    let s = render(&svg(
        r##"<linearGradient id="base"><stop offset="0" stop-color="#FF0000"/><stop offset="1" stop-color="#0000FF"/></linearGradient>
            <linearGradient id="g" href="#base" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="0" y2="100"/>
            <rect x="0" y="0" width="100" height="100" fill="url(#g)"/>"##,
    ));
    let (top, bottom) = (s.pixel(50, 2), s.pixel(50, 97));
    assert!(top[0] > 0.9 && top[2] < 0.01, "{top:?}");
    assert!(bottom[2] > 0.9 && bottom[0] < 0.01, "{bottom:?}");
}

#[test]
fn a_radial_gradient_fades_from_its_centre() {
    let s = render(&svg(
        r##"<radialGradient id="g"><stop offset="0" stop-color="#FFFFFF"/><stop offset="1" stop-color="#FFFFFF" stop-opacity="0"/></radialGradient>
            <rect x="0" y="0" width="100" height="100" fill="url(#g)"/>"##,
    ));
    assert!(s.pixel(50, 50)[3] > 0.95);
    assert!(close(s.pixel(75, 50)[3], 0.5), "{}", s.pixel(75, 50)[3]);
    assert!(s.pixel(2, 50)[3] < 0.05);
}

#[test]
fn a_clip_path_keeps_only_what_is_inside() {
    let s = render(&svg(
        r##"<clipPath id="c"><circle cx="50" cy="50" r="30.5"/></clipPath>
            <g clip-path="url(#c)"><rect x="0" y="0" width="100" height="100" fill="#00FF00"/></g>"##,
    ));
    assert_eq!(s.pixel(50, 50), [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(s.pixel(5, 5)[3], 0.0);
    assert_eq!(s.pixel(50, 15)[3], 0.0);
    // The edge is anti-aliased.
    let edge = s.pixel(80, 50)[3];
    assert!(edge > 0.05 && edge < 0.95, "{edge}");
}

#[test]
fn a_mask_scales_by_luminance() {
    let s = render(&svg(
        r##"<mask id="m"><rect x="0" y="0" width="50" height="100" fill="#FFFFFF"/><rect x="50" y="0" width="50" height="100" fill="#808080"/></mask>
            <rect x="10" y="10" width="80" height="80" fill="#FF0000" mask="url(#m)"/>"##,
    ));
    assert!(close(s.pixel(30, 50)[3], 1.0));
    assert!(close(s.pixel(70, 50)[3], 0.5), "{}", s.pixel(70, 50)[3]);
    assert_eq!(s.pixel(5, 50)[3], 0.0);
}

#[test]
fn dashes_leave_gaps_in_a_stroke() {
    let s = render(&svg(
        r##"<path d="M0 50 H100" stroke="#FFFFFF" stroke-width="10" stroke-dasharray="20" fill="none"/>"##,
    ));
    assert!(s.pixel(10, 50)[3] > 0.99);
    assert_eq!(s.pixel(30, 50)[3], 0.0);
    assert!(s.pixel(50, 50)[3] > 0.99);
}

#[test]
fn an_image_fills_its_rectangle() {
    let s = render(&document(
        "",
        "",
        r#"<image src="images/badge.png" x="20" y="30" width="40" alt="A badge"/>"#,
    ));
    let b = s.dirty().unwrap();
    // The height follows from the square picture.
    assert!(
        b.x0 >= 18 && b.x1 <= 62 && b.y0 >= 28 && b.y1 <= 72,
        "{b:?}"
    );
    // The centre of the badge is its white star; its corners are clear.
    let centre = s.pixel(40, 50);
    assert!(
        centre[3] > 0.99 && centre[0] > 0.9 && centre[2] > 0.9,
        "{centre:?}"
    );
    assert!(s.pixel(21, 31)[3] < 0.05);

    let jpeg = render(&document(
        "",
        "",
        r#"<image src="images/backdrop.jpg" x="0" y="0" width="100" height="100" alt="Colours"/>"#,
    ));
    assert!(jpeg.pixel(50, 50)[3] > 0.99);
}

#[test]
fn blend_modes_see_the_backdrop() {
    let source = document(
        "",
        r#"blend="multiply""#,
        r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">
              <rect x="0" y="0" width="50" height="100" fill="#FF0000"/></svg>"##,
    );
    let scene = scene(&source);
    let space = scene.colour_space();
    let frame = [200u8; 100 * 100 * 3];
    let mut target = Surface::from_rgb(100, 100, &frame, space, Depth::Eight);
    scene.render_onto(Rational::ZERO, &mut target).unwrap();
    let mut out = frame;
    target.write_rgb(&mut out, space, Depth::Eight);
    // Red times grey keeps the red channel and removes the others.
    assert_eq!(out[(50 * 100 + 10) * 3..][..3], [200, 0, 0]);
    assert_eq!(out[(50 * 100 + 90) * 3..][..3], [200, 200, 200]);
}

#[test]
fn an_anchor_takes_an_offset_and_applies_to_items() {
    let shape = r##"<svg id="s" ANCHOR x="0" y="0" width="10" height="10" viewBox="0 0 10 10" role="decoration">
        <rect x="0" y="0" width="10" height="10" fill="#FFFFFF"/></svg>"##;
    let layer = render(&document(
        "",
        r#"anchor="box:top-left 5 -10""#,
        &shape.replace("ANCHOR", ""),
    ));
    // The region's corner is at 20, 40; the offset moves it to 25, 30.
    assert!(layer.pixel(26, 31)[3] > 0.99 && layer.pixel(23, 31)[3] == 0.0);
    assert!(layer.pixel(34, 39)[3] > 0.99 && layer.pixel(36, 41)[3] == 0.0);

    let item = render(&document(
        "",
        "",
        &shape.replace("ANCHOR", r#"anchor="box:bottom-right""#),
    ));
    assert!(item.pixel(85, 85)[3] > 0.99 && item.pixel(75, 75)[3] == 0.0);
}

#[test]
fn origin_centre_pivots_on_the_middle_of_the_item() {
    // A 40x20 bar turned a quarter turn about its centre becomes 20x40.
    let s = render(&document(
        "",
        "",
        r##"<svg x="30" y="40" width="40" height="20" viewBox="0 0 40 20" role="decoration"
                 transform="rotate(90)" origin="centre">
              <rect x="0" y="0" width="40" height="20" fill="#FFFFFF"/></svg>"##,
    ));
    assert!(s.pixel(50, 32)[3] > 0.99, "above the unrotated bar");
    assert!(s.pixel(50, 68)[3] > 0.99);
    assert_eq!(s.pixel(33, 50)[3], 0.0, "left end of the unrotated bar");
}

#[test]
fn repeat_restarts_an_animation() {
    let source = document(
        "",
        "",
        r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">
              <animate attr="opacity" from="0" to="1" dur="2s" repeat="indefinite"/>
              <rect x="0" y="0" width="100" height="100" fill="#FFFFFF"/></svg>"##,
    );
    let alpha = |seconds: i64| render_at(&source, Rational::from_int(seconds)).pixel(50, 50)[3];
    assert!(close(alpha(1), 0.5));
    assert!(close(alpha(7), 0.5));
    assert!(close(alpha(101), 0.5));
}

#[test]
fn hdr_documents_put_white_at_graphics_white() {
    let white = r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">
        <rect x="0" y="0" width="100" height="100" fill="#FFFFFF"/></svg>"##;
    let signal = |attrs: &str| {
        let scene = scene(&document(attrs, "", white));
        let space = scene.colour_space();
        assert!(space.is_hdr());
        let rgba = scene
            .render(Rational::ZERO)
            .unwrap()
            .to_rgba(space, Depth::Sixteen);
        f32::from(u16::from_le_bytes([rgba[0], rgba[1]])) / 65535.0
    };
    assert!(close(signal(r#"colourSpace="rec2020-pq""#), 0.58));
    assert!(close(signal(r#"colourSpace="rec2020-hlg""#), 0.75));
    assert!(signal(r#"colourSpace="rec2020-pq" graphicsWhite="1000""#) > 0.74);
    // SDR output of the same document is plain white.
    let sdr = render(&document("", "", white)).to_rgba(ColourSpace::SRGB, Depth::Eight);
    assert_eq!(sdr[..4], [255, 255, 255, 255]);
}

#[test]
fn the_showcase_example_renders() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let source = std::fs::read_to_string(examples.join("showcase.gol")).unwrap();
    let doc = golf_core::parse(&source).unwrap();
    let options = SceneOptions {
        width: 960,
        height: 540,
        lang: None,
    };
    let scene = Scene::new(&doc, &options, &|src| std::fs::read(examples.join(src))).unwrap();
    let b = scene.render(Rational::ONE).unwrap().dirty().unwrap();
    assert!(b.x1 - b.x0 > 800 && b.y1 - b.y0 > 300, "{b:?}");
}

#[test]
fn a_track_moves_an_item_a_sample_a_frame() {
    let square = |animation: &str| {
        document(
            r#"frameRate="10""#,
            "",
            &format!(
                r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">
                    <rect x="0" y="0" width="20" height="20" fill="#FFFFFF"/>{animation}</svg>"##
            ),
        )
    };
    let tracked = square(r#"<track begin="1s" values="0,0 40,0 40,60 80,60"/>"#);
    let alpha = |tenths: i128, x: u32, y: u32| {
        render_at(&tracked, Rational::new(tenths, 10).unwrap()).pixel(x, y)[3]
    };
    // Before the track begins the square is where it was drawn.
    assert!(close(alpha(5, 10, 10), 1.0));
    // On each frame it is at that frame's sample.
    assert!(close(alpha(11, 50, 10), 1.0));
    assert!(close(alpha(11, 10, 10), 0.0));
    assert!(close(alpha(12, 50, 70), 1.0));
    // After the last sample it stays there.
    assert!(close(alpha(13, 90, 70), 1.0));
    assert!(close(alpha(90, 90, 70), 1.0));

    // Between two frames it is on the straight line between their samples,
    // exactly as the same points written as keyframes.
    let keyed = square(
        r#"<keyframes attr="transform">
             <k t="10f" value="translate(0, 0)"/><k t="11f" value="translate(40, 0)"/>
             <k t="12f" value="translate(40, 60)"/><k t="13f" value="translate(80, 60)"/>
           </keyframes>"#,
    );
    let time = Rational::new(21, 20).unwrap();
    let (a, b) = (render_at(&tracked, time), render_at(&keyed, time));
    assert!(close(a.pixel(30, 10)[3], 1.0));
    for y in 0..100 {
        for x in 0..100 {
            assert_eq!(a.pixel(x, y), b.pixel(x, y), "at {x},{y}");
        }
    }
}
