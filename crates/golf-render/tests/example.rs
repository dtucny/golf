//! Renders the repository's example document.

use std::path::{Path, PathBuf};

use golf_core::Rational;
use golf_render::{Bounds, Scene, SceneOptions, Surface};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn scene(width: u32, height: u32, lang: Option<&str>) -> Scene {
    let source = std::fs::read_to_string(examples().join("workshop-vlog.gol")).unwrap();
    let doc = golf_core::parse(&source).unwrap();
    let options = SceneOptions {
        width,
        height,
        lang: lang.map(str::to_string),
    };
    Scene::new(&doc, &options, &|src| std::fs::read(examples().join(src))).unwrap()
}

fn at(scene: &Scene, seconds: i64) -> Surface {
    scene.render(Rational::from_int(seconds)).unwrap()
}

fn dirty(surface: &Surface) -> Bounds {
    surface.dirty().expect("something is drawn")
}

#[test]
fn nothing_is_drawn_outside_every_layer() {
    let scene = scene(1920, 1080, None);
    for seconds in [0, 13, 30] {
        assert_eq!(at(&scene, seconds).dirty(), None, "at {seconds}s");
    }
}

#[test]
fn the_title_is_centred_while_its_layer_is_active() {
    let frame = at(&scene(1920, 1080, None), 3);
    let b = dirty(&frame);
    let centre = (b.x0 + b.x1) as i64 / 2;
    assert!((centre - 960).abs() < 12, "centred on the canvas: {b:?}");
    assert!(
        b.y0 > 380 && b.y1 < 620,
        "around the baseline at 540: {b:?}"
    );
    assert!(b.x1 - b.x0 <= 1640, "shrunk to the 1600 unit width: {b:?}");
    // White glyphs, fully opaque somewhere on the baseline row.
    let opaque = (b.x0..b.x1).any(|x| {
        let [r, g, bl, a] = frame.pixel(x, 520);
        a > 0.99 && r > 0.99 && g > 0.99 && bl > 0.99
    });
    assert!(opaque);
}

#[test]
fn the_title_fades_in() {
    let scene = scene(1920, 1080, None);
    let peak = |surface: &Surface| {
        let b = dirty(surface);
        let mut max = 0f32;
        for y in b.y0..b.y1 {
            for x in b.x0..b.x1 {
                max = max.max(surface.pixel(x, y)[3]);
            }
        }
        max
    };
    // The layer begins at 1 s; the fade lasts 12 frames at 30000/1001 fps.
    let early = scene.render(Rational::new(11, 10).unwrap()).unwrap();
    let full = at(&scene, 3);
    assert!(
        peak(&early) > 0.05 && peak(&early) < 0.9,
        "{}",
        peak(&early)
    );
    assert!(peak(&full) > 0.99);
}

#[test]
fn the_lower_third_sits_in_its_region() {
    let frame = at(&scene(1920, 1080, None), 8);
    let b = dirty(&frame);
    assert!(b.x0 >= 90 && b.x0 <= 100, "left edge of lower-band: {b:?}");
    assert!(b.y0 >= 840 && b.y1 <= 1000, "{b:?}");
    // The amber edge of the bar: #F59E0B, opaque.
    let [r, g, bl, a] = frame.pixel(100, 900);
    assert!(a > 0.99 && r > 0.8 && g > 0.3 && g < 0.4 && bl < 0.01);
}

#[test]
fn output_scales_with_the_display_not_the_canvas() {
    let hd = dirty(&at(&scene(1920, 1080, None), 8));
    let uhd = dirty(&at(&scene(3840, 2160, None), 8));
    for (small, large) in [
        (hd.x0, uhd.x0),
        (hd.y0, uhd.y0),
        (hd.x1, uhd.x1),
        (hd.y1, uhd.y1),
    ] {
        assert!(
            (small as i64 * 2 - large as i64).abs() <= 2,
            "{hd:?} {uhd:?}"
        );
    }
}

#[test]
fn a_language_changes_the_text() {
    let default = at(&scene(1920, 1080, None), 3).to_rgba8();
    let other_lang = {
        let source = std::fs::read_to_string(examples().join("workshop-vlog.gol")).unwrap();
        let doc = golf_core::parse(&source).unwrap();
        doc.languages()
            .into_iter()
            .map(str::to_string)
            .find(|l| Some(l.as_str()) != doc.lang())
            .expect("the example has a second language")
    };
    let other = at(&scene(1920, 1080, Some(&other_lang)), 3).to_rgba8();
    assert_ne!(default, other);
}

#[test]
fn a_portrait_display_selects_the_portrait_variant() {
    let landscape = scene(1920, 1080, None);
    let portrait = scene(1080, 1920, None);
    assert_eq!(landscape.variant(), None);
    assert!(portrait.variant().is_some());
    let b = dirty(&at(&portrait, 8));
    assert!(b.x1 <= 1080 && b.y1 <= 1920);
}

#[test]
fn the_example_uses_nothing_the_renderer_lacks() {
    assert_eq!(scene(1920, 1080, None).unsupported(), Vec::<String>::new());
}
