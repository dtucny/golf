//! The plugin in a small OpenFX host: described, instanced and rendered,
//! and its picture compared with the reference renderer's.

// The host's functions that C declares with `...` are written here with
// the arguments the plugin passes, which is the same call where variadic
// arguments travel as named ones do. On Apple's arm64 they do not.
#![cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", not(target_vendor = "apple"))
))]

use std::collections::HashMap;
use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;

use golf_core::Rational;
use golf_ofx::ofx::*;
use golf_ofx::OfxGetPlugin;
use golf_render::{Depth, Scene, SceneOptions};

enum Value {
    Int(c_int),
    Double(c_double),
    Text(CString),
    Pointer(*mut c_void),
}

/// A property set: values by name and index.
#[derive(Default)]
struct Set(HashMap<String, Vec<Value>>);

impl Set {
    fn put(&mut self, name: &CStr, index: c_int, value: Value) {
        let values = self
            .0
            .entry(name.to_str().unwrap().to_string())
            .or_default();
        while values.len() <= index as usize {
            values.push(Value::Int(0));
        }
        values[index as usize] = value;
    }

    fn get(&self, name: &CStr, index: c_int) -> Option<&Value> {
        self.0.get(name.to_str().unwrap())?.get(index as usize)
    }

    fn text(&self, name: &CStr, index: c_int) -> Option<&str> {
        match self.get(name, index)? {
            Value::Text(text) => text.to_str().ok(),
            _ => None,
        }
    }

    fn handle(&mut self) -> Handle {
        ptr::from_mut(self).cast()
    }
}

unsafe fn set<'a>(handle: Handle) -> &'a mut Set {
    &mut *handle.cast::<Set>()
}

unsafe fn name<'a>(name: *const c_char) -> &'a CStr {
    CStr::from_ptr(name)
}

unsafe extern "C" fn set_pointer(h: Handle, n: *const c_char, i: c_int, v: *mut c_void) -> Status {
    set(h).put(name(n), i, Value::Pointer(v));
    kOfxStatOK
}
unsafe extern "C" fn set_string(h: Handle, n: *const c_char, i: c_int, v: *const c_char) -> Status {
    set(h).put(name(n), i, Value::Text(CStr::from_ptr(v).to_owned()));
    kOfxStatOK
}
unsafe extern "C" fn set_double(h: Handle, n: *const c_char, i: c_int, v: c_double) -> Status {
    set(h).put(name(n), i, Value::Double(v));
    kOfxStatOK
}
unsafe extern "C" fn set_int(h: Handle, n: *const c_char, i: c_int, v: c_int) -> Status {
    set(h).put(name(n), i, Value::Int(v));
    kOfxStatOK
}
unsafe extern "C" fn set_n<T>(_: Handle, _: *const c_char, _: c_int, _: *const T) -> Status {
    kOfxStatFailed
}
unsafe extern "C" fn get_pointer(
    h: Handle,
    n: *const c_char,
    i: c_int,
    v: *mut *mut c_void,
) -> Status {
    match set(h).get(name(n), i) {
        Some(Value::Pointer(p)) => {
            *v = *p;
            kOfxStatOK
        }
        _ => kOfxStatFailed,
    }
}
unsafe extern "C" fn get_string(
    h: Handle,
    n: *const c_char,
    i: c_int,
    v: *mut *mut c_char,
) -> Status {
    match set(h).get(name(n), i) {
        Some(Value::Text(t)) => {
            *v = t.as_ptr().cast_mut();
            kOfxStatOK
        }
        _ => kOfxStatFailed,
    }
}
unsafe extern "C" fn get_double(h: Handle, n: *const c_char, i: c_int, v: *mut c_double) -> Status {
    match set(h).get(name(n), i) {
        Some(Value::Double(d)) => {
            *v = *d;
            kOfxStatOK
        }
        _ => kOfxStatFailed,
    }
}
unsafe extern "C" fn get_int(h: Handle, n: *const c_char, i: c_int, v: *mut c_int) -> Status {
    match set(h).get(name(n), i) {
        Some(Value::Int(d)) => {
            *v = *d;
            kOfxStatOK
        }
        _ => kOfxStatFailed,
    }
}
unsafe extern "C" fn get_n<T>(_: Handle, _: *const c_char, _: c_int, _: *mut T) -> Status {
    kOfxStatFailed
}
unsafe extern "C" fn reset(h: Handle, n: *const c_char) -> Status {
    set(h).0.remove(name(n).to_str().unwrap());
    kOfxStatOK
}
unsafe extern "C" fn dimension(_: Handle, _: *const c_char, _: *mut c_int) -> Status {
    kOfxStatFailed
}

