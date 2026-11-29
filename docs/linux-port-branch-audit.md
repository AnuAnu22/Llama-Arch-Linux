# Llama — Branch & Release Audit (for the Linux port)

- **Date:** 2026-11-30
- **Working branch:** `feat/arch-linux` (port branch; base `main` @ `6609cfd`)
- **Fork remote audited:** `origin` → `https://github.com/AnuAnu22/Llama-Arch-Linux`
- **Official upstream compared against:** `https://github.com/ggml-org/Llama-Windows` (HEAD = `6609cfd`)
- **Audit method:** full ref enumeration (`git for-each-ref`), per-branch commit enumeration
  (`git rev-list main..<branch>`), content-merge detection (`git cherry main <branch>`, patch-id
  based), merge-base computation, and diff-stat review.

---

## 1. Ref inventory

### 1.1 Branches audited (local + remote)

| Kind | Name |
|---|---|
| working | `feat/arch-linux` (ours; docs-only so far) |
| base | `main` / `origin/main` |
| feat | `feat/fit-hardware-heuristic`, `feat/local-model-loading`, `feat/model-cfg-tuning`, `feat/open-with-llama-windows`, `feat/speculative-decoding` |
| fix | `fix/arch-detection`, `fix/chat-labels`, `fix/issue-140-hub-cache-subfolder`, `fix/load-failure-surface`, `fix/logo-unknown-provider`, `fix/memory-load-lifecycle`, `fix/msix-virtualized-child-paths`, `fix/publisher-name-wstore`, `fix/release-zip-trimming`, `fix/server-death-detection` |
| models | `models/microsoft-aion` |
| perf | `perf/llama-server-polling`, `perf/model-list-batching`, `perf/trim-msix` |
| security | `security/at-rest-and-webview-hardening`, `security/ci-and-ini-hardening`, `security/dependency-pinning`, `security/install-ps1-integrity-imprv`, `security/installer-integrity`, `security/listen-address-validation`, `security/model-id-escaping`, `security/runtime-update-dto`, `security/secrets-at-rest`, `security/serve-arg-hardening` |
| ui | `ui/cancel-download`, `ui/unifi-available-recommanded` |

All of the above except `feat/arch-linux` and `main` exist only as `origin/*` remote refs.

### 1.2 Tags audited

All 22 tags: `v0.0.1-alpha` … `v0.15.0`. **Finding: every tag is an ancestor of the current
checkout** (`git tag --no-merged <HEAD>` → empty), and `v0.15.0` resolves to `6609cfd` — the same
commit as `origin/main`, `main`, and the HEAD of the official upstream mirror.

**Conclusion:** there is **no release newer than v0.15.0** anywhere in the fork or upstream, and no
tag carries functionality absent from the current checkout. Nothing release-gated is missing from
the base the Linux port was cut from.

---

## 2. Upstream comparison

- Fork `origin/main` (`6609cfd`) == official upstream `ggml-org/Llama-Windows` HEAD (`6609cfd`).
- Therefore the audit baseline (`main @ 6609cfd`, = v0.15.0) is the official upstream snapshot the
  Linux port mirrors.
- The unmerged branch content below is therefore **genuinely new** relative to that baseline, not
  outdated or duplicated work.

---

## 3. Branch-by-branch audit

### 3.1 The unmerged development line — speculative decoding / draft heads, local-model loading, fit heuristic

Several branches share one continuous, never-merged commit line that forks at `4aa321c`
(`feat(app): llama:// protocol deep links (chat prompt, model load) (#99)`) and runs through
`82bb3b6`. All of these branches sit on that line (directly or stacked):

