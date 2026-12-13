//! The graphics device's picture against the reference renderer's.

use std::path::Path;

use golf_core::Rational;
use golf_render::{Depth, Scene, SceneOptions};
use golf_wgpu::Compositor;

/// How far a sample may be from the reference, in eight-bit code values,
/// once composited over a background: what the draft's test suite allows.
const TOLERANCE: i32 = 2;

/// How far the few samples beyond the tolerance may be, and how many of
/// them there may be in every million. A plan's tiles are eight bits a
/// sample, so where one picture the processor drew lies over another the
/// rounding of both can add up.
const WORST: i32 = 4;
const BEYOND_IN_A_MILLION: usize = 100;

fn scene(source: &str, dir: &Path, width: u32, height: u32) -> Scene {
    let doc = golf_core::parse(source).unwrap();
    let options = SceneOptions {
        width,
        height,
        lang: None,
    };
    Scene::new(&doc, &options, &|src| std::fs::read(dir.join(src))).unwrap()
}

/// A compositor on the machine's graphics device, or none where the
/// machine has no device to test on (a build machine, say). A device the
/// compositor cannot use is a failure.
fn compositor() -> Option<Compositor> {
    let (device, queue) = golf_wgpu::headless()
        .map_err(|e| eprintln!("{e}; not tested"))
        .ok()?;
    Some(Compositor::new(&device, &queue).unwrap())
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
    let Some(mut compositor) = compositor() else {
        return;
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
            worst <= WORST && beyond * 1_000_000 <= samples * BEYOND_IN_A_MILLION,
            "{name} at {num}/{den}s, {}x{}, {}: {beyond} of {samples} samples beyond the \
             tolerance, the worst by {worst}",
            size.0,
            size.1,
            compositor.describe()
        );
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

/// Moving text with each filter a plan carries out itself, narrow and
/// wide, and some it leaves to the reference renderer, at an opacity that
/// changes.
#[test]
fn filters_match() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for filter in [
        "shadow(0, 4, 0, #000000CC)",
        "shadow(3, 4, 6, #000000CC)",
        "shadow(-30, 14, 12, #102030CC)",
        "shadow(0, 4, 36, #000000CC)",
        "shadow(6, 8, 90, #000000CC)",
        "blur(40)",
        // Three passes each way, and then too wide for the chip at all.
        "shadow(0, 4, 400, #000000CC)",
        "shadow(0, 4, 900, #000000CC)",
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
