//! An OpenFX plugin that draws a GOLF document, for DaVinci Resolve and
//! other OpenFX hosts.
//!
//! As an effect on a clip (the filter context) it draws the document over
//! the clip's picture, at the time the host gives each frame, which is the
//! clip's own time: cutting or trimming the clip does not move the
//! graphics against the picture. As a generator it gives the graphics
//! alone, with alpha.
//!
//! The reference renderer draws every frame, on the processor, eight bits
//! a sample in the document's own encoding, and the plugin composites that
//! over the host's picture as the host gives it: bytes, sixteen-bit words
//! or floats. The host's picture is taken to be in the same encoding.
//!
//! The interface is OpenFX's C one, declared by hand in [`ofx`]: the plugin
//! needs no more of it than a few dozen names and three tables of
//! functions.

use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use golf_wasm::{Player, Prepare};

mod dialog;
pub mod ofx;
use ofx::*;

/// The parameters, by the names a project file keeps them under.
const FILE: &CStr = c"file";
const BROWSE: &CStr = c"browse";
const LANGUAGE: &CStr = c"language";
const LANGUAGES: &CStr = c"languages";
const OFFSET: &CStr = c"offset";
const STATUS: &CStr = c"status";

static HOST: AtomicPtr<OfxHost> = AtomicPtr::new(ptr::null_mut());
static PROPERTIES: AtomicPtr<PropertySuite> = AtomicPtr::new(ptr::null_mut());
static EFFECTS: AtomicPtr<ImageEffectSuite> = AtomicPtr::new(ptr::null_mut());
static PARAMETERS: AtomicPtr<ParameterSuite> = AtomicPtr::new(ptr::null_mut());

/// The host's tables of functions, fetched when the plugin is loaded.
#[derive(Clone, Copy)]
struct Suites {
    properties: &'static PropertySuite,
    effects: &'static ImageEffectSuite,
    parameters: &'static ParameterSuite,
}

fn suites() -> Option<Suites> {
    // SAFETY: each pointer is null or one the host gave for a suite of
    // that name, which the host keeps for as long as the plugin is loaded.
    unsafe {
        Some(Suites {
            properties: PROPERTIES.load(Ordering::Acquire).as_ref()?,
            effects: EFFECTS.load(Ordering::Acquire).as_ref()?,
            parameters: PARAMETERS.load(Ordering::Acquire).as_ref()?,
        })
    }
}

/// A property set of the host's.
#[derive(Clone, Copy)]
struct Props {
    suite: &'static PropertySuite,
    handle: Handle,
}

// SAFETY, for every method: `handle` is a property set the host gave and
// has not yet taken back, and names are NUL-terminated.
impl Props {
    fn set_str(self, name: &CStr, index: c_int, value: &CStr) {
        unsafe { (self.suite.set_string)(self.handle, name.as_ptr(), index, value.as_ptr()) };
    }

    fn set_int(self, name: &CStr, index: c_int, value: c_int) {
        unsafe { (self.suite.set_int)(self.handle, name.as_ptr(), index, value) };
    }

    fn set_double(self, name: &CStr, index: c_int, value: c_double) {
        unsafe { (self.suite.set_double)(self.handle, name.as_ptr(), index, value) };
    }

    fn reset(self, name: &CStr) {
        unsafe { (self.suite.reset)(self.handle, name.as_ptr()) };
    }

    fn set_pointer(self, name: &CStr, value: *mut c_void) {
        unsafe { (self.suite.set_pointer)(self.handle, name.as_ptr(), 0, value) };
    }

    fn int(self, name: &CStr, index: c_int) -> Option<c_int> {
        let mut value = 0;
        let status = unsafe { (self.suite.get_int)(self.handle, name.as_ptr(), index, &mut value) };
        (status == kOfxStatOK).then_some(value)
    }

    fn double(self, name: &CStr, index: c_int) -> Option<c_double> {
        let mut value = 0.0;
        let status =
            unsafe { (self.suite.get_double)(self.handle, name.as_ptr(), index, &mut value) };
        (status == kOfxStatOK).then_some(value)
    }

    fn pointer(self, name: &CStr) -> Option<*mut c_void> {
        let mut value = ptr::null_mut();
        let status = unsafe { (self.suite.get_pointer)(self.handle, name.as_ptr(), 0, &mut value) };
        (status == kOfxStatOK).then_some(value)
    }

