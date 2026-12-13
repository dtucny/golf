//! The parts of the OpenFX C interface the plugin uses, as `ofxCore.h`,
//! `ofxProperty.h`, `ofxImageEffect.h` and `ofxParam.h` declare them.

#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_double, c_int, c_uint, c_void, CStr};

/// A property set, an effect, a clip, a parameter or a parameter set: each
/// is a pointer only the host can follow.
pub type Handle = *mut c_void;
pub type Status = c_int;

pub const kOfxStatOK: Status = 0;
pub const kOfxStatFailed: Status = 1;
pub const kOfxStatErrMissingHostFeature: Status = 4;
pub const kOfxStatReplyDefault: Status = 14;

#[repr(C)]
pub struct OfxHost {
    pub host: Handle,
    pub fetch_suite: unsafe extern "C" fn(Handle, *const c_char, c_int) -> *const c_void,
}

pub type EntryPoint = unsafe extern "C" fn(*const c_char, *const c_void, Handle, Handle) -> Status;

#[repr(C)]
pub struct OfxPlugin {
    pub plugin_api: *const c_char,
    pub api_version: c_int,
    pub plugin_identifier: *const c_char,
    pub plugin_version_major: c_uint,
    pub plugin_version_minor: c_uint,
    pub set_host: unsafe extern "C" fn(*mut OfxHost),
    pub main_entry: EntryPoint,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectI {
    pub x1: c_int,
    pub y1: c_int,
    pub x2: c_int,
    pub y2: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectD {
    pub x1: c_double,
    pub y1: c_double,
    pub x2: c_double,
    pub y2: c_double,
}

type Set<T> = unsafe extern "C" fn(Handle, *const c_char, c_int, T) -> Status;
type SetN<T> = unsafe extern "C" fn(Handle, *const c_char, c_int, *const T) -> Status;
type Get<T> = unsafe extern "C" fn(Handle, *const c_char, c_int, *mut T) -> Status;

/// `OfxPropertySuiteV1`.
#[repr(C)]
pub struct PropertySuite {
    pub set_pointer: Set<*mut c_void>,
    pub set_string: Set<*const c_char>,
    pub set_double: Set<c_double>,
    pub set_int: Set<c_int>,
    pub set_pointer_n: SetN<*mut c_void>,
    pub set_string_n: SetN<*const c_char>,
    pub set_double_n: SetN<c_double>,
    pub set_int_n: SetN<c_int>,
    pub get_pointer: Get<*mut c_void>,
    pub get_string: Get<*mut c_char>,
    pub get_double: Get<c_double>,
    pub get_int: Get<c_int>,
    pub get_pointer_n: Get<*mut c_void>,
    pub get_string_n: Get<*mut c_char>,
    pub get_double_n: Get<c_double>,
    pub get_int_n: Get<c_int>,
    pub reset: unsafe extern "C" fn(Handle, *const c_char) -> Status,
    pub get_dimension: unsafe extern "C" fn(Handle, *const c_char, *mut c_int) -> Status,
}

/// `OfxImageEffectSuiteV1`.
#[repr(C)]
pub struct ImageEffectSuite {
    pub get_property_set: unsafe extern "C" fn(Handle, *mut Handle) -> Status,
    pub get_param_set: unsafe extern "C" fn(Handle, *mut Handle) -> Status,
    pub clip_define: unsafe extern "C" fn(Handle, *const c_char, *mut Handle) -> Status,
    pub clip_get_handle:
        unsafe extern "C" fn(Handle, *const c_char, *mut Handle, *mut Handle) -> Status,
    pub clip_get_property_set: unsafe extern "C" fn(Handle, *mut Handle) -> Status,
    pub clip_get_image: unsafe extern "C" fn(Handle, c_double, *const RectD, *mut Handle) -> Status,
    pub clip_release_image: unsafe extern "C" fn(Handle) -> Status,
    pub clip_get_region_of_definition: unsafe extern "C" fn(Handle, c_double, *mut RectD) -> Status,
    pub abort: unsafe extern "C" fn(Handle) -> c_int,
    pub image_memory_alloc: unsafe extern "C" fn(Handle, usize, *mut Handle) -> Status,
    pub image_memory_free: unsafe extern "C" fn(Handle) -> Status,
    pub image_memory_lock: unsafe extern "C" fn(Handle, *mut *mut c_void) -> Status,
    pub image_memory_unlock: unsafe extern "C" fn(Handle) -> Status,
}

/// The start of `OfxParameterSuiteV1`: the plugin uses nothing after
/// `paramSetValue`.
#[repr(C)]
pub struct ParameterSuite {
    pub define: unsafe extern "C" fn(Handle, *const c_char, *const c_char, *mut Handle) -> Status,
    pub get_handle: unsafe extern "C" fn(Handle, *const c_char, *mut Handle, *mut Handle) -> Status,
    pub set_get_property_set: unsafe extern "C" fn(Handle, *mut Handle) -> Status,
    pub get_property_set: unsafe extern "C" fn(Handle, *mut Handle) -> Status,
    pub get_value: unsafe extern "C" fn(Handle, ...) -> Status,
    pub get_value_at_time: unsafe extern "C" fn(Handle, c_double, ...) -> Status,
    pub get_derivative: unsafe extern "C" fn(Handle, c_double, ...) -> Status,
    pub get_integral: unsafe extern "C" fn(Handle, c_double, c_double, ...) -> Status,
    pub set_value: unsafe extern "C" fn(Handle, ...) -> Status,
}

macro_rules! names {
    ($($name:ident = $value:literal;)*) => {
        $(pub const $name: &CStr = $value;)*
    };
}

names! {
    kOfxActionLoad = c"OfxActionLoad";
    kOfxActionUnload = c"OfxActionUnload";
    kOfxActionDescribe = c"OfxActionDescribe";
    kOfxActionCreateInstance = c"OfxActionCreateInstance";
    kOfxActionDestroyInstance = c"OfxActionDestroyInstance";
    kOfxActionInstanceChanged = c"OfxActionInstanceChanged";
    kOfxImageEffectActionDescribeInContext = c"OfxImageEffectActionDescribeInContext";
    kOfxImageEffectActionRender = c"OfxImageEffectActionRender";
    kOfxImageEffectActionGetRegionOfDefinition = c"OfxImageEffectActionGetRegionOfDefinition";
    kOfxImageEffectActionGetClipPreferences = c"OfxImageEffectActionGetClipPreferences";

    kOfxImageEffectPluginApi = c"OfxImageEffectPluginAPI";
    kOfxPropertySuite = c"OfxPropertySuite";
    kOfxImageEffectSuite = c"OfxImageEffectSuite";
    kOfxParameterSuite = c"OfxParameterSuite";

    kOfxPropLabel = c"OfxPropLabel";
    kOfxPropName = c"OfxPropName";
    kOfxPropType = c"OfxPropType";
    kOfxPropTime = c"OfxPropTime";
    kOfxPropInstanceData = c"OfxPropInstanceData";
    kOfxPropPluginDescription = c"OfxPropPluginDescription";
    kOfxTypeParameter = c"OfxTypeParameter";

    kOfxImageEffectPluginPropGrouping = c"OfxImageEffectPluginPropGrouping";
    kOfxImageEffectPropSupportedContexts = c"OfxImageEffectPropSupportedContexts";
    kOfxImageEffectContextFilter = c"OfxImageEffectContextFilter";
    kOfxImageEffectContextGenerator = c"OfxImageEffectContextGenerator";
    kOfxImageEffectPropContext = c"OfxImageEffectPropContext";
    kOfxImageEffectPropSupportedPixelDepths = c"OfxImageEffectPropSupportedPixelDepths";
    kOfxBitDepthByte = c"OfxBitDepthByte";
    kOfxBitDepthShort = c"OfxBitDepthShort";
    kOfxBitDepthFloat = c"OfxBitDepthFloat";
    kOfxImageEffectPropSupportedComponents = c"OfxImageEffectPropSupportedComponents";
    kOfxImageComponentRGBA = c"OfxImageComponentRGBA";
    kOfxImageComponentNone = c"OfxImageComponentNone";
    kOfxImageClipPropComponentsOutput = c"OfxImageClipPropComponents_Output";
    kOfxImageEffectPluginRenderThreadSafety = c"OfxImageEffectPluginRenderThreadSafety";
    kOfxImageEffectRenderInstanceSafe = c"OfxImageEffectRenderInstanceSafe";
    kOfxImageEffectPluginPropHostFrameThreading = c"OfxImageEffectPluginPropHostFrameThreading";
    kOfxImageEffectPropSupportsTiles = c"OfxImageEffectPropSupportsTiles";
    kOfxImageEffectPropSupportsMultiResolution = c"OfxImageEffectPropSupportsMultiResolution";
    kOfxImageEffectPropSupportsMultipleClipDepths = c"OfxImageEffectPropMultipleClipDepths";
    kOfxImageEffectSimpleSourceClipName = c"Source";
    kOfxImageEffectOutputClipName = c"Output";
    kOfxImageEffectPropRenderWindow = c"OfxImageEffectPropRenderWindow";
    kOfxImageEffectPropRenderScale = c"OfxImageEffectPropRenderScale";
    kOfxImageEffectPropPixelDepth = c"OfxImageEffectPropPixelDepth";
    kOfxImageEffectPropComponents = c"OfxImageEffectPropComponents";
    kOfxImageEffectPropFrameRate = c"OfxImageEffectPropFrameRate";
    kOfxImageEffectPropProjectSize = c"OfxImageEffectPropProjectSize";
    kOfxImageEffectPropProjectOffset = c"OfxImageEffectPropProjectOffset";
    kOfxImageEffectPropRegionOfDefinition = c"OfxImageEffectPropRegionOfDefinition";
    kOfxImageEffectFrameVarying = c"OfxImageEffectFrameVarying";
    kOfxImageEffectPropPreMultiplication = c"OfxImageEffectPropPreMultiplication";
    kOfxImagePreMultiplied = c"OfxImageAlphaPremultiplied";
    kOfxImagePropData = c"OfxImagePropData";
    kOfxImagePropBounds = c"OfxImagePropBounds";
    kOfxImagePropRowBytes = c"OfxImagePropRowBytes";

    kOfxParamTypeString = c"OfxParamTypeString";
    kOfxParamTypeDouble = c"OfxParamTypeDouble";
    kOfxParamTypePushButton = c"OfxParamTypePushButton";
    kOfxParamTypeChoice = c"OfxParamTypeChoice";
    kOfxParamPropChoiceOption = c"OfxParamPropChoiceOption";
    kOfxPropChangeReason = c"OfxPropChangeReason";
    kOfxChangeUserEdited = c"OfxChangeUserEdited";
    kOfxChangePluginEdited = c"OfxChangePluginEdited";
    kOfxParamPropStringMode = c"OfxParamPropStringMode";
    kOfxParamStringIsFilePath = c"OfxParamStringIsFilePath";
    kOfxParamStringIsSingleLine = c"OfxParamStringIsSingleLine";
    kOfxParamPropDefault = c"OfxParamPropDefault";
    kOfxParamPropAnimates = c"OfxParamPropAnimates";
    kOfxParamPropHint = c"OfxParamPropHint";
    kOfxParamPropEnabled = c"OfxParamPropEnabled";
    kOfxParamPropEvaluateOnChange = c"OfxParamPropEvaluateOnChange";
    kOfxParamPropPersistant = c"OfxParamPropPersistant";
}
