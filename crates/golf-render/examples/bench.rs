//! Times the renderer on a document, frame by frame, as a player would use
//! it: `cargo run --release -p golf-render --example bench -- FILE WxH [LANG] [DUMP]`.
//! With DUMP, a directory, it also writes every sixth frame there as raw
//! RGBA, to compare two builds of the renderer pixel for pixel.
use std::path::Path;
use std::time::Instant;

use golf_core::Rational;
use golf_render::{Scene, SceneOptions, Surface};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let file = Path::new(&args[1]);
    let (w, h) = args[2].split_once('x').expect("WxH");
    let options = SceneOptions {
        width: w.parse().unwrap(),
        height: h.parse().unwrap(),
        lang: args.get(3).filter(|l| *l != "-").cloned(),
    };
    let doc = golf_core::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
    let dir = file.parent().unwrap();
    let scene = Scene::new(&doc, &options, &|p| std::fs::read(dir.join(p))).unwrap();

    // The clip twice over, as a looping player sees it: the first pass
    // also pays for everything that is set up once.
    let mut target = Surface::new(options.width, options.height);
    let mut pixels = Vec::new();
    let mut last_key = None;
    for pass in ["first", "second"] {
        // Twelve seconds at 30 frames a second, drawn the way a player draws:
        // one surface and one pixel buffer kept throughout, and no drawing at
        // all when a frame is the same picture as the last.
        let (mut total, mut worst, mut worst_at, mut skipped) = (0.0f64, 0.0f64, 0, 0);
        let mut by_second = [0.0f64; 12];
        for n in 0..360 {
            let pts = Rational::new(n, 30).unwrap();
            let start = Instant::now();
            let key = scene.frame_key(pts).unwrap();
            if last_key == Some(key) {
                skipped += 1;
            } else {
                let stale = target.dirty();
                target.clear();
                scene.render_onto(pts, &mut target).unwrap();
                target.to_rgba8_into(scene.colour_space(), &mut pixels, stale);
                last_key = Some(key);
            }
            let ms = start.elapsed().as_secs_f64() * 1e3;
            if let Some(dir) = args.get(4).filter(|_| n % 6 == 0) {
                std::fs::write(format!("{dir}/{n:03}.rgba"), &pixels).unwrap();
            }
            total += ms;
            by_second[n as usize / 30] += ms / 30.0;
            if ms > worst {
                (worst, worst_at) = (ms, n);
            }
        }
        println!(
            "{pass} pass, {}x{}: mean {:.2} ms, worst {:.2} ms at frame {}, {} of 360 frames unchanged",
            options.width,
            options.height,
            total / 360.0,
            worst,
            worst_at,
            skipped
        );
        let line: Vec<String> = by_second.iter().map(|ms| format!("{ms:.1}")).collect();
        println!("mean ms in each second: {}", line.join(" "));
    }
}
