//! A C interface to the GOLF reference renderer, for player plugins.
//!
//! [`Overlay`] is one document read from a file, with its fonts and images
//! read from the same folder. `include/golf.h` declares the `golf_overlay_*`
//! functions that export it; build this crate as a static library and link
//! it into the plugin.

use std::ffi::{c_char, c_int, CStr, CString};
use std::path::{Path, PathBuf};

use golf_wasm::{Player, Prepare};

/// A document from a file, and the scene for the current size and language.
pub struct Overlay {
    player: Player,
    /// The document's folder, which its resources are relative to.
    base: PathBuf,
    languages: Vec<CString>,
    error: Option<CString>,
}

fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).expect("no NUL is left")
}

impl Overlay {
    /// Reads a document. A failure is kept for [`Overlay::error`].
    pub fn open(path: &Path) -> Overlay {
        let mut overlay = Overlay {
            player: Player::new(),
            base: path.parent().unwrap_or(Path::new("")).to_path_buf(),
            languages: Vec::new(),
            error: None,
        };
        let opened = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|source| overlay.player.open(&source));
        match opened {
            Ok(()) => {
                overlay.languages = overlay
                    .player
                    .languages()
                    .iter()
                    .map(|l| c_text(l))
                    .collect();
            }
            Err(message) => overlay.fail(&format!("{}: {message}", path.display())),
        }
        overlay
    }

    fn fail(&mut self, message: &str) {
        self.error = Some(c_text(message));
    }

    /// Why the last call failed, if it did.
    pub fn error(&self) -> Option<&CStr> {
        self.error.as_deref()
    }

    /// Prepares to draw at a size, in a language, reading the fonts and
    /// images the document names from its folder.
    pub fn prepare(&mut self, width: u32, height: u32, lang: Option<&str>) -> bool {
        self.error = None;
        loop {
            match self.player.prepare(width, height, lang) {
                Ok(()) => return true,
                // The document's checks have already made sure the path is
                // relative and stays in its folder.
                Err(Prepare::Missing(path)) => match std::fs::read(self.base.join(&path)) {
                    Ok(bytes) => self.player.add_resource(&path, bytes),
                    Err(e) => {
                        self.fail(&format!("{}: {e}", self.base.join(&path).display()));
                        return false;
                    }
                },
                Err(Prepare::Failed(message)) => {
                    self.fail(&message);
                    return false;
                }
            }
        }
    }

    /// Draws the frame at `num / den` seconds. `Some(true)` when the picture
    /// changed, `Some(false)` when it is the same as the last one drawn.
    pub fn render(&mut self, num: i64, den: i64) -> Option<bool> {
        self.error = None;
        match self.player.render(num.into(), den.into()) {
            Ok(changed) => Some(changed),
            Err(message) => {
                self.fail(&message);
                None
            }
        }
    }

    /// The last frame drawn, as straight-alpha RGBA.
    pub fn pixels(&self) -> &[u8] {
        self.player.pixels()
    }

    /// The rectangle of the last frame that has anything in it.
    pub fn dirty(&self) -> [u32; 4] {
        self.player.dirty()
    }
}

/// # Safety
/// `path` must be a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_open(path: *const c_char) -> *mut Overlay {
    let overlay = match CStr::from_ptr(path).to_str() {
        Ok(path) => Overlay::open(Path::new(path)),
        Err(_) => {
            let mut overlay = Overlay::open(Path::new(""));
            overlay.fail("the path is not UTF-8");
            overlay
        }
    };
    Box::into_raw(Box::new(overlay))
}

/// # Safety
/// `overlay` must come from [`golf_overlay_open`] and not have been freed.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_free(overlay: *mut Overlay) {
    if !overlay.is_null() {
        drop(Box::from_raw(overlay));
    }
}

/// # Safety
/// `overlay` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_error(overlay: *const Overlay) -> *const c_char {
    let overlay = &*overlay;
    match overlay.error() {
        Some(message) => message.as_ptr(),
        None => std::ptr::null(),
    }
}

/// # Safety
/// `overlay` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_languages(overlay: *const Overlay) -> usize {
    let overlay = &*overlay;
    overlay.languages.len()
}

/// # Safety
/// `overlay` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_language(
    overlay: *const Overlay,
    index: usize,
) -> *const c_char {
    let overlay = &*overlay;
    match overlay.languages.get(index) {
        Some(lang) => lang.as_ptr(),
        None => std::ptr::null(),
    }
}

/// # Safety
/// `overlay` must be live, and `lang` NULL or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_prepare(
    overlay: *mut Overlay,
    width: u32,
    height: u32,
    lang: *const c_char,
) -> c_int {
    let overlay = &mut *overlay;
    let lang = if lang.is_null() {
        None
    } else {
        match CStr::from_ptr(lang).to_str() {
            Ok(lang) => Some(lang),
            Err(_) => {
                overlay.fail("the language is not UTF-8");
                return 0;
            }
        }
    };
    overlay.prepare(width, height, lang).into()
}

/// # Safety
/// `overlay` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_render(overlay: *mut Overlay, num: i64, den: i64) -> c_int {
    let overlay = &mut *overlay;
    match overlay.render(num, den) {
        Some(true) => 1,
        Some(false) => 2,
        None => 0,
    }
}

/// # Safety
/// `overlay` must be live.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_pixels(overlay: *const Overlay) -> *const u8 {
    let overlay = &*overlay;
    let pixels = overlay.pixels();
    if pixels.is_empty() {
        std::ptr::null()
    } else {
        pixels.as_ptr()
    }
}

/// # Safety
/// `overlay` must be live, and `rectangle` must have room for four numbers.
#[no_mangle]
pub unsafe extern "C" fn golf_overlay_dirty(overlay: *const Overlay, rectangle: *mut u32) {
    let overlay = &*overlay;
    let dirty = overlay.dirty();
    std::ptr::copy_nonoverlapping(dirty.as_ptr(), rectangle, 4);
}

#[cfg(test)]
mod tests {
    use super::Overlay;
    use std::path::Path;

    fn example() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/workshop-vlog.gol")
    }

    #[test]
    fn opens_prepares_and_renders_an_example() {
        let mut overlay = Overlay::open(&example());
        assert!(overlay.error().is_none(), "{:?}", overlay.error());
        assert!(!overlay.languages.is_empty());
        assert!(overlay.prepare(320, 180, None), "{:?}", overlay.error());
        assert_eq!(overlay.render(2, 1), Some(true));
        assert_eq!(overlay.pixels().len(), 320 * 180 * 4);
        let [x0, y0, x1, y1] = overlay.dirty();
        assert!(x0 < x1 && y0 < y1 && x1 <= 320 && y1 <= 180);
        // The same frame again draws nothing.
        assert_eq!(overlay.render(2, 1), Some(false));
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let mut overlay = Overlay::open(Path::new("no/such/file.gol"));
        assert!(overlay.error().is_some());
        assert!(!overlay.prepare(320, 180, None));
    }
}