static PROPERTIES: PropertySuite = PropertySuite {
    set_pointer,
    set_string,
    set_double,
    set_int,
    set_pointer_n: set_n,
    set_string_n: set_n,
    set_double_n: set_n,
    set_int_n: set_n,
    get_pointer,
    get_string,
    get_double,
    get_int,
    get_pointer_n: get_n,
    get_string_n: get_n,
    get_double_n: get_n,
    get_int_n: get_n,
    reset,
    get_dimension: dimension,
};

struct Param {
    /// The instance the parameter is of, once there is one, and its name.
    owner: *mut Effect,
    name: CString,
    props: Set,
    kind: CString,
    text: CString,
    number: c_double,
}

struct Clip {
    props: Set,
    image: Set,
    /// The picture, bottom row first: bytes or floats, four a pixel.
    bytes: Vec<u8>,
    floats: Vec<f32>,
    size: (c_int, c_int),
}

/// An effect, its description or an instance of it.
#[derive(Default)]
struct Effect {
    props: Set,
    params: HashMap<String, Box<Param>>,
    clips: HashMap<String, Box<Clip>>,
}

unsafe fn effect<'a>(handle: Handle) -> &'a mut Effect {
    &mut *handle.cast::<Effect>()
}

unsafe extern "C" fn get_property_set(h: Handle, out: *mut Handle) -> Status {
    *out = effect(h).props.handle();
    kOfxStatOK
}
unsafe extern "C" fn get_param_set(h: Handle, out: *mut Handle) -> Status {
    *out = h;
    kOfxStatOK
}
unsafe extern "C" fn clip_define(h: Handle, n: *const c_char, out: *mut Handle) -> Status {
    let clip = Box::new(Clip {
        props: Set::default(),
        image: Set::default(),
        bytes: Vec::new(),
        floats: Vec::new(),
        size: (0, 0),
    });
    let clips = &mut effect(h).clips;
    let clip = clips
        .entry(name(n).to_str().unwrap().to_string())
        .or_insert(clip);
    *out = clip.props.handle();
    kOfxStatOK
}
unsafe extern "C" fn clip_get_handle(
    h: Handle,
    n: *const c_char,
    out: *mut Handle,
    _: *mut Handle,
) -> Status {
    match effect(h).clips.get_mut(name(n).to_str().unwrap()) {
        Some(clip) => {
            *out = ptr::from_mut(&mut **clip).cast();
            kOfxStatOK
        }
        None => kOfxStatFailed,
    }
}
unsafe extern "C" fn clip_get_property_set(h: Handle, out: *mut Handle) -> Status {
    *out = (*h.cast::<Clip>()).props.handle();
    kOfxStatOK
}
unsafe extern "C" fn clip_get_image(
    h: Handle,
    _: c_double,
    _: *const RectD,
    out: *mut Handle,
) -> Status {
    let clip = &mut *h.cast::<Clip>();
    if clip.size.0 == 0 {
        return kOfxStatFailed;
    }
    *out = clip.image.handle();
    kOfxStatOK
}
unsafe extern "C" fn clip_release_image(_: Handle) -> Status {
    kOfxStatOK
}
unsafe extern "C" fn clip_get_region_of_definition(
    h: Handle,
    _: c_double,
    out: *mut RectD,
) -> Status {
    let clip = &*h.cast::<Clip>();
    *out = RectD {
        x1: 0.0,
        y1: 0.0,
        x2: f64::from(clip.size.0),
        y2: f64::from(clip.size.1),
    };
    kOfxStatOK
}
unsafe extern "C" fn abort(_: Handle) -> c_int {
    0
}
unsafe extern "C" fn memory_alloc(_: Handle, _: usize, _: *mut Handle) -> Status {
    kOfxStatFailed
}
unsafe extern "C" fn memory(_: Handle) -> Status {
    kOfxStatFailed
}
unsafe extern "C" fn memory_lock(_: Handle, _: *mut *mut c_void) -> Status {
    kOfxStatFailed
}

