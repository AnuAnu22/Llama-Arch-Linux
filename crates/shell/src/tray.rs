//! System tray integration through the StatusNotifierItem protocol.
//!
//! KDE Plasma, most desktop bars, and the AppIndicator extensions all host
//! `org.kde.StatusNotifierItem`, so a single implementation covers the Linux
//! desktops the app targets. The tray lives on its own thread: menu callbacks
//! post a [`TrayAction`] through a channel and the GTK main loop performs the
//! work, keeping all wayland/GTK calls on the main thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use ksni::menu::{MenuItem, StandardItem};
use ksni::blocking::TrayMethods;
use ksni::{ToolTip, Tray};

/// A request from the tray that must run on the GTK main loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// Left click: show the flyout, or hide it when already visible.
    Toggle,
    /// Summon the chat overlay.
    Chat,
    /// Open the settings window.
    Settings,
    /// Stop a managed server, or start/repair one when it is down.
    ToggleServer,
    /// Quit the application.
    Quit,
}

/// The tray item. State is shared through cheap atomics so the menu always
/// reflects the live server state without cross-thread GTK access.
pub struct LlamaTray {
    sender: Sender<TrayAction>,
    running: Arc<AtomicBool>,
    icons: Vec<ksni::Icon>,
    description: String,
}

impl LlamaTray {
    fn send(&self, action: TrayAction) {
        let _ = self.sender.send(action);
    }
}

impl Tray for LlamaTray {
    fn id(&self) -> String {
        "org.ggml.llama.linux".into()
    }

    fn title(&self) -> String {
        "Llama".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Llama".into(),
            description: self.description.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayAction::Toggle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let running = self.running.load(Ordering::Relaxed);
        vec![
            StandardItem {
                label: "Open".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Toggle)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Chat".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Chat)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Settings".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Settings)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: if running {
                    "Stop server".into()
                } else {
                    "Start server".into()
                },
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::ToggleServer)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Exit".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayAction::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Publishes the tray, returning a handle that keeps the service alive.
///
/// `running` is updated by the UI pump so the Start/Stop entry stays correct.
/// A missing StatusNotifierWatcher is not fatal: the app still runs, it just
/// has no tray icon to click.
pub fn spawn(
    sender: Sender<TrayAction>,
    running: Arc<AtomicBool>,
    description: String,
) -> Option<ksni::blocking::Handle<LlamaTray>> {
    let tray = LlamaTray {
        sender,
        running,
        icons: icons(),
        description,
    };
    // Assume SNI availability so a session without a watcher (or a watcher
    // that starts later) does not turn a missing tray into a startup error.
    match tray.assume_sni_available(true).spawn() {
        Ok(handle) => Some(handle),
        Err(error) => {
            eprintln!("tray: StatusNotifierItem unavailable: {error}");
            None
        }
    }
}

/// Rasterizes the brand icon at the sizes panels ask for.
fn icons() -> Vec<ksni::Icon> {
    use gtk4::gdk_pixbuf::prelude::*;
    use gtk4::gdk_pixbuf::{InterpType, PixbufLoader};

    let loader = PixbufLoader::new();
    if loader.write(include_bytes!("../assets/app-icon.png")).is_err() {
        return Vec::new();
    }
    if loader.close().is_err() {
        return Vec::new();
    }
    let Some(source) = loader.pixbuf() else {
        return Vec::new();
    };
    [16, 22, 24, 32, 48]
        .iter()
        .filter_map(|size| {
            let scaled = source.scale_simple(*size, *size, InterpType::Bilinear)?;
            Some(argb_icon(&scaled))
        })
        .collect()
}

/// Converts a pixbuf into the ARGB32, network-byte-order layout the SNI
/// specification (and `ksni`) expect.
fn argb_icon(pixbuf: &gtk4::gdk_pixbuf::Pixbuf) -> ksni::Icon {
    let width = pixbuf.width();
    let height = pixbuf.height();
    let channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    let pixels = pixbuf.read_pixel_bytes();
    let source = pixels.as_ref();
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let row = y as usize * rowstride;
        for x in 0..width {
            let at = row + x as usize * channels;
            let (red, green, blue, alpha) = if channels >= 4 {
                (
                    source[at],
                    source[at + 1],
                    source[at + 2],
                    source[at + 3],
                )
            } else {
                (source[at], source[at + 1], source[at + 2], 0xff)
            };
            data.extend_from_slice(&[alpha, red, green, blue]);
        }
    }
    ksni::Icon {
        width,
        height,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_conversion_is_argb_with_expected_size() {
        let pixbuf = gtk4::gdk_pixbuf::Pixbuf::new(
            gtk4::gdk_pixbuf::Colorspace::Rgb,
            true,
            8,
            2,
            1,
        )
        .expect("pixbuf");
        pixbuf.put_pixel(0, 0, 0x11, 0x22, 0x33, 0x44);
        pixbuf.put_pixel(1, 0, 0xaa, 0xbb, 0xcc, 0xdd);
        let icon = argb_icon(&pixbuf);
        assert_eq!(icon.width, 2);
        assert_eq!(icon.height, 1);
        assert_eq!(icon.data, vec![0x44, 0x11, 0x22, 0x33, 0xdd, 0xaa, 0xbb, 0xcc]);
    }

    #[test]
    fn menu_matches_server_state() {
        let running = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = std::sync::mpsc::channel();
        let tray = LlamaTray {
            sender,
            running: running.clone(),
            icons: Vec::new(),
            description: "test".into(),
        };
        let labels: Vec<String> = tray
            .menu()
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some(item.label),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"Start server".to_string()));
        running.store(true, Ordering::Relaxed);
        let labels: Vec<String> = tray
            .menu()
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some(item.label),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"Stop server".to_string()));
        drop(receiver);
    }

    #[test]
    fn missing_watcher_is_not_fatal() {
        // `spawn` must return `None` rather than panic when no tray host
        // exists; the exact result depends on the test environment.
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = spawn(sender, Arc::new(AtomicBool::new(false)), "test".into());
        drop(handle);
        drop(receiver);
    }
}
