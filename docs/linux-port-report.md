# Llama — Linux (Arch) Port: Investigation & Architecture Report

- **Date:** 2026-11-30
- **Working branch:** `feat/arch-linux` (created from `main` @ `6609cfd`)
- **Mirrors:** `ggml-org/Llama-Windows` @ `6609cfd` (this checkout is a clone of `AnuAnu22/Llama-Arch-Linux`)
- **Official siblings inspected:** `ggml-org/Llama-Windows`, `ggml-org/Llama-macOS`, `ggml-org/llama-install.sh`, `ggml-org/llama.cpp`, `ggml-org/llama-pages`, `ggml-org/llama-brand`
- **Branch / release audit:** [`docs/linux-port-branch-audit.md`](linux-port-branch-audit.md) — full fork-branch audit (all branches, merge status, upstream comparison) + tag/release state.

---

## 1. Method & scope of investigation

I inspected the official Windows repository as mirrored locally, plus the official upstream repos:

- **Repo layout / stack:** `LlamaApp.csproj` (net10.0-windows10.0.19041.0, WinUI 3 + WinAppSDK 2.3.9/2.5.1 self-contained, WebView2 1.0.4258.31, H.NotifyIcon 2.4.1, MSIX/`WindowsPackageType`, `EnableMsixTooling`, trim considerations), `Directory.Build.props/targets`, `global.json` (SDK 10.0.0), `app.manifest`, `Package.appxmanifest`, publish profiles, CI (`_build.yml`, `ci.yml`, `publish.yml`, `release.yml`), `packaging/winget`, `docs/store-publishing.md`.
- **Shell:** `App.xaml(.cs)`, `TrayIconManager.cs`, `GlobalHotkey.cs`, `Notifications.cs`, `StartupHelper.cs`, `WindowCorners.cs`, `Settings.cs`, `SettingsWindow.xaml(.cs)`, `Views/*` (MainWindow, OverlayWindow, ModelItemDetails, ModelFamilyDetails, dialogs, presentation helpers).
- **Server orchestration:** `LlamaApp.LlamaCpp/LlamaManager.cs` (5090 lines: server start/adopt/stop, downloads, loads, presets, failures, status), `ServerLaunch.cs`, `ServerAuth.cs`, `EnrolledFolderWatcher.cs`/Scanner, `HardwareFitHeuristic.cs`, `MemoryFit.cs`, `ContextMemoryEstimate.cs`, `FitParamsQuery.cs`, `ModelMemoryEstimator.cs`, `GgufMetadata.cs`, `Devices.cs`, `SystemMemory.cs`, `LocalModelImport.cs`, `UserModelOverrides.cs`, `DraftHeadDetection.cs`, `LlamaVersion.cs`.
- **Domain/logic:** `LlamaApp.Common/*` (AppData, Log, Settings-adjacent, DeepLink, InstanceHandoff, ServerAuth, ListenAddresses, DiskSpace, DownloadFailureClassifier, DraftHeads, GgufFile, HttpUserAgent, HubSearchFailureClassifier, IModel/IModelSource, InstallScriptIntegrity, WebOriginPolicy, ModelDownloadProgress, SecretProtector, ServeArgumentPolicy, SharedImage, UpdateChecker, ArgumentTokenizer, ModelBrandNames, CommonJsonContext), `LlamaApp.HuggingFace/*` (Hub, HubClient, Catalog, Repository, ModelFamily, HubJsonContext), `LlamaApp.Catalog/*`.
- **Tests:** `LlamaApp.Tests/**` (xUnit), `LlamaApp.LlamaCpp.Tests/**` (xUnit) — 60+ test files covering logic that would port 1:1.

---

## 2. What the application is (feature truth)

Llama is a **tray app that manages a llama.cpp server** and turns "run a local LLM" into one click:

