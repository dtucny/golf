//! An OpenGL ES context with no window, through EGL: for tests, benchmarks
//! and players that draw to a framebuffer of their own.

use khronos_egl as egl;

/// Mesa's platform with no window system (`EGL_PLATFORM_SURFACELESS_MESA`).
const SURFACELESS: egl::Enum = 0x31DD;

type Instance = egl::DynamicInstance<egl::EGL1_5>;

/// A context that is current on the thread that made it for as long as
/// this lives.
pub struct Headless {
    egl: Instance,
    display: egl::Display,
    context: egl::Context,
}

impl Headless {
    /// Makes a context of the given OpenGL ES version, 2 or 3, current,
    /// and gives the bindings to draw with it. Fails with the reason when
    /// the machine has no EGL or no such context.
    pub fn new(version: u8) -> Result<(Headless, glow::Context), String> {
        let fail = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
        // SAFETY: the library is the system's EGL, loaded by its name.
        let lib = unsafe { libloading::Library::new("libEGL.so.1") }
            .map_err(|e| fail("no EGL library", &e))?;
        // SAFETY: the library was just loaded and is EGL.
        let egl: Instance = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required_from(lib) }
            .map_err(|e| fail("EGL 1.5 is needed", &e))?;
        // SAFETY: the default display of a platform that takes no handle.
        let display = unsafe {
            egl.get_platform_display(SURFACELESS, egl::DEFAULT_DISPLAY, &[egl::ATTRIB_NONE])
        }
        .map_err(|e| fail("no display without a window", &e))?;
        egl.initialize(display)
            .map_err(|e| fail("EGL did not start", &e))?;
        egl.bind_api(egl::OPENGL_ES_API)
            .map_err(|e| fail("no OpenGL ES", &e))?;
        let bit = if version >= 3 {
            egl::OPENGL_ES3_BIT
        } else {
            egl::OPENGL_ES2_BIT
        };
        let wanted = [
            egl::RENDERABLE_TYPE,
            bit,
            egl::SURFACE_TYPE,
            egl::PBUFFER_BIT,
            egl::NONE,
        ];
        let config = egl
            .choose_first_config(display, &wanted)
            .map_err(|e| fail("no configuration", &e))?
            .ok_or("no configuration for this OpenGL ES version")?;
        let attributes = [egl::CONTEXT_CLIENT_VERSION, i32::from(version), egl::NONE];
        let context = egl
            .create_context(display, config, None, &attributes)
            .map_err(|e| fail("no context", &e))?;
        egl.make_current(display, None, None, Some(context))
            .map_err(|e| fail("the context cannot be used without a surface", &e))?;
        // SAFETY: the context is current, and the loader returns EGL's own
        // address for each function or null.
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const _)
            })
        };
        Ok((
            Headless {
                egl,
                display,
                context,
            },
            gl,
        ))
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
    }
}
