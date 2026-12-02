//! Global hotkey (Alt+Space) through the `org.freedesktop.portal.GlobalShortcuts`
//! portal.
//!
//! Wayland has no client API for system-wide key grabs, so the desktop's
//! portal is the supported route: the compositor owns the binding and tells us
//! when it fires. KDE Plasma, GNOME, and recent wlroots desktops implement the
//! portal, which keeps the shortcut working no matter which one is running.
//!
//! The session is created and the shortcut bound on a worker thread while the
//! GTK main loop keeps dispatching the portal's reply signals. A desktop that
//! lacks the portal simply ends up without the hotkey; the tray still works.

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use gtk4::gio;
use gtk4::glib;

/// What the hotkey asked the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// Show the chat overlay, or hide it when it is already visible.
    ToggleOverlay,
}

/// A live portal session. Dropping it closes the session and unbinds the key.
pub struct GlobalHotkey {
    connection: gio::DBusConnection,
    session: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    _activated: gio::SignalSubscription,
    _responses: gio::SignalSubscription,
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        let Some(session) = self.session.lock().ok().and_then(|slot| slot.clone()) else {
            return;
        };
        let _ = self.connection.call_sync(
            Some("org.freedesktop.portal.Desktop"),
            &session,
            "org.freedesktop.portal.Session",
            "Close",
            None,
            None,
            gio::DBusCallFlags::NONE,
            2_000,
            None::<&gio::Cancellable>,
        );
    }
}

/// The shortcut id we bind inside the portal session.
const SHORTCUT_ID: &str = "toggle-overlay";

/// The default binding, matching the Windows app.
const PREFERRED_TRIGGER: &str = "ALT+space";

/// The prefix every portal Request object path starts with.
const REQUEST_PREFIX: &str = "/org/freedesktop/portal/desktop/request";

/// Starts the portal session and binds Alt+Space, delivering presses to
/// `sender`. Returns `None` when the portal is unavailable or refused.
pub fn start(sender: Sender<HotkeyEvent>) -> Option<GlobalHotkey> {
    let connection = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).ok()?;

    // `Activated` is emitted from the session object, whose path is not known
    // until CreateSession answers, so match the interface without a path.
    let activated = {
        let sender = sender.clone();
        connection.subscribe_to_signal(
            Some("org.freedesktop.portal.Desktop"),
            Some("org.freedesktop.portal.GlobalShortcuts"),
            Some("Activated"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let Some(id) = signal.parameters.child_value(1).get::<String>() else {
                    return;
                };
                if id == SHORTCUT_ID {
                    let _ = sender.send(HotkeyEvent::ToggleOverlay);
                }
            },
        )
    };

    // Responses to CreateSession / BindShortcuts arrive on the Request object
    // named by each call's return value. Forward them to the worker thread.
    let (response_sender, response_receiver) =
        mpsc::channel::<(String, u32, HashMap<String, glib::Variant>)>();
    let responses = {
        let response_sender = response_sender.clone();
        connection.subscribe_to_signal(
            Some("org.freedesktop.portal.Desktop"),
            Some("org.freedesktop.portal.Request"),
            Some("Response"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |signal| {
                if !signal.object_path.starts_with(REQUEST_PREFIX) {
                    return;
                }
                let response = signal.parameters.child_value(0).get::<u32>().unwrap_or(2);
                let results = signal
                    .parameters
                    .child_value(1)
                    .get::<HashMap<String, glib::Variant>>()
                    .unwrap_or_default();
                let _ = response_sender.send((signal.object_path.to_string(), response, results));
            },
        )
    };

    let worker_connection = connection.clone();
    let session_slot = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    {
        let session_slot = session_slot.clone();
        std::thread::spawn(move || {
            match create_session(&worker_connection, &response_receiver) {
                Ok(session) => {
                    if let Ok(mut slot) = session_slot.lock() {
                        *slot = Some(session.clone());
                    }
                    match bind_shortcut(&worker_connection, &response_receiver, &session) {
                        Ok(()) => {
                            eprintln!("hotkey: {PREFERRED_TRIGGER} bound through the portal")
                        }
                        Err(error) => eprintln!("hotkey: bind failed: {error}"),
                    }
                }
                Err(error) => eprintln!("hotkey: session failed: {error}"),
            }
        });
    }

    Some(GlobalHotkey {
        connection,
        session: session_slot,
        _activated: activated,
        _responses: responses,
    })
}

/// Creates the global-shortcuts session and returns its object path.
fn create_session(
    connection: &gio::DBusConnection,
    responses: &mpsc::Receiver<(String, u32, HashMap<String, glib::Variant>)>,
) -> Result<String, String> {
    let token = format!("llama_create_{}", std::process::id());
    let options = session_options(&token, "llama_session");
    let request_handle = call_request(connection, "CreateSession", &options, &token)?;
    let (response, results) = wait_for_response(responses, &request_handle, 10)?;
    if response != 0 {
        return Err(format!("CreateSession returned response {response}"));
    }
    results
        .get("session_handle")
        .and_then(glib::Variant::get::<String>)
        .ok_or_else(|| "CreateSession returned no session handle".to_string())
}