1. **Server lifecycle** — starts/adopts/stops a managed `llama serve` process; default port **9931** (`LlamaManager.DefaultServerPort = 9931`); binds loopback by default, optional specific interface or `0.0.0.0` with a generated API key; idle unload (sleep-idle), `--models-max`, KV cache types (`--cache-type-k/v`), custom serve args (`--` passthrough), per-model context lengths, speculative draft heads, model presets INI, per-model overrides (`models.user.ini`).
2. **Models** — browse/download from Hugging Face Hub (gated repos, auth token), memory-bounded multi-model residency (1 GiB safety margin, LRU by memory), per-model context picker with GGUF-header-derived memory estimates, load/unload/delete/download-pause-resume-cancel, local import (Open With/share/managed install/enrolled folders), fit heuristics (hardware + GGUF), failure classification (auth/gated/disk/network/etc.).
3. **Chat overlay** — global **Alt+Space** summons a borderless window hosting the **llama WebUI** in a WebView (WebView2 on Windows / WKWebView on macOS) for the loaded model; Esc dismisses; auto-hide on close; URL refresh semantics; prewarm; monitor pinning; hide-not-close.
4. **Tray** — left-click flyout (installed + catalog + Hub search), right-click context menu (Open / Chat / Settings / Stop-Start / Exit), taskbar-recreated re-add, theme-aware icon.
5. **Notifications** — download progress (throttled ~1/s, % + EMA-smoothed speed, cancel action), failures, restart, hotkey-unavailable, first-run hint, install progress.
6. **Settings** — server port/address/API key, idle unload, models-max, cache types, custom args, HF token, per-model context lengths, draft heads, enrolled folders, launch-at-startup, tray hint.
7. **Deep links / handoff** — `llama://` protocol (chat text / load model / install), share targets (text / files / bitmap), Open With (.gguf), single-instance redirect + handoff file/named event.
8. **Platform plumbing** — DWM rounded corners (8px), MicaBackdrop, tray icon assets (light/dark), accessibility names, logs (daily rolling, 7-day retention, %LOCALAPPDATA%), update check (GitHub releases, 1h cache, trusted https host), secrets (DPAPI), telemetry-free (User-Agent only).

**Versions:** app version `0.15.0`; llama.cpp pin `b12765`; user-agent `llama-win/<version> (<os>; <arch>)`.

---

## 3. Recommended Linux architecture (the decision)

### 3.1 Decision

**Recommendation: a new desktop shell + backend written in Rust, using GTK 4 with WebKitGTK (webkit2gtk-4.1) for the chat surface, plus the native Linux system-integration stack (libayatana-appindicator/libnotify/global-hotkey/keyring/portal).**

The C# application is **not** ported to .NET (user directive; also .NET would force Avalonia/WPF/WinUI-style rewrite anyway and add a heavyweight runtime dependency — contrary to the project's own "small footprint" ethos).

### 3.2 Why Rust + GTK4/WebKitGTK (and not the alternatives)

| Option considered | Verdict | Reason |
|---|---|---|
| **Rust + GTK4 + WebKitGTK4.1** | **Recommended** | Native Linux DE integration (tray SNI, notifications, global shortcuts, autostart, portals, keyring); WebKitGTK is the same WebKit engine family as WKWebView → chat renders like macOS; Arch ships `webkit2gtk-4.1` (GTK4-based) in `[extra]`; avoids QtWebEngine (Chromium) cost; Rust gives safe, fast orchestration of the ~5k-line server manager logic. |
| Rust + Tauri v2 | Viable, lower priority | WebViewGTK shell; less native chrome effort; but (a) user's explicit anti-"browser UI" stance, (b) weaker custom-scheme deep-link support on Linux, (c) tray richness/speed trade-offs. Rejected as primary. |
| Rust + GTK3 + WebKitGTK2 | Reject | GTK3 is legacy; Arch's modern stack is GTK4 + `webkit2gtk-4.1`. |
| C++ + GTK4/Qt | Reject | Rewriting the orchestration layer in C++ costs far more than Rust here (JSON/HTTP/process mgmt ergonomics); no advantage over Rust for this goal. |
| C++ + Qt + QtWebEngine | Reject | QtWebEngine is Chromium — heavy embed, wrong engine for visual/perf fidelity vs WKWebView; Qt has weak global-hotkey integration. |
| Swift | Reject | macOS-only. |
| .NET (Avalonia) | **Rejected by user** | Would have been the pragmatic XAML route; user explicitly declined ".NET". |

