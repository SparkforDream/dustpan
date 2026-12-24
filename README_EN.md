<div align="center">

<img src="desktop/src-tauri/icons/128x128.png" width="72" alt="Dustpan logo" />

<h1>Dustpan</h1>

<p><b>Native Windows 10 / 11 disk space analyzer &amp; safe cleaner built for the AI-agent era.</b></p>

<p>
  <a href="./README.md">简体中文</a> · <b>English</b>
</p>

<p>
  <a href="https://github.com/SparkforDream/dustpan/releases/latest"><img src="https://img.shields.io/github/v/release/SparkforDream/dustpan?style=flat-square&label=Release&color=0078D4" alt="Latest Release" /></a>
  <a href="https://github.com/SparkforDream/dustpan/releases"><img src="https://img.shields.io/github/downloads/SparkforDream/dustpan/total?style=flat-square&label=Downloads&color=2ea44f" alt="Downloads" /></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D4?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Core-Rust-b7410e?style=flat-square&logo=rust&logoColor=white" alt="Rust Core" />
  <img src="https://img.shields.io/badge/Desktop-Tauri%20v2-24c8db?style=flat-square&logo=tauri&logoColor=white" alt="Tauri v2" />
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square" alt="AGPL-3.0 License" /></a>
  <a href="https://space.bilibili.com/178820690"><img src="https://img.shields.io/badge/Bilibili-Profile-FB7299?style=flat-square&logo=bilibili&logoColor=white" alt="Bilibili" /></a>
</p>

<p>
  <a href="#download--install">Download</a> ·
  <a href="#why-dustpan">Why Dustpan</a> ·
  <a href="#semantic-scanners">Scanners</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#safety-architecture">Safety</a> ·
  <a href="#cli--build-from-source">CLI &amp; Build</a>
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.webp" />
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.webp" />
  <img src="docs/assets/hero-dark.webp" alt="Dustpan Liquid Glass Desktop Preview" width="920" />
</picture>

<p><sub>Frameless Windows 11 Liquid Glass UI · Automatically adapts to system Light &amp; Dark themes</sub></p>

</div>

---

## Why Dustpan

Modern Windows developer and AI workflows accumulate gigabytes of clutter in places traditional cleaners cannot safely understand:

- **AI agent directories grow silently alongside private data**: `.claude`, `.codex`, `.gemini`, and `.dsh` mix huge logs/snapshots with private sessions and credentials.
- **Deleting virtual environments without reclaiming space**: `uv` and `pnpm` rely heavily on same-volume NTFS hardlinks—removing a single `.venv` or `node_modules` often frees zero physical disk blocks.
- **Render frame leftovers from AI video & editing pipelines**: Thousands of intermediate frame images pile up next to finished renders with no easy way to verify completion.
- **Dormant build artifacts & duplicated `%TEMP%` clutter**: Old project dependencies, orphan Python venvs, duplicate temp files, and stale installers accumulate without clear evidence of what is safe to remove.

Dustpan is built around four principles: **Read-Only First, Visible Evidence, Tiered Safety, and Explicit Confirmation**.

---

## Download & Install