static EFFECTS: ImageEffectSuite = ImageEffectSuite {
    get_property_set,
    get_param_set,
    clip_define,
    clip_get_handle,
    clip_get_property_set,
    clip_get_image,
    clip_release_image,
    clip_get_region_of_definition,
    abort,
    image_memory_alloc: memory_alloc,
    image_memory_free: memory,
    image_memory_lock: memory_lock,
    image_memory_unlock: memory,
};

unsafe extern "C" fn param_define(
    h: Handle,
    kind: *const c_char,
    n: *const c_char,
    out: *mut Handle,
) -> Status {
    let param = Box::new(Param {
        owner: ptr::null_mut(),
        name: name(n).to_owned(),
        props: Set::default(),
        kind: name(kind).to_owned(),
        text: CString::default(),
        number: 0.0,
    });
    let params = &mut effect(h).params;
    let param = params
        .entry(name(n).to_str().unwrap().to_string())
        .or_insert(param);
    *out = param.props.handle();
    kOfxStatOK
}
unsafe extern "C" fn param_get_handle(
    h: Handle,
    n: *const c_char,
    out: *mut Handle,
    _: *mut Handle,
) -> Status {
    match effect(h).params.get_mut(name(n).to_str().unwrap()) {
        Some(param) => {
            *out = ptr::from_mut(&mut **param).cast();
            kOfxStatOK
        }
        None => kOfxStatFailed,
    }
}
unsafe extern "C" fn param_set_props(h: Handle, out: *mut Handle) -> Status {
    get_property_set(h, out)
}
unsafe extern "C" fn param_props(h: Handle, out: *mut Handle) -> Status {
    *out = (*h.cast::<Param>()).props.handle();
    kOfxStatOK
}
/// `paramGetValue(param, ...)` as the plugin calls it: one pointer to
/// write the value through.
unsafe extern "C" fn param_get(h: Handle, out: *mut c_void) -> Status {
    let param = &*h.cast::<Param>();
    if param.kind.as_c_str() == kOfxParamTypeString {
        *out.cast::<*const c_char>() = param.text.as_ptr();
    } else if param.kind.as_c_str() == kOfxParamTypeChoice {
        *out.cast::<c_int>() = param.number as c_int;
    } else {
        *out.cast::<c_double>() = param.number;
    }
    kOfxStatOK
}
unsafe extern "C" fn param_get_at(h: Handle, _: c_double, out: *mut c_void) -> Status {
    param_get(h, out)
}
unsafe extern "C" fn param_unused(_: Handle, _: c_double, _: *mut c_void) -> Status {
    kOfxStatFailed
}
unsafe extern "C" fn param_unused2(_: Handle, _: c_double, _: c_double, _: *mut c_void) -> Status {
    kOfxStatFailed
}
/// `paramSetValue(param, ...)` for a string or a choice. As a real host may, this
/// one tells the plugin of the change before the call returns.
unsafe extern "C" fn param_set(h: Handle, value: *const c_char) -> Status {
    let param = &mut *h.cast::<Param>();
    if param.kind.as_c_str() == kOfxParamTypeChoice {
        // An int, which arrives where the pointer would.
        param.number = f64::from(value as usize as u32);
    } else {
        param.text = CStr::from_ptr(value).to_owned();
    }
    let (owner, changed) = (param.owner, param.name.clone());
    if !owner.is_null() {
        tell(&mut *owner, &changed, kOfxChangePluginEdited);
    }
    kOfxStatOK
}