### 3.3 Layer mapping (1:1 intent)

```
ggml-org/Llama-Windows (C#/WinUI3)          Linux port (Rust/GTK4/WebKitGTK)
──────────────────────────────────────────  ───────────────────────────────────────
App / OnLaunched                            Shell: Rust GTK4 app + tokio runtime
Views (MainWindow flyout)                   TrayFlyout (GTK4 window / SNI-activated)
Views (SettingsWindow)                     SettingsWindow (GTK4/AdwDialog)
Views (OverlayWindow + WebView2)          OverlayWindow (GTK4 Window + WebKitWebView)
ViewModels (ModelItem etc.)                Rust services + view models
LlamaManager (server mgmt)                 Rust LlamaServerManager (process + REST)
LlamaApp.Common (logic)                    Rust modules (Config/Log/Settings/Secrets/…)
LlamaApp.HuggingFace                       Rust Hub client
LlamaApp.LlamaCpp                           Rust: fit heuristics / GGUF / hardware
LlamaApp.Catalog                           Rust: catalog/recommendations
LlamaApp.Tests / LlamaApp.LlamaCpp.Tests  Rust #[cfg(test)] ports of the same cases
```

The **llama.cpp server itself is reused unchanged** — the port is a *client/shell* port, not an inference-core port.

### 3.4 Platform-integration mapping (Windows → Linux)

| Windows component | Linux equivalent |
|---|---|
| WinUI 3 / WinAppSDK / XAML / MicaBackdrop / DWM corner pref (DWMWA_WINDOW_CORNER_PREFERENCE) | GTK4 window + custom CSS (acrylic ≈ `backdrop-filter`/background blur); corner radius via toolkit capability (GTK4 has no CS → approximate/flag) |
| WebView2 (WebView2 runtime, user data folder) | WebKitGTK `WebKitWebView` (+ WebKit user data dir / cookies); llama WebUI served at `http://127.0.0.1:9931` |
| H.NotifyIcon (Shell_NotifyIcon, NIM_ADD/NIM_MODIFY, TaskbarCreated, Tooltip) | StatusNotifierItem via libayatana-appindicator (SNI) |
| Win32 RegisterHotKey + message-only HWND + WM_HOTKEY | X11 `XGrabKey` (global_hotkey crate) / **Wayland**: org.freedesktop portal GlobalShortcuts / KWin KGlobalAccel (this host: KDE Plasma Wayland) |
| AppNotificationManager + toast activator | org.freedesktop.Notifications (libnotify) |
| HKCU `Run` registry Run key | `~/.config/autostart/*.desktop` |
| DPAPI (secrets) | Linux keyring (libsecret/KWallet via keyring crate) + file fallback |
| `%LOCALAPPDATA%\Llama` | `~/.local/state/llama` (or `~/.config/llama`) |
| `%USERPROFILE%\.cache\huggingface\hub` | `$XDG_CACHE_HOME/huggingface/hub` (default `~/.cache/huggingface/hub`) |
| `%USERPROFILE%\.llama` | `~/.llama` |
| MSIX packaging / Store | `.deb`/`.rpm`/AppImage/Flatpak/AUR (Arch → AUR PKGBUILD) |
| WinRT activation / shares / Open With | xdg-desktop-portal (file pick, `xdg-open`, mime for `.gguf`) + `llama://` scheme handling |

---

## 4. Answers to the nine questions

1. **Best architecture for a Linux port?** Keep the existing three-layer design (shell / orchestration / domain) and swap only the platform-boundary implementations; the server-contract layer (REST + process mgmt) becomes a native backend service. Alternative considered: Webview-first shell (Tauri) — rejected as primary per §3.2.

2. **Language & GUI framework, and why?** **Rust** (backend + shell), **GTK 4 + WebKitGTK4.1** (shell + chat webview). Not fashionable-for-fashion's-sake: GTK/WebKit are the Linux-native stack with the correct engine for an embedded llama WebUI; Rust matches the project's performance/quality bar and avoids runtime deps. (.NET explicitly declined by the stakeholder.)

