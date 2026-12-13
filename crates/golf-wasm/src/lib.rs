//! The GOLF reference renderer for the browser.
//!
//! [`Player`] holds one document and draws its frames as RGBA pixels. The
//! `golf_*` functions export it from a WebAssembly module with a plain C
//! interface, so the page needs no generated glue: `web/golf-player.js` is
//! the JavaScript side.
//!
//! The module cannot fetch anything itself. Preparing a scene fails with
//! [`Prepare::Missing`] and the path of a font or image the document names;
//! the page fetches it, hands it over with [`Player::add_resource`] and
//! tries again.
//!
//! Links are the page's to follow. [`Player::links`] says where they are on
//! a frame and where each leads, and [`Player::hover`] says which one the
//! viewer is pointing at, so that it is drawn with its `hoverStyle`.
//!
//! Live updates are the page's to deliver. [`Player::update`] takes one
//! however it arrived, and frames from its time on are drawn with it.
//!
//! In the browser the graphics chip can composite the frames, straight onto
//! a canvas with a WebGL context: `golf_gl_start` gives the player one, and
//! `golf_render` then says when a frame went there and not into the pixels.
//! The calls to WebGL are the page's to make, as `golf_gl::web` describes.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;

use golf_core::{Document, Link, Live, Rational, Timeline, Update};
use golf_render::{LinkArea, LiveScene, Scene, SceneOptions, Surface};

/// Why a scene could not be prepared.
#[derive(Debug, PartialEq, Eq)]
pub enum Prepare {
    /// The document needs this resource, by the path written in it.
    Missing(String),
    /// Nothing the page can fix by fetching.
    Failed(String),
}

/// Where following a link takes the viewer.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A web address to open.
    Address(String),
    /// A time to seek the video to, in seconds of media time.
    Time(Rational),
}

/// A link a viewer can follow on a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerLink {
    /// What to call it for a viewer who cannot see it.
    pub label: Option<String>,
    /// The corners of its area in output pixels, in order round its edge.
    pub corners: [(f32, f32); 4],
    pub target: Target,
}

/// One document, its resources, and the scene for the current size and
/// language.
#[derive(Default)]
pub struct Player {
    doc: Option<Document>,
    resources: BTreeMap<String, Vec<u8>>,
    scene: Option<LiveScene>,
    /// The document as opened and the updates taken so far, to check each
    /// new one against whether or not a scene is prepared.
    live: Option<Live>,
    /// Every update taken, with the time it came at, to give to each scene
    /// prepared from now on: a new size or language starts a new scene.
    updates: Vec<(Update, Rational)>,
    /// Which of `links` the viewer is pointing at.
    hot: Option<usize>,
    /// The graphics chip, where the page has given a WebGL context.
    #[cfg(target_arch = "wasm32")]
    chip: Option<golf_gl::Compositor>,
    /// The chip could not draw this scene: the processor draws it.
    #[cfg(target_arch = "wasm32")]
    refused: bool,
    /// Whether the last frame went to the screen and not into `pixels`.
    on_screen: bool,
    /// The surface every frame is drawn on by the processor, kept from
    /// frame to frame, and made when the first is.
    target: Option<Surface>,
    /// [`Scene::frame_key`] of the frame in `pixels`: while the next frame's
    /// is the same, there is nothing to draw.
    drawn: Option<u64>,
    /// The last frame: straight-alpha RGBA, eight bits a sample.
    pixels: Vec<u8>,
    /// The rectangle of the last frame that has anything in it:
    /// `[x0, y0, x1, y1]`, all zero when the frame is empty.
    dirty: [u32; 4],
    /// The links [`Player::links`] last found, for [`Player::hover`] to
    /// pick one of.
    links: Vec<LinkArea>,
    /// Text for the page: an error message, a missing path, the languages,
    /// the links.
    text: String,
}

impl Player {
    pub fn new() -> Player {
        Player::default()
    }

    /// Reads a document. Errors `golf check` would report make this fail.
    pub fn open(&mut self, source: &str) -> Result<(), String> {
        self.scene = None;
        self.doc = None;
        self.live = None;
        self.updates.clear();
        self.hot = None;
        let doc = golf_core::parse(source).map_err(|d| d.to_string())?;
        let errors: Vec<String> = golf_core::check(&doc)
            .iter()
            .filter(|d| d.is_error())
            .map(ToString::to_string)
            .collect();
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        self.live = Some(Live::new(doc.clone()));
        self.doc = Some(doc);
        Ok(())
    }

