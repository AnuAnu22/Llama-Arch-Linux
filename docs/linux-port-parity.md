# Llama Linux Port — Feature-Parity Checklist

Living checklist for the Arch Linux port. Source of truth is the Windows
baseline at `6609cfd` (v0.15.0), with the Llama-macOS app as the primary
architectural reference and unmerged Windows branches consulted only where a
feature is genuinely missing from the baseline.

Legend: ✅ implemented · 🟨 in progress · ⬜ pending · ➖ platform equivalent

## Target crate layout

| Crate | Mirrors | Responsibility |
| --- | --- | --- |
| `crates/common` | `LlamaApp.Common` | Pure, testable utilities: deep links, tokenizer, GGUF, disk space, policies, secrets, update checks |
| `crates/catalog` | `LlamaApp.Catalog` | Built-in model catalogue |
| `crates/huggingface` | `LlamaApp.HuggingFace` | Hub client, search, repository/file resolution |
| `crates/backend` | `LlamaApp.LlamaCpp` | Server lifecycle, model resolution, memory fit, presets, downloads |
| `crates/shell` | `App.xaml`, `Views`, `SettingsWindow`, tray/notify/hotkey | GTK4 + WebKitGTK 6.0 application and binary |

## 1. Server lifecycle (`LlamaApp.LlamaCpp/LlamaManager.cs`)

| Feature | Rust target | Status |
| --- | --- | --- |
| Spawn managed `llama serve` | `backend::LlamaServer::spawn` | ✅ |
| Health polling | `backend::LlamaServer::wait_for_health` | ✅ |
| Clean stop / kill on drop | `backend::LlamaServerHandle` | ✅ |
| Default port 9931 | `backend::DEFAULT_SERVER_PORT` | ✅ |
| Adopt already-running server | `backend::LlamaServer::adopt` | ✅ |
| Binary resolution (setting → `LLAMA_BIN` → supported PATH → managed) | `backend::llama_install::resolve` | ✅ |
| Version floor (`b12765`, newer accepted, never downgraded) | `backend::llama_install::parse_build` | ✅ |
| Install/repair via `llama.app/install.sh` (latest, floor-verified) | `backend::llama_install::ensure` | ✅ |
| Non-blocking startup + install status in the flyout | `shell::app` | ✅ |
| Loopback / specific / all-interfaces bind | `backend::LlamaServerConfig::health_host` | ✅ |
| API key generation, persistence, loopback exemption | `common::server_auth` | ✅ |
| Idle unload, models-max, KV cache type | `backend::LlamaServerConfig::full_args` | ✅ |
| Custom serve-argument policy + passthrough | `common::serve_args` + `full_args` | ✅ |
| Model presets INI + per-model overrides | `backend::presets` | ✅ |
| Draft-head detection / speculative decoding | `common::draft_heads` + `--spec-type` | ✅ |
| Restart on settings change | `backend::LlamaServer::restart` | ✅ |
| Failure tails, status derivation, PID file | `backend::LlamaServer` | ✅ |
| Chat completions + SSE event parsing | `backend::client`, `backend::sse` | ✅ |
| Live spawn/health/stop integration test | `crates/backend/tests/live_server.rs` | ✅ |
| Snapshot/equality + schema tests | `backend::snapshot` | ✅ |

## 2. Models, catalogue, Hugging Face

| Feature | Rust target | Status |
| --- | --- | --- |
| Remote catalogue (families → sizes → builds, flatten) | `catalog::fetch_families` / `flatten` | ✅ |
| Microsoft Aion catalogue supplement (genuinely missing in baseline) | `catalog::aion` | ✅ |
| Hub search / pagination / failure classification | `huggingface::HubClient` | ✅ |
| Repository file listing + GGUF selection | `huggingface::repo` | ✅ |
| Model family metadata | `huggingface::family` | ✅ |
| Download with progress, speed, ETA, pause/resume/cancel | `backend::download` | ✅ |
| Download failure classification | `common::download_failure` | ✅ |
| Model load / unload / delete | `backend::models` + `backend::manager` | ✅ |
| Local import (Open With, share, managed, install, enrolled folders) | `backend::local_import` | ✅ |
| Enrolled folder scan + watch | `backend::enrolled` | ✅ |
| Memory fit + context memory estimate | `backend::memory` | ✅ |
| Hardware fit heuristic (Fit / Might / NoWay) | `backend::fit` | ✅ |
| Per-model context/quantization options subrow (genuinely missing in baseline) | `shell::views::model_options` | ✅ |
| Model brand names / display names | `common::brands` | ✅ |
| Installed models from the Hub cache | `catalog::fetch_local` | ✅ |
| Managed-server cache wiring (`HF_HUB_CACHE` → `cache_directory`) | `backend::LlamaServerConfig::cache_directory` | ✅ |
| Installed / family / Hub row UI parity | `shell::views` (flyout rows) | ✅ |
| Flyout sizing (Windows 420 width, macOS content-sized height) | `shell::ui::flyout` | ✅ |
| Single-scroll model list + separate details scroller | `shell::ui::flyout` | ✅ |
| Hub results viewport (190 DIP cap, reserved scrollbar gutter) | `shell::ui::flyout` | ✅ |

