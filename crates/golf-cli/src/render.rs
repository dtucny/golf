//! `golf frame` and `golf render`: drawing an overlay to a still image, and
//! compositing it onto a video through ffmpeg.

use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};

use clap::{Arg, ArgMatches, Command};
use golf_core::{Document, Rational, TimeValue};
use golf_render::{ColourSpace, Depth, Encoding, LiveScene, Scene, SceneOptions, Surface};

fn overlay_arg() -> Arg {
    Arg::new("file")
        .value_name("FILE")
        .help("The .gol, .golx or .golj overlay document")
        .required(true)
        .value_parser(clap::value_parser!(PathBuf))
}

fn size_arg() -> Arg {
    Arg::new("size")
        .long("size")
        .value_name("WxH")
        .help("Output size in pixels, such as 1920x1080")
}

fn lang_arg() -> Arg {
    Arg::new("lang")
        .long("lang")
        .value_name("TAG")
        .help("Language of the string table to show, such as fil")
}

pub fn updates_arg() -> Arg {
    Arg::new("updates")
        .long("updates")
        .value_name("FILE")
        .help("A file of live updates to apply, each from its `at` time on")
        .value_parser(clap::value_parser!(PathBuf))
}

fn scaler_arg() -> Arg {
    Arg::new("scaler")
        .long("scaler")
        .value_name("NAME")
        .default_value("bicubic")
        .help("How ffmpeg scales the video to the output size")
}