    /// The document's default language, then every language with a string
    /// table, without repeats.
    pub fn languages(&self) -> Vec<String> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for lang in doc.lang().into_iter().chain(doc.languages()) {
            if !out.iter().any(|l| l == lang) {
                out.push(lang.to_string());
            }
        }
        out
    }

    /// Hands over a font or image, under the path the document names it by.
    pub fn add_resource(&mut self, path: &str, bytes: Vec<u8>) {
        self.resources.insert(path.to_string(), bytes);
    }

    /// Prepares to draw at an output size, in a language (`None` or empty
    /// for the document's own).
    pub fn prepare(&mut self, width: u32, height: u32, lang: Option<&str>) -> Result<(), Prepare> {
        let doc = self
            .doc
            .as_ref()
            .ok_or_else(|| Prepare::Failed("no document is open".into()))?;
        let options = SceneOptions {
            width,
            height,
            lang: lang.filter(|l| !l.is_empty()).map(str::to_string),
        };
        let missing = RefCell::new(None);
        let load = |path: &str| match self.resources.get(path) {
            Some(bytes) => Ok(bytes.clone()),
            None => {
                missing.borrow_mut().get_or_insert_with(|| path.to_string());
                Err(io::Error::new(io::ErrorKind::NotFound, "not loaded yet"))
            }
        };
        match Scene::new(doc, &options, &load) {
            Ok(scene) => {
                let mut scene = LiveScene::new(scene);
                for (update, pts) in &self.updates {
                    // Each was valid for the document as opened. One that
                    // this size's variant has made impossible is left out.
                    let _ = scene.update(update.clone(), *pts);
                }
                self.hot = None;
                self.scene = Some(scene);
                self.target = None;
                #[cfg(target_arch = "wasm32")]
                {
                    self.refused = false;
                }
                self.on_screen = false;
                self.drawn = None;
                self.pixels.clear();
                self.dirty = [0; 4];
                self.links.clear();
                Ok(())
            }
            Err(e) => Err(match missing.into_inner() {
                Some(path) => Prepare::Missing(path),
                None => Prepare::Failed(e.to_string()),
            }),
        }
    }

    /// Draws the frame at a presentation time of `num / den` seconds.
    /// Returns whether the picture changed: `false` means the frame is the
    /// same as the last one drawn, and nothing was drawn. A frame that
    /// changed is in [`Player::pixels`], unless [`Player::on_screen`] says
    /// the graphics chip put it on the screen.
    pub fn render(&mut self, num: i128, den: i128) -> Result<bool, String> {
        let Some(live) = &mut self.scene else {
            return Err("no scene is prepared".into());
        };
        let pts = Rational::new(num, den).ok_or("the time is not a number")?;
        if live.seek(pts).map_err(|e| e.to_string())? {
            // Another document: nothing kept from the last frame holds. The
            // link pointed at stays pointed at if it is still there.
            self.drawn = None;
            let scene = live.scene();
            let areas = scene.links(pts).map_err(|e| e.to_string())?;
            let kept = self.hot.filter(|&i| {
                matches!((self.links.get(i), areas.get(i)), (Some(a), Some(b)) if a.link == b.link)
            });
            scene.hover(kept.and_then(|i| areas.get(i)));
            self.hot = kept;
            self.links = areas;
        }
        let scene = live.scene();
        let key = scene.frame_key(pts).map_err(|e| e.to_string())?;
        if self.drawn == Some(key) {
            return Ok(false);
        }
        self.drawn = None;
        #[cfg(target_arch = "wasm32")]
        if let Some(chip) = self.chip.as_mut().filter(|_| !self.refused) {
            // What the chip cannot draw (an HDR document, a frame larger
            // than its textures) the processor draws, for the page to put
            // on the screen.
            if chip.draw(scene, pts, &golf_gl::Output::SCREEN).is_ok() {
                self.on_screen = true;
                self.drawn = Some(key);
                return Ok(true);
            }
            self.refused = true;
        }
        self.on_screen = false;
        let target = self
            .target
            .get_or_insert_with(|| Surface::new(scene.width(), scene.height()));
        let stale = target.dirty();
        target.clear();
        scene.render_onto(pts, target).map_err(|e| e.to_string())?;
        target.to_rgba8_into(scene.colour_space(), &mut self.pixels, stale);
        self.dirty = match target.dirty() {
            Some(b) => [b.x0, b.y0, b.x1, b.y1],
            None => [0; 4],
        };
        self.drawn = Some(key);
        Ok(true)
    }

    /// The links a viewer can follow on the frame at `num / den` seconds, in
    /// paint order: where two overlap, the later one is on top. Links that
    /// lead nowhere are left out.
    pub fn links(&mut self, num: i128, den: i128) -> Result<Vec<PlayerLink>, String> {
        let Some(live) = &mut self.scene else {
            return Err("no scene is prepared".into());
        };
        let pts = Rational::new(num, den).ok_or("the time is not a number")?;
        if live.seek(pts).map_err(|e| e.to_string())? {
            self.drawn = None;
            self.hot = None;
        }
        let scene = live.scene();
        let timeline = Timeline::build(scene.document()).map_err(|e| e.to_string())?;
        self.links.clear();
        let mut out = Vec::new();
        for area in scene.links(pts).map_err(|e| e.to_string())? {
            let target = match Link::parse(&area.link) {
                Ok(Link::Web(address)) => Target::Address(address.to_string()),
                Ok(link) => match timeline.link_pts(&link) {
                    Some(time) => Target::Time(time),
                    None => continue,
                },
                Err(_) => continue,
            };
            out.push(PlayerLink {
                label: area.label.clone(),
                corners: area.corners,
                target,
            });
            self.links.push(area);
        }
        Ok(out)
    }

    /// Says which link the viewer is pointing at or has the focus on, by its
    /// place in what [`Player::links`] last returned, or `None` for no
    /// link. That link is drawn with its `hoverStyle` from the next
    /// [`Player::render`] on.
    pub fn hover(&mut self, index: Option<usize>) {
        self.hot = index.filter(|&i| i < self.links.len());
        if let Some(live) = &self.scene {
            live.scene().hover(index.and_then(|i| self.links.get(i)));
        }
    }

    /// Takes live updates from their text, XML or JSON: one `<update>`, or
    /// `<updates>` holding several. One with no `at` holds from the frame at
    /// `num / den` seconds on, which the page gives as the frame on screen.
    /// An update that cannot be applied is refused whole; those before it in
    /// the text are kept, and the error says which was refused.
    pub fn update(&mut self, source: &str, num: i128, den: i128) -> Result<(), String> {
        let (Some(live), Some(doc)) = (&mut self.live, &self.doc) else {
            return Err("no document is open".into());
        };
        let pts = Rational::new(num, den).ok_or("the time is not a number")?;
        let offset = Timeline::build(doc).map_or(Rational::ZERO, |t| t.offset());
        for update in golf_core::parse_updates(source).map_err(|d| d.to_string())? {
            live.push(update.clone(), pts + offset)
                .map_err(|d| d.to_string())?;
            if let Some(scene) = &mut self.scene {
                let _ = scene.update(update.clone(), pts);
            }
            self.updates.push((update, pts));
        }
        Ok(())
    }

    /// Whether the last frame [`Player::render`] drew went straight to the
    /// screen, composited by the graphics chip. [`Player::pixels`] and
    /// [`Player::dirty`] then say nothing about it.
    pub fn on_screen(&self) -> bool {
        self.on_screen
    }

    /// Gives the player a WebGL context to draw frames on, by the number
    /// the page knows it by, in place of any it had. Returns what the
    /// context says of itself. On failure the player goes on drawing into
    /// [`Player::pixels`].
    #[cfg(target_arch = "wasm32")]
    pub fn start_gl(&mut self, context: u32) -> Result<String, String> {
        self.chip = None;
        self.refused = false;
        self.drawn = None;
        let chip = golf_gl::Compositor::new(golf_gl::web::Context::new(context))
            .map_err(|e| e.to_string())?;
        let says = chip.describe();
        self.chip = Some(chip);
        Ok(says)
    }

    /// The last frame the processor drew: `width * height * 4` bytes of
    /// straight-alpha RGBA, or nothing before the first such frame. From one frame
    /// to the next, only pixels inside the two frames' [`Player::dirty`]
    /// rectangles change.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The rectangle of the last frame that has anything in it, as
    /// `[x0, y0, x1, y1]`; all zero when the frame is empty.
    pub fn dirty(&self) -> [u32; 4] {
        self.dirty
    }
}