The flyout keeps the Windows 420 px width and card language, but sizes its
height to the content like the macOS menu: the featured/family list shows all
rows at the default size, while a long installed library scrolls inside a
screen-derived cap. The Hub results panel reserves its own 190 px scroll
viewport (the Windows `HubResultsPanel` cap) and the window grows around it, so
opening search never squeezes the model list. Details use a dedicated scroller
instead of the outer card, which removes the nested-scrollbar behaviour of the
first port.

## 3. Chat overlay and WebView

| Feature | Rust target | Status |
| --- | --- | --- |
| GTK4 window hosting WebKitGTK 6.0 | `shell::window` | ✅ |
| Load managed server chat URL | `shell::window` | ✅ |
| Alt+Space global hotkey summon/dismiss | `shell::hotkey` (GlobalShortcuts portal) | ✅ (falls back when the chord is taken) |
| Esc dismiss, hide-not-close, prewarm | `shell::overlay` (WebKit) | ✅ |
| Refresh semantics / monitor pin | `shell::overlay` | ✅ |
| WebView origin policy | `common::web_origin` | ✅ |
| Chat round-trip through managed server | verified via `/v1/chat/completions` | ✅ |

### Global shortcut negotiation

The Windows app registers Alt+Space with `RegisterHotKey`. On Wayland that API
does not exist, so the port asks `org.freedesktop.portal.GlobalShortcuts` to
bind `toggle-overlay`. The portal is the only portable path: it works on KDE,
GNOME 48+, and wlroots compositors, and the desktop owns the actual grab, which
keeps sandboxed/Flatpak builds possible.

Three details make the binding reliable in practice:

- **Availability probe.** KDE's `isGlobalShortcutAvailable` counts the caller's
  own registration as a conflict, so using it directly makes the app walk to
  the next candidate on every launch. The port instead calls
  `getGlobalShortcutsByKey` and ignores entries whose component id is our own
  (`org.ggml.llama.linux`). Triggers are tried in order: `Alt+Space` (Windows
  parity), `Ctrl+Alt+Space`, `Meta+Space`, `Ctrl+Shift+Space`. `LLAMA_HOTKEY`
  overrides the whole list.
- **Stale portal grants.** `BindShortcuts` only prompts for shortcut ids the
  desktop has not seen; for a known id KDE restores the previously approved
  chord and ignores `preferred_trigger`. If that restored chord is now held by
  another component (KRunner owns `Alt+Space` on stock Plasma), the port moves
  only its own action with
  `org.kde.KGlobalAccel.setShortcut(..., NoAutoloading)` to the free trigger it
  picked, then logs the result. No other component is touched.
- **Timing.** The bind request can wait up to an hour for a user answer, so it
  runs on a dedicated thread; the overlay and tray stay responsive while the
  desktop's shortcut dialog is open.

The granted chord is written to `kglobalshortcutsrc` (KDE) or the equivalent
desktop store, so later launches are prompt-free. The log always prints the
chord actually in effect:

```text
hotkey: portal granted Alt+Space
hotkey: Alt+Space is reserved; rebound to CTRL+ALT+space
hotkey: CTRL+ALT+space bound through the portal
```

## 4. Tray, notifications, settings

| Feature | Rust target | Status |
| --- | --- | --- |
| StatusNotifierItem tray icon/menu | `shell::tray` (ksni) | ✅ |
| Anchored flyout above the panel | `shell::ui::layer_shell` | ✅ (GTK fallback when unavailable) |
| Theme-aware icon | `shell::tray` | ✅ |
| Freedesktop notifications + progress/cancel actions | `shell::app::notify` | ✅ |
| Settings model + persistence | `shell::settings` | ✅ |
| Settings window parity | `shell::settings_window` | ✅ |
| Startup autostart entry | `shell::autostart` | ✅ |
| Logging + sanitization | `common::log` | ✅ |
| Update checker | `common::update_checker` | ✅ |
| Secret storage via keyring | `common::secrets` | ✅ (AES-256-GCM per-user key; DPAPI equivalent) |
| User-agent policy | `common::user_agent` | ✅ (every HTTP client, incl. the local server) |
| Footer device indicator + API-key lock | `shell::ui::flyout` | ✅ (GPU/CPU chip + lock → clipboard copy) |

### Flyout anchoring

A plain Wayland toplevel cannot choose its own position, so the tray flyout
would appear wherever the compositor decides. On compositors that implement
`zwlr_layer_shell_v1` (Plasma, wlroots) the port pins the flyout to the
bottom-right corner of the output, above any reserved panel area, matching the
Windows tray popup; without layer-shell it falls back to a normal window
rather than failing to start.

