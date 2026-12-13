//! What a shadow's blur costs with a graphics chip compositing through
//! `wgpu`: the same documents as the `blur_cap` example of `golf-render`
//! and the `blur_cap_gl` example of `golf-gl`, timed the same way, for
//! comparing the three on one machine.
//!
//! `cargo run --release -p golf-wgpu --example blur_cap_wgpu -- [WxH ...]`
//!
//! A frame is drawn on a texture of the benchmark's own, as a player would
//! draw on the screen, and timed until the chip has finished it. The
//! picture is not read back. "Processor" is the time until the frame's
//! commands are handed over: what a player's thread is busy for.
use std::time::Instant;

use golf_core::Rational;
use golf_render::{Scene, SceneOptions};
use golf_wgpu::{wgpu, Compositor, Output};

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

/// Mean milliseconds a frame, and the mean the processor is busy for.
fn time(compositor: &mut Compositor, blur: f64, width: u32, height: u32) -> (f64, f64) {
    let doc = golf_core::parse(&document(blur)).unwrap();
    let options = SceneOptions {
        width,
        height,
        lang: None,
    };
    let scene = Scene::new(&doc, &options, &|_| Ok(FONT.to_vec())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let texture = compositor
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let output = Output {
        view: &view,
        format,
        premultiplied: true,
    };
    let (mut total, mut busy) = (0.0f64, 0.0f64);
    for n in 0..WARM_UP + FRAMES {
        let pts = Rational::new(n, 30).unwrap();
        let start = Instant::now();
        compositor.draw(&scene, pts, &output).unwrap();
        let handed_over = start.elapsed().as_secs_f64() * 1e3;
        compositor.finish().unwrap();
        let finished = start.elapsed().as_secs_f64() * 1e3;
        if n >= WARM_UP {
            total += finished;
            busy += handed_over;
        }
    }
    (total / FRAMES as f64, busy / FRAMES as f64)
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
        sizes = vec![(1280, 720), (1920, 1080)];
    }
    let (device, queue) = golf_wgpu::headless().expect("a graphics device");
    let mut compositor = Compositor::new(&device, &queue).expect("a compositor");
    println!("{}, {FRAMES} frames a row", compositor.describe());
    println!();
    println!("| Output | Blur (canvas height /) | Mean ms | Processor ms | Mean over no blur |");
    println!("| --- | --- | --- | --- | --- |");
    for (width, height) in sizes {
        let mut plain = 0.0;
        for divisor in DIVISORS {
            let blur = match divisor {
                0 => 0.0,
                d => 1080.0 / f64::from(d),
            };
            let (mean, busy) = time(&mut compositor, blur, width, height);
            if divisor == 0 {
                plain = mean;
            }
            let name = match divisor {
                0 => "none".to_string(),
                90 => "90 (the cap)".to_string(),
                d => d.to_string(),
            };
            println!(
                "| {width}×{height} | {name} | {mean:.2} | {busy:.2} | {:+.2} |",
                mean - plain
            );
        }
    }
}
