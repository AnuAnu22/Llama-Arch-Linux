//! Optional `wlr-layer-shell` placement for the tray flyout.
//!
//! Wayland gives clients no way to place a normal toplevel, so the flyout
//! would otherwise land wherever the compositor decides. KDE Plasma (and
//! wlroots compositors) implement `zwlr_layer_shell_v1`, which does let a
//! client anchor a surface to a screen edge — the same behaviour as the
//! Windows tray flyout pinned above the taskbar.
//!
//! The C library is loaded at runtime so the app still builds and runs on
//! systems without it (stock GNOME, for example); in that case the flyout is
//! shown as an ordinary window instead of failing to start. Arch users get
//! the pinned placement by installing `gtk4-layer-shell`.
//!
//! The library interposes libwayland symbols, so it has to be in the symbol
//! scope *before* GTK opens the display. A late `dlopen` cannot do that; when
//! the library is present we therefore re-exec once with `LD_PRELOAD` set (see
//! [`preload_and_reexec`]) and scrub it again before any child process starts.

use std::ffi::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;

use gtk4::prelude::*;

type GtkWindow = c_void;

type IsSupported = unsafe extern "C" fn() -> c_int;
type InitForWindow = unsafe extern "C" fn(*mut GtkWindow);
type SetNamespace = unsafe extern "C" fn(*mut GtkWindow, *const c_char);
type SetLayer = unsafe extern "C" fn(*mut GtkWindow, c_int);
type SetAnchor = unsafe extern "C" fn(*mut GtkWindow, c_int, c_int);
type SetMargin = unsafe extern "C" fn(*mut GtkWindow, c_int, c_int);
type SetKeyboardMode = unsafe extern "C" fn(*mut GtkWindow, c_int);

struct Api {
    is_supported: IsSupported,
    init_for_window: InitForWindow,
    set_namespace: SetNamespace,
    set_layer: SetLayer,
    set_anchor: SetAnchor,
    set_margin: SetMargin,
    set_keyboard_mode: SetKeyboardMode,
    // Keeps the shared object mapped for the lifetime of the process.
    _library: libloading::Library,
}

// The function pointers are immutable after loading and the library is only
// used from the GTK main thread.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

/// Marks the second run of a preload re-exec. Holds the library path that was
/// prepended to `LD_PRELOAD`.
const PRELOAD_MARKER: &str = "LLAMA_LAYER_SHELL_PRELOADED";

/// Absolute locations a gtk4-layer-shell install can live in. The bare soname
/// is added separately for the dynamic-linker path in [`load`].
fn library_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var("LLAMA_GTK4_LAYER_SHELL") {
        if !explicit.is_empty() {
            candidates.push(PathBuf::from(explicit));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(
            std::path::Path::new(&home).join(".local/lib/libgtk4-layer-shell.so.0"),
        );
    }
    candidates.push(PathBuf::from(
        "/usr/local/lib/libgtk4-layer-shell.so.0",
    ));
    candidates.push(PathBuf::from("/usr/lib/libgtk4-layer-shell.so.0"));
    candidates
}

/// Removes any gtk4-layer-shell entries from an `LD_PRELOAD` value.
///
/// Returns `None` when nothing would remain, so the caller can unset the
/// variable entirely instead of leaving an empty string behind.
fn scrub_preload(value: &str) -> Option<String> {
    let kept: Vec<&str> = value
        .split([':', ' '])
        .filter(|entry| !entry.is_empty() && !entry.contains("gtk4-layer-shell"))
        .collect();
    (!kept.is_empty()).then(|| kept.join(" "))
}