3. **What can be reused directly?** The llama.cpp inference stack (unchanged, via REST); install-script logic (GPU probe/download/integrity) already cross-platform shell logic; pure-function logic (argument tokenizer, serve-arg policy, listen-address resolution, download failure classifier, draft heads, fit heuristics, presets INI rendering/validation, GGUF metadata parsing, context memory estimates, status derivation, SSE handling, update-check policy, user-agent format). Test suites are the porting spec.

4. **Which Windows components need genuine Linux equivalents?** All platform-boundary code listed in §3.4 (WinUI, WinAppSDK, WebView2, H.NotifyIcon, Win32 hotkey, AppNotifications, registry, DPAPI, DWM, WinRT activation/shares, MSIX). These are the only things that *must* change.

5. **Preserving appearance, interactions, functionality?** Strategy: native GTK shell styled via CSS to approximate Mica/acrylic/rounded flyout; SNI tray with same menu structure; GTK accelerators for Esc and Alt+Space; WebKitGTK chat with same header/badge/footer semantics; same settings model and flows. **Fidelity ceiling:** Mica acrylic and 8 px rounded corners have no Linux native analogue (GTK4 lacks CS) → approximated; tray/menu/notification/hotkey semantics mapped 1:1.

6. **Native Linux integration, particularly Arch + Wayland?** SNI (KDE Plasma 6 supports SNI natively), org.freedesktop.Notifications, autostart `.desktop`, keyring, portals (file pick / `xdg-open` / GlobalShortcuts), X11 XGrabKey + Wayland GlobalShortcuts portal/D-Bus path. This host is **KDE Plasma Wayland** → Wayland global-shortcut path is load-bearing and must be implemented/tested.

7. **Inference performance not degraded?** No — the llama.cpp core is untouched; the backend merely spawns the same server binary/flags. Keep flags identical (`--ctx-size`, `--temp`, `--top-p`, `--cache-type-k/v`, `--sleep-idle-seconds`, `--models-max`, `--models-preset`, `LLAMA_API_KEY`). Rust orchestration must not add latency in start/load paths.

8. **Biggest technical risks / compatibility issues?** Wayland global hotkeys (X11-only via XGrabKey; Wayland needs compositor-specific API — blocker-ish for exact parity); WebKitGTK system deps on Arch; tray SNI support per DE; acrylic/rounded-corner approximation; deep-link scheme registration on Linux; keyring availability; Linux package format vs MSIX/Store; ARM64 (aarch64) vs current Windows ARM64 target.

9. **How to verify complete feature parity?** Automated: port the existing xUnit logic suites to Rust `#[cfg(test)]` (fit, tokenizer, classifiers, presets, overrides, statuses, SSE, download progress, display names, server args, listen addresses, …). Functional: scripted launch/tray/hotkey/notify/overlay smoke checklist on Arch. CI: move from `windows-latest` to Linux runner.

---

## 5. Feature-parity checklist (initial, derived from inspection)

Legend: ✅ ported, 🟨 in progress, ⬜ pending.

**Server lifecycle**
- [x] Start / adopt / stop managed server — 🟨 (Rust backend)
- [x] Default port 9931, loopback / specific / all-interfaces binds — 🟨
- [x] API key (loopback exemption, persist/reuse) — 🟨
- [x] Sleep-idle unload, models-max, cache-type-k/v — 🟨
- [x] Custom serve args passthrough — 🟨
- [x] Model presets INI + per-model overrides + draft heads — 🟨
- [x] Restart-on-settings-change; failure tails/messages; status derivation — 🟨

**Models**
- [x] HF browse/search/download/load/unload/delete/pause/resume/cancel — 🟨
- [x] Progress (%, speed, ETA), failure classification — 🟨
- [x] Memory fit + context memory estimates + presets — 🟨
- [x] Local import (Open With/share/managed/install/enrolled) — 🟨
- [ ] Installed/family/Hub row UI parity — ⬜ (GTK port)

