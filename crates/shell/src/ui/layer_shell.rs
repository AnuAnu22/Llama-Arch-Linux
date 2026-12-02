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

use std::ffi::{c_char, c_int, c_void};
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

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

fn load() -> Option<Api> {
    // SAFETY: the symbols come from the well-known gtk4-layer-shell shared
    // library. Every function is looked up by its stable C name and only used
    // with a valid GtkWindow pointer.
    unsafe {
        let library = match libloading::Library::new("libgtk4-layer-shell.so.0") {
            Ok(library) => library,
            Err(error) => {
                eprintln!("layer-shell: unavailable: {error}");
                return None;
            }
        };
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