// The C interface. Text goes in as UTF-8 at a pointer with a length, in
// memory from `golf_alloc`; text comes out through `golf_text`. Functions
// that can fail return 1 for success and 0 for failure, with the reason in
// the text.

/// Allocates `len` bytes for the page to write into.
#[no_mangle]
pub extern "C" fn golf_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Frees memory from [`golf_alloc`].
///
/// # Safety
/// `ptr` must come from `golf_alloc(len)` and not have been freed.
#[no_mangle]
pub unsafe extern "C" fn golf_free(ptr: *mut u8, len: usize) {
    drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
}

#[no_mangle]
pub extern "C" fn golf_player_new() -> *mut Player {
    Box::into_raw(Box::new(Player::new()))
}

/// # Safety
/// `player` must come from [`golf_player_new`] and not have been freed.
#[no_mangle]
pub unsafe extern "C" fn golf_player_free(player: *mut Player) {
    drop(Box::from_raw(player));
}

unsafe fn text<'a>(ptr: *const u8, len: usize) -> Result<&'a str, String> {
    if len == 0 {
        return Ok("");
    }
    std::str::from_utf8(std::slice::from_raw_parts(ptr, len))
        .map_err(|_| "text is not UTF-8".to_string())
}

/// Opens a document from its source text.
///
/// # Safety
/// `player` must be live, and `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn golf_open(player: *mut Player, ptr: *const u8, len: usize) -> i32 {
    let player = &mut *player;
    match text(ptr, len).and_then(|source| player.open(source)) {
        Ok(()) => 1,
        Err(message) => {
            player.text = message;
            0
        }
    }
}

