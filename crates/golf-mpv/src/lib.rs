//! GOLF overlays in mpv.
//!
//! This is an mpv C plugin: a shared library mpv loads with `--script`, or
//! from its `scripts` folder. When a video opens it looks for a `.gol` file
//! of the same name beside it, and draws that document's frames over the
//! picture with mpv's `overlay-add` command, at the size the picture has in
//! the window.
//!
//! mpv calls [`mpv_open_cplugin`] on a thread of the plugin's own, after
//! filling in the `pfn_mpv_*` pointers below with its client functions
//! (mpv 0.37 and later). Everything else happens in [`Plugin`].

#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use golf_wasm::{Player, Prepare};

mod picture;

// The part of mpv's client API this plugin uses. mpv looks each pointer up
// by name when it loads the library and sets it before calling the plugin.

#[repr(C)]
pub struct Handle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct PropertyEvent {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct ClientMessage {
    count: c_int,
    args: *const *const c_char,
}

const FORMAT_NONE: c_int = 0;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_CLIENT_MESSAGE: c_int = 16;
const EVENT_PROPERTY_CHANGE: c_int = 22;

type WaitEvent = unsafe extern "C" fn(*mut Handle, f64) -> *mut Event;
type ObserveProperty = unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int;
type GetProperty = unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int;
type GetPropertyString = unsafe extern "C" fn(*mut Handle, *const c_char) -> *mut c_char;
type Free = unsafe extern "C" fn(*mut c_void);
type Command = unsafe extern "C" fn(*mut Handle, *const *const c_char) -> c_int;
type ClientName = unsafe extern "C" fn(*mut Handle) -> *const c_char;

#[no_mangle]
pub static mut pfn_mpv_wait_event: Option<WaitEvent> = None;
#[no_mangle]
pub static mut pfn_mpv_observe_property: Option<ObserveProperty> = None;
#[no_mangle]
pub static mut pfn_mpv_get_property: Option<GetProperty> = None;
#[no_mangle]
pub static mut pfn_mpv_get_property_string: Option<GetPropertyString> = None;
#[no_mangle]
pub static mut pfn_mpv_free: Option<Free> = None;
#[no_mangle]
pub static mut pfn_mpv_command: Option<Command> = None;
#[no_mangle]
pub static mut pfn_mpv_client_name: Option<ClientName> = None;

/// mpv's client functions, once it has set them all.
#[derive(Clone, Copy)]
struct Api {
    handle: *mut Handle,
    wait_event: WaitEvent,
    observe_property: ObserveProperty,
    get_property: GetProperty,
    get_property_string: GetPropertyString,
    free: Free,
    command: Command,
    client_name: ClientName,
}

impl Api {
    /// # Safety
    /// Call only from `mpv_open_cplugin`, with the handle it was given.
    unsafe fn new(handle: *mut Handle) -> Option<Api> {
        Some(Api {
            handle,
            wait_event: pfn_mpv_wait_event?,
            observe_property: pfn_mpv_observe_property?,
            get_property: pfn_mpv_get_property?,
            get_property_string: pfn_mpv_get_property_string?,
            free: pfn_mpv_free?,
            command: pfn_mpv_command?,
            client_name: pfn_mpv_client_name?,
        })
    }

    fn observe(&self, name: &str, format: c_int) {
        let name = CString::new(name).expect("a property name has no NUL");
        unsafe { (self.observe_property)(self.handle, 0, name.as_ptr(), format) };
    }

    fn text(&self, name: &str) -> Option<String> {
        let name = CString::new(name).ok()?;
        unsafe {
            let value = (self.get_property_string)(self.handle, name.as_ptr());
            if value.is_null() {
                return None;
            }
            let text = CStr::from_ptr(value).to_string_lossy().into_owned();
            (self.free)(value.cast());
            Some(text)
        }
    }

    fn whole(&self, name: &str) -> Option<i64> {
        let name = CString::new(name).ok()?;
        let mut value = 0i64;
        let status = unsafe {
            (self.get_property)(
                self.handle,
                name.as_ptr(),
                FORMAT_INT64,
                (&raw mut value).cast(),
            )
        };
        (status >= 0).then_some(value)
    }

