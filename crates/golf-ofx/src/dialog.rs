//! The system's dialog for choosing a file, for hosts that show a file's
//! path as a box to type in.

/// Asks for a document, starting from the folder of the one chosen now.
/// `None` when nothing was chosen or the system has no dialog to ask with.
pub fn choose(current: &str) -> Option<String> {
    let folder = std::path::Path::new(current)
        .parent()
        .filter(|folder| folder.is_dir())
        .map(|folder| folder.to_string_lossy().into_owned());
    system::choose(folder.as_deref()).filter(|path| !path.is_empty())
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::ptr;

    /// `OPENFILENAMEW`, as `commdlg.h` declares it.
    #[repr(C)]
    struct OpenFileName {
        size: u32,
        owner: *mut c_void,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: *mut c_void,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved_too: u32,
        flags_ex: u32,
    }

    const OFN_HIDEREADONLY: u32 = 0x4;
    const OFN_NOCHANGEDIR: u32 = 0x8;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_EXPLORER: u32 = 0x80000;

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(arguments: *mut OpenFileName) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetActiveWindow() -> *mut c_void;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub fn choose(folder: Option<&str>) -> Option<String> {
        // Pairs of a name and a pattern, each ended by a NUL, and one more
        // NUL after the last.
        let filter = wide("GOLF documents\0*.gol;*.golx;*.golj\0All files\0*.*\0");
        let title = wide("Choose a GOLF document");
        let folder = folder.map(wide);
        let mut file = vec![0u16; 4096];
        // SAFETY: every pointer is to a buffer that outlives the call, the
        // strings end in a NUL, and `max_file` is the buffer's length.
        let chosen = unsafe {
            let mut arguments: OpenFileName = std::mem::zeroed();
            arguments.size = size_of::<OpenFileName>() as u32;
            // The host's window, so that the dialog stays in front of it.
            arguments.owner = GetActiveWindow();
            arguments.filter = filter.as_ptr();
            arguments.file = file.as_mut_ptr();
            arguments.max_file = file.len() as u32;
            arguments.initial_dir = folder.as_ref().map_or(ptr::null(), |f| f.as_ptr());
            arguments.title = title.as_ptr();
            // The host's working folder is left where it is.
            arguments.flags = OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY;
            GetOpenFileNameW(&mut arguments) != 0
        };
        let length = file.iter().position(|unit| *unit == 0)?;
        chosen.then(|| String::from_utf16_lossy(&file[..length]))
    }
}

#[cfg(not(windows))]
mod system {
    use std::process::Command;

    /// What a program that asks for a file printed, when it was given one.
    fn answer(command: &mut Command) -> Option<String> {
        let output = command.output().ok()?;
        let path = String::from_utf8(output.stdout).ok()?;
        output.status.success().then(|| path.trim_end().to_string())
    }

    #[cfg(target_os = "macos")]
    pub fn choose(folder: Option<&str>) -> Option<String> {
        let mut script =
            String::from("POSIX path of (choose file with prompt \"Choose a GOLF document\"");
        if let Some(folder) = folder {
            let folder = folder.replace('\\', "\\\\").replace('"', "\\\"");
            script.push_str(&format!(" default location POSIX file \"{folder}\""));
        }
        script.push(')');
        answer(Command::new("osascript").args(["-e", &script]))
    }

    /// Whichever of the desktops' own askers is installed.
    #[cfg(not(target_os = "macos"))]
    pub fn choose(folder: Option<&str>) -> Option<String> {
        let start = folder.map(|f| format!("{f}/")).unwrap_or_default();
        let filter = "GOLF documents | *.gol *.golx *.golj";
        let zenity = answer(Command::new("zenity").args([
            "--file-selection",
            "--title=Choose a GOLF document",
            &format!("--file-filter={filter}"),
            &format!("--filename={start}"),
        ]));
        zenity.or_else(|| {
            let start = if start.is_empty() { "." } else { &start };
            answer(Command::new("kdialog").args([
                "--getopenfilename",
                start,
                "*.gol *.golx *.golj",
            ]))
        })
    }
}