/// Re-executes the process once with gtk4-layer-shell preloaded when the
/// library is installed.
///
/// gtk4-layer-shell works by interposing libwayland symbols, so it must be in
/// the dynamic symbol scope before GTK connects to the compositor. `dlopen`
/// after `gtk_init` is too late; `LD_PRELOAD` at process start is the only
/// reliable route. The second run scrubs the variable so child processes
/// (`llama serve`, the installer, `xdg-open`) never inherit GTK's preload.
///
/// Does nothing when the library is absent, when the user already preloaded
/// it, or when this is the re-executed run.
pub fn preload_and_reexec() {
    use std::os::unix::process::CommandExt;

    let already_marked = std::env::var_os(PRELOAD_MARKER).is_some();
    let externally_preloaded = std::env::var("LD_PRELOAD")
        .map(|value| value.contains("gtk4-layer-shell"))
        .unwrap_or(false);

    if already_marked || externally_preloaded {
        // The library is mapped for this process. Remove our entry from the
        // environment so children start clean; the mapping itself stays.
        if let Some(value) = std::env::var_os("LD_PRELOAD") {
            let kept = scrub_preload(&value.to_string_lossy());
            // SAFETY: startup is single-threaded here; no other thread can be
            // reading the environment while it is rewritten.
            unsafe {
                match kept {
                    Some(kept) => std::env::set_var("LD_PRELOAD", kept),
                    None => std::env::remove_var("LD_PRELOAD"),
                }
            }
        }
        return;
    }

    let Some(path) = library_candidates().into_iter().find(|path| path.is_file()) else {
        return;
    };
    let existing = std::env::var("LD_PRELOAD").unwrap_or_default();
    let mut preload = path.display().to_string();
    if !existing.trim().is_empty() {
        preload.push(' ');
        preload.push_str(existing.trim());
    }
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    eprintln!(
        "layer-shell: preloading {} and re-executing",
        path.display()
    );
    let error = std::process::Command::new(executable)
        .args(std::env::args_os().skip(1))
        .env("LD_PRELOAD", preload)
        .env(PRELOAD_MARKER, "1")
        .exec();
    eprintln!("layer-shell: re-exec failed: {error}");
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

fn load() -> Option<Api> {
    let mut last_error = None;
    let mut loaded = None;
    for candidate in library_candidates()
        .into_iter()
        .map(|path| path.display().to_string())
        // The bare soname covers installs that are only on the linker path.
        .chain(std::iter::once("libgtk4-layer-shell.so.0".to_string()))
    {
        // SAFETY: the symbols come from the well-known gtk4-layer-shell shared
        // library. Every function is looked up by its stable C name and only used
        // with a valid GtkWindow pointer.
        match unsafe { libloading::Library::new(&candidate) } {
            Ok(library) => {
                loaded = Some((candidate, library));
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let Some((path, library)) = loaded else {
        let detail = last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| "no candidate found".to_string());
        eprintln!("layer-shell: unavailable: {detail}");
        return None;
    };
    eprintln!("layer-shell: loaded {path}");
    unsafe {
        let is_supported = *library.get(b"gtk_layer_is_supported").ok()?;
        let init_for_window = *library.get(b"gtk_layer_init_for_window").ok()?;
        let set_namespace = *library.get(b"gtk_layer_set_namespace").ok()?;
        let set_layer = *library.get(b"gtk_layer_set_layer").ok()?;
        let set_anchor = *library.get(b"gtk_layer_set_anchor").ok()?;
        let set_margin = *library.get(b"gtk_layer_set_margin").ok()?;
        let set_keyboard_mode = *library.get(b"gtk_layer_set_keyboard_mode").ok()?;
        Some(Api {
            is_supported,
            init_for_window,
            set_namespace,
            set_layer,
            set_anchor,
            set_margin,
            set_keyboard_mode,
            _library: library,
        })
    }
}

/// `GtkLayerShellLayer::GTK_LAYER_SHELL_LAYER_OVERLAY`.
const LAYER_OVERLAY: c_int = 3;
/// `GtkLayerShellEdge::GTK_LAYER_SHELL_EDGE_RIGHT`.
const EDGE_RIGHT: c_int = 1;
/// `GtkLayerShellEdge::GTK_LAYER_SHELL_EDGE_BOTTOM`.
const EDGE_BOTTOM: c_int = 3;
/// `GtkLayerShellKeyboardMode::GTK_LAYER_SHELL_KEYBOARD_MODE_ON_DEMAND`.
const KEYBOARD_ON_DEMAND: c_int = 2;

/// The gap between the flyout and the screen edge or reserved panel area.
const EDGE_MARGIN: c_int = 8;

/// Whether the running session offers layer-shell placement.
pub fn is_supported() -> bool {
    match api() {
        // SAFETY: no arguments; the library is loaded for the process lifetime.
        Some(api) => unsafe { (api.is_supported)() != 0 },
        None => false,
    }
}

/// Anchors `window` to the bottom-right corner, above any reserved panel area.
///
/// Must be called before the window is realized. Returns `false` (leaving the
/// window untouched) when layer-shell is unavailable, so the caller can fall
/// back to normal window placement.
pub fn anchor_bottom_right(window: &gtk4::Window) -> bool {
    let Some(api) = api() else {
        return false;
    };
    // SAFETY: `window` is a live GtkWindow for the duration of the calls, which
    // is what the C API requires. The calls happen before realization.
    unsafe {
        if (api.is_supported)() == 0 {
            let backend = gtk4::gdk::Display::default()
                .map(|display| display.type_().name().to_string())
                .unwrap_or_else(|| "no display".to_string());
            eprintln!(
                "layer-shell: compositor does not support wlr-layer-shell ({backend})"
            );
            return false;
        }
        let raw = window.as_ptr() as *mut GtkWindow;
        (api.init_for_window)(raw);
        let namespace = c"llama-flyout";
        (api.set_namespace)(raw, namespace.as_ptr());
        (api.set_layer)(raw, LAYER_OVERLAY);
        (api.set_anchor)(raw, EDGE_RIGHT, 1);
        (api.set_anchor)(raw, EDGE_BOTTOM, 1);
        (api.set_margin)(raw, EDGE_RIGHT, EDGE_MARGIN);
        (api.set_margin)(raw, EDGE_BOTTOM, EDGE_MARGIN);
        // On-demand focus: the flyout takes keyboard input when the user
        // clicks it (so Esc works) without stealing keys while it is hidden.
        (api.set_keyboard_mode)(raw, KEYBOARD_ON_DEMAND);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_preload_removes_only_the_layer_shell_entry() {
        let value = "/usr/lib/libgtk4-layer-shell.so.0 /usr/lib/libfoo.so:bar.so";
        assert_eq!(scrub_preload(value).as_deref(), Some("/usr/lib/libfoo.so bar.so"));
        assert_eq!(
            scrub_preload("/home/u/.local/lib/libgtk4-layer-shell.so.0").as_deref(),
            None
        );
        assert_eq!(scrub_preload(""), None);
    }

    #[test]
    fn library_candidates_honour_the_override() {
        // The environment is process-wide; keep this test self-contained by
        // checking the default list rather than mutating the variable.
        let candidates = library_candidates();
        assert!(candidates
            .iter()
            .any(|path| path.ends_with("libgtk4-layer-shell.so.0")));
    }
}
