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

/// Stable application id, shared with the tray icon and desktop entry. KDE's
/// global-shortcut registry keys our component by this name.
const APP_ID: &str = "org.ggml.llama.linux";

/// Trigger candidates in preference order. `ALT+space` matches the desktop
/// app; KDE reserves it for KRunner, so when the registry reports a conflict
/// the next free combination is requested instead.
const TRIGGERS: &[&str] = &[
    "ALT+space",
    "CTRL+ALT+space",
    "META+space",
    "CTRL+SHIFT+space",
];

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
                eprintln!("hotkey: activated {id}");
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
    let trigger = choose_trigger(&connection);
    let session_slot = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    {
        let session_slot = session_slot.clone();
        let worker_trigger = trigger.clone();
        std::thread::spawn(move || {
            match create_session(&worker_connection, &response_receiver) {
                Ok(session) => {
                    if let Ok(mut slot) = session_slot.lock() {
                        *slot = Some(session.clone());
                    }
                    match bind_shortcut(
                        &worker_connection,
                        &response_receiver,
                        &session,
                        &worker_trigger,
                    ) {
                        Ok(granted) => {
                            let mut effective = worker_trigger.clone();
                            if let Some(granted) = granted.as_deref() {
                                if !same_trigger(granted, &worker_trigger)
                                    // The portal returns the previously approved
                                    // chord when it has one. If another
                                    // component holds that chord (KRunner owns
                                    // Alt+Space on KDE), it will never reach
                                    // us, so move our own action to the free
                                    // trigger we picked.
                                    && trigger_held_by_others(&worker_connection, granted) == Some(true)
                                {
                                    match retarget_shortcut(&worker_connection, &worker_trigger) {
                                        Ok(()) => {
                                            eprintln!(
                                                "hotkey: {granted} is reserved; rebound to {worker_trigger}"
                                            )
                                        }
                                        Err(error) => {
                                            eprintln!(
                                                "hotkey: could not move {granted} to {worker_trigger}: {error}"
                                            );
                                            effective = granted.to_string();
                                        }
                                    }
                                } else if !same_trigger(granted, &worker_trigger) {
                                    // The desktop honoured a custom binding the
                                    // user chose earlier; keep it.
                                    effective = granted.to_string();
                                }
                            }
                            eprintln!("hotkey: {effective} bound through the portal")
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

/// Picks the shortcut to ask the portal for.
///
/// `LLAMA_HOTKEY` overrides everything (useful for testing or for users who
/// prefer a different chord). Otherwise the first candidate that KDE's
/// registry reports as free wins; on desktops without that registry the
/// Windows default is used unchanged.
fn choose_trigger(connection: &gio::DBusConnection) -> String {
    if let Ok(explicit) = std::env::var("LLAMA_HOTKEY") {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            return explicit.to_string();
        }
    }
    for trigger in TRIGGERS {
        match trigger_held_by_others(connection, trigger) {
            Some(true) => continue,
            _ => return (*trigger).to_string(),
        }
    }
    TRIGGERS[0].to_string()
}

/// Compares portal/KDE trigger spellings ("ALT+space" vs "Alt+Space").
fn same_trigger(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// One entry of `org.kde.KGlobalAccel.getGlobalShortcutsByKey`: shortcut id,
/// description, component id, component name, context id, context name, keys,
/// default keys.
type ShortcutInfo = (
    String,
    String,
    String,
    String,
    String,
    String,
    Vec<i32>,
    Vec<i32>,
);

/// Whether a component other than ours owns `trigger`.
///
/// `isGlobalShortcutAvailable` cannot be used here: it reports the caller's own
/// registration as a conflict, which would make the app walk to the next
/// candidate on every launch. Returns `None` when KDE's registry is absent or
/// the trigger cannot be translated.
fn trigger_held_by_others(connection: &gio::DBusConnection, trigger: &str) -> Option<bool> {
    let key = qt_key(trigger)?;
    let parameters = glib::Variant::tuple_from_iter([glib::Variant::from(key)]);
    let reply = connection
        .call_sync(
            Some("org.kde.kglobalaccel"),
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
            "getGlobalShortcutsByKey",
            Some(&parameters),
            None,
            gio::DBusCallFlags::NONE,
            2_000,
            None::<&gio::Cancellable>,
        )
        .ok()?;
    let reply = if reply.type_().is_tuple() {
        reply.child_value(0)
    } else {
        reply
    };
    let entries = reply.get::<Vec<ShortcutInfo>>()?;
    Some(entries.iter().any(|entry| entry.2 != APP_ID))
}

/// Maps a portal trigger string to the Qt key code KDE's registry expects.
fn qt_key(trigger: &str) -> Option<i32> {
    // Qt::KeyboardModifier bits (the registry uses Qt 5/6 key codes).
    const SHIFT: i32 = 0x0200_0000;
    const CTRL: i32 = 0x0400_0000;
    const ALT: i32 = 0x0800_0000;
    const META: i32 = 0x1000_0000;
    const SPACE: i32 = 0x20;
    match trigger.to_ascii_uppercase().as_str() {
        "ALT+SPACE" => Some(ALT | SPACE),
        "CTRL+ALT+SPACE" => Some(CTRL | ALT | SPACE),
        "META+SPACE" => Some(META | SPACE),
        "CTRL+SHIFT+SPACE" => Some(CTRL | SHIFT | SPACE),
        _ => None,
    }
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
        .and_then(|value| {
            // The portal spec says `o` (object path), but some fronts hand it
            // back as `s`. `str()` accepts both.
            value
                .try_get::<String>()
                .ok()
                .or_else(|| value.str().map(str::to_string))
        })
        .ok_or_else(|| "CreateSession returned no session handle".to_string())
}

/// Binds the chosen trigger inside the session and reports what the desktop
/// actually granted for our shortcut.
fn bind_shortcut(
    connection: &gio::DBusConnection,
    responses: &mpsc::Receiver<(String, u32, HashMap<String, glib::Variant>)>,
    session: &str,
    trigger: &str,
) -> Result<Option<String>, String> {
    let token = format!("llama_bind_{}", std::process::id());
    let properties = glib::VariantDict::new(None);
    let description = glib::Variant::from("Open the Llama chat overlay");
    let preferred = glib::Variant::from(trigger);
    properties.insert_value("description", &description);
    properties.insert_value("preferred_trigger", &preferred);
    // The portal (and xdg-desktop-portal-kde) expects `(sa{sv})` per shortcut
    // — `(id, options)` — inside an `a(sa{sv})` array, with the human-readable
    // description in the options dict.
    let shortcut =
        glib::Variant::tuple_from_iter([glib::Variant::from(SHORTCUT_ID), properties.end()]);
    let shortcut_type = glib::VariantTy::new("(sa{sv})")
        .map_err(|error| format!("BindShortcuts: invalid shortcut type: {error}"))?;
    let shortcuts =
        glib::Variant::array_from_iter_with_type(&shortcut_type, std::iter::once(shortcut));
    // The session handle is a DBus object path (`o`), not a string; build a
    // real object-path variant so the method signature matches. (The portal
    // returns it as a string inside the results dict.)
    let session = glib::variant::ObjectPath::try_from(session.to_string())
        .map_err(|_| "BindShortcuts: invalid session path".to_string())?;
    let session: glib::Variant = session.into();
    let options = glib::VariantDict::new(None);
    let token_value = glib::Variant::from(token.clone());
    options.insert_value("handle_token", &token_value);
    let parameters = glib::Variant::tuple_from_iter([
        session,
        shortcuts,
        glib::Variant::from(""),
        options.end(),
    ]);
    let request_handle = call_request_with(connection, "BindShortcuts", &parameters, &token)?;
    // The desktop shows a confirmation/selection dialog the first time and the
    // answer is entirely user-driven. An hour is effectively "wait for the
    // user": the reply normally arrives in seconds, and a frontend that never
    // shows the dialog only costs one sleeping worker thread.
    let (response, results) = wait_for_response(responses, &request_handle, 3600)?;
    if response != 0 {
        return Err(format!("BindShortcuts returned response {response}"));
    }
    // The desktop may have granted a different trigger than the one we asked
    // for (for example when Alt+Space is already taken). Report what it chose
    // so the binding is visible in the log instead of silently wrong.
    let granted = results
        .get("shortcuts")
        .and_then(|value| value.get::<Vec<(String, HashMap<String, glib::Variant>)>>())
        .and_then(|shortcuts| {
            shortcuts
                .into_iter()
                .find(|(id, _)| id == SHORTCUT_ID)
                .and_then(|(_, options)| {
                    options
                        .get("trigger_description")
                        .and_then(|value| value.str())
                        .map(str::to_string)
                })
        });
    match granted.as_deref() {
        Some(granted) => eprintln!("hotkey: portal granted {granted}"),
        None => eprintln!("hotkey: portal granted no concrete trigger"),
    }
    Ok(granted)
}

/// Moves our own action in KDE's global-shortcut registry to `trigger`.
///
/// The portal returns a previously approved chord for a known shortcut id and
/// ignores `preferred_trigger`, so a user who once approved an unusable chord
/// (Alt+Space belongs to KRunner) would otherwise keep a dead binding. Only
/// our own action is touched, and only when the grant is known to be held by
/// another component.
fn retarget_shortcut(connection: &gio::DBusConnection, trigger: &str) -> Result<(), String> {
    let key = qt_key(trigger).ok_or_else(|| format!("unsupported trigger {trigger}"))?;
    if trigger_held_by_others(connection, trigger) == Some(true) {
        return Err(format!("{trigger} is already held by another component"));
    }
    let action_id = glib::Variant::array_from_iter_with_type(
        &glib::VariantTy::new("s").map_err(|error| error.to_string())?,
        [APP_ID, SHORTCUT_ID, "Llama", "Open the Llama chat overlay"]
            .into_iter()
            .map(glib::Variant::from),
    );
    let keys = glib::Variant::array_from_iter_with_type(
        &glib::VariantTy::new("i").map_err(|error| error.to_string())?,
        std::iter::once(glib::Variant::from(key)),
    );
    // KGlobalAccel::NoAutoloading: assign this chord instead of restoring the
    // saved one. The new binding is persisted for the next launch.
    let parameters = glib::Variant::tuple_from_iter([action_id, keys, glib::Variant::from(4u32)]);
    let reply = connection
        .call_sync(
            Some("org.kde.kglobalaccel"),
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
            "setShortcut",
            Some(&parameters),
            None,
            gio::DBusCallFlags::NONE,
            2_000,
            None::<&gio::Cancellable>,
        )
        .map_err(|error| error.to_string())?;
    // The daemon answers with the keys it actually assigned. An empty list
    // means it refused (another component grabbed the chord in the meantime),
    // in which case the caller keeps the chord the portal granted.
    let assigned = if reply.type_().is_tuple() {
        reply.child_value(0).get::<Vec<i32>>()
    } else {
        reply.get::<Vec<i32>>()
    }
    .unwrap_or_default();
    if assigned.contains(&key) {
        Ok(())
    } else {
        Err(format!("KDE did not assign {trigger}"))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_spellings_compare_case_insensitively() {
        assert!(same_trigger("Alt+Space", "ALT+space"));
        assert!(same_trigger(" CTRL+ALT+space ", "Ctrl+Alt+Space"));
        assert!(!same_trigger("Alt+Space", "Ctrl+Alt+Space"));
    }

    #[test]
    fn qt_key_codes_match_kglobalaccel_values() {
        // Values verified against org.kde.kglobalaccel.isGlobalShortcutAvailable
        // on Plasma 6: Qt::ALT|Key_Space etc.
        assert_eq!(qt_key("ALT+space"), Some(134_217_760));
        assert_eq!(qt_key("CTRL+ALT+space"), Some(201_326_624));
        assert_eq!(qt_key("META+space"), Some(268_435_488));
        assert_eq!(qt_key("CTRL+SHIFT+space"), Some(100_663_328));
        assert_eq!(qt_key("Alt+L"), None);
    }

    #[test]
    fn default_trigger_list_starts_with_the_desktop_app_binding() {
        assert_eq!(TRIGGERS.first().copied(), Some("ALT+space"));
        assert!(TRIGGERS.iter().all(|trigger| qt_key(trigger).is_some()));
    }
}