```
e1c7d0f fix(common): report the machine's native architecture in the HTTP User-Agent
7e05586 fix(llama): use the shared User-Agent for the llama.cpp release check
f4310bb misc: update publisher for the windows store
6155d8e feat(app): engage speculative decoding draft heads (MTP / DFlash), like the Mac app
384fa82 feat(app): continuous draft-head detection and instant engagement
9d73abd feat(app): enroll local model folders for discovery (recursive scan)
9378b53 feat(ui): never show an empty logo tile for local models
582474d fix(server): keep every server-read path out of the MSIX virtualization sandbox (fixes #107)   [content already in main]
7fcca40 security(settings): put the server API key behind the same door as the HF token
486b618 security(settings): the plaintext API-key file lives only for the launch window
b8b6007 security(settings): deliver the API key via env only — no plaintext file ever; DPAPI …      [content in security/secrets-at-rest too]
03de9d3 feat(fit): three-level hardware fit heuristic — model variations tint green/orange/red
0a28ea1 build(tests): build the app reference as the test project's platform …                        [content in all: tests]
82cb01d feat(fit): context ladder renders the same green/orange/red fit levels as the variants
93882ee refactor(fit): drop the visible fit labels — the tint already speaks
9351b74 feat(fit): render fit levels with the Hugging Face Hub's badge icons
bb06545 refactor(fit): drop the "Default" caption; "might fit" badge gets a question mark
82bb3b6 style(fit): use the hub's exact badge palette — green-600 / yellow-500 / red-600
```

#### `origin/feat/speculative-decoding` — 5 commits not in `main`

- **What it changes:** engages speculative decoding draft heads (MTP / DFlash) with continuous
  draft-head detection and instant engagement, "like the Mac app".
- **Key files:** `DraftHeadDetection.cs` (new, ~292 lines), `LlamaApp.Common/DraftHeads.cs` (new, ~117),
  `App.xaml.cs`, `LlamaManager.cs`, `Settings.cs`, `LlamaApp.Common/HttpUserAgent.cs`,
  `LlamaApp.HuggingFace/HubClient.cs`, tests, `RuntimeUpdateScheduler.cs`, `Views/MainWindow.xaml.cs`.
- **Important features/fixes:** draft-head-driven speculative decoding; user-agent fixes
  (`e1c7d0f`, `7e05586`); store publisher metadata (`f4310bb` — content already in `main`).
- **Already upstream?** Partially. `f4310bb` is content-present in `main`; `6155d8e`, `384fa82`,
  `e1c7d0f`, `7e05586` are **not** in `main`.
- **Incorporate into Linux port?** **Yes — must.** Speculative decoding is a feature-parity
  requirement; the Linux port must implement draft-head detection + engagement.
- **Why:** the Linux port is meant to be a superset of both platform implementations.

#### `origin/feat/local-model-loading` — 7 commits not in `main`

- **What it changes:** enrolls local model folders for discovery (recursive scan), never shows an
  empty logo tile for local models; stacked on top of the speculative-decoding line.
- **Key files:** `EnrolledFolderScanner.cs` (new, ~285), `DraftHeads.cs`, `HttpUserAgent.cs`,
  `ModelBrandNames.cs`, `HubClient.cs`, `LlamaManager.cs`, tests, `Views/MainWindow.xaml.cs`.
- **Important features/fixes:** local `.gguf` folder enrollment for discovery; local-model logo tiles.
- **Already upstream?** No (all of `9378b53`, `9d73abd`, `384fa82`, `6155d8e`, `f4310bb`, `7e05586`,
  `e1c7d0f`).
- **Incorporate into Linux port?** **Yes — must.** Local model support is a documented feature of the
  port (local import / enrolled folders).
- **Why:** needed for parity with the best available implementation.

#### `origin/feat/fit-hardware-heuristic` — 18 commits not in `main` (tip: `82bb3b6`)

- **What it changes:** three-level hardware fit heuristic with tinted model variations; context
  ladder rendering the same green/orange/red fit levels; fit levels rendered with the Hugging Face
  Hub badge icons; drop visible fit labels; drop the "Default" caption; context ladder; test-platform
  fix; plus the security/local-loading line items below.
- **Key files:** `LlamaApp.LlamaCpp/HardwareFitHeuristic.cs` (+216), `Views/HardwareFitPresentation.cs`
  (new, ~94), `Views/ContextLengthOption.cs`, `Views/ModelItem*.cs`, `Views/ModelFamilyDetails*`,
  `Views/AvatarCache.cs`, `Settings*.xaml`, tests, `Settings.cs`, `LlamaManager.cs`.
- **Important features/fixes:** 3-level fit heuristic; hub badge palette; context ladder; "might fit"
  badge.