/// Tells the plugin that a parameter changed.
fn tell(effect: &mut Effect, param: &CStr, reason: &CStr) {
    let mut in_args = Set::default();
    in_args.put(kOfxPropChangeReason, 0, Value::Text(reason.to_owned()));
    in_args.put(kOfxPropType, 0, Value::Text(kOfxTypeParameter.to_owned()));
    in_args.put(kOfxPropName, 0, Value::Text(param.to_owned()));
    act(
        kOfxActionInstanceChanged,
        Some(effect),
        Some(&mut in_args),
        None,
    );
}

// A function of the host's as it is written here, and as C declares it.
type Plain = unsafe extern "C" fn(Handle, *mut c_void) -> Status;
type PlainSet = unsafe extern "C" fn(Handle, *const c_char) -> Status;
type Variadic = unsafe extern "C" fn(Handle, ...) -> Status;
type PlainAt = unsafe extern "C" fn(Handle, c_double, *mut c_void) -> Status;
type VariadicAt = unsafe extern "C" fn(Handle, c_double, ...) -> Status;
type PlainOver = unsafe extern "C" fn(Handle, c_double, c_double, *mut c_void) -> Status;
type VariadicOver = unsafe extern "C" fn(Handle, c_double, c_double, ...) -> Status;

struct Shared<T>(T);
// SAFETY: the tables are never written to.
unsafe impl<T> Sync for Shared<T> {}

fn parameters() -> &'static ParameterSuite {
    use std::mem::transmute;
    use std::sync::OnceLock;
    static SUITE: OnceLock<Shared<ParameterSuite>> = OnceLock::new();
    // SAFETY: see the note at the top of the file.
    &SUITE
        .get_or_init(|| unsafe {
            Shared(ParameterSuite {
                define: param_define,
                get_handle: param_get_handle,
                set_get_property_set: param_set_props,
                get_property_set: param_props,
                get_value: transmute::<Plain, Variadic>(param_get),
                get_value_at_time: transmute::<PlainAt, VariadicAt>(param_get_at),
                get_derivative: transmute::<PlainAt, VariadicAt>(param_unused),
                get_integral: transmute::<PlainOver, VariadicOver>(param_unused2),
                set_value: transmute::<PlainSet, Variadic>(param_set),
            })
        })
        .0
}

unsafe extern "C" fn fetch_suite(_: Handle, suite: *const c_char, version: c_int) -> *const c_void {
    let suite = name(suite);
    if version != 1 {
        ptr::null()
    } else if suite == kOfxPropertySuite {
        ptr::from_ref(&PROPERTIES).cast()
    } else if suite == kOfxImageEffectSuite {
        ptr::from_ref(&EFFECTS).cast()
    } else if suite == kOfxParameterSuite {
        ptr::from_ref(parameters()).cast()
    } else {
        ptr::null()
    }
}

/// Gives the plugin an action.
fn act(
    action: &CStr,
    effect: Option<&mut Effect>,
    in_args: Option<&mut Set>,
    out_args: Option<&mut Set>,
) -> Status {
    // SAFETY: the plugin is given handles of this host's own, as a host
    // gives them.
    unsafe {
        let plugin = &*OfxGetPlugin(0);
        let effect = effect.map_or(ptr::null(), |e| ptr::from_mut(e).cast_const().cast());
        let in_args = in_args.map_or(ptr::null_mut(), Set::handle);
        let out_args = out_args.map_or(ptr::null_mut(), Set::handle);
        (plugin.main_entry)(action.as_ptr(), effect, in_args, out_args)
    }
}