/// Puts the document's languages in the text, one to a line, the default
/// first.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_languages(player: *mut Player) {
    let player = &mut *player;
    player.text = player.languages().join("\n");
}

/// Hands over a resource. The module copies the bytes.
///
/// # Safety
/// `player` must be live, and both pointers must point at as many readable
/// bytes as their lengths say.
#[no_mangle]
pub unsafe extern "C" fn golf_add_resource(
    player: *mut Player,
    path: *const u8,
    path_len: usize,
    data: *const u8,
    data_len: usize,
) -> i32 {
    let player = &mut *player;
    match text(path, path_len) {
        Ok(path) => {
            let bytes = if data_len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(data, data_len).to_vec()
            };
            player.add_resource(path, bytes);
            1
        }
        Err(message) => {
            player.text = message;
            0
        }
    }
}

/// Prepares a scene. Returns 1 when ready, 2 when a resource is missing
/// (its path is in the text), 0 on any other failure.
///
/// # Safety
/// `player` must be live, and `lang` must point at `lang_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn golf_prepare(
    player: *mut Player,
    width: u32,
    height: u32,
    lang: *const u8,
    lang_len: usize,
) -> i32 {
    let player = &mut *player;
    let result = match text(lang, lang_len) {
        Ok(lang) => player.prepare(width, height, Some(lang)),
        Err(message) => Err(Prepare::Failed(message)),
    };
    match result {
        Ok(()) => 1,
        Err(Prepare::Missing(path)) => {
            player.text = path;
            2
        }
        Err(Prepare::Failed(message)) => {
            player.text = message;
            0
        }
    }
}

/// Draws the frame at `num / den` seconds. The numerator is a float so that
/// JavaScript can pass it without a BigInt; it must be a whole number.
/// Returns 1 when the picture changed and is in the pixels, 3 when it
/// changed and the graphics chip has put it on the canvas, 2 when it is the
/// same as the last frame drawn (nothing was drawn, and the pixels and the
/// dirty rectangle are as they were), and 0 on failure.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_render(player: *mut Player, num: f64, den: u32) -> i32 {
    let player = &mut *player;
    let result = if num.is_finite() && num.fract() == 0.0 && num.abs() < 9.0e15 {
        player.render(num as i128, den.into())
    } else {
        Err("the time is not a whole number of ticks".to_string())
    };
    match result {
        Ok(true) if player.on_screen() => 3,
        Ok(true) => 1,
        Ok(false) => 2,
        Err(message) => {
            player.text = message;
            0
        }
    }
}

