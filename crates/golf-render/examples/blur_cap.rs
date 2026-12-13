//! Measures what a shadow's blur costs on this machine, to settle the blur
//! cap of the `core` profile: the largest blur every player must draw.
//!
//! `cargo run --release -p golf-render --example blur_cap -- [WxH ...]`
//!
//! It draws a line of text with a shadow that moves every frame, so nothing
//! can be kept from one frame to the next, at blurs from none to three
//! times the provisional cap, and prints the time a frame takes as a table
//! to paste into a report. `crates/golf-wasm/web/blur-cap.html` runs the
//! same documents in a browser; keep the two in step.
use std::time::Instant;

use golf_core::Rational;
use golf_render::{Scene, SceneOptions, Surface};

/// Blurs to time, as the canvas height divided by each. 90 is the
/// provisional cap; 0 stands for no blur.
const DIVISORS: [u32; 6] = [0, 180, 90, 60, 45, 30];
const FONT: &[u8] = include_bytes!("../../../examples/fonts/Inter-Bold.woff2");
const WARM_UP: i128 = 30;
const FRAMES: i128 = 120;

fn document(blur: f64) -> String {
    format!(
        r##"<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector" frameRate="30">
  <head><canvas width="1920" height="1080"/>
    <font id="f" family="Inter" weight="700" src="fonts/Inter-Bold.woff2"/>
    <style id="t" font="f" size="72" fill="#FFFFFF" filter="shadow(0, 4, {blur}, #000000CC)"/>
  </head>
  <body><layer begin="0s">
    <text style="t" x="200" y="500">A moving line of text with a shadow
      <animate attr="transform" from="translate(0, 0)" to="translate(300, 200)" dur="5s"/>
    </text>
  </layer></body>
</golf>"##
    )
}

/// Mean and worst milliseconds a frame, drawn as a player draws: one surface
/// and one pixel buffer kept throughout.
fn time(blur: f64, width: u32, height: u32) -> (f64, f64) {
    let doc = golf_core::parse(&document(blur)).unwrap();
    let options = SceneOptions {
        width,
        height,
        lang: None,
    };
    // The font is built in, so the program can be copied to a device alone.
    let scene = Scene::new(&doc, &options, &|_| Ok(FONT.to_vec())).unwrap();
    let mut target = Surface::new(width, height);
    let mut pixels = Vec::new();
    let (mut total, mut worst) = (0.0f64, 0.0f64);
    for n in 0..WARM_UP + FRAMES {
        let pts = Rational::new(n, 30).unwrap();
        let start = Instant::now();
        let stale = target.dirty();
        target.clear();
        scene.render_onto(pts, &mut target).unwrap();
        target.to_rgba8_into(scene.colour_space(), &mut pixels, stale);
        let ms = start.elapsed().as_secs_f64() * 1e3;
        if n >= WARM_UP {
            total += ms;
            worst = worst.max(ms);
        }
    }
    (total / FRAMES as f64, worst)
}

fn main() {
    let mut sizes: Vec<(u32, u32)> = std::env::args()
        .skip(1)
        .map(|a| {
            let (w, h) = a.split_once('x').expect("sizes are written WxH");
            (w.parse().expect("width"), h.parse().expect("height"))
        })
        .collect();
    if sizes.is_empty() {
        sizes = vec![(1280, 720), (1920, 1080), (3840, 2160)];
    }
    // `GOLF_THREADS=1` in the environment keeps the renderer to one.
    let threads = match golf_render::threads() {
        1 => "one thread".to_string(),
        n => format!("{n} threads"),
    };
    println!(
        "{} {}, {threads}, {FRAMES} frames a row",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    println!();
    println!("| Output | Blur (canvas height /) | Mean ms | Worst ms | Mean over no blur |");
    println!("| --- | --- | --- | --- | --- |");
    for (width, height) in sizes {
        let mut plain = 0.0;
        for divisor in DIVISORS {
            let blur = match divisor {
                0 => 0.0,
                d => 1080.0 / f64::from(d),
            };
            let (mean, worst) = time(blur, width, height);
            if divisor == 0 {
                plain = mean;
            }
            let name = match divisor {
                0 => "none".to_string(),
                90 => "90 (the cap)".to_string(),
                d => d.to_string(),
            };
            println!(
                "| {width}×{height} | {name} | {mean:.2} | {worst:.2} | {:+.2} |",
                mean - plain
            );
        }
    }
}