fn load() {
    // The host lives as long as the plugin is loaded: for good.
    let host = Box::leak(Box::new(OfxHost {
        host: ptr::null_mut(),
        fetch_suite,
    }));
    // SAFETY: as a host loads a plugin.
    unsafe { ((*OfxGetPlugin(0)).set_host)(host) };
    assert_eq!(act(kOfxActionLoad, None, None, None), kOfxStatOK);
}

const SIZE: (c_int, c_int) = (640, 360);
const UNDER: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

/// An instance of the plugin in a context, with pictures of a depth.
fn instance(context: &CStr, float: bool) -> Box<Effect> {
    load();
    let mut described = Effect::default();
    assert_eq!(
        act(kOfxActionDescribe, Some(&mut described), None, None),
        kOfxStatOK
    );
    let contexts = [0, 1].map(|i| {
        described
            .props
            .text(kOfxImageEffectPropSupportedContexts, i)
            .unwrap()
    });
    assert!(contexts.contains(&context.to_str().unwrap()));

    let mut effect = Box::new(Effect::default());
    effect.props.put(
        kOfxImageEffectPropContext,
        0,
        Value::Text(context.to_owned()),
    );
    let mut in_args = Set::default();
    in_args.put(
        kOfxImageEffectPropContext,
        0,
        Value::Text(context.to_owned()),
    );
    let status = act(
        kOfxImageEffectActionDescribeInContext,
        Some(&mut effect),
        Some(&mut in_args),
        None,
    );
    assert_eq!(status, kOfxStatOK);
    for param in [
        "file",
        "browse",
        "languages",
        "language",
        "offset",
        "status",
    ] {
        assert!(effect.params.contains_key(param), "{param}");
    }
    let filter = context == kOfxImageEffectContextFilter;
    assert_eq!(effect.clips.contains_key("Source"), filter);

    effect
        .props
        .put(kOfxImageEffectPropFrameRate, 0, Value::Double(30.0));
    for (name, clip) in &mut effect.clips {
        let samples = (SIZE.0 * SIZE.1 * 4) as usize;
        clip.size = SIZE;
        let data: *mut c_void = if float {
            clip.floats = (0..samples)
                .map(|i| if name == "Source" { UNDER[i % 4] } else { 9.0 })
                .collect();
            clip.floats.as_mut_ptr().cast()
        } else {
            let under = |i: usize| (UNDER[i % 4] * 255.0).round() as u8;
            clip.bytes = (0..samples)
                .map(|i| if name == "Source" { under(i) } else { 9 })
                .collect();
            clip.bytes.as_mut_ptr().cast()
        };
        let depth = if float {
            kOfxBitDepthFloat
        } else {
            kOfxBitDepthByte
        };
        clip.image.put(kOfxImagePropData, 0, Value::Pointer(data));
        for (i, v) in [0, 0, SIZE.0, SIZE.1].into_iter().enumerate() {
            clip.image
                .put(kOfxImagePropBounds, i as c_int, Value::Int(v));
        }
        let row = SIZE.0 * 4 * if float { 4 } else { 1 };
        clip.image.put(kOfxImagePropRowBytes, 0, Value::Int(row));
        clip.image.put(
            kOfxImageEffectPropPixelDepth,
            0,
            Value::Text(depth.to_owned()),
        );
        // As DaVinci Resolve does, a generator's picture is said to have
        // no components, though it has four samples a pixel.
        let components = if context == kOfxImageEffectContextGenerator {
            kOfxImageComponentNone
        } else {
            kOfxImageComponentRGBA
        };
        clip.image.put(
            kOfxImageEffectPropComponents,
            0,
            Value::Text(components.to_owned()),
        );
    }
    assert_eq!(
        act(kOfxActionCreateInstance, Some(&mut effect), None, None),
        kOfxStatOK
    );
    let owner = ptr::from_mut(&mut *effect);
    for param in effect.params.values_mut() {
        param.owner = owner;
    }
    effect
}

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