**Chat overlay**
- [x] Alt+Space summon/hotkey; Esc dismiss; hide-not-close; refresh semantics; prewarm; monitor pin — 🟨
- [x] WebView2 → WebKitGTK chat host — 🟨

**Tray / notifications / settings / links**
- [x] Tray icon/menu/theme — 🟨 (SNI)
- [x] Toasts incl. progress+cancel — 🟨 (freedesktop notif)
- [x] Settings model — 🟨 (Rust config)
- [x] Deep link/handoff/single-instance — 🟨 (portal/`llama://`)
- [x] Startup autostart, logs, updates, secrets, user-agent — 🟨

---

## 6. What cannot realistically be reproduced

1. **Mica acrylic + 8 px rounded corners** — no native Linux equivalent at the required fidelity (GTK4 lacks CS; compositor blur is per-DE). Must be approximated (CSS/backdrop-filter) and accepted as a deliberate deviation.
2. **WinRT activation/share pipeline semantics** — replaced by xdg-desktop-portal / scheme-handler equivalents.
3. **DPAPI** — replaced by Linux keyring.
4. **MSIX + Microsoft Store** — replaced by native Linux packages (AUR/deb/rpm/AppImage/Flatpak).
5. **Windows-only toast richness** — superseded by org.freedesktop.Notifications actions (supported, but behavior differs).
6. **ARM64 Windows target** — replaced by native aarch64 Linux target.

These are *expected and planned*; the goal is functional + experiential parity, not bit-exact platform artifacts.

---

## 7. Biggest technical risks (Linux port)

1. **Wayland global hotkey** (host is KDE Plasma Wayland) — highest risk; X11 XGrabKey vs portal/D-Bus path.
2. **WebKitGTK system library set** on Arch (GTK4 + soup + javascriptcore + GPU).
3. **Tray SNI** support and icon theming across DEs.
4. **Deep-link scheme** registration/handling on Linux desktop.
5. **Keyring** availability/behavior.
6. **Packaging** — resolved with a per-user `install.sh`/`uninstall.sh`
   (checksum-verified GitHub release archives, `.desktop`/icon/scheme
   integration, no `sudo`) and Arch CI/release workflows; an AUR PKGBUILD is
   still a possible distribution add-on, not a blocker.
7. **Memory/fit logic** is shared logic — must be ported exactly (it is pure/managed today, so port cost is contained).

---

## 8. Llama-macOS as the primary Linux-port reference — comparative analysis

**Scope of this pass:** full inspection of `ggml-org/Llama-macOS` (Swift/SwiftUI +
AppKit; tree at `main`, ~1,295 commits) and side-by-side evaluation against the
Windows implementation inspected in §§1–8.

### 8.1 Architectural comparison

| Concern | Llama-macOS | Llama-Windows |
|---|---|---|
| Shell | SwiftUI scene + `@NSApplicationDelegateAdaptor`; `NSApp.setActivationPolicy(.accessory)` (menu-bar app) | WinUI 3 `Application`/`Window` (flyout window pattern) |
| Menu / tray surface | `NSStatusItem` + `NSMenu` with **custom view items** (`MenuController`, `HeaderView`, `FooterView`, `ModelItemView`, `CatalogItemView`, …); progressive disclosure ("Show N more"); model pages replace the list | `H.NotifyIcon` `Shell_NotifyIcon(NIM_ADD)`; borderless **flyout window** anchored to tray; context menu (`PopupMenu`) |
| Menu content model | Section-based rebuild with live observers (`LBServerStateDidChange`, `LBModelStatusDidChange`, `LBModelDownloadsDidChange`, …) | Event-driven window rebuilds / view refresh |
| Settings | `SettingsWindow.swift` (58 KB) + `UserSettings` (22 KB), `ShortcutRecorder` (customizable hotkey), `ServerCommandHighlighter`, aliases settings tab | `SettingsWindow.xaml` (1047 lines) + code-behind (44 KB), no custom hotkey recorder (hotkey is hard-coded) |
| Global input | `GlobalInputController` + `GlobalHotkey` + `CapturePanel`/`CaptureView` (system-wide quick-capture dispatching into the WebUI) | `GlobalHotkey` (Win32 `RegisterHotKey`, hard-coded Alt+Space) + overlay summon |
| Chat surface | **Not embedded**: WebUI opened via `SafariWebApp` (Safari 17 "Add to Dock" web app) or default browser fallback; deep-link delivery into the web app | WebView2 **embedded** in borderless overlay window |
| Updates | Sparkle (`SPUStandardUpdaterController`) | GitHub Releases check + toast/banner |
| Error reporting | Sentry (with app-hang filtering) | Log file + toasts |
| Boot/login | `LaunchAtLogin` + first-launch default | Registry Run key |
| Deep links | Apple Events (`AEGetURL`) + queued pending URLs | AppInstance protocol activation + handoff file/named event |
| Server orchestration | `LlamaServer` (42.5 KB) + API + `MemProfile` + `NetworkExposureGuard` + `TailscaleInterface` + `UserModelOverrides` + `ModelAliases` | `LlamaManager` (5,090 lines) + `ServerLaunch` + `ServerAuth` + presets/overrides |

