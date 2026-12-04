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
| Alt+Space global hotkey summon/dismiss | `shell::hotkey` (GlobalShortcuts portal) | ✅ |
| Esc dismiss, hide-not-close, prewarm | `shell::overlay` (WebKit) | ✅ |
| Refresh semantics / monitor pin | `shell::overlay` | ✅ |
| WebView origin policy | `common::web_origin` | ✅ |
| Chat round-trip through managed server | verified via `/v1/chat/completions` | ✅ |

## 4. Tray, notifications, settings

| Feature | Rust target | Status |
| --- | --- | --- |
| StatusNotifierItem tray icon/menu | `shell::tray` (ksni) | ✅ |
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
| MSIX / Store | native package (AUR/deb/rpm/AppImage/Flatpak) | ➖ |
| Windows toast richness | `org.freedesktop.Notifications` actions | ➖ |
| ARM64 Windows target | native aarch64 Linux target | ➖ |

## Build requirements

- Rust 1.92+ (workspace currently builds with the installed toolchain).
- GTK4 development files (`gtk4` 4.24.x).
- WebKitGTK 6.0 development files: Arch package `webkitgtk-6.0`.
- `libsoup-3.0`, `javascriptcoregtk-6.0` (pulled in by the above).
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