/// Sets a string parameter as a person would, and tells the plugin.
fn choose(effect: &mut Effect, param: &str, value: &str) {
    effect.params.get_mut(param).unwrap().text = CString::new(value).unwrap();
    tell(effect, &CString::new(param).unwrap(), kOfxChangeUserEdited);
}

fn render(effect: &mut Effect, time: f64) {
    let mut in_args = Set::default();
    in_args.put(kOfxPropTime, 0, Value::Double(time));
    for (i, v) in [0, 0, SIZE.0, SIZE.1].into_iter().enumerate() {
        in_args.put(kOfxImageEffectPropRenderWindow, i as c_int, Value::Int(v));
    }
    for i in 0..2 {
        in_args.put(kOfxImageEffectPropRenderScale, i, Value::Double(1.0));
    }
    assert_eq!(
        act(
            kOfxImageEffectActionRender,
            Some(effect),
            Some(&mut in_args),
            None
        ),
        kOfxStatOK
    );
}

/// The reference renderer's frame of the workshop example at eight
/// seconds: straight alpha, top row first.
fn reference(lang: Option<&str>) -> Vec<u8> {
    let dir = examples();
    let source = std::fs::read_to_string(dir.join("workshop-vlog.gol")).unwrap();
    let doc = golf_core::parse(&source).unwrap();
    let options = SceneOptions {
        width: SIZE.0 as u32,
        height: SIZE.1 as u32,
        lang: lang.map(str::to_string),
    };
    let scene = Scene::new(&doc, &options, &|src| std::fs::read(dir.join(src))).unwrap();
    let frame = scene.render(Rational::new(8, 1).unwrap()).unwrap();
    frame.to_rgba(scene.colour_space(), Depth::Eight)
}

/// What the output should hold at a pixel, counted from the bottom row,
/// given what is under the overlay there.
fn expected(reference: &[u8], x: usize, y: usize, under: [f32; 4]) -> [f32; 4] {
    let row = SIZE.1 as usize - 1 - y;
    let at = (row * SIZE.0 as usize + x) * 4;
    let over = &reference[at..at + 4];
    let alpha = f32::from(over[3]) / 255.0;
    std::array::from_fn(|c| {
        let value = if c == 3 {
            1.0
        } else {
            f32::from(over[c]) / 255.0
        };
        under[c] + (value - under[c]) * alpha
    })
}