/// Binds Alt+Space inside the session.
fn bind_shortcut(
    connection: &gio::DBusConnection,
    responses: &mpsc::Receiver<(String, u32, HashMap<String, glib::Variant>)>,
    session: &str,
) -> Result<(), String> {
    let token = format!("llama_bind_{}", std::process::id());
    let properties = glib::VariantDict::new(None);
    let description = glib::Variant::from("Open the Llama chat overlay");
    let preferred = glib::Variant::from(PREFERRED_TRIGGER);
    properties.insert_value("description", &description);
    properties.insert_value("preferred_trigger", &preferred);
    let shortcut = glib::Variant::tuple_from_iter([
        glib::Variant::from(SHORTCUT_ID),
        properties.end(),
    ]);
    let shortcuts = glib::Variant::array_from_iter::<glib::Variant>(std::iter::once(shortcut));
    // The session handle is a DBus object path (`o`), not a string; and the
    // trailing argument is the usual portal `a{sv}` options dict carrying the
    // handle token.
    let session = glib::Variant::parse(Some(glib::VariantTy::OBJECT_PATH), session)
        .map_err(|error| format!("BindShortcuts: invalid session path: {error}"))?;
    let options = glib::VariantDict::new(None);
    let token_value = glib::Variant::from(token.clone());
    options.insert_value("handle_token", &token_value);
    let parameters = glib::Variant::tuple_from_iter([
        session,
        shortcuts,
        glib::Variant::from(""),
        options.end(),
    ]);
    let request_handle =
        call_request_with(connection, "BindShortcuts", &parameters, &token)?;
    // The desktop shows a confirmation/selection dialog the first time; give
    // the user plenty of time to answer it.
    let (response, _results) = wait_for_response(responses, &request_handle, 180)?;
    if response != 0 {
        return Err(format!("BindShortcuts returned response {response}"));
    }
    Ok(())
}

/// Builds the `a{sv}` options for CreateSession.
fn session_options(handle_token: &str, session_token: &str) -> glib::Variant {
    let options = glib::VariantDict::new(None);
    let handle = glib::Variant::from(handle_token);
    let session = glib::Variant::from(session_token);
    options.insert_value("handle_token", &handle);
    options.insert_value("session_handle_token", &session);
    glib::Variant::tuple_from_iter([options.end()])
}

/// Calls a portal method with one `a{sv}` argument and returns the request
/// object path it reports.
fn call_request(
    connection: &gio::DBusConnection,
    method: &str,
    parameters: &glib::Variant,
    token: &str,
) -> Result<String, String> {
    call_request_with(connection, method, parameters, token)
}

/// Calls a portal method and derives the Request object path.
fn call_request_with(
    connection: &gio::DBusConnection,
    method: &str,
    parameters: &glib::Variant,
    token: &str,
) -> Result<String, String> {
    let reply = connection
        .call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.GlobalShortcuts",
            method,
            Some(parameters),
            // Do not let GDBus enforce `o` here: several portal frontends
            // (notably the KDE one) wrap the single out argument in a tuple,
            // so accept either shape below.
            None,
            gio::DBusCallFlags::NONE,
            10_000,
            None::<&gio::Cancellable>,
        )
        .map_err(|error| format!("{method}: {error}"))?;
    let handle = if reply.type_().is_tuple() {
        reply
            .child_value(0)
            .get::<String>()
            .ok_or_else(|| format!("{method}: no request handle"))?
    } else {
        reply
            .get::<String>()
            .ok_or_else(|| format!("{method}: no request handle"))?
    };
    // The portal returns the concrete request path; the fallback reconstructs
    // the documented form when a portal returns an empty path.
    if handle.is_empty() {
        let sender = connection
            .unique_name()
            .map(|name| name.trim_start_matches(':').replace('.', "_"))
            .unwrap_or_default();
        Ok(format!("{REQUEST_PREFIX}/{sender}/{token}"))
    } else {
        Ok(handle)
    }
}

/// Blocks until the named request's Response signal arrives.
fn wait_for_response(
    responses: &mpsc::Receiver<(String, u32, HashMap<String, glib::Variant>)>,
    request: &str,
    timeout_seconds: u64,
) -> Result<(u32, HashMap<String, glib::Variant>), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err("the portal did not answer".to_string());
        }
        match responses.recv_timeout(remaining.min(Duration::from_millis(250))) {
            Ok((path, response, results)) if path == request => return Ok((response, results)),
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("the portal connection closed".to_string())
            }
        }
    }
}