pub fn frame_command() -> Command {
    Command::new("frame")
        .about("Render one frame of an overlay to a PNG")
        .long_about(
            "Render one frame of an overlay to a PNG.\n\n\
             Without --video the PNG is the overlay alone on a transparent background, \
             at the canvas size unless --size is given. With --video, the frame of the \
             video at that time is scaled to the output size and the overlay is \
             composited over it.",
        )
        .arg(overlay_arg())
        .arg(updates_arg())
        .arg(
            Arg::new("time")
                .short('t')
                .long("time")
                .value_name("TIME")
                .required(true)
                .help("Media time of the frame: 12.5s, 300f or 00:00:12:15"),
        )
        .arg(
            Arg::new("output")
                .short('o')
                .long("output")
                .value_name("PNG")
                .required(true)
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(size_arg())
        .arg(lang_arg())
        .arg(
            Arg::new("video")
                .long("video")
                .value_name("VIDEO")
                .help("Composite over this video's frame at the same time")
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(scaler_arg())
        .arg(
            Arg::new("background")
                .long("background")
                .value_name("COLOUR")
                .conflicts_with("video")
                .help("Composite over a solid colour, such as #202020"),
        )
}

pub fn render_command() -> Command {
    Command::new("render")
        .about("Composite an overlay onto a video")
        .long_about(
            "Composite an overlay onto a video, using ffmpeg to decode and encode.\n\n\
             The video is decoded and scaled to the output size first, and the overlay is \
             then rendered at that size and composited in linear light, so the graphics \
             are as sharp as the output allows whatever the video's own resolution. \
             Audio is copied from the input.",
        )
        .arg(overlay_arg())
        .arg(updates_arg())
        .arg(
            Arg::new("video")
                .long("video")
                .value_name("VIDEO")
                .required(true)
                .help("The video to composite onto")
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(
            Arg::new("output")
                .short('o')
                .long("output")
                .value_name("VIDEO")
                .required(true)
                .value_parser(clap::value_parser!(PathBuf)),
        )
        .arg(size_arg().help("Output size in pixels; defaults to the video's size"))
        .arg(lang_arg())
        .arg(scaler_arg())
        .arg(
            Arg::new("codec")
                .long("codec")
                .value_name("NAME")
                .default_value("libx264")
                .help("ffmpeg video encoder"),
        )
        .arg(
            Arg::new("crf")
                .long("crf")
                .value_name("N")
                .default_value("18")
                .conflicts_with("bitrate")
                .help("Constant quality; lower is better"),
        )
        .arg(
            Arg::new("bitrate")
                .long("bitrate")
                .value_name("RATE")
                .help("Target video bitrate, such as 150k, instead of --crf"),
        )
        .arg(
            Arg::new("preset")
                .long("preset")
                .value_name("NAME")
                .default_value("medium")
                .help("Encoder speed preset"),
        )
}

/// A parsed overlay with the directory its resources are relative to.
struct Overlay {
    doc: Document,
    base: PathBuf,
}

fn load_overlay(path: &Path) -> Result<Overlay, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: cannot read file: {e}", path.display()))?;
    let doc = golf_core::parse(&source).map_err(|d| format!("{}:{d}", path.display()))?;
    let errors: Vec<_> = golf_core::check(&doc)
        .into_iter()
        .filter(|d| d.is_error())
        .collect();
    if let Some(first) = errors.first() {
        return Err(format!(
            "{}:{first}\n{} is not valid; run `golf check` for the full list",
            path.display(),
            path.display()
        ));
    }
    Ok(Overlay {
        doc,
        base: path.parent().unwrap_or(Path::new("")).to_path_buf(),
    })
}

fn scene(overlay: &Overlay, width: u32, height: u32, args: &ArgMatches) -> Result<Scene, String> {
    let options = SceneOptions {
        width,
        height,
        lang: args.get_one::<String>("lang").cloned(),
    };
    Scene::new(&overlay.doc, &options, &|src| {
        std::fs::read(overlay.base.join(src))
    })
    .map_err(|e| e.to_string())
}

/// Reads a file of live updates. Each must say when it holds from: nothing
/// carries a file's updates that could give them a time.
pub fn load_updates(path: &Path) -> Result<Vec<golf_core::Update>, String> {
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: cannot read file: {e}", path.display()))?;
    let updates =
        golf_core::parse_updates(&source).map_err(|d| format!("{}:{d}", path.display()))?;
    if let Some(update) = updates.iter().find(|u| u.at.is_none()) {
        return Err(format!(
            "{}:{}: an <update> in a file needs `at`",
            path.display(),
            update.pos
        ));
    }
    Ok(updates)
}

/// The scene with the updates of `--updates`, if any, taken.
fn live(scene: Scene, args: &ArgMatches) -> Result<LiveScene, String> {
    let mut live = LiveScene::new(scene);
    if let Some(path) = args.get_one::<PathBuf>("updates") {
        for update in load_updates(path)? {
            live.update(update, Rational::ZERO)
                .map_err(|d| format!("{}:{d}", path.display()))?;
        }
    }
    Ok(live)
}

/// How frames of a colour space travel to and from ffmpeg.
struct Pixels {
    depth: Depth,
    /// ffmpeg's name for packed RGB at that depth.
    format: &'static str,
    /// ffmpeg's names for the space: matrix, primaries, transfer.
    tags: [&'static str; 3],
    /// The Y'CbCr format to encode.
    encoded: &'static str,
}

fn pixels(space: ColourSpace) -> Pixels {
    let wide = |transfer| Pixels {
        depth: Depth::Sixteen,
        format: "rgb48le",
        tags: ["bt2020nc", "bt2020", transfer],
        encoded: "yuv420p10le",
    };
    match space.encoding {
        Encoding::Srgb | Encoding::Rec709 => Pixels {
            depth: Depth::Eight,
            format: "rgb24",
            tags: ["bt709", "bt709", "bt709"],
            encoded: "yuv420p",
        },
        Encoding::Rec2020 => wide("bt2020-10"),
        Encoding::Rec2020Pq => wide("smpte2084"),
        Encoding::Rec2020Hlg => wide("arib-std-b67"),
    }
}

/// Warns when the video's transfer characteristic is not the one the
/// overlay's colour space expects. The frames are composited as they are.
fn check_transfer(video: &Path, info: &VideoInfo, space: ColourSpace) {
    let expected = pixels(space).tags[2];
    let matches = match info.transfer.as_deref() {
        // Untagged video is taken to be what the overlay expects.
        None | Some("unknown") => true,
        Some(actual) if space.is_hdr() => actual == expected,
        // The SDR curves are close enough to composite on one another.
        Some(actual) => !matches!(actual, "smpte2084" | "arib-std-b67"),
    };
    if !matches {
        eprintln!(
            "golf: warning: {} has the transfer `{}`, but the overlay's colourSpace expects `{expected}`; colours will be wrong",
            video.display(),
            info.transfer.as_deref().unwrap_or("unknown"),
        );
    }
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let bad = || format!("`{text}` is not a size; expected WIDTHxHEIGHT, such as 1920x1080");
    let (w, h) = text.split_once(['x', 'X']).ok_or_else(bad)?;
    let w: u32 = w.trim().parse().map_err(|_| bad())?;
    let h: u32 = h.trim().parse().map_err(|_| bad())?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(bad());
    }
    Ok((w, h))
}

/// What ffprobe reports about a video's first video stream.
struct VideoInfo {
    width: u32,
    height: u32,
    /// Frames per second, as a ratio.
    rate: Rational,
    frames: Option<u64>,
    /// ffmpeg's name for the transfer characteristic, when tagged.
    transfer: Option<String>,
}

fn probe(video: &Path) -> Result<VideoInfo, String> {
    let output = Process::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg("stream=width,height,r_frame_rate,nb_frames,color_transfer")
        .args(["-of", "default=noprint_wrappers=1"])
        .arg(video)
        .output()
        .map_err(|e| format!("cannot run ffprobe: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffprobe could not read {}: {}",
            video.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
            .map(str::trim)
    };
    let missing = |name: &str| format!("{}: ffprobe reported no {name}", video.display());
    let width = field("width")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| missing("width"))?;
    let height = field("height")
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| missing("height"))?;
    let rate = field("r_frame_rate")
        .and_then(|v| {
            let (n, d) = v.split_once('/').unwrap_or((v, "1"));
            Rational::new(n.parse().ok()?, d.parse().ok()?)
        })
        .filter(|r| *r > Rational::ZERO)
        .ok_or_else(|| missing("frame rate"))?;
    Ok(VideoInfo {
        width,
        height,
        rate,
        frames: field("nb_frames").and_then(|v| v.parse().ok()),
        transfer: field("color_transfer").map(str::to_string),
    })
}

fn scale_filter(width: u32, height: u32, args: &ArgMatches) -> String {
    let scaler = args
        .get_one::<String>("scaler")
        .map_or("bicubic", String::as_str);
    format!("scale={width}:{height}:flags={scaler},setsar=1")
}

fn wait(mut child: Child, what: &str) -> Result<(), String> {
    let status = child.wait().map_err(|e| format!("{what}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

/// Writes a PNG from samples as the renderer produces them: 16-bit ones
/// little-endian. Only sRGB output is tagged; PNGs in other spaces carry no
/// colour information and need a viewer told what they are.
fn write_png(
    path: &Path,
    (width, height): (u32, u32),
    colour: png::ColorType,
    space: ColourSpace,
    depth: Depth,
    data: &[u8],
) -> Result<(), String> {
    let failed = |e: String| format!("{}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| failed(e.to_string()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(colour);
    if space.encoding == Encoding::Srgb {
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    let big_endian: Vec<u8>;
    let data = match depth {
        Depth::Eight => {
            encoder.set_depth(png::BitDepth::Eight);
            data
        }
        Depth::Sixteen => {
            encoder.set_depth(png::BitDepth::Sixteen);
            big_endian = data.chunks_exact(2).flat_map(|s| [s[1], s[0]]).collect();
            &big_endian
        }
    };
    let mut writer = encoder.write_header().map_err(|e| failed(e.to_string()))?;
    writer
        .write_image_data(data)
        .map_err(|e| failed(e.to_string()))
}

pub fn frame(args: &ArgMatches) -> Result<(), String> {
    let path: &PathBuf = args.get_one("file").expect("required");
    let output: &PathBuf = args.get_one("output").expect("required");
    let overlay = load_overlay(path)?;

    let time_text: &String = args.get_one("time").expect("required");
    let rate = match overlay.doc.frame_rate() {
        Some(Ok(rate)) => Some(rate),
        _ => None,
    };
    let pts = TimeValue::parse(time_text)
        .and_then(|t| t.resolve(rate))
        .map_err(|e| format!("--time: {e}"))?;

    let video: Option<&PathBuf> = args.get_one("video");
    let requested = args
        .get_one::<String>("size")
        .map(|s| parse_size(s))
        .transpose()?;
    let (width, height) = match (requested, video) {
        (Some(size), _) => size,
        (None, Some(video)) => {
            let info = probe(video)?;
            (info.width, info.height)
        }
        (None, None) => {
            let (w, h) = overlay
                .doc
                .canvas_size()
                .ok_or("the document has no canvas size; give --size")?;
            (w.round() as u32, h.round() as u32)
        }
    };

    let mut live = live(scene(&overlay, width, height, args)?, args)?;
    live.seek(pts).map_err(|e| e.to_string())?;
    let scene = live.scene();
    let space = scene.colour_space();
    let Pixels { depth, .. } = pixels(space);
    let size = (width, height);

    let backdrop = if let Some(video) = video {
        check_transfer(video, &probe(video)?, space);
        Some(grab_frame(video, pts, width, height, space, args)?)
    } else if let Some(background) = args.get_one::<String>("background") {
        let c = space.graphics8(parse_colour(background)?);
        let mut pixel = vec![0u8; 3 * depth.bytes()];
        let mut one = Surface::from_rgb(1, 1, &pixel, space, depth);
        one.fill([c[0], c[1], c[2], 1.0]);
        one.write_rgb(&mut pixel, space, depth);
        Some(pixel.repeat(width as usize * height as usize))
    } else {
        None
    };
    match backdrop {
        Some(mut frame) => {
            composite(scene, pts, &mut frame)?;
            write_png(output, size, png::ColorType::Rgb, space, depth, &frame)
        }
        None => {
            let surface = scene.render(pts).map_err(|e| e.to_string())?;
            let data = surface.to_rgba(space, depth);
            write_png(output, size, png::ColorType::Rgba, space, depth, &data)
        }
    }
}

/// Draws the overlay for the frame at `pts` over `frame`, packed RGB in the
/// scene's colour space.
fn composite(scene: &Scene, pts: Rational, frame: &mut [u8]) -> Result<(), String> {
    let space = scene.colour_space();
    let Pixels { depth, .. } = pixels(space);
    if scene.needs_backdrop() {
        // Blend modes must see the video: render onto the frame itself.
        let mut surface = Surface::from_rgb(scene.width(), scene.height(), frame, space, depth);
        scene
            .render_onto(pts, &mut surface)
            .map_err(|e| e.to_string())?;
        surface.write_rgb(frame, space, depth);
    } else {
        let surface = scene.render(pts).map_err(|e| e.to_string())?;
        surface.composite_over_rgb(frame, space, depth);
    }
    Ok(())
}

fn parse_colour(text: &str) -> Result<[u8; 4], String> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    match hex.len() {
        6 => Some([byte(0), byte(2), byte(4), Some(255)]),
        8 => Some([byte(0), byte(2), byte(4), byte(6)]),
        _ => None,
    }
    .and_then(|c| Some([c[0]?, c[1]?, c[2]?, c[3]?]))
    .ok_or_else(|| format!("`{text}` is not a colour; expected #RRGGBB"))
}

/// Decodes the frame of `video` shown at `pts`, scaled to the output size,
/// as packed RGB at the depth the colour space travels in.
fn grab_frame(
    video: &Path,
    pts: Rational,
    width: u32,
    height: u32,
    space: ColourSpace,
    args: &ArgMatches,
) -> Result<Vec<u8>, String> {
    let Pixels { depth, format, .. } = pixels(space);
    let output = Process::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{:.6}", pts.to_f64()), "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", &scale_filter(width, height, args)])
        .args(["-f", "rawvideo", "-pix_fmt", format, "-"])
        .output()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;
    let expected = width as usize * height as usize * 3 * depth.bytes();
    if !output.status.success() || output.stdout.len() != expected {
        return Err(format!(
            "ffmpeg could not decode a frame of {} at {:.3} s: {}",
            video.display(),
            pts.to_f64(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

pub fn render(args: &ArgMatches) -> Result<(), String> {
    let path: &PathBuf = args.get_one("file").expect("required");
    let video: &PathBuf = args.get_one("video").expect("required");
    let output: &PathBuf = args.get_one("output").expect("required");
    let overlay = load_overlay(path)?;
    let info = probe(video)?;
    let (width, height) = match args.get_one::<String>("size") {
        Some(size) => parse_size(size)?,
        None => (info.width, info.height),
    };
    if width % 2 != 0 || height % 2 != 0 {
        return Err(format!(
            "the output size {width}x{height} must be even for video encoding"
        ));
    }
    let mut live = live(scene(&overlay, width, height, args)?, args)?;
    let space = live.scene().colour_space();
    check_transfer(video, &info, space);
    let Pixels {
        depth,
        format,
        tags: [matrix, primaries, transfer],
        encoded,
    } = pixels(space);
    // x264 is the default, but wide-gamut and HDR output need a 10-bit
    // encoder: use x265 for those unless a codec was asked for.
    let codec_given = args.value_source("codec") == Some(clap::parser::ValueSource::CommandLine);
    let codec = match (codec_given, depth) {
        (false, Depth::Sixteen) => "libx265",
        _ => args.get_one::<String>("codec").expect("default").as_str(),
    };
    let rate = format!("{}/{}", info.rate.numer(), info.rate.denom());

    let mut decoder = Process::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(video)
        .args(["-map", "0:v:0", "-vf", &scale_filter(width, height, args)])
        .args(["-f", "rawvideo", "-pix_fmt", format, "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;

    let mut encode = Process::new("ffmpeg");
    encode
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", format])
        .args([
            "-s",
            &format!("{width}x{height}"),
            "-r",
            &rate,
            "-i",
            "-",
            "-i",
        ])
        .arg(video)
        .args(["-map", "0:v", "-map", "1:a?", "-c:a", "copy"])
        // Convert to video-range Y'CbCr with the space's own matrix and say
        // so in the file; ffmpeg would otherwise use BT.601 and leave it
        // untagged.
        .args([
            "-vf",
            &format!(
                "scale=out_color_matrix={}:out_range=tv,format={encoded},\
                 setparams=colorspace={matrix}:color_primaries={primaries}:\
                 color_trc={transfer}:range=tv",
                if matrix == "bt709" { "bt709" } else { "bt2020" }
            ),
        ])
        .args(["-colorspace", matrix, "-color_primaries", primaries])
        .args(["-color_trc", transfer])
        .args(["-c:v", codec])
        .args([
            "-preset",
            args.get_one::<String>("preset").expect("default"),
        ]);
    match args.get_one::<String>("bitrate") {
        Some(bitrate) => encode.args(["-b:v", bitrate]),
        None => encode.args(["-crf", args.get_one::<String>("crf").expect("default")]),
    };
    let mut encoder = encode
        .arg(output)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run ffmpeg: {e}"))?;

    let mut frames_in = decoder.stdout.take().expect("piped");
    let mut frames_out = BufWriter::new(encoder.stdin.take().expect("piped"));
    let mut frame = vec![0u8; width as usize * height as usize * 3 * depth.bytes()];
    let frame_time = Rational::ONE
        .checked_div(info.rate)
        .expect("rate is positive");
    let mut count: u64 = 0;
    let result = loop {
        match read_frame(&mut frames_in, &mut frame) {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(e) => break Err(format!("reading decoded video: {e}")),
        }
        let pts = frame_time * Rational::new(count.into(), 1).expect("non-zero");
        if let Err(e) = live.seek(pts) {
            break Err(e.to_string());
        }
        if let Err(e) = composite(live.scene(), pts, &mut frame) {
            break Err(e);
        }
        if let Err(e) = frames_out.write_all(&frame) {
            break Err(format!("writing to the encoder: {e}"));
        }
        count += 1;
        if count % 30 == 0 {
            match info.frames {
                Some(total) => eprint!("\r{count}/{total} frames"),
                None => eprint!("\r{count} frames"),
            }
        }
    };
    eprintln!("\r{count} frames rendered at {width}x{height}");
    drop(frames_in);
    let flushed = frames_out
        .flush()
        .map_err(|e| format!("writing to the encoder: {e}"));
    drop(frames_out);
    let decoded = wait(decoder, "ffmpeg (decoding)");
    let encoded = wait(encoder, "ffmpeg (encoding)");
    result?;
    flushed?;
    // A decoder cut short by an earlier failure is not the error to report.
    encoded?;
    decoded
}

/// Fills `frame` from the stream. Returns `false` at a clean end of stream.
fn read_frame(input: &mut impl Read, frame: &mut [u8]) -> std::io::Result<bool> {
    let mut filled = 0;
    while filled < frame.len() {
        match input.read(&mut frame[filled..])? {
            0 if filled == 0 => return Ok(false),
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => filled += n,
        }
    }
    Ok(true)
}
