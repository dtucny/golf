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

#[test]
fn an_outline_surrounds_the_shape_and_a_shadow_follows_the_outline() {
    let square = |filter: &str| {
        document(
            "",
            "",
            &format!(
                r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
                     filter="{filter}"><rect x="40" y="40" width="20" height="20" fill="#FFFFFF"/></svg>"##
            ),
        )
    };
    let outlined = render(&square("outline(5, #FF0000)"));
    // The shape is untouched, and the outline is red out to its width.
    assert!(close(outlined.pixel(50, 50)[1], 1.0));
    let ring = outlined.pixel(37, 50);
    assert!(close(ring[0], 1.0) && close(ring[1], 0.0) && close(ring[3], 1.0));
    assert!(close(outlined.pixel(50, 63)[3], 1.0));
    assert!(close(outlined.pixel(33, 50)[3], 0.0));
    // Its corners are round: the corner of the square 5 out is left clear.
    assert!(close(outlined.pixel(35, 35)[3], 0.0));
    assert!(outlined.pixel(37, 37)[3] > 0.5);

    // Filters apply in order, so the shadow is the shadow of the outlined
    // shape: it reaches 5 further than the shape alone would cast it.
    let both = render(&square("outline(5, #FF0000) shadow(20, 0, 0, #0000FF)"));
    let cast = both.pixel(83, 50);
    assert!(close(cast[2], 1.0) && close(cast[0], 0.0) && close(cast[3], 1.0));
    assert!(close(both.pixel(87, 50)[3], 0.0));
    let alone = render(&square("shadow(20, 0, 0, #0000FF)"));
    assert!(close(alone.pixel(83, 50)[3], 0.0));
    // The other order outlines the shape together with its shadow.
    let reversed = render(&square("shadow(20, 0, 0, #0000FF) outline(5, #FF0000)"));
    let around_shadow = reversed.pixel(83, 50);
    assert!(close(around_shadow[0], 1.0) && close(around_shadow[2], 0.0));
}