- **Already upstream?** No for the fit commits; `582474d` (MSIX sandbox) is content-in-`main`.
- **Incorporate into Linux port?** **Yes — must.** Fit logic is shared, pure logic; it must be ported
  exactly and is currently absent from the Linux port's source of truth.
- **Why:** the Linux port should implement the best available fit heuristic, not a guess.

#### `origin/fix/arch-detection` — 2 commits not in `main`

- **What it changes:** report the machine's native architecture in the HTTP User-Agent; use the
  shared User-Agent for the llama.cpp release check.
- **Important features/fixes:** native-arch user agent (HF/llama.cpp compatibility).
- **Already upstream?** No.
- **Incorporate into Linux port?** **Yes — must.** The user-agent format is load-bearing for the
  llama.cpp release check and HF model downloads; the Linux port must use the final format
  (`llama-win/<version> (<os>; <arch>)` per the current baseline).
- **Why:** prevents false version-mismatch rejections on Linux.

### 3.2 Open With / local `.gguf` import — `origin/feat/open-with-llama-windows` — 3 commits not in `main`

- **Commits:** `ed47ead` (load local .gguf via server models dir), `dd34eb3` (Open With → Llama for
  .gguf), `99d6937` (import multimodal/draft/shard sidecars with the model).
- **Key files:** `LlamaApp.Common/OpenWithHandoff.cs` (+103), `LlamaApp.Common/GgufFile.cs` (+28),
  `LlamaApp.LlamaCpp/LlamaManager.cs` (+62), `LlamaApp.LlamaCpp/LocalModelImport.cs` (+410),
  tests, `ServeArgumentPolicy.cs`, `Package.appxmanifest`.
- **Already upstream?** No.
- **Incorporate into Linux port?** **Yes — must.** Deep-link/Open-With/local-import is a headline
  feature of the port.
- **Why:** local `.gguf` handoff parity.

### 3.3 Per-model context / preset tuning — `origin/feat/model-cfg-tuning` — 7 commits not in `main`