/// Gives the player a WebGL context to draw frames on, by the number the
/// page knows it by: the first argument of every `golf_gl` import the module
/// then calls. Returns 1 with what the context says of itself in the text,
/// or 0 with why it cannot be used, and the player then draws into the
/// pixels as before. Call it again with a new number when the browser has
/// restored a lost context.
///
/// # Safety
/// `player` must be live.
#[cfg(target_arch = "wasm32")]
#[no_mangle]
pub unsafe extern "C" fn golf_gl_start(player: *mut Player, context: u32) -> i32 {
    let player = &mut *player;
    let (text, result) = match player.start_gl(context) {
        Ok(says) => (says, 1),
        Err(message) => (message, 0),
    };
    player.text = text;
    result
}

/// Writes `text` as a JSON string.
fn json_string(text: &str, out: &mut String) {
    use std::fmt::Write;
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The links as JSON: an array of objects, each with `label` (a string or
/// null), `corners` (eight numbers: x then y for each corner) and either
/// `address` (a string) or `time` (seconds, a number).
pub fn links_json(links: &[PlayerLink]) -> String {
    use std::fmt::Write;
    let mut out = String::from("[");
    for (i, link) in links.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"label\":");
        match &link.label {
            Some(label) => json_string(label, &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",\"corners\":[");
        for (n, (x, y)) in link.corners.iter().enumerate() {
            let _ = write!(out, "{}{x},{y}", if n > 0 { "," } else { "" });
        }
        match &link.target {
            Target::Address(address) => {
                out.push_str("],\"address\":");
                json_string(address, &mut out);
            }
            Target::Time(time) => {
                let _ = write!(out, "],\"time\":{}", time.to_f64());
            }
        }
        out.push('}');
    }
    out.push(']');
    out
}

/// Puts the links on the frame at `num / den` seconds in the text, as
/// [`links_json`] writes them. The numerator is a float, as for
/// [`golf_render`]. Returns 1 for success and 0 for failure.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_links(player: *mut Player, num: f64, den: u32) -> i32 {
    let player = &mut *player;
    let result = if num.is_finite() && num.fract() == 0.0 && num.abs() < 9.0e15 {
        player.links(num as i128, den.into())
    } else {
        Err("the time is not a whole number of ticks".to_string())
    };
    match result {
        Ok(links) => {
            player.text = links_json(&links);
            1
        }
        Err(message) => {
            player.text = message;
            0
        }
    }
}

/// Takes live updates from their text. One with no `at` holds from the
/// frame at `num / den` seconds on. Returns 1 when all were taken and 0 when
/// one was refused, with the reason in the text.
///
/// # Safety
/// `player` must be live, and `ptr` must point at `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn golf_update(
    player: *mut Player,
    ptr: *const u8,
    len: usize,
    num: f64,
    den: u32,
) -> i32 {
    let player = &mut *player;
    let result = if num.is_finite() && num.fract() == 0.0 && num.abs() < 9.0e15 {
        text(ptr, len).and_then(|source| player.update(source, num as i128, den.into()))
    } else {
        Err("the time is not a whole number of ticks".to_string())
    };
    match result {
        Ok(()) => 1,
        Err(message) => {
            player.text = message;
            0
        }
    }
}

/// Says which of the links [`golf_links`] last listed the viewer is
/// pointing at or has the focus on, counting from 0, or -1 for none.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_hover(player: *mut Player, index: i32) {
    let player = &mut *player;
    player.hover(usize::try_from(index).ok());
}

/// Where the last frame's pixels are. Valid until the next call that
/// renders or prepares.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_pixels(player: *const Player) -> *const u8 {
    let player = &*player;
    player.pixels.as_ptr()
}

/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_pixels_len(player: *const Player) -> usize {
    let player = &*player;
    player.pixels.len()
}

/// One edge of the last frame's dirty rectangle: 0 to 3 for x0, y0, x1, y1.
///
/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_dirty(player: *const Player, edge: u32) -> u32 {
    let player = &*player;
    player.dirty.get(edge as usize).copied().unwrap_or(0)
}

/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_text(player: *const Player) -> *const u8 {
    let player = &*player;
    player.text.as_ptr()
}

/// # Safety
/// `player` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_text_len(player: *const Player) -> usize {
    let player = &*player;
    player.text.len()
}
