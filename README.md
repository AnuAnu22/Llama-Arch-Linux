# Llama for Linux

**Local LLMs, one click away — right from your Linux system tray.**

Llama is a native Arch Linux tray app for running
[llama.cpp](https://github.com/ggml-org/llama.cpp) models locally. It is a
one-to-one port of [Llama for Windows](https://github.com/ggml-org/Llama-Windows)
and [Llama for Mac](https://github.com/ggml-org/Llama-macOS), rebuilt with
**GTK4 + WebKitGTK 6.0 + Rust** — no .NET, no WinUI, no Electron.

<img width="420" height="660" alt="Llama flyout pinned above the KDE Plasma taskbar, showing installed models" src=".images/linux-flyout.png" />

## Install

Arch Linux, per-user, no `sudo`:

```bash
curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/install.sh | sh
```

That downloads the latest release for your architecture, verifies its
checksum, installs it to `~/.local`, and registers the launcher entry, icon,
and `llama://` scheme handler. Open **Llama** from your application launcher,
or run `llama-app`.

From a clone, run the same script locally:

```bash
./install.sh
```

### Uninstall

```bash
curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/uninstall.sh | sh
```

Your settings, logs, and downloaded models are kept. Add `--purge` to remove
those too. A local clone can use `./uninstall.sh`.

### Requirements

The installer checks for the runtime libraries and tells you exactly what is
missing:

```bash
sudo pacman -S --needed gtk4 webkitgtk-6.0
```

`gtk4-layer-shell` is optional; with it the flyout is pinned to the corner of
the screen above your panel, exactly like the Windows tray popup. Without it,
Llama still runs and shows a normal window.

llama.cpp itself needs no compiler: the app runs the official
[`llama.app` installer](https://llama.app/install.sh) on first run, picks the
CUDA/ROCm/Vulkan/CPU build that matches your hardware, and keeps a `b12765`
minimum (newer is accepted, never downgraded).

## Highlights

- **Lives in your tray** — a borderless flyout pinned to the bottom-right corner
  above the panel (layer-shell), with a StatusNotifierItem icon on KDE, GNOME,
  and wlroots desktops
- **Zero-setup llama.cpp** — uses your existing `llama`, or installs the right
  build for you
- **One-click models** — browse and download recommended models from the
  Hugging Face Hub
- **Memory-bounded multi-model serving** — models stay loaded while they fit,
  with a 1 GiB safety margin and least-recently-used eviction instead of a
  one-model cap
- **Model details** — context-length picker with per-option memory estimates
  read from the GGUF header, remembered per model, plus chat, copy-model-ID,
  curl-request, and Hugging Face actions
- **Standard storage** — models live in the Hugging Face cache, shared with
  `llama.cpp` and other tools
- **Spotlight-like overlay** — press `Ctrl+Alt+Space` from any app to chat with
  your loaded model

## The overlay

`Ctrl+Alt+Space` from any app opens a borderless window with the WebUI for
whichever model is loaded. It hides instead of closing, so re-summoning is
instant and your conversation is still there.

Windows uses `Alt+Space`. On KDE Plasma that chord belongs to KRunner, so the
Linux port asks the `org.freedesktop.portal.GlobalShortcuts` portal for the
first free chord in this order: `Alt+Space`, `Ctrl+Alt+Space`, `Meta+Space`,
`Ctrl+Shift+Space`. The granted chord is remembered by the desktop. Set
`LLAMA_HOTKEY` to force a specific one.

<p align="center">
  <img src=".images/overlay_streaming.gif" alt="Streaming a response in the overlay" width="640">
</p>

## How it works

Llama manages a `llama serve` process and talks to it over its REST API. Your
models stay in the standard Hugging Face cache
(`~/.cache/huggingface/hub`), shared with `llama.cpp` and HF tooling.
Settings, logs, and runtime state live under the XDG directories:

| What | Where |
| --- | --- |
| Settings | `~/.config/llama/` |
| Logs and state | `~/.local/state/llama/` |
| Models (HF cache) | `~/.cache/huggingface/hub/` |
| Launcher entry | `~/.local/share/applications/` |
| Icon | `~/.local/share/icons/hicolor/256x256/apps/` |

## Per-model overrides

Advanced llama.cpp options can be set per model in
`~/.llama/models.user.ini`. Open an installed model's details and choose
**Edit** beside Context length to add its section automatically, or open the
file from **Settings → Llama → Model Overrides**. Only the keys you set are
needed; Llama keeps its generated model paths and other defaults. Choose
**Apply overrides** after editing; changes take effect the next time each
model loads.

```ini
[ggml-org/gemma-4-E4B-it-GGUF:Q8_0]
ctx-size = 32768
temp = 0.7
top-p = 0.8
```

The generated `model-context-presets.ini` is rewritten by Llama, so keep custom
changes in `models.user.ini`. If llama.cpp rejects an unknown option, Llama
retries without the overrides and shows a warning until the file changes.

## Privacy

Llama sends no telemetry — no events, no analytics, no install id. The only
thing outbound HTTP requests (model downloads, release-update checks, and calls
to the local llama-server) carry is the standard User-Agent header:

```
llama-linux/0.1.0 (6.12.0; x86_64)
```

— the app version, the kernel release, and the processor architecture. Prompts
and inference stay 100% local.

## Building from source

You'll need **Rust** and the GTK4/WebKitGTK 6.0 development headers on Arch:

```bash
sudo pacman -S --needed rust cargo pkgconf gtk4 webkitgtk-6.0 \
    libsoup3 glib2 openssl zstd
```

```bash
cargo build --release -p llama-shell
cargo test --workspace

# run it against a model of your choice
LLAMA_BIN=/path/to/llama LLAMA_MODEL=/path/to/model.gguf \
    ./target/release/llama-shell
```

The workspace is split into focused crates:

| Crate | Responsibility |
| --- | --- |
| `crates/common` | Deep links, tokenizer, GGUF, disk space, policies, secrets, update checks |
| `crates/catalog` | Built-in model catalogue |
| `crates/huggingface` | Hub client, search, repository/file resolution |
| `crates/backend` | Server lifecycle, model resolution, memory fit, presets, downloads |
| `crates/shell` | GTK4 + WebKitGTK application, tray, hotkey, settings window |

### Packaging a release

`scripts/package-linux.sh` produces the same archive `install.sh` downloads:

```bash
scripts/package-linux.sh
# target/package/llama-app-x86_64.tar.gz (+ .sha256)
```

Tagging `vX.Y.Z` runs `.github/workflows/linux-release.yml`, which builds
x86_64 and aarch64 archives on Arch Linux and attaches them to the GitHub
release. `install.sh` always requests the `latest` asset, so no version is
hardcoded in the download path.

## Platforms

The Linux port aims for full feature parity with the Windows and macOS apps:
server lifecycle, model catalogue and Hub search, downloads with
pause/resume, local imports and enrolled folders, presets, settings, tray,
notifications, deep links, and the overlay all behave the same. The living
checklist is in [`docs/linux-port-parity.md`](docs/linux-port-parity.md), and
platform-specific substitutions (Mica → compositor blur, DPAPI → Secret
Service, MSIX → script install, WinRT share → xdg-desktop-portal) are listed
there.

The original .NET/WinUI sources remain in the tree for reference and are still
built by the Windows workflows. They are not used by the Linux app.

---

Made with 🦙 for Arch Linux · Models run 100% locally — your prompts never leave your machine.