    fn number(&self, name: &str) -> Option<f64> {
        let name = CString::new(name).ok()?;
        let mut value = 0f64;
        let status = unsafe {
            (self.get_property)(
                self.handle,
                name.as_ptr(),
                FORMAT_DOUBLE,
                (&raw mut value).cast(),
            )
        };
        (status >= 0).then_some(value)
    }

    /// Runs an mpv command. Returns whether mpv accepted it.
    fn run(&self, args: &[&str]) -> bool {
        let Ok(owned) = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let mut pointers: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        pointers.push(std::ptr::null());
        unsafe { (self.command)(self.handle, pointers.as_ptr()) >= 0 }
    }

    /// A line in mpv's terminal output.
    fn say(&self, message: &str) {
        self.run(&["print-text", &format!("golf: {message}")]);
    }

    /// A line on the screen for a moment.
    fn show(&self, message: &str) {
        self.run(&["show-text", message]);
    }

    fn name(&self) -> String {
        unsafe {
            CStr::from_ptr((self.client_name)(self.handle))
                .to_string_lossy()
                .into_owned()
        }
    }
}

/// The overlay's slot among mpv's 64. High, to stay clear of scripts that
/// count up from zero.
const SLOT: &str = "57";

/// Where the picture sits in the window, in window pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Place {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

struct Plugin {
    api: Api,
    player: Player,
    /// The open document's folder, which its fonts and images are relative to.
    base: Option<PathBuf>,
    languages: Vec<String>,
    lang: Option<String>,
    visible: bool,
    place: Option<Place>,
    /// The size frames are drawn at: the picture's, or smaller when the
    /// picture has more pixels than `max_pixels`, for mpv to scale up.
    drawn: Option<(u32, u32)>,
    max_pixels: u64,
    /// How many frames ahead of mpv's position to draw while playing.
    lead: f64,
    frame: picture::Frame,
    shown: bool,
}

impl Plugin {
    fn option(&self, key: &str) -> Option<String> {
        let wanted = format!("{}-{key}", self.api.name());
        let all = self.api.text("script-opts")?;
        all.split(',').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == wanted || name == format!("golf-{key}")).then(|| value.to_string())
        })
    }

    /// Looks for the playing file's overlay and opens it.
    fn file_loaded(&mut self) {
        self.close();
        if let Some(max) = self.option("max-pixels").and_then(|v| v.parse().ok()) {
            self.max_pixels = max;
        }
        if let Some(lead) = self.option("lead").and_then(|v| v.parse().ok()) {
            self.lead = lead;
        }
        self.lang = self.option("lang");
        let path = match self.option("file") {
            Some(named) => Some(self.absolute(&named)),
            None => self.sidecar(),
        };
        if let Some(path) = path {
            self.open(&path);
        }
    }

    fn absolute(&self, path: &str) -> PathBuf {
        let path = Path::new(path);
        if path.is_absolute() {
            return path.to_path_buf();
        }
        match self.api.text("working-directory") {
            Some(dir) => Path::new(&dir).join(path),
            None => path.to_path_buf(),
        }
    }

    /// The `.gol`, `.golx` or `.golj` file with the video's name, beside it,
    /// if there is one.
    fn sidecar(&self) -> Option<PathBuf> {
        let video = self.absolute(&self.api.text("path")?);
        ["gol", "golx", "golj"]
            .into_iter()
            .map(|extension| video.with_extension(extension))
            .find(|overlay| *overlay != video && overlay.is_file())
    }

    fn open(&mut self, path: &Path) {
        self.close();
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(e) => return self.api.say(&format!("{}: {e}", path.display())),
        };
        if let Err(message) = self.player.open(&source) {
            return self.api.say(&format!("{}: {message}", path.display()));
        }
        self.base = Some(path.parent().unwrap_or(Path::new("")).to_path_buf());
        self.languages = self.player.languages();
        if let Some(lang) = &self.lang {
            if !self.languages.iter().any(|l| l == lang) {
                self.lang = None;
            }
        }
        self.api.say(&format!("showing {}", path.display()));
        self.update();
    }

    fn close(&mut self) {
        self.player = Player::new();
        self.base = None;
        self.languages.clear();
        self.drawn = None;
        self.hide();
    }

    fn hide(&mut self) {
        if self.shown {
            self.api.run(&["overlay-remove", SLOT]);
            self.shown = false;
        }
    }

    /// Reads where the picture is in the window. Returns whether it moved.
    fn measure(&mut self) -> bool {
        let get = |name: &str| self.api.whole(&format!("osd-dimensions/{name}"));
        let place = (|| {
            let (w, h) = (get("w")?, get("h")?);
            let (left, right, top, bottom) = (get("ml")?, get("mr")?, get("mt")?, get("mb")?);
            let place = Place {
                x: left,
                y: top,
                width: w - left - right,
                height: h - top - bottom,
            };
            (place.width > 0 && place.height > 0).then_some(place)
        })();
        let moved = place != self.place;
        self.place = place;
        moved
    }

    /// Prepares the document for the picture's size and the chosen language.
    fn prepare(&mut self) -> bool {
        let (Some(place), Some(base)) = (self.place, self.base.clone()) else {
            return false;
        };
        // Draw no more pixels than the limit; mpv scales the result up.
        let pixels = (place.width * place.height) as f64;
        let shrink = (self.max_pixels as f64 / pixels).sqrt().min(1.0);
        let width = ((place.width as f64 * shrink).round() as u32).max(1);
        let height = ((place.height as f64 * shrink).round() as u32).max(1);
        loop {
            match self.player.prepare(width, height, self.lang.as_deref()) {
                Ok(()) => break,
                // A font or an image: the document's checks have already
                // made sure the path is relative and stays in its folder.
                Err(Prepare::Missing(path)) => match std::fs::read(base.join(&path)) {
                    Ok(bytes) => self.player.add_resource(&path, bytes),
                    Err(e) => {
                        self.api
                            .say(&format!("{}: {e}", base.join(&path).display()));
                        self.base = None;
                        return false;
                    }
                },
                Err(Prepare::Failed(message)) => {
                    self.api.say(&message);
                    self.base = None;
                    return false;
                }
            }
        }
        self.drawn = Some((width, height));
        self.frame.resize(width, height);
        true
    }

    /// Draws the overlay for the frame on screen, if it differs from the
    /// one already there.
    fn update(&mut self) {
        if self.base.is_none() || !self.visible {
            return self.hide();
        }
        if (self.measure() || self.drawn.is_none()) && !self.prepare() {
            return self.hide();
        }
        let (Some(place), Some((width, height))) = (self.place, self.drawn) else {
            return self.hide();
        };
        let Some(mut time) = self.api.number("time-pos") else {
            return;
        };
        // While playing, what is handed to mpv now reaches the screen with
        // a later frame, so draw for that frame. Paused, draw for this one.
        if self.lead != 0.0 && self.api.text("pause").as_deref() == Some("no") {
            if let Some(fps) = self.api.number("container-fps").filter(|fps| *fps > 0.0) {
                time += self.lead / fps;
            }
        }
        // In microseconds, and half a millisecond on, so that a time that
        // falls a hair short of a frame's start still lands in that frame.
        let ticks = (time.max(0.0) * 1e6).round() as i128 + 500;
        match self.player.render(ticks, 1_000_000) {
            Ok(true) => {}
            Ok(false) if self.shown || self.frame.is_empty() => return,
            Ok(false) => {}
            Err(message) => {
                self.api.say(&message);
                return self.hide();
            }
        }
        let [x0, y0, x1, y1] = self.player.dirty();
        self.frame.take(self.player.pixels(), [x0, y0, x1, y1]);
        if self.frame.is_empty() {
            return self.hide();
        }
        // Only the part of the frame with anything in it goes to mpv.
        let (w, h) = (x1 - x0, y1 - y0);
        let scale_x = place.width as f64 / width as f64;
        let scale_y = place.height as f64 / height as f64;
        let stride = width as usize * 4;
        let args = [
            "overlay-add".to_string(),
            SLOT.to_string(),
            (place.x + (x0 as f64 * scale_x).round() as i64).to_string(),
            (place.y + (y0 as f64 * scale_y).round() as i64).to_string(),
            format!("&{}", self.frame.address()),
            (y0 as usize * stride + x0 as usize * 4).to_string(),
            "bgra".to_string(),
            w.to_string(),
            h.to_string(),
            stride.to_string(),
            ((w as f64 * scale_x).round() as i64).max(1).to_string(),
            ((h as f64 * scale_y).round() as i64).max(1).to_string(),
        ];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.shown = self.api.run(&args);
    }

    /// Draws again from nothing: after a change of language, size or
    /// visibility.
    fn redraw(&mut self) {
        self.drawn = None;
        self.hide();
        self.update();
    }

    fn cycle_language(&mut self) {
        if self.languages.len() < 2 {
            return self.api.show("GOLF overlay: one language only");
        }
        let now = self
            .lang
            .as_ref()
            .and_then(|lang| self.languages.iter().position(|l| l == lang))
            .unwrap_or(0);
        let next = self.languages[(now + 1) % self.languages.len()].clone();
        self.api.show(&format!("GOLF overlay language: {next}"));
        self.lang = Some(next);
        self.redraw();
    }

    fn toggle(&mut self) {
        self.visible = !self.visible;
        self.api.show(if self.visible {
            "GOLF overlay: on"
        } else {
            "GOLF overlay: off"
        });
        self.redraw();
    }

    fn message(&mut self, args: &[String]) {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            // A key: mpv sends the binding's name and whether the key went
            // down, repeated or came up.
            ["key-binding", name, state, ..] => {
                if state.starts_with('d') || state.starts_with('p') {
                    match *name {
                        "toggle" => self.toggle(),
                        "cycle-language" => self.cycle_language(),
                        _ => {}
                    }
                }
            }
            ["toggle"] => self.toggle(),
            ["cycle-language"] => self.cycle_language(),
            ["language", lang] => {
                if self.languages.iter().any(|l| l == lang) {
                    self.lang = Some(lang.to_string());
                    self.redraw();
                } else {
                    self.api
                        .say(&format!("the overlay has no language `{lang}`"));
                }
            }
            ["load", path] => {
                let path = self.absolute(path);
                self.open(&path);
            }
            ["unload"] => self.close(),
            _ => {}
        }
    }

    fn run(&mut self) {
        let api = self.api;
        api.observe("time-pos", FORMAT_DOUBLE);
        api.observe("osd-dimensions", FORMAT_NONE);
        api.observe("pause", FORMAT_FLAG);
        // Keys, in a section of their own so that input.conf can override them.
        let name = api.name();
        api.run(&[
            "define-section",
            "golf-keys",
            &format!(
                "Alt+g script-binding {name}/toggle\nAlt+l script-binding {name}/cycle-language\n"
            ),
            "default",
        ]);
        api.run(&[
            "enable-section",
            "golf-keys",
            "allow-hide-cursor+allow-vo-dragging",
        ]);
        loop {
            let event = unsafe { &*(api.wait_event)(api.handle, -1.0) };
            match event.id {
                EVENT_SHUTDOWN => break,
                EVENT_FILE_LOADED => self.file_loaded(),
                EVENT_END_FILE => self.close(),
                EVENT_PROPERTY_CHANGE => {
                    let property = unsafe { &*(event.data as *const PropertyEvent) };
                    let _ = (property.name, property.format, property.data);
                    self.update();
                }
                EVENT_CLIENT_MESSAGE => {
                    let message = unsafe { &*(event.data as *const ClientMessage) };
                    let args: Vec<String> = (0..message.count.max(0) as usize)
                        .map(|i| unsafe {
                            CStr::from_ptr(*message.args.add(i))
                                .to_string_lossy()
                                .into_owned()
                        })
                        .collect();
                    self.message(&args);
                }
                _ => {}
            }
        }
        self.hide();
    }
}

/// mpv's entry point for a C plugin. Returns when mpv shuts down.
///
/// # Safety
/// For mpv to call, with a live client handle.
#[no_mangle]
pub unsafe extern "C" fn mpv_open_cplugin(handle: *mut Handle) -> c_int {
    let Some(api) = Api::new(handle) else {
        eprintln!("golf: this mpv is too old for the plugin; it needs mpv 0.37 or later");
        return -1;
    };
    let mut plugin = Plugin {
        api,
        player: Player::new(),
        base: None,
        languages: Vec::new(),
        lang: None,
        visible: true,
        place: None,
        drawn: None,
        max_pixels: 2560 * 1440,
        lead: 1.0,
        frame: picture::Frame::default(),
        shown: false,
    };
    plugin.run();
    0
}