fn file() -> String {
    examples()
        .join("workshop-vlog.gol")
        .to_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_filter_draws_the_document_over_the_picture() {
    let mut effect = instance(kOfxImageEffectContextFilter, true);
    choose(&mut effect, "file", &file());
    let status = effect.params["status"].text.to_str().unwrap().to_string();
    assert!(status.starts_with("Loaded. Languages: en"), "{status}");

    // Frame 240 at 30 frames a second is eight seconds in.
    render(&mut effect, 240.0);
    let reference = reference(None);
    assert!(reference.chunks_exact(4).any(|p| p[3] == 255));
    let out = &effect.clips["Output"].floats;
    for y in 0..SIZE.1 as usize {
        for x in 0..SIZE.0 as usize {
            let at = (y * SIZE.0 as usize + x) * 4;
            let want = expected(&reference, x, y, UNDER);
            for c in 0..4 {
                assert!(
                    (out[at + c] - want[c]).abs() < 1e-5,
                    "{x},{y}: {:?} for {want:?}",
                    &out[at..at + 4]
                );
            }
        }
    }

    // The same frame by the offset, and another language.
    effect.params.get_mut("offset").unwrap().number = 8.0;
    render(&mut effect, 0.0);
    let again = effect.clips["Output"].floats.clone();
    assert_eq!(&again, out_of(&effect));
    // The list holds the document's languages; typing a tag shows it in
    // the list, and choosing from the list writes the tag.
    let options = |effect: &Effect| -> Vec<String> {
        let props = &effect.params["languages"].props;
        (0..)
            .map_while(|i| props.text(kOfxParamPropChoiceOption, i).map(str::to_string))
            .collect()
    };
    let listed = options(&effect);
    assert_eq!(listed[..2], ["The document's own", "en"], "{listed:?}");
    choose(&mut effect, "language", "es");
    let entry = listed.iter().position(|l| l == "es");
    if let Some(entry) = entry {
        assert_eq!(effect.params["languages"].number, entry as f64);
        effect.params.get_mut("languages").unwrap().number = 1.0;
        tell(&mut effect, c"languages", kOfxChangeUserEdited);
        assert_eq!(effect.params["language"].text.as_c_str(), c"en");
        effect.params.get_mut("languages").unwrap().number = entry as f64;
        tell(&mut effect, c"languages", kOfxChangeUserEdited);
        assert_eq!(effect.params["language"].text.as_c_str(), c"es");
    }
    render(&mut effect, 0.0);
    let spanish = reference_or_none("es");
    if let Some(spanish) = spanish {
        let out = out_of(&effect);
        let at = |x: usize, y: usize| (y * SIZE.0 as usize + x) * 4;
        let differs = (0..SIZE.1 as usize).any(|y| {
            (0..SIZE.0 as usize).any(|x| {
                let want = expected(&spanish, x, y, UNDER);
                (out[at(x, y)] - want[0]).abs() > 1e-5
            })
        });
        assert!(!differs, "the Spanish frame");
        assert_ne!(spanish, reference);
    }
    assert_eq!(
        act(kOfxActionDestroyInstance, Some(&mut effect), None, None),
        kOfxStatOK
    );
}

fn out_of(effect: &Effect) -> &Vec<f32> {
    &effect.clips["Output"].floats
}

/// The reference frame in a language, when the example has it.
fn reference_or_none(lang: &str) -> Option<Vec<u8>> {
    let source = std::fs::read_to_string(examples().join("workshop-vlog.gol")).unwrap();
    let doc = golf_core::parse(&source).unwrap();
    doc.languages()
        .contains(&lang)
        .then(|| reference(Some(lang)))
}

#[test]
fn a_generator_gives_the_document_alone_in_bytes() {
    let mut effect = instance(kOfxImageEffectContextGenerator, false);
    choose(&mut effect, "file", &file());
    render(&mut effect, 240.0);
    let reference = reference(None);
    let out = &effect.clips["Output"].bytes;
    for y in 0..SIZE.1 as usize {
        for x in 0..SIZE.0 as usize {
            let at = (y * SIZE.0 as usize + x) * 4;
            // Nothing under it: the overlay, multiplied by its alpha.
            let want = expected(&reference, x, y, [0.0; 4]);
            for c in 0..4 {
                let want = (want[c] * 255.0).round() as i32;
                assert!((i32::from(out[at + c]) - want).abs() <= 1, "{x},{y}");
            }
        }
    }
    assert_eq!(
        act(kOfxActionDestroyInstance, Some(&mut effect), None, None),
        kOfxStatOK
    );
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_picture_alone() {
    let mut effect = instance(kOfxImageEffectContextFilter, true);
    choose(&mut effect, "file", "/no/such/file.gol");
    let status = effect.params["status"].text.to_str().unwrap().to_string();
    assert!(status.starts_with("/no/such/file.gol"), "{status}");
    render(&mut effect, 240.0);
    let out = out_of(&effect);
    assert!(out.chunks_exact(4).all(|p| p == UNDER));
    assert_eq!(
        act(kOfxActionDestroyInstance, Some(&mut effect), None, None),
        kOfxStatOK
    );
}

#[test]
fn a_frame_number_is_a_time() {
    assert_eq!(golf_ofx::document_time(240.0, 30.0, 0.0), (240_000, 30_000));
    // 23.976 frames a second is 24000/1001.
    assert_eq!(
        golf_ofx::document_time(24.0, 23.976, 0.0),
        (24_000 * 1001, 24_000_000)
    );
    assert_eq!(golf_ofx::document_time(0.0, 25.0, 1.5), (1500 * 25, 25_000));
}