- **Commits:** `1523912` (drop unfriendly quant labels), `cdb9a84` (expandable Recommended rows with
  quant/context pickers), `5f8aa87` (per-model context size via router's model presets),
  `64ff154` (side-by-side pickers), `3a2f171` (compact options subrow), `4f289ef` (continuous
  surface), `403ed2b` (row-surface brush).
- **Key files:** `LlamaManager.cs` (+98), `Views/ModelItem.cs` (+125), `Views/ModelOptions.cs` (new, +46),
  `Views/MainWindow.xaml` (+111), tests, `Settings.cs`.
- **Already upstream?** No.
- **Incorporate into Linux port?** **Yes — should** (context ladder / quant picker UX).
- **Why:** per-model context tuning via model presets is a feature the Linux port should ship.

### 3.4 UI work — `origin/ui/cancel-download`, `origin/ui/unifi-available-recommanded`, `origin/fix/load-failure-surface`

- **`origin/ui/cancel-download`** (5 commits not in `main`): cancel download with the llama server
  (`0e34ed0`, `ee86bb8`), reintroduce pause/cancel buttons (`d7858d3`, `5d7c06a`), cancel plumbing
  (`4cc8ee2`). Key files: `LlamaManagerDownloadControlTests.cs` (+233), `LlamaManager.cs` (+160),
  `ModelItemStateMachineTests.cs`, `Views/MainWindow.xaml` (+107), `MainWindow.xaml.cs` (+272).
- **Verdict:** incorporate — download cancel/pause is part of the documented feature set.
- **`origin/ui/unifi-available-recommanded`** (1 commit, `8d2414a`): unify Available and Recommended
  lists. UI-only.
- **Verdict:** incorporate if parity is the goal (small).

### 3.5 Fixes — `origin/fix/load-failure-surface`, `origin/fix/issue-140-hub-cache-subfolder`

- **`origin/fix/load-failure-surface`** (2 commits): `d11ee9a` (surface failed loads — crashed model
  must not spin forever); `41dc0f3` (fit-params estimates were discarded — stream-order bug).
- **Verdict:** incorporate — failure surfacing + fit-estimates correctness are parity requirements.

- **`origin/fix/issue-140-hub-cache-subfolder`** (2 commits incl. merge): `167dd89` find hub-cache
  GGUFs in snapshot subfolders (issue #140).
- **Verdict:** incorporate — model path resolution correctness.

### 3.6 Already-merged branches (content present in `main`) — audit only

- `origin/fix/chat-labels` (`1a02256`) → content-merged (squash; subject also on `main` as
  `de51a1a fix(ui): label the WebUI buttons as chat (#192)`). **No new work.**
- `origin/fix/memory-load-lifecycle` (`1cb43c8`) → content-merged (squash; `f721ea7 fix(memory): … (#173)`).
  **No new work.**
- `origin/security/runtime-update-dto` (`0f06555`) → content-merged. **No new work.**

### 3.7 Security hardening lines (unmerged) — `origin/security/*`

| Branch | New commits | Content | Incorporate into Linux port? |
|---|---|---|---|
| `security/at-rest-and-webview-hardening` | 5 | fail-closed overlay WebView policy; confine overlay WebView2 to local server origin; pin PowerShell interpreter/workdir; encrypt HF token at rest; DPAPI secret protector + web origin policy | **Yes** (logic/equivalent) |
| `security/serve-arg-hardening` | 13 | serve-argument policy; server auth helpers; require API key for non-loopback binds; inject API key via `--api-key-file`; confirm non-loopback exposure; keep API key out of URLs | **Yes** (logic) |
| `security/installer-integrity` | 6 | verify & bound downloaded installer; pin installer PowerShell interpreter/bound; install.ps1 provenance policy; validate model ids at FS/JSON sinks | **Yes** (logic) |
| `security/listen-address-validation` | 8 | resolve persisted listen address against live interfaces; fall back to loopback when gone | **Yes** (logic) |
| `security/model-id-escaping` | 3 | validate model ids at FS/JSON sinks; shell-quote/serialize copyable curl request | **Yes** (logic) |
| `security/secrets-at-rest` | 11 | API key via env only (no plaintext file except launch window); HF token behind same door; DPAPI at rest | **Yes** (logic → Linux keyring equivalent) |
| `security/dependency-pinning` | 8 | pin NuGet versions/lock files; pin CI action SHAs; refresh ProtectedData lock | **CI/build only** (no app-feature delta) |
| `security/ci-and-ini-hardening` | 25 | skip INI section names with brackets/control chars; CI env-pass tag names, pin action SHAs, locked restores | **Yes** (INI sanitizer is app logic) |
| `security/install-ps1-integrity-imprv` | 20 | run install.ps1 in memory; plus stacked hardening | **Yes** (install path) |
| `security/runtime-update-dto` | 1 | bind GitHub `tag_name` so runtime updates actually install | **Already merged** |

**Verdict:** the security lines are unmerged and constitute real hardening. The Linux port should
adopt the *logic* (install integrity, listen-address validation, serve-arg policy, model-id safety,
webview origin policy, secrets handling) even though the platform primitives (DPAPI, PowerShell,
MSIX sandbox) map to Linux equivalents (keyring, shell, portals/sandbox).

### 3.8 Performance / packaging — `origin/perf/*`

| Branch | Content | Status | Linux-port relevance |
|---|---|---|---|
| `perf/llama-server-polling` | fingerprint-gate `/models` poll; settle to 2 s when idle; install.ps1 in memory | partly merged | Adopt poll logic (poll interval/strategy) |
| `perf/model-list-batching` | coalesce per-row rebuilds; diff-gate browse tail; server-death detection fix | partly merged | Adopt batching logic |
| `perf/trim-msix` | trim MSIX builds | unmerged | Packaging-specific → **not applicable** to Linux packaging (skip) |

### 3.9 Model catalog — `origin/models/microsoft-aion` (1 commit, unmerged)

- **Commit:** `2daa49f feat(models): add Microsoft Aion catalog supplement`.
- **Key files:** `LlamaApp.HuggingFace/CatalogForcedModels.cs` (+238), `Catalog.cs`, `ModelFamily.cs`,
  `Repository.cs`, tests, `Views/*`.
- **Verdict:** incorporate — catalog supplement is model-data work, trivially portable.

---

## 4. Should each branch be incorporated into the Linux port? (synthesis)

| Branch | Incorporate? | Priority |
|---|---|---|
| `feat/speculative-decoding` | **Yes** (draft heads + UA fixes) | P0 — feature parity |
| `feat/local-model-loading` | **Yes** (enrolled folders, logo tile) | P0 — feature parity |
| `feat/fit-hardware-heuristic` | **Yes** (3-level fit + presentation) | P0 — shared logic |
| `fix/arch-detection` | **Yes** (native UA) | P0 — correctness |
| `feat/open-with-llama-windows` | **Yes** (local .gguf) | P0 — feature parity |
| `feat/model-cfg-tuning` | **Yes** (context ladder) | P1 — feature parity |
| `ui/cancel-download` | **Yes** | P1 — feature parity |
| `ui/unifi-available-recommanded` | **Yes** (small) | P3 — polish |
| `fix/load-failure-surface` | **Yes** | P1 — robustness |
| `fix/issue-140-hub-cache-subfolder` | **Yes** | P2 — correctness |
| `security/at-rest-and-webview-hardening` | **Yes** (logic) | P0 — security parity |
| `security/serve-arg-hardening` | **Yes** (logic) | P0 — security parity |
| `security/installer-integrity` | **Yes** (logic) | P0 — security parity |
| `security/listen-address-validation` | **Yes** (logic) | P0 — security parity |
| `security/model-id-escaping` | **Yes** (logic) | P1 — security/parity |
| `security/secrets-at-rest` | **Yes** (logic) | P0 — security parity |
| `security/ci-and-ini-hardening` | **Yes** (INI sanitizer) | P2 — robustness |
| `security/install-ps1-integrity-imprv` | **Yes** (install logic) | P0 — security parity |
| `security/dependency-pinning` | CI/build only | P3 — hygiene |
| `security/runtime-update-dto` | already merged | — |
| `security/listen-address-validation` etc. | see above | — |
| `perf/*` | polling/batching logic: **Yes**; `trim-msix`: **No** (Windows-only) | P2 |
| `models/microsoft-aion` | **Yes** | P3 |

---

## 5. Cherry-picked vs. branch-merged — guidance for the Linux port

**Do not blindly merge or cherry-pick whole branches.** Several branches are *stacked snapshots*
that contain unrelated feature commits already covered elsewhere (e.g. `fix/*` branches that carry
the speculative-decoding and fit-heuristic commits, `security/*` branches that carry install/webview
hardening commits, `perf/*` branches that carry security fixes).

**Recommended port strategy:** treat the unmerged commit line as the source of truth and port the
individual commits (via logic-level porting rather than literal cherry-pick, since the Linux port is
a rewrite in Rust):

1. Draft heads / speculative decoding (`6155d8e`, `384fa82`) — port logic.
2. Local model loading / enrolled folders / logo tile (`9d73abd`, `9378b53`) — port logic.
3. Fit heuristic v3 + presentation (`03de9d3`, `82cb01d`, `93882ee`, `9351b74`, `bb06545`, `82bb3b6`) — port logic + tests.
4. Security / secrets / install / listen-address / serve-arg / model-id / webview hardening — port
   logic to Linux equivalents (keyring, portals, shell, env).
5. Load-failure surface, hub-cache subfolder, context/preset tuning, cancel-download, UI unification —
   port logic.
6. Microsoft Aion catalog supplement — port data.

---

## 6. Final state for the Linux-port planning

- **Baseline for the Linux port:** `main` @ `6609cfd` (v0.15.0) **plus** the unmerged work above.
- **Nothing newer exists** via tags/releases.
- **Best available implementation across the project's history** identified by this audit:
  speculative decoding + draft heads, three-level fit heuristic, local-model discovery, secrets-at-rest,
  security hardening, install integrity, load-failure surfacing — all currently unmerged in the
  fork but present on the audited branches.
- **No implementation has started** on `feat/arch-linux` as a result of this audit; the only repo
  changes remain the committed investigation artifacts (`docs/linux-port-report.md`, `12d8f38`;
  `docs/linux-port-branch-audit.md`, `14f4e1f`).

---

**Awaiting your approval before any implementation begins.**