    fn string(self, name: &CStr) -> Option<String> {
        let mut value: *mut c_char = ptr::null_mut();
        let status = unsafe { (self.suite.get_string)(self.handle, name.as_ptr(), 0, &mut value) };
        if status != kOfxStatOK || value.is_null() {
            return None;
        }
        // SAFETY: the host's string is good until the next call to it.
        Some(
            unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn rect(self, name: &CStr) -> Option<RectI> {
        Some(RectI {
            x1: self.int(name, 0)?,
            y1: self.int(name, 1)?,
            x2: self.int(name, 2)?,
            y2: self.int(name, 3)?,
        })
    }
}

/// What an effect on the timeline keeps: the document and what draws it.
struct Instance {
    player: Player,
    /// Whether there is a picture to draw over.
    filter: bool,
    /// The file that is open, with when it was last written: a file that
    /// is edited is read again.
    file: String,
    written: Option<SystemTime>,
    /// Why the file could not be used.
    error: Option<String>,
    /// The size and language the player is ready to draw.
    prepared: Option<(u32, u32, String)>,
}

// SAFETY: the player holds counted references that are not safe to share,
// but all of them are inside it, and an instance is only ever reached
// through its mutex, so one thread at a time has the whole of it.
unsafe impl Send for Instance {}

impl Instance {
    /// Makes `file` the open document, reading it if it is another file
    /// than last time or has been written since.
    fn open(&mut self, file: &str) {
        let written = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        if file == self.file && written == self.written {
            return;
        }
        self.file = file.to_string();
        self.written = written;
        self.prepared = None;
        self.player = Player::new();
        self.error = if file.is_empty() {
            Some("Choose a .gol file".to_string())
        } else {
            std::fs::read_to_string(file)
                .map_err(|e| format!("{file}: {e}"))
                .and_then(|source| self.player.open(&source))
                .err()
        };
    }

    /// Makes the player ready to draw at a size in a language, reading the
    /// fonts and images the document names from beside it.
    fn prepare(&mut self, width: u32, height: u32, lang: &str) -> bool {
        if self.error.is_some() {
            return false;
        }
        if self
            .prepared
            .as_ref()
            .is_some_and(|p| (p.0, p.1, p.2.as_str()) == (width, height, lang))
        {
            return true;
        }
        let base = PathBuf::from(&self.file);
        let base = base.parent().map(PathBuf::from).unwrap_or_default();
        // A resource is asked for once: one that is still missing after
        // it was handed over would otherwise be asked for for ever.
        let mut handed: Vec<String> = Vec::new();
        loop {
            match self.player.prepare(width, height, Some(lang)) {
                Ok(()) => {
                    self.prepared = Some((width, height, lang.to_string()));
                    return true;
                }
                Err(Prepare::Missing(path)) if handed.contains(&path) => {
                    self.error = Some(format!("{path}: could not be used"));
                    return false;
                }
                Err(Prepare::Missing(path)) => match std::fs::read(base.join(&path)) {
                    Ok(bytes) => {
                        self.player.add_resource(&path, bytes);
                        handed.push(path);
                    }
                    Err(e) => {
                        self.error = Some(format!("{path}: {e}"));
                        return false;
                    }
                },
                Err(Prepare::Failed(message)) => {
                    self.error = Some(message);
                    return false;
                }
            }
        }
    }

    /// What to tell whoever chose the file.
    fn status(&self) -> String {
        match &self.error {
            Some(error) => error.lines().next().unwrap_or_default().to_string(),
            None => match self.player.languages() {
                languages if languages.is_empty() => "Loaded".to_string(),
                languages => format!("Loaded. Languages: {}", languages.join(", ")),
            },
        }
    }
}

/// The plugin as the host finds it.
struct Described(OfxPlugin);

// SAFETY: it is never written to, and its pointers are to constants.
unsafe impl Sync for Described {}

static PLUGIN: Described = Described(OfxPlugin {
    plugin_api: kOfxImageEffectPluginApi.as_ptr(),
    api_version: 1,
    plugin_identifier: c"graphics.overlaid.golf".as_ptr(),
    plugin_version_major: 0,
    plugin_version_minor: 1,
    set_host,
    main_entry,
});

/// How many plugins the library holds.
#[no_mangle]
pub extern "C" fn OfxGetNumberOfPlugins() -> c_int {
    1
}

/// The `nth` plugin of the library.
#[no_mangle]
pub extern "C" fn OfxGetPlugin(nth: c_int) -> *const OfxPlugin {
    if nth == 0 {
        &PLUGIN.0
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn set_host(host: *mut OfxHost) {
    HOST.store(host, Ordering::Release);
}

unsafe extern "C" fn main_entry(
    action: *const c_char,
    handle: *const c_void,
    in_args: Handle,
    out_args: Handle,
) -> Status {
    if action.is_null() {
        return kOfxStatFailed;
    }
    // SAFETY: the host gives the action as a NUL-terminated string.
    let action = unsafe { CStr::from_ptr(action) };
    // A panic must not cross into the host.
    catch_unwind(AssertUnwindSafe(|| {
        act(action, handle as Handle, in_args, out_args)
    }))
    .unwrap_or(kOfxStatFailed)
}

/// Where notes on what the host asks are kept, when they are kept: the
/// file `GOLF_OFX_LOG` names, or `golf-ofx.log` in the temporary folder
/// when somebody has put one there.
fn log() -> Option<&'static Mutex<(std::fs::File, u32)>> {
    static LOG: OnceLock<Option<Mutex<(std::fs::File, u32)>>> = OnceLock::new();
    LOG.get_or_init(|| {
        let path = match std::env::var_os("GOLF_OFX_LOG") {
            Some(path) => PathBuf::from(path),
            None => {
                let path = std::env::temp_dir().join("golf-ofx.log");
                path.exists().then_some(path)?
            }
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        Some(Mutex::new((file, 0)))
    })
    .as_ref()
}

/// Keeps a note, when notes are kept. No more than a few hundred are, so
/// that a long render does not fill a disk.
fn note(text: impl FnOnce() -> String) {
    use std::io::Write;
    let Some(log) = log() else { return };
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if log.1 < 600 {
        log.1 += 1;
        let _ = writeln!(log.0, "{}", text());
    }
}

fn act(action: &CStr, effect: Handle, in_args: Handle, out_args: Handle) -> Status {
    let status = act_on(action, effect, in_args, out_args);
    note(|| format!("{} -> {status}", action.to_string_lossy()));
    status
}

fn act_on(action: &CStr, effect: Handle, in_args: Handle, out_args: Handle) -> Status {
    if action == kOfxActionLoad {
        return load();
    }
    if action == kOfxActionUnload {
        return kOfxStatOK;
    }
    let Some(suites) = suites() else {
        return kOfxStatFailed;
    };
    let props = |handle| Props {
        suite: suites.properties,
        handle,
    };
    let mut own = ptr::null_mut();
    // SAFETY: for every action but load and unload the handle is an
    // effect or its description.
    if unsafe { (suites.effects.get_property_set)(effect, &mut own) } != kOfxStatOK {
        return kOfxStatFailed;
    }
    let own = props(own);
    if action == kOfxActionDescribe {
        describe(own)
    } else if action == kOfxImageEffectActionDescribeInContext {
        describe_in_context(suites, effect, props(in_args))
    } else if action == kOfxActionCreateInstance {
        let filter = own.string(kOfxImageEffectPropContext).as_deref()
            == kOfxImageEffectContextFilter.to_str().ok();
        let instance = Box::new(Mutex::new(Instance {
            player: Player::new(),
            filter,
            file: String::new(),
            written: None,
            error: Some("Choose a .gol file".to_string()),
            prepared: None,
        }));
        own.set_pointer(kOfxPropInstanceData, Box::into_raw(instance).cast());
        // A project that is opened again has the file already: the list
        // of its languages is made anew, and what is chosen is left.
        let file = text(suites, effect, FILE, None);
        if !file.is_empty() {
            with(own, |instance| instance.open(&file));
            list_languages(suites, effect, own);
        }
        kOfxStatOK
    } else if action == kOfxActionDestroyInstance {
        if let Some(data) = own.pointer(kOfxPropInstanceData).filter(|p| !p.is_null()) {
            own.set_pointer(kOfxPropInstanceData, ptr::null_mut());
            // SAFETY: the pointer is the one `Box::into_raw` gave when the
            // instance was made, and is forgotten above.
            drop(unsafe { Box::from_raw(data.cast::<Mutex<Instance>>()) });
        }
        kOfxStatOK
    } else if action == kOfxActionInstanceChanged {
        changed(suites, effect, own, props(in_args))
    } else if action == kOfxImageEffectActionRender {
        render(suites, effect, own, props(in_args))
    } else if action == kOfxImageEffectActionGetRegionOfDefinition {
        region(own, props(out_args))
    } else if action == kOfxImageEffectActionGetClipPreferences {
        // The picture changes from frame to frame though no parameter does.
        props(out_args).set_int(kOfxImageEffectFrameVarying, 0, 1);
        if own.string(kOfxImageEffectPropContext).as_deref()
            == kOfxImageEffectContextGenerator.to_str().ok()
        {
            props(out_args).set_str(
                kOfxImageEffectPropPreMultiplication,
                0,
                kOfxImagePreMultiplied,
            );
            props(out_args).set_str(kOfxImageClipPropComponentsOutput, 0, kOfxImageComponentRGBA);
        }
        kOfxStatOK
    } else {
        kOfxStatReplyDefault
    }
}

/// Runs something on an effect's instance, which is locked meanwhile.
///
/// Nothing run here may call the host. A host may answer a call by
/// calling the plugin again before it returns, when a parameter is set
/// for one, and that call would wait for the lock this one holds.
fn with<T>(own: Props, run: impl FnOnce(&mut Instance) -> T) -> Option<T> {
    let data = own.pointer(kOfxPropInstanceData).filter(|p| !p.is_null())?;
    // SAFETY: the pointer is the one made when the instance was, and the
    // host does not destroy an instance while it is acting on it.
    let instance = unsafe { &*data.cast::<Mutex<Instance>>() };
    let mut instance = instance.lock().unwrap_or_else(|e| e.into_inner());
    Some(run(&mut instance))
}

fn load() -> Status {
    // SAFETY: the host pointer is the one given to `set_host`, good while
    // the plugin is loaded; a suite it gives is a table of that suite's
    // functions, good as long.
    unsafe {
        let Some(host) = HOST.load(Ordering::Acquire).as_ref() else {
            return kOfxStatFailed;
        };
        let fetch = |name: &CStr| (host.fetch_suite)(host.host, name.as_ptr(), 1);
        PROPERTIES.store(fetch(kOfxPropertySuite) as *mut _, Ordering::Release);
        EFFECTS.store(fetch(kOfxImageEffectSuite) as *mut _, Ordering::Release);
        PARAMETERS.store(fetch(kOfxParameterSuite) as *mut _, Ordering::Release);
    }
    if suites().is_some() {
        kOfxStatOK
    } else {
        kOfxStatErrMissingHostFeature
    }
}

fn describe(own: Props) -> Status {
    own.set_str(kOfxPropLabel, 0, c"GOLF Overlay");
    own.set_str(kOfxImageEffectPluginPropGrouping, 0, c"GOLF");
    own.set_str(
        kOfxPropPluginDescription,
        0,
        c"Draws a GOLF (Graphics Overlaid Layer Format) document: titles, captions and motion graphics kept as a file beside the video.",
    );
    own.set_str(
        kOfxImageEffectPropSupportedContexts,
        0,
        kOfxImageEffectContextFilter,
    );
    own.set_str(
        kOfxImageEffectPropSupportedContexts,
        1,
        kOfxImageEffectContextGenerator,
    );
    own.set_str(
        kOfxImageEffectPropSupportedPixelDepths,
        0,
        kOfxBitDepthFloat,
    );
    own.set_str(
        kOfxImageEffectPropSupportedPixelDepths,
        1,
        kOfxBitDepthShort,
    );
    own.set_str(kOfxImageEffectPropSupportedPixelDepths, 2, kOfxBitDepthByte);
    // One frame of an instance at a time: the instance is behind a lock.
    own.set_str(
        kOfxImageEffectPluginRenderThreadSafety,
        0,
        kOfxImageEffectRenderInstanceSafe,
    );
    own.set_int(kOfxImageEffectPluginPropHostFrameThreading, 0, 0);
    // Whole frames, all of one size and depth.
    own.set_int(kOfxImageEffectPropSupportsTiles, 0, 0);
    own.set_int(kOfxImageEffectPropSupportsMultiResolution, 0, 0);
    own.set_int(kOfxImageEffectPropSupportsMultipleClipDepths, 0, 0);
    kOfxStatOK
}

fn describe_in_context(suites: Suites, effect: Handle, in_args: Props) -> Status {
    let props = |handle| Props {
        suite: suites.properties,
        handle,
    };
    let filter = in_args.string(kOfxImageEffectPropContext).as_deref()
        == kOfxImageEffectContextFilter.to_str().ok();
    let mut names = vec![kOfxImageEffectOutputClipName];
    if filter {
        names.push(kOfxImageEffectSimpleSourceClipName);
    }
    for name in names {
        let mut clip = ptr::null_mut();
        // SAFETY: the effect is the description the host is asking about.
        if unsafe { (suites.effects.clip_define)(effect, name.as_ptr(), &mut clip) } != kOfxStatOK {
            return kOfxStatFailed;
        }
        props(clip).set_str(
            kOfxImageEffectPropSupportedComponents,
            0,
            kOfxImageComponentRGBA,
        );
    }

    let mut set = ptr::null_mut();
    // SAFETY: as above.
    if unsafe { (suites.effects.get_param_set)(effect, &mut set) } != kOfxStatOK {
        return kOfxStatFailed;
    }
    let define = |kind: &CStr, name: &CStr, label: &CStr, hint: &CStr| {
        let mut made = ptr::null_mut();
        // SAFETY: the set is the description's, and the names are constants.
        unsafe { (suites.parameters.define)(set, kind.as_ptr(), name.as_ptr(), &mut made) };
        let made = props(made);
        if !made.handle.is_null() {
            made.set_str(kOfxPropLabel, 0, label);
            made.set_str(kOfxParamPropHint, 0, hint);
            made.set_int(kOfxParamPropAnimates, 0, 0);
        }
        made
    };
    let file = define(
        kOfxParamTypeString,
        FILE,
        c"GOLF file",
        c"The .gol or .golj document to draw. Its fonts and images are read from beside it.",
    );
    file.set_str(kOfxParamPropStringMode, 0, kOfxParamStringIsFilePath);
    // A host may show a file's path as no more than a box to type in.
    define(
        kOfxParamTypePushButton,
        BROWSE,
        c"Browse...",
        c"Choose the document with the system's file dialog.",
    );
    // The list is filled when a file is chosen. A host that does not
    // show a list that changes still has the tag to type.
    let languages = define(
        kOfxParamTypeChoice,
        LANGUAGES,
        c"Language",
        c"The document's languages. Choosing one writes its tag below.",
    );
    languages.set_str(kOfxParamPropChoiceOption, 0, OWN);
    languages.set_int(kOfxParamPropDefault, 0, 0);
    let language = define(
        kOfxParamTypeString,
        LANGUAGE,
        c"Language tag",
        c"A language the document has a string table for, such as fr. Empty for the document's own.",
    );
    language.set_str(kOfxParamPropStringMode, 0, kOfxParamStringIsSingleLine);
    let offset = define(
        kOfxParamTypeDouble,
        OFFSET,
        c"Start at (seconds)",
        c"The document's time at the clip's first frame.",
    );
    offset.set_double(kOfxParamPropDefault, 0, 0.0);
    let status = define(
        kOfxParamTypeString,
        STATUS,
        c"Status",
        c"Whether the document was read, and the languages it has.",
    );
    status.set_str(kOfxParamPropStringMode, 0, kOfxParamStringIsSingleLine);
    status.set_int(kOfxParamPropEnabled, 0, 0);
    status.set_int(kOfxParamPropEvaluateOnChange, 0, 0);
    status.set_int(kOfxParamPropPersistant, 0, 0);
    kOfxStatOK
}

/// A parameter of an effect.
fn parameter(suites: Suites, effect: Handle, name: &CStr) -> Option<Handle> {
    let (mut set, mut found) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: the effect is one the host is acting on.
    unsafe {
        if (suites.effects.get_param_set)(effect, &mut set) != kOfxStatOK {
            return None;
        }
        let status =
            (suites.parameters.get_handle)(set, name.as_ptr(), &mut found, ptr::null_mut());
        (status == kOfxStatOK && !found.is_null()).then_some(found)
    }
}

/// A string parameter's value: at a time while rendering, and as it
/// stands otherwise.
fn text(suites: Suites, effect: Handle, name: &CStr, time: Option<f64>) -> String {
    let Some(found) = parameter(suites, effect, name) else {
        return String::new();
    };
    let mut value: *const c_char = ptr::null();
    // SAFETY: a string parameter gives a pointer to a string that is good
    // until the next call to the host.
    unsafe {
        let status = match time {
            Some(time) => (suites.parameters.get_value_at_time)(found, time, &mut value),
            None => (suites.parameters.get_value)(found, &mut value),
        };
        if status != kOfxStatOK || value.is_null() {
            return String::new();
        }
        CStr::from_ptr(value).to_string_lossy().into_owned()
    }
}

/// A parameter was changed: when it is the file or the language, say how
/// the file reads.
fn changed(suites: Suites, effect: Handle, own: Props, in_args: Props) -> Status {
    if in_args.string(kOfxPropType).as_deref() != kOfxTypeParameter.to_str().ok() {
        return kOfxStatReplyDefault;
    }
    let name = in_args.string(kOfxPropName).unwrap_or_default();
    if name == BROWSE.to_str().unwrap_or_default() {
        let chosen = dialog::choose(&text(suites, effect, FILE, None))
            .and_then(|path| CString::new(path).ok());
        if let (Some(chosen), Some(file)) = (chosen, parameter(suites, effect, FILE)) {
            // SAFETY: a string parameter takes a NUL-terminated string.
            // The host then says the file has changed, which is when it
            // is read.
            unsafe { (suites.parameters.set_value)(file, chosen.as_ptr()) };
        }
        return kOfxStatOK;
    }
    if name == LANGUAGES.to_str().unwrap_or_default() {
        // Only a person's choice: the plugin sets the list itself to keep
        // it in step with the tag, and is told of that too.
        if in_args.string(kOfxPropChangeReason).as_deref() != kOfxChangeUserEdited.to_str().ok() {
            return kOfxStatReplyDefault;
        }
        let languages = with(own, |instance| instance.player.languages()).unwrap_or_default();
        let chosen = chosen(suites, effect).unwrap_or(0) as usize;
        let tag = chosen.checked_sub(1).and_then(|i| languages.get(i));
        let tag = CString::new(tag.cloned().unwrap_or_default()).unwrap_or_default();
        if let Some(language) = parameter(suites, effect, LANGUAGE) {
            // SAFETY: a string parameter takes a NUL-terminated string.
            unsafe { (suites.parameters.set_value)(language, tag.as_ptr()) };
        }
        return kOfxStatOK;
    }
    if name == LANGUAGE.to_str().unwrap_or_default() {
        show_language(suites, effect, own);
        return kOfxStatOK;
    }
    if name != FILE.to_str().unwrap_or_default() {
        return kOfxStatReplyDefault;
    }
    let file = text(suites, effect, FILE, None);
    let Some(says) = with(own, |instance| {
        instance.open(&file);
        instance.status()
    }) else {
        return kOfxStatFailed;
    };
    let says = CString::new(says.replace('\0', " ")).unwrap_or_default();
    if let Some(status) = parameter(suites, effect, STATUS) {
        // SAFETY: a string parameter takes a NUL-terminated string.
        unsafe { (suites.parameters.set_value)(status, says.as_ptr()) };
    }
    list_languages(suites, effect, own);
    show_language(suites, effect, own);
    kOfxStatOK
}

/// The first entry of the list of languages.
const OWN: &CStr = c"The document's own";

/// Which entry of the list of languages is chosen.
fn chosen(suites: Suites, effect: Handle) -> Option<c_int> {
    let list = parameter(suites, effect, LANGUAGES)?;
    let mut value: c_int = 0;
    // SAFETY: a choice parameter writes one int.
    let status = unsafe { (suites.parameters.get_value)(list, &mut value as *mut c_int) };
    (status == kOfxStatOK).then_some(value)
}

/// Fills the list of languages from the open document.
fn list_languages(suites: Suites, effect: Handle, own: Props) {
    let languages = with(own, |instance| instance.player.languages()).unwrap_or_default();
    let Some(list) = parameter(suites, effect, LANGUAGES) else {
        return;
    };
    let mut props = ptr::null_mut();
    // SAFETY: the parameter is one of the effect's.
    if unsafe { (suites.parameters.get_property_set)(list, &mut props) } != kOfxStatOK {
        return;
    }
    let props = Props {
        suite: suites.properties,
        handle: props,
    };
    props.reset(kOfxParamPropChoiceOption);
    props.set_str(kOfxParamPropChoiceOption, 0, OWN);
    for (index, language) in languages.iter().enumerate() {
        if let Ok(language) = CString::new(language.as_str()) {
            props.set_str(kOfxParamPropChoiceOption, index as c_int + 1, &language);
        }
    }
}

/// Makes the list of languages show the language whose tag is written.
fn show_language(suites: Suites, effect: Handle, own: Props) {
    let languages = with(own, |instance| instance.player.languages()).unwrap_or_default();
    let tag = text(suites, effect, LANGUAGE, None);
    let entry = languages
        .iter()
        .position(|language| *language == tag.trim())
        .map_or(0, |i| i as c_int + 1);
    if chosen(suites, effect) == Some(entry) {
        return;
    }
    if let Some(list) = parameter(suites, effect, LANGUAGES) {
        // SAFETY: a choice parameter takes one int.
        unsafe { (suites.parameters.set_value)(list, entry) };
    }
}

/// A generator's picture is the project's frame.
fn region(own: Props, out_args: Props) -> Status {
    if own.string(kOfxImageEffectPropContext).as_deref()
        != kOfxImageEffectContextGenerator.to_str().ok()
    {
        return kOfxStatReplyDefault;
    }
    let size = (
        own.double(kOfxImageEffectPropProjectSize, 0),
        own.double(kOfxImageEffectPropProjectSize, 1),
    );
    let (Some(width), Some(height)) = size else {
        return kOfxStatReplyDefault;
    };
    if width <= 0.0 || height <= 0.0 {
        return kOfxStatReplyDefault;
    }
    let x = own
        .double(kOfxImageEffectPropProjectOffset, 0)
        .unwrap_or(0.0);
    let y = own
        .double(kOfxImageEffectPropProjectOffset, 1)
        .unwrap_or(0.0);
    for (index, value) in [x, y, x + width, y + height].into_iter().enumerate() {
        out_args.set_double(kOfxImageEffectPropRegionOfDefinition, index as c_int, value);
    }
    kOfxStatOK
}

/// A frame rate as a fraction: 23.976 is 24000/1001.
fn rate(fps: f64) -> (i128, i128) {
    if !(fps.is_finite() && fps > 0.0) {
        return (24, 1);
    }
    if (fps - fps.round()).abs() < 1e-6 {
        return (fps.round() as i128, 1);
    }
    let ntsc = fps * 1.001;
    if (ntsc - ntsc.round()).abs() < 1e-3 {
        return (ntsc.round() as i128 * 1000, 1001);
    }
    ((fps * 1000.0).round() as i128, 1000)
}

/// The document's time, in seconds as a fraction, at a host's time in
/// frames, with the offset in seconds added.
pub fn document_time(time: f64, fps: f64, offset: f64) -> (i128, i128) {
    let (num, den) = rate(fps);
    let frames = (time * 1000.0).round() as i128;
    let offset = (offset * 1000.0).round() as i128;
    (frames * den + offset * num, 1000 * num)
}

/// One of the host's pictures.
struct Image {
    handle: Handle,
    release: unsafe extern "C" fn(Handle) -> Status,
    data: *mut u8,
    bounds: RectI,
    row_bytes: isize,
    depth: Depth,
}

#[derive(Clone, Copy, PartialEq)]
enum Depth {
    Byte,
    Short,
    Float,
}

impl Depth {
    fn bytes(self) -> usize {
        match self {
            Depth::Byte => 1,
            Depth::Short => 2,
            Depth::Float => 4,
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the handle is an image the host gave and still holds.
        unsafe { (self.release)(self.handle) };
    }
}

impl Image {
    /// A clip's picture at a time, when it has one of four samples a
    /// pixel in a depth the plugin said it takes.
    fn fetch(suites: Suites, clip: Handle, time: f64) -> Option<Image> {
        let mut handle = ptr::null_mut();
        // SAFETY: the clip is one of the effect being rendered.
        let status =
            unsafe { (suites.effects.clip_get_image)(clip, time, ptr::null(), &mut handle) };
        if status != kOfxStatOK || handle.is_null() {
            note(|| format!("  no picture at {time}: status {status}"));
            return None;
        }
        let props = Props {
            suite: suites.properties,
            handle,
        };
        note(|| {
            format!(
                "  picture: data {:?} bounds {:?} row bytes {:?} depth {:?} components {:?} premultiplication {:?}",
                props.pointer(kOfxImagePropData).map(|p| !p.is_null()),
                props.rect(kOfxImagePropBounds),
                props.int(kOfxImagePropRowBytes, 0),
                props.string(kOfxImageEffectPropPixelDepth),
                props.string(kOfxImageEffectPropComponents),
                props.string(kOfxImageEffectPropPreMultiplication),
            )
        });
        // From here the picture is handed back whatever happens.
        let mut image = Image {
            handle,
            release: suites.effects.clip_release_image,
            data: ptr::null_mut(),
            bounds: RectI::default(),
            row_bytes: 0,
            depth: Depth::Byte,
        };
        image.data = props.pointer(kOfxImagePropData)?.cast();
        image.bounds = props.rect(kOfxImagePropBounds)?;
        image.row_bytes = props.int(kOfxImagePropRowBytes, 0)? as isize;
        let depth = props.string(kOfxImageEffectPropPixelDepth)?;
        image.depth = [
            (kOfxBitDepthByte, Depth::Byte),
            (kOfxBitDepthShort, Depth::Short),
            (kOfxBitDepthFloat, Depth::Float),
        ]
        .into_iter()
        .find(|(name, _)| name.to_str().ok() == Some(depth.as_str()))?
        .1;
        // DaVinci Resolve says a generator's picture has no components at
        // all, though it has four samples a pixel: its rows are believed
        // then, when they are long enough to hold four.
        let components = props.string(kOfxImageEffectPropComponents);
        let width = i64::from(image.bounds.x2) - i64::from(image.bounds.x1);
        let rgba = match components.as_deref() {
            Some(named) if kOfxImageComponentRGBA.to_str().ok() == Some(named) => true,
            Some(named) if kOfxImageComponentNone.to_str().ok() != Some(named) => false,
            _ => (image.row_bytes as i64).abs() >= width * 4 * image.depth.bytes() as i64,
        };
        if !rgba {
            note(|| format!("  not four samples a pixel: {components:?}"));
        }
        (rgba && !image.data.is_null()).then_some(image)
    }

    /// Where the pixel at `x`, `y` is. Rows go up the picture, and
    /// `row_bytes` may be negative.
    ///
    /// SAFETY: the pixel must be inside `bounds`.
    unsafe fn at(&self, x: c_int, y: c_int) -> *mut u8 {
        let across = (x - self.bounds.x1) as isize * 4 * self.depth.bytes() as isize;
        let up = (y - self.bounds.y1) as isize * self.row_bytes;
        self.data.offset(up + across)
    }
}

fn render(suites: Suites, effect: Handle, own: Props, in_args: Props) -> Status {
    let (Some(time), Some(window)) = (
        in_args.double(kOfxPropTime, 0),
        in_args.rect(kOfxImageEffectPropRenderWindow),
    ) else {
        return kOfxStatFailed;
    };
    let scale = (
        in_args
            .double(kOfxImageEffectPropRenderScale, 0)
            .unwrap_or(1.0),
        in_args
            .double(kOfxImageEffectPropRenderScale, 1)
            .unwrap_or(1.0),
    );
    let clip = |name: &CStr| {
        let mut found = ptr::null_mut();
        // SAFETY: the effect is the one being rendered.
        let status = unsafe {
            (suites.effects.clip_get_handle)(effect, name.as_ptr(), &mut found, ptr::null_mut())
        };
        (status == kOfxStatOK && !found.is_null()).then_some(found)
    };
    note(|| {
        format!(
            "render: context {:?} time {time} window {window:?} scale {scale:?}",
            own.string(kOfxImageEffectPropContext)
        )
    });
    let Some(output) = clip(kOfxImageEffectOutputClipName) else {
        note(|| "  no output clip".to_string());
        return kOfxStatFailed;
    };
    let Some(out) = Image::fetch(suites, output, time) else {
        return kOfxStatFailed;
    };
    let Some(filter) = with(own, |instance| instance.filter) else {
        return kOfxStatFailed;
    };
    let source = filter
        .then(|| clip(kOfxImageEffectSimpleSourceClipName))
        .flatten()
        .and_then(|source| Image::fetch(suites, source, time))
        .filter(|source| source.depth == out.depth);

    // The frame the document is drawn to fill: all of the output, in
    // pixels at this render's scale.
    let mut whole = RectD::default();
    // SAFETY: the clip is the effect's output.
    let known = unsafe { (suites.effects.clip_get_region_of_definition)(output, time, &mut whole) };
    let mut frame = RectI {
        x1: (whole.x1 * scale.0).round() as c_int,
        y1: (whole.y1 * scale.1).round() as c_int,
        x2: (whole.x2 * scale.0).round() as c_int,
        y2: (whole.y2 * scale.1).round() as c_int,
    };
    if known != kOfxStatOK || frame.x2 <= frame.x1 || frame.y2 <= frame.y1 {
        frame = out.bounds;
    }
    let (width, height) = ((frame.x2 - frame.x1) as u32, (frame.y2 - frame.y1) as u32);
    note(|| {
        format!(
            "  region {whole:?} (status {known}) frame {frame:?} source {}",
            source.is_some()
        )
    });

    let file = text(suites, effect, FILE, Some(time));
    let language = text(suites, effect, LANGUAGE, Some(time));
    let offset = parameter(suites, effect, OFFSET).map_or(0.0, |found| {
        let mut value: c_double = 0.0;
        // SAFETY: a double parameter writes one double.
        unsafe { (suites.parameters.get_value_at_time)(found, time, &mut value as *mut c_double) };
        value
    });
    let fps = own.double(kOfxImageEffectPropFrameRate, 0).unwrap_or(24.0);
    let (num, den) = document_time(time, fps, offset);

    // Everything the host is asked for is in hand: the rest is the
    // instance's own work.
    let done = with(own, |instance| {
        instance.open(&file);
        let drawn = num >= 0
            && width > 0
            && height > 0
            && instance.prepare(width, height, language.trim())
            && instance.player.render(num, den).is_ok()
            && instance.player.pixels().len() == width as usize * height as usize * 4;
        let overlay = Overlay {
            pixels: if drawn { instance.player.pixels() } else { &[] },
            // Where on the frame there is anything, from the frame's top
            // left.
            dirty: if drawn {
                instance.player.dirty()
            } else {
                [0; 4]
            },
            frame,
        };
        composite(&out, source.as_ref(), &overlay, window);
    });
    if done.is_some() {
        kOfxStatOK
    } else {
        kOfxStatFailed
    }
}

/// The document's frame: straight-alpha bytes, top row first.
struct Overlay<'a> {
    pixels: &'a [u8],
    dirty: [u32; 4],
    frame: RectI,
}

/// A sample of a host's picture.
trait Sample: Copy {
    /// The value of white.
    const WHITE: f32;
    fn get(self) -> f32;
    fn put(value: f32) -> Self;
}

impl Sample for u8 {
    const WHITE: f32 = 255.0;
    fn get(self) -> f32 {
        f32::from(self)
    }
    fn put(value: f32) -> u8 {
        (value + 0.5).clamp(0.0, 255.0) as u8
    }
}

impl Sample for u16 {
    const WHITE: f32 = 65535.0;
    fn get(self) -> f32 {
        f32::from(self)
    }
    fn put(value: f32) -> u16 {
        (value + 0.5).clamp(0.0, 65535.0) as u16
    }
}

impl Sample for f32 {
    const WHITE: f32 = 1.0;
    fn get(self) -> f32 {
        self
    }
    fn put(value: f32) -> f32 {
        value
    }
}

/// Writes the window of the output: the source's picture, or nothing
/// where there is none, with the overlay over it.
fn composite(out: &Image, source: Option<&Image>, overlay: &Overlay, window: RectI) {
    match out.depth {
        Depth::Byte => rows::<u8>(out, source, overlay, window),
        Depth::Short => rows::<u16>(out, source, overlay, window),
        Depth::Float => rows::<f32>(out, source, overlay, window),
    }
}

fn rows<S: Sample>(out: &Image, source: Option<&Image>, overlay: &Overlay, window: RectI) {
    let x1 = window.x1.max(out.bounds.x1);
    let x2 = window.x2.min(out.bounds.x2);
    let y1 = window.y1.max(out.bounds.y1);
    let y2 = window.y2.min(out.bounds.y2);
    if x1 >= x2 || y1 >= y2 {
        return;
    }
    let pixel = 4 * size_of::<S>();
    let frame = overlay.frame;
    let width = (frame.x2 - frame.x1) as usize;
    // The part of each row the overlay has anything in, as output pixels.
    let [dx1, dy1, dx2, dy2] = overlay.dirty.map(|v| v as c_int);
    let (ox1, ox2) = ((frame.x1 + dx1).max(x1), (frame.x1 + dx2).min(x2));
    for y in y1..y2 {
        // SAFETY: `x1..x2` and `y` are inside the output's bounds, and
        // inside the source's where the source is read. The two pictures
        // are of the same depth and are not the same memory.
        unsafe {
            let row = out.at(x1, y);
            // Nothing, and then the picture underneath where there is one.
            ptr::write_bytes(row, 0, (x2 - x1) as usize * pixel);
            if let Some(s) = source.filter(|s| y >= s.bounds.y1 && y < s.bounds.y2) {
                let (sx1, sx2) = (x1.max(s.bounds.x1), x2.min(s.bounds.x2));
                if sx1 < sx2 {
                    let span = (sx2 - sx1) as usize * pixel;
                    ptr::copy_nonoverlapping(s.at(sx1, y), out.at(sx1, y), span);
                }
            }

            // The overlay's row: the frame's top row is the highest `y`.
            let line = frame.y2 - 1 - y;
            if line < dy1 || line >= dy2 || overlay.pixels.is_empty() {
                continue;
            }
            for x in ox1..ox2 {
                let at = (line as usize * width + (x - frame.x1) as usize) * 4;
                let over = &overlay.pixels[at..at + 4];
                if over[3] == 0 {
                    continue;
                }
                let alpha = f32::from(over[3]) / 255.0;
                let samples = out.at(x, y).cast::<S>();
                for (c, value) in over.iter().enumerate() {
                    let sample = samples.add(c);
                    let under = sample.read_unaligned().get();
                    let value = if c == 3 {
                        S::WHITE
                    } else {
                        f32::from(*value) / 255.0 * S::WHITE
                    };
                    sample.write_unaligned(S::put(under + (value - under) * alpha));
                }
            }
        }
    }
}