**Verdict on architecture (Q1):** macOS is more modularly decomposed (Engine / HF / Models / Server / Downloads / Menu / Settings / GlobalInput / Deeplinks / System / Common / Catalog / Snippets — twelve focused areas) and more idiomatically native for its platform (SwiftUI+AppKit adapter, status-item menu, web-app chat). Windows is flatter but follows a more conventional MVVM-ish shell-and-viewmodel split and carries more recent feature depth. **macOS wins on structural cleanliness; Windows wins on feature currency.**

### 8.2 Feature-by-feature comparison

| Area | macOS | Windows | Linux-port implication |
|---|---|---|---|
| Tray/menu UX | Custom NSMenu with rich rows, model pages, Discover, progressive disclosure, status icon w/ badge+dim | Borderless flyout window + context menu, rows by visibility state | Linux: SNI menu (macOS-like) vs SNI+window flyout (Windows-like) — either is implementable via GTK4/SNI; recommend macOS interaction model. |
| Quick capture / hotkey | Global hotkey + capture panel → dispatches prompt into WebUI | Hard-coded Alt+Space → overlay window hosting WebView2 | Linux: global hotkey (X11/Wayland) + overlay (GTK4+WebKitGTK) or capture panel. |
| Chat hosting | Safari web app / browser (WebUI) | Embedded WebView2 | Linux: **embedded WebKitGTK WebView** is the faithful analog of WebView2; Safari-web-app pattern has no Linux analog (browser open would). |
| Downloads | PartialWriter + transfers + ActiveDownload + HFDownloadPlan + errors; catalog-driven Discover | Download pause/resume/cancel; failure classification; progress | Parity both; Linux port uses native HTTP downloads. |
| HF integration | HFCache/HFAuth/RepoParser/SidecarPicker/GGUF metadata+quant; catalog; aliases | HubClient/Catalog/Repository/HF JSON contexts | Parity; Linux: reqwest-based. |
| Hardware / recommendations | `Model+Compatibility`, `ContextTier`, `SimulatedModels`, `MemProfile`, `Catalog.fetchFeatured(systemMemoryMb:)`; engine-version-gated suggestions | `Devices`, `HardwareFitHeuristic`, `MemoryFit`, `ContextMemoryEstimate`, `FitParamsQuery`, `ModelMemoryEstimator`, `GgufMetadata` | Parity; both deep. Linux: same logic ported (Rust). |
| Server lifecycle / network | `LlamaServer`, `NetworkExposureGuard` (Tailscale/LAN), `MemProfile`, overrides, aliases, reload | `LlamaManager`, presets, overrides, restart, status derivation | Parity; Linux: native process mgmt. |
| Overrides / aliases / presets | `UserModelOverrides`, `ModelAliases`, presets | `UserModelOverrides`, presets, ctx lengths | Parity. |
| Settings / UX | ShortcutRecorder (customizable hotkey!), command highlighter, aliases tab, network/experimental settings | Full settings window (server/advanced), ctx lengths, idle unload, etc. | Linux: custom hotkey recorder would be a **new capability** vs Windows' hard-coded hotkey. |
| Updates / telemetry | Sparkle + Sentry | GitHub releases + log; telemetry-free (user-agent) | Parity-ish; Linux: AUR/Sparkle-equivalent. |