#[test]
fn a_wide_blur_is_close_to_the_gaussian() {
    // Half a plane of white, blurred: across the edge the alpha follows the
    // Gaussian's cumulative curve. A radius of 16 is a deviation of 8.
    let edge = document(
        "",
        "",
        r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
             filter="blur(16)"><rect x="50" y="-100" width="300" height="300" fill="#FFFFFF"/></svg>"##,
    );
    let blurred = render(&edge);
    let erf = |x: f64| {
        // Abramowitz and Stegun 7.1.26, good to 1.5e-7.
        let t = 1.0 / (1.0 + 0.3275911 * x.abs());
        let poly = t
            * (0.254829592
                + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
        (1.0 - poly * (-x * x).exp()) * x.signum()
    };
    for x in 30..70u32 {
        let centre = f64::from(x) + 0.5 - 50.0;
        let want = 0.5 * (1.0 + erf(centre / (8.0 * std::f64::consts::SQRT_2)));
        let got = f64::from(blurred.pixel(x, 50)[3]);
        assert!((got - want).abs() < 0.02, "at {x}: {got} against {want}");
    }
}

/// A frame of vertical stripes four pixels wide, black and white.
fn stripes() -> Vec<u8> {
    (0..100 * 100)
        .flat_map(|i| [if (i % 100) / 4 % 2 == 0 { 0u8 } else { 255 }; 3])
        .collect()
}

fn plate(attrs: &str) -> String {
    document(
        "",
        "",
        &format!(
            r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
                 {attrs}><rect x="0" y="40" width="100" height="40" fill="#FFFFFF"/></svg>"##
        ),
    )
}

/// Renders over a frame, as a player that can read the video does.
fn over(source: &str, frame: &[u8]) -> Vec<u8> {
    let scene = scene(source);
    assert!(scene.needs_backdrop());
    let space = scene.colour_space();
    let mut target = Surface::from_rgb(100, 100, frame, space, Depth::Eight);
    assert!(target.holds_picture());
    scene.render_onto(Rational::ZERO, &mut target).unwrap();
    let mut out = frame.to_vec();
    target.write_rgb(&mut out, space, Depth::Eight);
    out
}

fn red_at(frame: &[u8], x: usize, y: usize) -> u8 {
    frame[(y * 100 + x) * 3]
}

#[test]
fn a_backdrop_blurs_the_video_under_the_shape() {
    let frame = stripes();
    let out = over(&plate(r##"filter="backdrop(24, #00000000)""##), &frame);
    // Outside the shape the stripes are untouched.
    assert_eq!((red_at(&out, 1, 20), red_at(&out, 5, 20)), (0, 255));
    // Inside, they have run together into one grey. Half black and half
    // white in linear light is a light grey once encoded.
    let inside: Vec<u8> = (35..65).map(|x| red_at(&out, x, 60)).collect();
    let (low, high) = (inside.iter().min().unwrap(), inside.iter().max().unwrap());
    assert!(high - low < 6, "{low} to {high}");
    assert!((175..=200).contains(low), "{low}");
    // Beyond the edge of the frame the picture's edge repeats. Both edges
    // here are black stripes, so the glass is darker there, but nowhere near
    // as dark as it would be with nothing beyond the edge.
    for x in [0, 99] {
        let edge = red_at(&out, x, 60);
        assert!(edge > 110 && edge < *low, "{edge} at {x}");
    }

    // The colour goes over the blurred picture: half black over it.
    let tinted = over(&plate(r##"filter="backdrop(24, #00000080)""##), &frame);
    let (plain, dark) = (red_at(&out, 50, 60), red_at(&tinted, 50, 60));
    assert!(dark < plain - 30 && dark > 100, "{plain} then {dark}");

    // With no blur the picture is left as it was.
    let sharp = over(&plate(r##"filter="backdrop(0, #00000000)""##), &frame);
    assert_eq!(sharp, frame);
}

#[test]
fn a_backdrop_fades_with_its_group() {
    // The plate is inside a group at half opacity. What the group is over is
    // the video, so the glass is half way between sharp and blurred.
    let frame = stripes();
    let source = document(
        "",
        "",
        r##"<group opacity="0.5"><svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100"
              role="decoration" filter="backdrop(24, #00000000)">
              <rect x="0" y="40" width="100" height="40" fill="#FFFFFF"/></svg></group>"##,
    );
    let half = over(&source, &frame);
    let full = over(&plate(r##"filter="backdrop(24, #00000000)""##), &frame);
    let (black, white) = (red_at(&half, 49, 60), red_at(&half, 53, 60));
    assert_eq!((red_at(&frame, 49, 60), red_at(&frame, 53, 60)), (0, 255));
    let grey = red_at(&full, 49, 60);
    assert!(black > 60 && black < grey - 20, "{black} under {grey}");
    assert!(white < 255 && white > grey + 20, "{white} over {grey}");
}

#[test]
fn without_a_picture_a_backdrop_is_its_colour() {
    // A player that draws the overlay on a plane of its own has nothing to
    // blur: the fallback is the colour in the shape, and what the overlay
    // drew underneath stays sharp.
    let source = document(
        "",
        "",
        r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration">
              <rect x="0" y="0" width="10" height="100" fill="#FFFFFF"/></svg>
            <svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
              filter="backdrop(24, #FF000080)"><rect x="0" y="40" width="100" height="40" fill="#FFFFFF"/></svg>"##,
    );
    let overlay = render(&source);
    assert!(!overlay.holds_picture());
    let glass = overlay.pixel(50, 60);
    assert!(close(glass[3], 0.5) && close(glass[0], 0.5) && close(glass[1], 0.0));
    assert!(close(overlay.pixel(50, 20)[3], 0.0));
    // The white bar under the plate is still sharp: full at 9, absent at 11.
    assert!(close(overlay.pixel(9, 60)[3], 1.0));
    assert!(close(overlay.pixel(11, 60)[3], 0.5));
}

#[test]
fn a_box_sits_behind_text() {
    let caption = |attrs: &str| {
        let source = format!(
            r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/>
    <font id="f" family="Inter" weight="400" src="fonts/Inter-Regular.woff2"/></head>
  <body><layer begin="0s"><text font="f" size="10" fill="#FFFFFF" x="50" y="40" width="60"
        align="centre" {attrs}>A much longer first line here then short</text></layer></body>
</golf>"##
        );
        render(&source)
    };
    let red = |s: &Surface, x: u32, y: u32| {
        let p = s.pixel(x, y);
        close(p[0], 1.0) && close(p[1], 0.0) && close(p[3], 1.0)
    };
    let clear = |s: &Surface, x: u32, y: u32| close(s.pixel(x, y)[3], 0.0);

    // No box without a colour.
    let bare = caption("");
    assert!(clear(&bare, 22, 36));

    // Glyphs are opaque too, so the box's extent is where anything is.
    let solid = |s: &Surface, x: u32, y: u32| s.pixel(x, y)[3] > 0.99;
    let left_of = |s: &Surface, y: u32| (0..100).find(|x| solid(s, *x, y)).unwrap();

    // One rectangle round the whole block: as wide as the widest line on
    // every line, and from the top of the first line to the foot of the last.
    let block = caption(r##"box="#FF0000""##);
    let lines = caption(r##"box="#FF0000" boxFit="lines""##);
    let last = (30..100).rev().find(|y| solid(&block, 50, *y)).unwrap();
    let first = (0..60).find(|y| solid(&block, 50, *y)).unwrap();
    assert!(first < 34 && first > 26, "{first}");
    assert!(last - first > 30, "{first} to {last}");
    let left = left_of(&block, first + 3);
    assert!(left >= 15, "{left}");
    assert!((first..=last).all(|y| left_of(&block, y) == left));
    assert!(red(&block, left, first));

    // A rectangle for each line: the first line is narrower than the block,
    // lines differ, and they meet with nothing between them.
    assert!(left_of(&lines, first + 3) > left);
    assert_ne!(left_of(&lines, first + 3), left_of(&lines, last - 3));
    assert!((first..=last).any(|y| left_of(&lines, y) == left));
    assert!((first..=last).all(|y| solid(&lines, 50, y)));
    assert!(clear(&lines, 50, last + 2) && clear(&lines, 50, first - 2));

    // Padding grows the box; a radius cuts its corners.
    let padded = caption(r##"box="#FF0000" boxPadding="4 8""##);
    assert!(red(&padded, left - 6, first - 2));
    assert!(clear(&padded, left - 10, first - 2));
    assert!(clear(&padded, left - 6, first - 6));
    let round = caption(r##"box="#FF0000" boxPadding="4 8" boxRadius="6""##);
    // The corner pixel of the square box is outside the round one.
    assert!(red(&padded, left - 8, first - 4));
    assert!(round.pixel(left - 8, first - 4)[3] < 0.2);
    assert!(red(&round, left - 2, first + 3));

    // The glyphs are drawn over it, in their own colour.
    let white = (left..80).any(|x| {
        (first..last).any(|y| {
            let p = block.pixel(x, y);
            p[1] > 0.9 && p[2] > 0.9
        })
    });
    assert!(white);
}

#[test]
fn links_are_found_where_their_items_are() {
    let source = document(
        r#"frameRate="10""#,
        "",
        r##"<svg id="plain" x="10" y="10" width="20" height="10" viewBox="0 0 20 10" alt="Plain"
              link="https://example.org/"><rect width="20" height="10" fill="#FFFFFF"/></svg>
            <group id="moved" transform="translate(40, 50)" link="#t=5s">
              <svg x="0" y="0" width="20" height="10" viewBox="0 0 20 10" role="decoration">
                <rect width="20" height="10" fill="#FFFFFF"/></svg>
              <svg x="5" y="0" width="10" height="10" viewBox="0 0 10 10" alt="Inner" link="#plain">
                <rect width="10" height="10" fill="#FF0000"/></svg>
            </group>
            <svg x="70" y="70" width="20" height="20" viewBox="0 0 20 20" alt="Turned" link="#moved"
              transform="rotate(45)" origin="centre"><rect width="20" height="20" fill="#FFFFFF"/></svg>
            <svg x="0" y="90" width="10" height="10" viewBox="0 0 10 10" alt="Hidden" link="#t=1s"
              opacity="0"><rect width="10" height="10" fill="#FFFFFF"/></svg>
            <svg x="90" y="0" width="10" height="10" viewBox="0 0 10 10" alt="Later" link="#t=1s"
              begin="5s"><rect width="10" height="10" fill="#FFFFFF"/></svg>"##,
    );
    let scene = scene(&source);
    let now = Rational::ZERO;
    let at = |x: f32, y: f32| {
        scene
            .link_at(now, x, y)
            .unwrap()
            .map(|area| (area.link, area.label))
    };
    let named = |link: &str, label: &str| Some((link.to_string(), Some(label.to_string())));

    assert_eq!(at(20.0, 15.0), named("https://example.org/", "Plain"));
    assert_eq!(at(20.0, 25.0), None);
    // A group's area is the box round what is in it, where the group is.
    assert_eq!(at(42.0, 55.0), Some(("#t=5s".to_string(), None)));
    assert_eq!(at(42.0, 45.0), None);
    // A linked item inside a linked group is on top of it.
    assert_eq!(at(50.0, 55.0), named("#plain", "Inner"));
    // A turned item's area turns with it: the corner of its box before the
    // turn is outside, and a point beyond its old edge is inside.
    assert_eq!(at(71.0, 71.0), None);
    assert_eq!(at(80.0, 67.0), named("#moved", "Turned"));
    // Nothing can be followed while it is invisible or not yet on screen.
    assert_eq!(at(5.0, 95.0), None);
    assert_eq!(at(95.0, 5.0), None);
    let later = scene.link_at(Rational::from_int(6), 95.0, 5.0).unwrap();
    assert_eq!(later.and_then(|area| area.label).as_deref(), Some("Later"));

    let all: Vec<String> = scene
        .links(now)
        .unwrap()
        .into_iter()
        .map(|a| a.link)
        .collect();
    assert_eq!(all, ["https://example.org/", "#t=5s", "#plain", "#moved"]);
}

#[test]
fn a_pointed_at_link_is_drawn_with_its_hover_style() {
    let source = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="full" frameRate="10">
  <head>
    <canvas width="100" height="100"/>
    <style id="faint" opacity="0.5"/>
    <style id="lower" transform="translate(0, 30)"/>
    <style id="button" hoverStyle="faint"/>
  </head>
  <body><layer begin="0s">
    <svg x="0" y="0" width="10" height="10" viewBox="0 0 10 10" alt="One" link="#t=1s"
      hoverStyle="faint"><rect width="10" height="10" fill="#FFFFFF"/>
      <animate attr="opacity" from="1" to="0.9" dur="100s"/></svg>
    <group transform="translate(0, 20)" link="#t=2s">
      <svg x="0" y="0" width="10" height="10" viewBox="0 0 10 10" role="decoration"
        style="button"><rect width="10" height="10" fill="#FFFFFF"/></svg>
      <svg x="20" y="0" width="10" height="10" viewBox="0 0 10 10" alt="Inner" link="#t=3s"
        hoverStyle="faint"><rect width="10" height="10" fill="#FFFFFF"/></svg>
    </group>
    <svg x="50" y="0" width="10" height="10" viewBox="0 0 10 10" alt="Drops" link="#t=4s"
      hoverStyle="lower"><rect width="10" height="10" fill="#FFFFFF"/></svg>
  </layer></body>
</golf>"##;
    let scene = scene(source);
    let now = Rational::ZERO;
    let alpha = |x: u32, y: u32| scene.render(now).unwrap().pixel(x, y)[3];
    let solid = |x: u32, y: u32| alpha(x, y) > 0.95;
    let faint = |x: u32, y: u32| close(alpha(x, y), 0.5);
    let point_at = |x: f32, y: f32| {
        let area = scene.link_at(now, x, y).unwrap();
        scene.hover(area.as_ref());
        area.map(|a| a.link)
    };

    let idle = scene.frame_key(now).unwrap();
    assert!(solid(5, 5) && solid(5, 25) && solid(25, 25) && solid(55, 5));

    // The hover style comes before the item's own value and its animation,
    // and nothing else changes.
    assert_eq!(point_at(5.0, 5.0).as_deref(), Some("#t=1s"));
    assert!(faint(5, 5) && solid(5, 25) && solid(25, 25) && solid(55, 5));
    assert_ne!(scene.frame_key(now).unwrap(), idle);

    // Pointing at a group reaches what is inside it, through a style too,
    // but not a link of its own in there.
    assert_eq!(point_at(5.0, 25.0).as_deref(), Some("#t=2s"));
    assert!(solid(5, 5) && faint(5, 25) && solid(25, 25));
    assert_eq!(point_at(25.0, 25.0).as_deref(), Some("#t=3s"));
    assert!(solid(5, 25) && faint(25, 25));

    // A hover style that moves an item leaves the link's area where it was.
    let before = scene.links(now).unwrap();
    assert_eq!(point_at(55.0, 5.0).as_deref(), Some("#t=4s"));
    assert!(alpha(55, 5) < 0.05 && solid(55, 35));
    assert_eq!(scene.links(now).unwrap(), before);
    assert_eq!(point_at(55.0, 5.0).as_deref(), Some("#t=4s"));

    // Pointing at nothing puts everything back.
    assert_eq!(point_at(80.0, 80.0), None);
    assert!(solid(5, 5) && solid(5, 25) && solid(25, 25) && solid(55, 5));
    assert_eq!(scene.frame_key(now).unwrap(), idle);
}

#[test]
fn a_hover_style_recolours_text_and_gives_it_a_box() {
    let source = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/>
    <font id="f" family="Inter" weight="400" src="fonts/Inter-Regular.woff2"/>
    <style id="chapter" font="f" size="10" fill="#FFFFFF" hoverStyle="chapter-hot"/>
    <style id="chapter-hot" fill="#FF0000" box="#0000FF"/></head>
  <body><layer begin="0s"><text style="chapter" x="10" y="40" link="#t=5s">Chapter two</text></layer></body>
</golf>"##;
    let scene = scene(source);
    let now = Rational::ZERO;
    // How many pixels are mostly white, mostly red and mostly blue.
    let count = |s: &Surface| {
        let mut found = [0, 0, 0];
        for y in 0..100 {
            for x in 0..100 {
                let p = s.pixel(x, y);
                let kind = match (p[0] > 0.8, p[1] > 0.8, p[2] > 0.8, p[3] > 0.8) {
                    (true, true, true, true) => 0,
                    (true, false, false, true) => 1,
                    (false, false, true, true) => 2,
                    _ => continue,
                };
                found[kind] += 1;
            }
        }
        found
    };
    let [white, red, blue] = count(&scene.render(now).unwrap());
    assert!(white > 20 && red == 0 && blue == 0);

    let link = scene.links(now).unwrap().pop().unwrap();
    assert_eq!(link.label.as_deref(), Some("Chapter two"));
    scene.hover(Some(&link));
    let [white, red, blue] = count(&scene.render(now).unwrap());
    assert!(white == 0 && red > 20 && blue > 200);
    // A box that is only there while the link is pointed at is not part of
    // where it is followed from.
    assert_eq!(scene.links(now).unwrap(), [link]);
}

#[test]
fn a_plate_is_part_of_its_link() {
    let source = |attrs: &str| {
        format!(
            r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="core">
  <head><canvas width="100" height="100"/>
    <font id="f" family="Inter" weight="400" src="fonts/Inter-Regular.woff2"/></head>
  <body><layer begin="0s"><group link="#t=1s"><text font="f" size="10" fill="#FFFFFF" x="30" y="50"
        {attrs}>Button</text></group>
    <text font="f" size="10" fill="#FFFFFF" x="30" y="80" link="#t=2s" {attrs}>Button</text>
    </layer></body>
</golf>"##
        )
    };
    let areas = |attrs: &str| {
        let scene = scene(&source(attrs));
        let links = scene.links(Rational::ZERO).unwrap();
        // Left, top, right and bottom of the group's link, then the text's.
        let edges = |n: usize| {
            let c = links[n].corners;
            [c[0].0, c[0].1, c[2].0, c[2].1]
        };
        (edges(0), edges(1), scene)
    };
    let (bare, bare_text, _) = areas("");
    let (boxed, boxed_text, scene) = areas(r##"box="#FF0000" boxPadding="4 12""##);

    // The plate reaches at least its padding beyond the glyphs, on a text
    // item and on a group that holds one.
    for (bare, boxed) in [(bare, boxed), (bare_text, boxed_text)] {
        assert!(boxed[0] <= bare[0] - 12.0 && boxed[2] >= bare[2] + 12.0);
        assert!(boxed[1] <= bare[1] - 4.0 && boxed[3] >= bare[3] + 4.0);
    }
    // Everywhere the plate is drawn can be followed.
    let mut covered = 0;
    let frame = scene.render(Rational::ZERO).unwrap();
    for y in 0..100 {
        for x in 0..100 {
            let p = frame.pixel(x, y);
            // A pixel the plate covers all of, not one on its edge.
            if p[3] > 0.99 {
                let at = scene.link_at(Rational::ZERO, x as f32 + 0.5, y as f32 + 0.5);
                assert!(at.unwrap().is_some(), "{x}, {y}");
                covered += 1;
            }
        }
    }
    assert!(covered > 1500, "{covered}");
}

/// A 40 by 20 picture at (5, 5), red on the left half and blue on the
/// right, with these attributes.
fn halves(attrs: &str) -> String {
    format!(
        r##"<svg x="5" y="5" width="40" height="20" viewBox="0 0 40 20" role="decoration" {attrs}>
          <rect width="20" height="20" fill="#FF0000"/><rect x="20" width="20" height="20" fill="#0000FF"/>
        </svg>"##
    )
}

fn is_red(p: [f32; 4]) -> bool {
    p[0] > 0.9 && p[2] < 0.1 && p[3] > 0.95
}

fn is_blue(p: [f32; 4]) -> bool {
    p[0] < 0.1 && p[2] > 0.9 && p[3] > 0.95
}

#[test]
fn a_pin_shows_a_picture_from_an_angle() {
    // The left edge is twice as long as the right: the picture leans away
    // to the right.
    let frame = render(&document(
        "",
        "",
        &halves(r#"pin="10 10  90 30  90 70  10 90""#),
    ));
    let clear = |x: u32, y: u32| frame.pixel(x, y)[3] < 0.02;

    // Inside the four points and nowhere else.
    assert!(is_red(frame.pixel(12, 50)) && is_blue(frame.pixel(88, 50)));
    assert!(is_red(frame.pixel(12, 14)) && is_red(frame.pixel(12, 86)));
    assert!(is_blue(frame.pixel(88, 33)) && is_blue(frame.pixel(88, 67)));
    assert!(clear(7, 50) && clear(93, 50) && clear(50, 15) && clear(50, 85));
    assert!(clear(88, 25) && clear(88, 75));
    // The far half looks shorter: the middle of the picture is where the
    // diagonals of the four points cross, at x = 63.3, not half way along.
    assert!(is_red(frame.pixel(60, 50)) && is_blue(frame.pixel(67, 50)));
    // Along the top edge too, which runs from (10, 10) to (90, 30).
    assert!(is_red(frame.pixel(60, 26)) && is_blue(frame.pixel(67, 28)));
}

#[test]
fn a_pin_to_its_own_box_changes_nothing() {
    let plain = render(&document("", "", &halves("")));
    let pinned = render(&document("", "", &halves(r#"pin="5 5 45 5 45 25 5 25""#)));
    for y in 0..100 {
        for x in 0..100 {
            let (a, b) = (plain.pixel(x, y), pinned.pixel(x, y));
            assert!((0..4).all(|c| close(a[c], b[c])), "{x}, {y}: {a:?} {b:?}");
        }
    }
}

#[test]
fn a_pin_takes_its_box_and_what_is_inside_it_only() {
    // The box is the right half of the picture and as much again beyond it.
    let frame = render(&document(
        "",
        "",
        &halves(r#"pin="0 0 100 0 100 100 0 100" pinBox="25 5 40 20""#),
    ));
    assert!(is_blue(frame.pixel(25, 50)) && is_blue(frame.pixel(48, 50)));
    assert!(frame.pixel(52, 50)[3] < 0.02 && frame.pixel(98, 50)[3] < 0.02);
    assert!((0..100).all(|x| !is_red(frame.pixel(x, 50))));
}

#[test]
fn a_pin_is_placed_by_what_the_element_is_inside() {
    // Its own transform and anchor do nothing; its group's still do.
    let body = format!(
        r#"<group transform="translate(50, 40)">{}</group>"#,
        halves(
            r#"pin="0 0 40 0 40 20 0 20" transform="scale(4)" anchor="box:centre" opacity="0.5""#
        )
    );
    let frame = render(&document("", "", &body));
    let p = frame.pixel(55, 50);
    assert!(close(p[3], 0.5) && p[0] > 0.45 && p[2] < 0.05);
    assert!(close(frame.pixel(85, 50)[3], 0.5));
    assert!(frame.pixel(45, 50)[3] < 0.02 && frame.pixel(95, 50)[3] < 0.02);
    assert!(frame.pixel(55, 35)[3] < 0.02 && frame.pixel(55, 65)[3] < 0.02);
}

#[test]
fn a_pin_that_no_rectangle_looks_like_draws_nothing() {
    let frame = render(&document(
        "",
        "",
        &halves(r#"pin="10 10 90 10 10 90 90 90""#),
    ));
    assert_eq!(frame.dirty(), None);
}

#[test]
fn a_corner_pin_track_moves_the_corners() {
    let track = r#"<track kind="corner-pin" values="0,0,40,0,40,20,0,20 50,50,90,50,90,70,50,70 50,50,90,60,90,70,50,90"/>"#;
    let body = halves("").replace(
        r##"<rect width="20""##,
        &format!(r##"{track}<rect width="20""##),
    );
    let source = document(r#"frameRate="10""#, "", &body);
    let scene = scene(&source);
    let at = |tenths: i64, x: u32, y: u32| {
        let time = Rational::new(tenths.into(), 10).unwrap();
        scene.render(time).unwrap().pixel(x, y)
    };
    assert!(is_red(at(0, 10, 10)) && is_blue(at(0, 30, 10)));
    assert!(is_red(at(1, 60, 60)) && is_blue(at(1, 80, 60)));
    assert!(at(1, 10, 10)[3] < 0.02);
    // Half way between two samples the corners are half way too.
    let half = Rational::new(1, 20).unwrap();
    let mid = scene.render(half).unwrap();
    assert!(is_red(mid.pixel(35, 35)) && is_blue(mid.pixel(55, 35)));
    assert!(mid.pixel(22, 35)[3] < 0.02 && mid.pixel(68, 35)[3] < 0.02);
    // The last sample holds.
    assert!(is_red(at(9, 52, 85)) && at(9, 88, 85)[3] < 0.02);
}

#[test]
fn links_follow_a_pin() {
    let body = format!(
        r##"{}<group pin="0 50 100 50 100 100 0 100" pinBox="0 0 200 100">
             <svg x="100" y="0" width="100" height="100" viewBox="0 0 1 1" alt="Inner" link="#t=2s">
               <rect width="1" height="1" fill="#FFFFFF"/></svg></group>"##,
        halves(r##"pin="10 10 90 30 90 40 10 40" link="#t=1s""##)
            .replace("role=\"decoration\"", "alt=\"Pinned\"")
    );
    let scene = scene(&document(r#"frameRate="10""#, "", &body));
    let links = scene.links(Rational::ZERO).unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(
        links[0].corners,
        [(10.0, 10.0), (90.0, 30.0), (90.0, 40.0), (10.0, 40.0)]
    );
    // An item inside a pinned group is where the pin shows it.
    assert_eq!(
        links[1].corners,
        [(50.0, 50.0), (100.0, 50.0), (100.0, 100.0), (50.0, 100.0)]
    );
    let at = |x: f32, y: f32| {
        let area = scene.link_at(Rational::ZERO, x, y).unwrap();
        area.and_then(|a| a.label)
    };
    assert_eq!(at(80.0, 30.0).as_deref(), Some("Pinned"));
    assert_eq!(at(80.0, 25.0), None);
    assert_eq!(at(75.0, 75.0).as_deref(), Some("Inner"));
    assert_eq!(at(25.0, 75.0), None);
}

#[test]
fn a_live_update_changes_the_picture_from_its_time_on() {
    use golf_render::LiveScene;
    let source = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector" frameRate="25" timeOffset="10s">
  <head><canvas width="100" height="100"/></head>
  <body>
    <layer><svg id="dot" x="0" y="0" width="50" height="100" viewBox="0 0 50 100" role="decoration"><rect id="r" width="50" height="100" fill="#FF0000"/></svg></layer>
    <layer id="late" begin="indefinite"><svg x="50" y="0" width="50" height="100" viewBox="0 0 50 100" role="decoration"><rect width="50" height="100" fill="#0000FF"/></svg>
      <animate attr="opacity" from="0" to="1" dur="1s"/>
    </layer>
  </body>
</golf>"##;
    let mut live = LiveScene::new(scene(source));
    let update = |text: &str| {
        golf_core::parse_updates(&format!(
            r#"<update xmlns="urn:x-golf:0.1" {text}</update>"#
        ))
        .unwrap()
        .remove(0)
    };
    let secs = Rational::from_int;
    let draw = |live: &mut LiveScene, pts: i64| {
        let changed = live.seek(secs(pts)).unwrap();
        (changed, live.scene().render(secs(pts)).unwrap())
    };

    let (changed, s) = draw(&mut live, 0);
    assert!(!changed);
    assert!(is_red(s.pixel(25, 50)));
    assert_eq!(s.pixel(75, 50)[3], 0.0);

    // Pushed with no time while the frame at 5 s is on screen: the left
    // half moves down from then on, and the waiting layer comes on.
    live.update(
        update(
            r#"><set ref="dot" attr="y" value="50"/><set ref="late" attr="begin" value="now"/>"#,
        ),
        secs(5),
    )
    .unwrap();
    // The document's time runs 10 s ahead of the video's, and `at` is in
    // the document's: 18 s there is 8 s of video.
    live.update(
        update(r#"at="18s"><set ref="dot" attr="opacity" value="0"/>"#),
        secs(5),
    )
    .unwrap();

    let (changed, s) = draw(&mut live, 4);
    assert!(!changed);
    assert!(is_red(s.pixel(25, 20)));
    let (changed, s) = draw(&mut live, 5);
    assert!(changed);
    assert_eq!(s.pixel(25, 20)[3], 0.0);
    assert!(is_red(s.pixel(25, 80)));
    // The layer fades in over the second after it was brought on.
    assert_eq!(s.pixel(75, 50)[3], 0.0);
    let (changed, s) = draw(&mut live, 7);
    assert!(!changed);
    assert!(is_blue(s.pixel(75, 50)));
    let (changed, s) = draw(&mut live, 8);
    assert!(changed);
    assert_eq!(s.pixel(25, 80)[3], 0.0);
    assert!(is_blue(s.pixel(75, 50)));

    // Seeking back shows what was there then.
    let (changed, s) = draw(&mut live, 2);
    assert!(changed);
    assert!(is_red(s.pixel(25, 20)));
    assert_eq!(s.pixel(75, 50)[3], 0.0);

    // A refused update changes nothing.
    assert!(live
        .update(
            update(r#"><set ref="nobody" attr="y" value="1"/>"#),
            secs(0)
        )
        .is_err());
    assert_eq!(live.updates(), 2);
}

/// Drawing frame after frame on the same surface, as a player does, keeps
/// work from one frame for the next. None of it may change the picture.
#[test]
fn a_filtered_item_is_the_same_picture_however_often_it_is_drawn() {
    let source = document(
        r#"frameRate="10""#,
        "",
        r##"<svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
             opacity="0.8" filter="outline(2, #FF0000) shadow(3, 4, 6, #000000CC)">
          <rect x="40" y="40" width="20" height="20" fill="#FFFFFF"/>
          <animate attr="transform" from="translate(0, 0)" to="translate(10, 0)" begin="1s" dur="1s"/>
        </svg>
        <svg x="0" y="0" width="100" height="100" viewBox="0 0 100 100" role="decoration"
             filter="shadow(0, 2, 0, #0000FF)">
          <rect x="5" y="5" width="10" height="10" fill="#00FF00"/>
        </svg>"##,
    );
    let kept = scene(&source);
    let mut target = Surface::new(100, 100);
    // Still, then moving, then still again.
    for tenth in [0, 1, 2, 3, 12, 13, 15, 22, 23, 24, 25] {
        let time = Rational::new(tenth, 10).unwrap();
        target.clear();
        kept.render_onto(time, &mut target).unwrap();
        let fresh = render_at(&source, time);
        assert_eq!(target.dirty(), fresh.dirty(), "at {tenth} tenths");
        for y in 0..100 {
            for x in 0..100 {
                assert_eq!(target.pixel(x, y), fresh.pixel(x, y), "at {tenth} tenths");
            }
        }
    }
}

/// The renderer shares the rows of a picture between threads. Whether it
/// does changes nothing: the examples come out the same to the bit, at a
/// size large enough for the work to be shared, drawn frame after frame on
/// one surface and converted for the screen.
#[test]
fn threads_do_not_change_the_picture() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for name in ["showcase.gol", "workshop-vlog.gol", "live-score.gol"] {
        let doc = golf_core::parse(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap();
        let options = SceneOptions {
            width: 1920,
            height: 1080,
            lang: None,
        };
        let frames = |alone: bool| {
            let scene = Scene::new(&doc, &options, &|src| std::fs::read(dir.join(src))).unwrap();
            let mut target = Surface::new(1920, 1080);
            let mut bytes = Vec::new();
            let mut all = Vec::new();
            for half in [1, 3, 5, 6, 9, 18, 62] {
                let draw = |target: &mut Surface, bytes: &mut Vec<u8>| {
                    let stale = target.dirty();
                    target.clear();
                    let time = Rational::new(half, 2).unwrap();
                    scene.render_onto(time, target).unwrap();
                    target.to_rgba8_into(scene.colour_space(), bytes, stale);
                };
                if alone {
                    golf_render::on_one_thread(|| draw(&mut target, &mut bytes));
                } else {
                    draw(&mut target, &mut bytes);
                }
                let sixteen = target.to_rgba(scene.colour_space(), Depth::Sixteen);
                all.push((bytes.clone(), sixteen, target.dirty()));
            }
            all
        };
        assert!(frames(true) == frames(false), "{name}");
    }
}