`gtk4-layer-shell` interposes libwayland symbols, so it must be mapped before
GTK opens the display. A late `dlopen` is too late. When the library is found,
`main()` calls `layer_shell::preload_and_reexec()`, which re-executes the
process once with `LD_PRELOAD` set, then removes the variable from the
environment and marks the second run. Children (`llama serve`, the installer,
`xdg-open`) therefore never inherit the preload.

The loader checks `$LLAMA_GTK4_LAYER_SHELL`, `~/.local/lib`,
`/usr/local/lib`, `/usr/lib`, then the bare soname on the linker path.
`gtk_layer_is_supported()` is the final gate, so an installed library on a
compositor without the protocol still degrades to the ordinary window.

## 5. Deep links, handoff, single instance

| Feature | Rust target | Status |
| --- | --- | --- |
| `llama://` scheme handling | `shell::deeplink` | ✅ |
| Open With deep-link handoff (genuinely missing in baseline) | `shell::deep_link` + `shell::handoff` + `backend::local_import` | ✅ |
| Single-instance handoff | `shell::handoff` (Unix socket + pending file) | ✅ |
| Shared image import | `common::shared_image` | ✅ |

The installed `.desktop` entry registers `MimeType=x-scheme-handler/llama;
application/x-gguf;`, so dropping or choosing a `.gguf` file under the app
name is offered as “Open with Llama”.

## 6. Deliberate platform deviations

| Windows behaviour | Linux equivalent | Status |
| --- | --- | --- |
| Mica acrylic + rounded corners | CSS/backdrop approximation; compositor blur per DE | ➖ |
| WinRT activation/share | xdg-desktop-portal + scheme handler | ➖ |
| DPAPI | Secret Service / keyring | ➖ |
| MSIX / Store | script installer + GitHub release archives (x86_64/aarch64) | ➖ |
| Windows toast richness | `org.freedesktop.Notifications` actions | ➖ |
| ARM64 Windows target | native aarch64 Linux target | ➖ |

## Distribution and installation

The Windows app ships as a signed MSIX and installs with a double-click. The
Linux port keeps the same one-command experience without requiring `sudo`:

```bash
curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/install.sh | sh
```

`install.sh` downloads `llama-app-$ARCH.tar.gz` from the latest GitHub release,
verifies its published SHA-256, installs the binary under
`~/.local/lib/llama-app`, links `~/.local/bin/llama-app`, then runs the binary's
`--integrate` command to register the `.desktop` entry, icon, and `llama://`
scheme handler. It checks the GTK4/WebKitGTK runtime first and prints the exact
`pacman` command when something is missing. `uninstall.sh` (or
`install.sh --uninstall`) stops the app and removes the binary, launcher entry,
icon, and autostart file; `--purge` also removes settings, logs, and models.
The llama.cpp runtime installed by `llama.app` is deliberately left untouched,
matching the Windows uninstaller's behaviour.

Release archives are built by `.github/workflows/linux-release.yml` on Arch
Linux for x86_64 and aarch64 and attached to the tag. The asset names
(`llama-app-x86_64.tar.gz`, `llama-app-aarch64.tar.gz`) and the
`releases/latest/download/...` path are a public contract with `install.sh`.
`.github/workflows/linux-ci.yml` runs the same test/package path on every push
and pull request.

## Flyout presentation

The flyout keeps the Windows 420 px width but adopts the macOS menu's finish:
one continuous 12 px-radius surface (no inner card outline), 13/11 px type,
quiet full-width row hovers, a 30 px rounded search field, overlay scrollbars
instead of a reserved gutter, a bottom fade when more rows are below, and a
footer with the status dot, version, runtime build, device chip, and API-key
lock separated into left/right groups. `Adwaita Sans` is preferred, falling
back to Inter/Cantarell/Noto Sans. On compositors without backdrop blur the
surface is opaque so text never bleeds through a bright wallpaper.



- Rust 1.92+ (workspace currently builds with the installed toolchain).
- GTK4 development files (`gtk4` 4.24.x).
- WebKitGTK 6.0 development files: Arch package `webkitgtk-6.0`.
- `libsoup-3.0`, `javascriptcoregtk-6.0` (pulled in by the above).
- `gtk4-layer-shell` (optional; Arch package `gtk4-layer-shell`) for pinned
  tray placement. Without it the flyout is a normal window.
- `curl` and `zstd` for the first-run llama.cpp install (the installer falls
  back to downloading its own `unzstd` when `zstd` is absent).

The app resolves an existing `llama` first and only runs
`https://llama.app/install.sh` when the binary is missing or older than the
`b12765` floor. The installer probes CUDA → ROCm → Vulkan → CPU and downloads
the matching prebuilt binary into `~/.llama-app`, then installs it as
`~/.local/bin/llama`. No compiler is required; unsupported hardware needs a
manual `llama.cpp` build.

Build and test:

```bash
cargo check --workspace
cargo test --workspace
cargo build --workspace
```

Run the prototype (managed server + GTK4/WebKitGTK window):

```bash
LLAMA_BIN=/path/to/llama \
LLAMA_MODEL=/path/to/model.gguf \
./target/debug/llama-shell
```
