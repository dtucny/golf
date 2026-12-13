//! The graphics chip's picture against the reference renderer's.

use std::path::Path;

use golf_core::Rational;
use golf_gl::egl::Headless;
use golf_gl::Compositor;
use golf_render::{Depth, Node, PlanOptions, Scene, SceneOptions};

/// How far a sample may be from the reference, in eight-bit code values,
/// once composited over a background: what the draft's test suite allows.
const TOLERANCE: i32 = 2;

/// How far the few samples beyond the tolerance may be, and how many of
/// them there may be in every thousand. A chip that blends as eight-bit
/// linear values has only a few steps at the dark end, so a dark colour
/// blended over another can come out a few code values off.
const WORST: i32 = 8;
const BEYOND_IN_A_THOUSAND: usize = 1;

fn scene(source: &str, dir: &Path, width: u32, height: u32) -> Scene {
    let doc = golf_core::parse(source).unwrap();
    let options = SceneOptions {
        width,
        height,
        lang: None,
    };
    Scene::new(&doc, &options, &|src| std::fs::read(dir.join(src))).unwrap()
}

/// A compositor on a context of this OpenGL ES version, or none where the
/// machine has no such context to test on (a build machine, say). Only one
/// context is current on a thread at a time, so each is used and dropped
/// before the next is made.
fn compositor(version: u8) -> Option<(Headless, Compositor)> {
    let made = Headless::new(version).and_then(|(context, gl)| {
        let compositor = Compositor::new(gl).map_err(|e| e.to_string())?;
        Ok((context, compositor))
    });
    made.map_err(|e| eprintln!("OpenGL ES {version}: {e}; not tested"))
        .ok()
}

/// The worst difference between two straight-alpha pictures once each is
/// composited over a dark, a middle and a light background, and how many
/// samples are beyond the tolerance.
fn compare(reference: &[u8], drawn: &[u8]) -> (i32, usize) {
    assert_eq!(reference.len(), drawn.len());
    let (mut worst, mut beyond) = (0, 0);
    for (r, d) in reference.chunks_exact(4).zip(drawn.chunks_exact(4)) {
        for background in [16, 128, 235] {
            for c in 0..3 {
                let over = |p: &[u8]| {
                    let a = i32::from(p[3]);
                    (i32::from(p[c]) * a + background * (255 - a) + 127) / 255
                };
                let difference = (over(r) - over(d)).abs();
                worst = worst.max(difference);
                beyond += usize::from(difference > TOLERANCE);
            }
        }
    }
    (worst, beyond)
}

fn check(name: &str, source: &str, dir: &Path, size: (u32, u32), times: &[(i128, i128)]) {
    for version in [2, 3] {
        let Some((_context, mut compositor)) = compositor(version) else {
            continue;
        };
        let scene = scene(source, dir, size.0, size.1);
        for &(num, den) in times {
            let pts = Rational::new(num, den).unwrap();
            let reference = scene
                .render(pts)
                .unwrap()
                .to_rgba(scene.colour_space(), Depth::Eight);
            let drawn = compositor.pixels(&scene, pts, false).unwrap();
            let (worst, beyond) = compare(&reference, &drawn);
            // Three backgrounds and three channels a pixel.
            let samples = reference.len() / 4 * 9;
            assert!(
                worst <= WORST && beyond * 1000 <= samples * BEYOND_IN_A_THOUSAND,
                "{name} at {num}/{den}s, {}x{}, OpenGL ES {version}: {beyond} of {samples} \
                 samples beyond the tolerance, the worst by {worst}",
                size.0,
                size.1
            );
        }
    }
}

fn example(name: &str, size: (u32, u32), times: &[(i128, i128)]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let source = std::fs::read_to_string(dir.join(name)).unwrap();
    check(name, &source, &dir, size, times);
}

const TIMES: [(i128, i128); 8] = [
    (1, 2),
    (3, 2),
    (11, 5),
    (3, 1),
    (47, 10),
    (6, 1),
    (9, 1),
    (15, 1),
];

#[test]
fn the_workshop_example_matches() {
    example("workshop-vlog.gol", (1280, 720), &TIMES);
    example("workshop-vlog.gol", (540, 960), &TIMES);
}

#[test]
fn the_showcase_example_matches() {
    example("showcase.gol", (1280, 720), &TIMES);
}

#[test]
fn the_live_score_example_matches() {
    example("live-score.gol", (1920, 1080), &TIMES);
}

/// Moving text with each filter a plan carries out itself, in one pass or
/// in several, and some it leaves to the reference renderer, at an opacity
/// that changes.
#[test]
fn filters_match() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for filter in [
        "shadow(0, 4, 0, #000000CC)",
        "shadow(3, 4, 6, #000000CC)",
        "shadow(-30, 14, 12, #102030CC)",
        // Too wide for one pass of a blur: two passes, then three.
        "shadow(0, 4, 36, #000000CC)",
        "shadow(6, 8, 90, #000000CC)",
        "blur(40)",
        // Too wide for the chip at all.
        "shadow(0, 4, 400, #000000CC)",
        "shadow(2000, 0, 5, #000000)",
        "blur(5)",
        "blur(1.5) shadow(4, 4, 3, #FF0000)",
        "shadow(0, 0, 1.5, #FF0000) shadow(6, 6, 10, #0000FF80)",
        "outline(3, #000000) shadow(0, 4, 8, #00000099)",
    ] {
        let source = format!(
            r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector" frameRate="30">
  <head><canvas width="1920" height="1080"/>
    <font id="f" family="Inter" weight="700" src="fonts/Inter-Bold.woff2"/>
    <style id="t" font="f" size="72" fill="#FFFFFFE0" filter="{filter}"/>
  </head>
  <body><layer begin="0s">
    <text style="t" x="-100" y="500" box="#20406080" boxPadding="10 20">A moving line of text
      <animate attr="transform" from="translate(0, 0)" to="translate(900, 500)" dur="5s"/>
      <animate attr="opacity" from="0.2" to="1" dur="3s"/>
    </text>
    <text style="t" x="1200" y="60" fill="#40C0FF">Still, at the edge of frame</text>
  </layer></body>
</golf>"##
        );
        check(filter, &source, &dir, (1280, 720), &TIMES[..5]);
    }
}

/// A shadow at the blur cap on a 3840x2160 screen is the chip's to draw:
/// the plan gives it as a filter, not as a picture the processor drew.
#[test]
fn the_blur_cap_at_2160_lines_is_planned_as_a_filter() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let source = r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector" frameRate="30">
  <head><canvas width="1920" height="1080"/>
    <font id="f" family="Inter" weight="700" src="fonts/Inter-Bold.woff2"/>
    <style id="t" font="f" size="72" fill="#FFFFFF" filter="shadow(0, 4, 12, #000000CC)"/>
  </head>
  <body><layer begin="0s"><text style="t" x="200" y="500">A line of text</text></layer></body>
</golf>"##;
    let scene = scene(source, &dir, 3840, 2160);
    for (samples, filtered) in [(64, true), (32, true), (16, false)] {
        let options = PlanOptions {
            max_blur_samples: samples,
        };
        let plan = scene.plan(Rational::new(1, 1).unwrap(), &options).unwrap();
        let as_filter = plan
            .nodes
            .iter()
            .any(|node| matches!(node, Node::Group { filters, .. } if !filters.is_empty()));
        assert_eq!(as_filter, filtered, "{samples} samples a pass");
    }
}