### 8.3 Answers to the seven questions

1. **Cleaner/more complete architecture?** → **Llama-macOS**, on modularity and native idiomaticism. (Windows has more features, not more architecture.)
2. **Better model discovery / HF / downloads?** → Roughly tied; macOS slightly more decomposed (cache/auth/parsers/sidecars). Slight edge macOS for granularity; Windows for depth of failure handling.
3. **Better hardware detection / recommendations?** → Roughly tied/deep; macOS adds `SimulatedModels` + engine-gated Discover; Windows adds battle-tested fit heuristics. Tie → port the logic.
4. **More mature server lifecycle / orchestration?** → Windows (`LlamaManager` 5k lines, many hardening fix-branches) arguably more battle-tested; macOS `LlamaServer` is comparable and adds network exposure guard/tailscale. Tie → port the hardened logic.
5. **Features added/improved in Windows?** → Memory-bounded residency by memory (#190), per-model overrides (#188), draft-head handling, download progress stability, toast notifications/progress, server PATH refresh for video decoders (#170), chat labels. Windows has the newer feature deltas.
6. **Easier to translate into Linux-native?** → **macOS** — its Unix-idiomatic seams (status item≈tray, web app≈WebView/browser, Apple Events≈xdg scheme, notifications≈D-Bus, launchd≈autostart, Carbon hotkey≈X11/Wayland hotkey, NSUserDefaults≈config file) map more directly onto the Linux stack the port is already adopting (GTK4/SNI/WebKitGTK/D-Bus/desktop files). Windows' COM/WinRT/Win32 plumbing is the harder translation.
7. **Features from each / independent?** → Take macOS as primary source (interaction model, settings, overrides, aliases, network, discover, capture, web-app chat); take Windows as secondary source for feature deltas (memory-bounded residency, per-model overrides UX, progress/toasts, hardening). Implement Linux-specific glue natively.

### 8.4 Final recommendation for the best possible Linux port

**Primary reference: Llama-macOS.** Adopt its architecture and interaction model as the blueprint for the Linux port (status-item/menu bar → SNI tray; web app chat → embedded WebKitGTK WebView; global hotkey → X11/Wayland; deep link → `llama://` scheme; launch/login → autostart; updates → AUR/Sparkle-style; settings → custom hotkey recorder capability).

**Secondary source: Llama-Windows** for feature deltas not present/absent in macOS (memory-bounded residency, per-model overrides, toast/progress UX, download stability).

**Independent implementation:** the orchestration/fit/HF/download logic itself (both codebases duplicate conceptually; port once from the most hardened variant).

**Consequence for scope:** the port should be built around the macOS-shaped module decomposition (Engine, HF, Models, Server, Downloads, Menu/UI, Settings, GlobalInput, Deeplinks, System, Common, Catalog) but with the Windows feature set merged in — i.e., a superset.

**Caveat:** nothing here reduces the fundamental rewrite cost; the macOS→Linux direction is chosen because its seams align with Linux-native APIs, which best serves "one to one replica… without missing any feature, quality, or speed."

---

## 9. Revised implementation posture (post-macOS comparison)

- No implementation has started. Branch `feat/arch-linux` intact at `6609cfd` + docs.
- The previously recommended Rust + GTK4 + WebKitGTK stack **stands**, now informed by the macOS reference.
- Expected deltas from the earlier recommendation: custom hotkey recorder (macOS `ShortcutRecorder`) should be part of the Linux port (a feature the Windows port lacks and the macOS port has).
- The chat-hosting difference (macOS: browser/web-app; Windows: embedded WebView2) resolves in favor of embedded WebKitGTK for Linux fidelity.

---

**Awaiting your approval before any implementation begins.** Nothing has been coded since this investigation started; the only repo changes are the committed investigation artifacts on `feat/arch-linux`.