Grab the latest release from **[GitHub Releases](https://github.com/SparkforDream/dustpan/releases/latest)** (Windows 10 / 11 x64; requires Microsoft Edge WebView2 Runtime, pre-installed on Windows 11). A direct mirror for mainland China is also available via **[Lanzou Cloud](https://wwblz.lanzouu.com/b01i62h0hi)** (passcode: `11`):

| Package | Best For | Notes |
| --- | --- | --- |
| **`Dustpan_v1.0.0_x64-setup.exe`** | **One-Click Installer (Recommended)** | Per-user NSIS wizard (with embedded GNU AGPL-3.0 license), desktop & Start Menu shortcuts, and standard Windows uninstaller; app auto-requests UAC elevation on launch |
| **`Dustpan_v1.0.0_windows_x64_portable.zip`** | **Portable Bundle** | Unzip and run; includes desktop `dustpan.exe`, CLI/MCP engine `agentsweep.exe`, and official sample plugins (`examples/`) |
| **`SHA256SUMS.txt`** | **Verification** | SHA-256 checksums for all release artifacts |

---

## Semantic Cleaning vs. Generic Disk Cleaners

| Dimension | Generic Cleaners / Size Analyzers | Dustpan |
| --- | --- | --- |
| **Detection Granularity** | File extensions, hardcoded cache paths, or raw folder size | 8 semantic scanners verifying lockfiles, dormancy, Git merge state, and file headers |
| **AI Agent Privacy Boundary** | Cannot separate logs from private state | Hard-isolates `sessions`, `attachments`, `vault`, and `credentials` at every nesting depth |
| **NTFS Hardlink Accounting** | Double-counts logical size; deleting may free nothing | Tracks same-volume NTFS `file_id` shared blocks and proposes compound cleanup (`Action::Compound`) |
| **Video Render Frames** | Requires manual folder-by-folder inspection | Verifies adjacent final MP4/MOV frame counts via `ffprobe` or a built-in zero-dep Rust ISO BMFF parser |
| **Selection & Deletion** | Often auto-selects aggressively and deletes directly | Strict 5-gate preselection; Recycle Bin by default with post-delete verification & JSONL audit log |
| **Desktop Experience** | Auto-scans on launch or flashes console windows | Manual launch screen; all subprocesses run silently with `CREATE_NO_WINDOW` |

---

## Semantic Scanners

| Scanner | Targets | Mechanics & Guardrails |
| --- | --- | --- |
| **AI Agent Data** | Logs, recovery snapshots, and update backups under `.claude`, `.codex`, `.gemini`, `.dsh` | `sessions`, `attachments`, `vault`, and `credentials` are hard-protected at all depths |
| **Project Artifacts & Orphan Venvs** | Dormant `node_modules`, `target`, `.venv`, `dist`, and unattached Python `venv`s | Verifies lockfiles and dormancy; orphan venvs are never preselected and include rebuild command hints |
| **Global Dev Caches & Hardlinks** | `uv`, `pnpm`, `npm`, `pip`, `cargo`, `rustup`, `sccache`, `conda`, `gradle`, `go`, `ruff`, `deno` caches | Queries real cache locations via native tool commands and prefers lossless `prune`; accounts for same-volume NTFS hardlinks |
| **Heavyweights & Duplicate Files** | Uncovered large folders/files and cross-directory duplicate weights/archives | Interactive TreeMap drilldown with one-click `rules.d/*.toml` draft generation; 3-stage exact SHA-256 dedupe skipping cloud placeholders & hardlinks (never preselected) |
| **Open Plugins, Overrides & Read-Only MCP** | `rules.d/*.toml`, `overrides.toml`, `plugin-api/v1`, `agentsweep mcp` | Compile-time read-only MCP Server (7 tools); discovery-only L2 Stdio JSON plugins (`CREATE_NO_WINDOW`, 5s timeout, host guardrails, never preselected); optional weekly disk sentinel & ZH/EN i18n |
| **`%TEMP%` 3-Layer Dedup** | Exact duplicate files, old installers, and 30d+ stale temp items | Size -> head/tail 8 KB -> full SHA-256 verification (always keeps newest copy); protects `Diagnostics` and locked files |
| **Video Render Frames** | Intermediate frame directories from AI video / compositing workflows | Matches adjacent rendered video via `ffprobe` or built-in pure-Rust MP4/MOV/M4V track parser (`stsz`/`stts`) |
| **Git Worktrees & Merged Branches** | Stale Git worktrees and squash/rebase-merged branches | Uses `git merge-tree --write-tree`; saves a permanent Git snapshot ref before cleaning dirty worktrees |
| **Local LLM Weights** | Ollama, GGUF, Safetensors weight files | Always classified as personal files and never preselected—surfaced strictly for visibility |
| **Browser History** | Local Chrome / Edge `History` SQLite databases | Never preselected; strict table-whitelist `DELETE + VACUUM` only when the browser is closed and unlocked; passwords, bookmarks, `credit_cards`, and `Cookies` are never auto-deleted |

---

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/assets/evidence-drawer.webp" alt="Evidence Drawer & NTFS Hardlink Details" />
      <br />
      <sub><b>Evidence Drawer</b>: Inspect exact paths, safety reasoning, rebuild commands, and NTFS hardlink sharing</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/assets/plan-modal.webp" alt="Plan Preview & Confirmation Modal" />
      <br />
      <sub><b>Plan Confirmation</b>: Review every action and estimated reclaimable space before execution</sub>
    </td>
  </tr>
</table>

---

## Safety Architecture

1. **Read-Only Scan -> Plan Preview -> Digest Lock -> Audit Journal**: Scanning and execution are completely decoupled. Every cleanup plan carries a **SHA-256 digest** and a **24-hour TTL**, and each item is re-validated immediately before execution.
2. **Five-Gate Preselection**: Items are preselected only when `rebuildable + hard evidence (e.g. lockfile) + dormant >= 30 days + no writes in 7 days + size >= 1 MB`. Personal files, LLM weights, orphan venvs, and browser data are **never preselected**.
3. **Verified Recycle Bin Outcome**: File deletions target the Windows Recycle Bin by default, verify the actual outcome afterward, and record honest `MovedToTrash` vs. `PermanentlyDeleted` entries in a local JSONL journal.
4. **Silent & Non-Intrusive**: All Windows subprocesses spawn with `CREATE_NO_WINDOW` (zero console flashes), and the desktop app waits on a clean launch screen until you confirm directories and scopes.

---

## CLI & Build from Source

Dustpan shares a single multi-crate Rust core between the CLI and Tauri v2 desktop app—no background daemon required.

<details>
<summary><b>Expand: CLI Usage</b></summary>

```powershell
.\agentsweep.exe scan D:\projects --temp --caches
```

Common flags:

| Flag | Description |
| --- | --- |
| `--caches` | Scan global dev caches and same-volume NTFS hardlink sharing |
| `--temp` | Scan `%TEMP%` exact duplicates, installers, and 30d+ stale items |
| `--models` | Scan local LLM weights |
| `--frames` | Scan and verify video render frame directories |
| `--browser` | Inspect browser history size and process lock status |
| `--worktrees` | Scan Git worktrees and merged branches |

</details>

<details>
<summary><b>Expand: Workspace Layout</b></summary>

```text
.
├── crates/
│   ├── core/       # Data models, safety tiers, report aggregation & shared-block dedup
│   ├── fs/         # Windows long/short paths, NTFS file_id, lock probes, silent subprocess wrapper
│   ├── scan/       # 8 semantic scanners
│   ├── plan/       # Cleanup plan generation, SHA-256 digest & 24h TTL verification
│   ├── exec/       # Verified Recycle Bin delete, native commands, Git snapshot ref, SQLite whitelist erase, JSONL journal
│   ├── index/      # Windows directory indexing experiment
│   └── cli/        # CLI binary (agentsweep)
└── desktop/
    ├── src/        # React 19 + TypeScript + Tailwind v4 Liquid Glass UI
    └── src-tauri/  # Tauri v2 shell reusing local Rust crates directly
```

</details>

<details>
<summary><b>Expand: Build, Bundle & Test</b></summary>

**Requirements**: Windows 10 / 11 (x64), Rust 1.85+ (Edition 2024) with MSVC toolchain, Node.js 20+ & pnpm 10+ (plus `cargo install tauri-cli` for NSIS bundling).

```powershell
# 1. Build CLI -> target/release/agentsweep.exe
cargo build --release

# 2. Build Desktop App -> desktop/src-tauri/target/release/dustpan.exe
cd desktop
pnpm install
pnpm build
cd src-tauri
cargo build --release

# 3. Build Windows NSIS One-Click Installer -> desktop/src-tauri/target/release/bundle/nsis/
cargo tauri build --bundles nsis

# 4. Run lint & tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --lib --bins --test scan_tests
```

</details>

---

## Releases

- **[`v0.5.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.5.0)**: Added Ollama OCI manifest reference counting to safely clean unreferenced orphan `sha256-*` blobs (individual models use `ollama rm` and are never preselected); added per-repo HuggingFace and per-file weight breakdown plus `.incomplete` / `.part` / `-partial` download fragment cleanup; added 2.5s-timeout Docker BuildKit & dangling-image probe (never passes `-a`); expanded scanners to OpenCode, Goose, Roo Code, Cline, Antigravity IDE, IDE `extensions/.obsolete` leftovers, `npx` MCP cache, `pipx`, NVIDIA DXCache, DirectX Shader Cache, Android SDK temp, and Unity UPM cache; added `Ctrl+K` Command Palette, sanitized Markdown audit export, top-bar preset switcher, SVG trend sparkline, real-time Win32 fixed-volume usage strip, Journal multi-filter & sanitized CSV/JSON export, 3-state `rules.toml` audit UI, and `dustpan-config/v1` JSON config import/export.
- **[`v0.4.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.4.0)**: Added a guided lossless WSL2 / Docker `.vhdx` compaction wizard (detects running instances and selects Pro `Optimize-VHD` or Home `diskpart` read-only attach compaction without ever deleting `.vhdx` files); added local sanitized space-trend snapshots and delta spike tracking (last 30 scans, desktop & CLI); added declarative custom rules via `%LOCALAPPDATA%\Dustpan\rules.toml` (hard-blocking sensitive paths and never preselecting); added multi-workspace scan presets and expanded scanners (Playwright, Puppeteer, Poetry, Flutter Pub, Gradle Wrapper, Kiro IDE, and legacy JetBrains caches); added Scoop / Winget manifest templates, GitHub Issue templates, and `CONTRIBUTING.md`.
- **[`v0.3.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.3.0)**: Added read-only WSL2 / Docker Desktop `.vhdx` virtual disk inspection with one-click compaction commands; expanded global dev caches to Conda/Mamba `pkgs`, Gradle, Maven, and Go Module Cache plus user-defined custom model directories; added AppData cache cleanup for Cursor / VS Code / Windsurf / Trae (strictly isolating settings & chats); added sorting, batch selection, inline locate/ignore controls, scan duration badge, and cumulative freed-space tracking.
- **[`v0.2.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.2.0)**: Rebuilt the core scanning engine with zero-extra-syscall NTFS metadata reads, multi-threaded parallel traversal, and in-memory PATH resolution (15x–23x faster dev-cache scans); added directory exclude whitelist, AI/dev environment variable discovery, instant post-cleanup UI updates, one-click Recycle Bin & sanitized diagnostics, lightweight update checker, and embedded GNU AGPL-3.0 in the NSIS installer.
- **[`v0.1.1`](https://github.com/SparkforDream/dustpan/releases/tag/v0.1.1)**: Replaced PowerShell deletion with native in-process Windows COM `IFileOperation` batch recycling, added automatic UAC elevation on desktop launch, fixed Windows local code page error decoding and Junction target-volume Recycle Bin counting, and added clear HRESULT diagnostics.
- **[`v0.1.0`](https://github.com/SparkforDream/dustpan/releases/tag/v0.1.0)**: Initial public release with all 8 semantic scanners, frameless Liquid Glass desktop app, CLI binary, and Windows NSIS one-click installer.

## Author

For demo videos, dev updates, and more tools, visit the author's [Bilibili channel](https://space.bilibili.com/178820690).

## License

[GNU AGPL-3.0](./LICENSE)
