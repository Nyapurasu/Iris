<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris logo"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>The Windows file explorer that doesn't freeze.</b><br>
GPU-drawn in Rust, with a native global launcher, sandboxed plugins, and fast local APIs — in one compact executable.</p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Latest release"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 and 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/preview.png" alt="Iris showing a folder with the preview pane open"></p>

## Why Iris

**Never freezes.** Listing, sorting, thumbnails, folder sizes, search, and file operations all run off the UI thread. A dead network share or a folder of 100,000 files never stops you from scrolling, typing, or switching tabs.

**Finds everything, immediately.** Iris keeps a filename index of your drives with Chinese Pinyin and Shuangpin support. With its optional background search service, it reads the NTFS Master File Table directly—indexing millions of files in seconds—and follows the change journal so the index stays fresh on launch.

**Native built-in global launcher (`Alt+Space`).** Integrated directly into Iris without needing any external tool or plugin. Summon it anywhere—even when Iris stays in the background tray—to search apps, indexed files, and Windows tools.

**File operations don't keep you waiting.** Moving a 20,000-file folder to the Recycle Bin takes 0.2 seconds instead of 47 in File Explorer, with restore still working identically. Copies and moves show progress, queue per disk, pause, and undo.

**Comfortable across many folders.** Tabs live in a vertical sidebar, can be pinned, and save into workspaces. Split any tab side-by-side with the Preview pane still available and compare folders cleanly via bottom-right toast notifications.

**Leaves your system alone.** No telemetry. Aside from the optional search service, Iris only touches the registry if you enable "Open folders in Iris" (scoped to `HKEY_CURRENT_USER\Software\Classes` and reverted automatically when toggled off). Third-party context-menu shell extensions run in a separate process so faulty ones cannot crash Iris.

If Iris is useful to you, a ⭐ on GitHub helps other people find it.

## Features

<table>
  <tr>
    <td width="50%"><img src=".github/assets/split-view.png" alt="A tab split into two panes, Details on the left and Icons on the right"></td>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris's context menu"></td>
  </tr>
  <tr>
    <td>Split any tab side-by-side to browse two locations together, with full Preview pane support and bottom-right folder comparison notifications.</td>
    <td>Iris's fast native context menu with startup-cached Windows "New" submenu items; the full Windows shell menu is always one click away.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/quick-look.png" alt="Quick Look showing a Markdown file"></td>
    <td width="50%"><img src=".github/assets/properties.png" alt="Iris's folder Properties window"></td>
  </tr>
  <tr>
    <td>Quick Look (Space) renders GitHub-style Markdown, images, PDFs, Office files, and syntax-highlighted code.</td>
    <td>Custom Properties window (Alt+Enter) showing folder space breakdown, SHA-256 checksums, and Zone unblocking.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Icons view in the light theme"></td>
    <td width="50%"><img src=".github/assets/themes.png" alt="Theme and accent settings"></td>
  </tr>
  <tr>
    <td>Details, Icons, and Columns views—most file types preview directly inside the adjustable Preview pane.</td>
    <td>Light, Dark, and Dim themes with customizable accents, translucent backdrop materials, background tint, or wallpaper images.</td>
  </tr>
</table>

**Browsing & Gestures**
- Three views: Details (with inline folder expansion, multi-column sorting, reordered columns, link targets, and collapsible grouping), Icons (scalable to 256 px with `Ctrl+Wheel`), and Columns (with adjustable widths). Each folder remembers its own layout and sort order.
- Explorer-compatible marquee selection: left-dragging on an unselected item starts a selection box cleanly without accidentally initiating a file drag; right-dragging supports visual mouse gestures when enabled or marquee selection when mouse gestures are off.
- Unified **Settings → Gestures** page configuring both **right-button mouse gestures** (with a live gesture HUD and customizable actions including jumping to specific folders) and **precision touchpad two-finger swipes** (with optional swipe direction inversion).
- Vertical pinned tabs, saved workspaces, split view (including Preview pane and toast notifications for comparisons), and drag-and-drop onto tabs, favorites, or path-bar segments.
- Collapsible sidebar (`Ctrl+B`) with optional hover-to-expand drawer, adjustable UI zoom (`80%`–`150%`), and a command palette (`Ctrl+Shift+P`) with customizable shortcuts.

**Native Global Launcher (`Alt+Space`)**
- Built directly into Iris (no plugin required) and introduced in the animated first-run Setup Guide.
- Searches installed applications, indexed files/folders, and Windows system tools. Configure the global shortcut, result sources, and display behavior under **Settings → Launcher**.

**Preview & Quick Look**
- Resizable Preview pane (retained in split view) and Quick Look (`Space`) supporting images (including SVG), PDFs, Word/Excel/PowerPoint documents, syntax-highlighted text & code, Markdown, archives, `.gz` files, and folders. Supports optional external previewers such as QuickLook.

**Search & Pinyin / Shuangpin**
- Type-ahead search scoped to current folder, subfolders, or This PC, supporting fuzzy matching, content search (including text inside PDF and Office documents), and `+` / `-` / `"exact phrase"` / regex-style query syntax.
- Full Chinese Pinyin and initials filename indexing out of the box, plus selectable Shuangpin layouts in **Settings → Search → Pinyin input**.

**Batch Rename & File Operations**
- Built-in **Batch Rename** supports text find/replace, pure sequential numbering independent of original filenames, and selectable date/time and EXIF photo metadata tokens.
- Per-disk queued file engine with progress, pause/resume, undo/redo, copy verification, optional external copier handoff (e.g. TeraCopy), "Move to new folder", and right-drag move/copy/shortcut menus.
- Built-in Properties (`Alt+Enter`) calculates full-drive sizes in seconds from the index or NTFS MFT, computes SHA-256 hashes, and unblocks downloaded files.

**Chrome-Style Favorites Manager**
- **Settings → Favorites** provides a bookmark-manager layout to search all favorites, move items between Tiles, Pinned list, and custom groups, reorder/rename items, assign custom folder colors per user-created group, and import/export JSON backups.

**Locations, Archives & Windows Integration**
- Network shares (cached offline view when unreachable, `\\server` share listing), experimental SFTP & WebDAV with custom aliases, OneDrive/cloud sync badges without forcing placeholder downloads, and USB MTP devices under This PC.
- Archive preview and extraction for `.zip`, `.7z` (including encrypted archives), `.tar` (`.gz`, `.xz`, `.bz2`, `.zst`), and `.rar`, plus `.zip` creation.
- Startup-cached Windows Explorer **"New"** context menu entries, extended ISO 8601 and Windows regional short/long date/time formats, optional **always display sizes in KB**, isolated third-party shell extensions, full UI Automation screen-reader support (Narrator/NVDA), and **9 UI languages** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Performance

<p align="center"><img src=".github/assets/responsive.gif" alt="Iris opening a 100,000-file folder, scrolling, sorting, and filtering immediately"></p>

<p align="center"><img src=".github/assets/search-compare.gif" alt="Searching C:\ in File Explorer, Files, and Iris at 3x speed"></p>

<p align="center"><img src=".github/assets/delete-compare.gif" alt="Sending 20,000 files (2.48 GB) to the Recycle Bin in 0.2s in Iris vs 47.3s in File Explorer"></p>

| | Iris (Arke Engine) | Baseline |
| --- | --- | --- |
| Build full-drive index (~4M files) from scratch | ~10 s, ~130 MB RAM settled | Everything 1.4.1: 21 s, ~400 MB |
| Find a file anywhere on `C:\` | Results appear as you type | Files 4.3: ~26 s · File Explorer: no result after 30 s\* |
| Open a 100,000-file folder | ~0.7 s, 128 MB | File Pilot 0.8.5: 1.0–1.4 s, 563 MB · File Explorer: 2–3 s |
| Move 20,000 files (2.48 GB) to Recycle Bin | 0.2 s | File Explorer: 47.3 s |

\* The target file was outside Windows Search's indexed folders; Explorer is faster inside indexed paths.

<details>
<summary>How this was measured (upstream Arke engine benchmark)</summary>

Tested on Intel i9-13900, 64 GB RAM, Samsung 990 PRO NVMe, Windows 11 (build 26200) with real-time antivirus active and warm filesystem cache. Run `iris.exe --bench index` on your own machine to measure index speed locally. Timings are written to `%LOCALAPPDATA%\Iris\iris.log`.

</details>

## Install & Portable Mode

Download from [Releases](https://github.com/Nyapurasu/Iris/releases). Portable and installer builds contain the same Iris binary and store settings in `%APPDATA%\Iris` (caches/indexes/plugins in `%LOCALAPPDATA%\Iris`):

- **Portable single executable** `iris-<version>.exe` (`iris-<version>-arm64.exe` for ARM64): run anywhere with zero installation. Creating an empty `portable.txt` next to `iris.exe` switches Iris to strict portable mode storing all data in an adjacent `data\` folder.
- **Installer** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` for ARM64): per-user install by default (no admin prompt), or all-users into `Program Files`, registering Start Menu shortcuts and Windows Settings › Apps uninstall.
- **In-app updates**: Release builds check [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) and verify every downloaded executable and changelog against Iris's built-in Minisign public key (`update_sig.rs`).

<details>
<summary><b>Optional background search service</b></summary>

Under **Settings → Search → Live updates**, you can install a lightweight Windows service (requires UAC consent) that reads only the NTFS Master File Table and USN Change Journal—never file contents—and can be removed cleanly from the same toggle.

</details>

## Search Syntax

Press `Ctrl+F` (`Ctrl+Shift+F` for subfolders, `Ctrl+K` for This PC). In addition to `+`, `-`, `"exact phrase"`, regex-style rules, and Chinese Pinyin/Shuangpin, combine filters directly in the query:

| Filter | Examples | Meaning |
| --- | --- | --- |
| `type:` | `type:image;video`, `type:folder` | Category: folder, document, image, audio, video, archive, code, executable |
| `ext:` or `*.` | `ext:pdf;docx`, `*.png` | File extension |
| `size:` | `size:>10mb`, `size:1mb..10mb`, `size:large` | Size (`empty`, `tiny`, `small`, `medium`, `large`, `huge`, `gigantic`) |
| `dm:` | `dm:today`, `dm:7d`, `dm:2026-12` | Modified date keyword, relative range, or ISO date |
| `file:` / `folder:` | `folder: photos` | Match files only or folders only |
| `folder\name` | `docs\report` | Match name inside a folder matching `docs` |
| `content:` | `content:"deadline"` | File text search including PDF and Office files (current folder & subfolders) |

## Integration API (JSON v1)

Launchers, dialog jump helpers, and automation scripts (ALTRun, Listary, AutoHotkey, PowerShell, etc.) can read open panes/selections, navigate folders, or trigger UI commands through one **local-only, non-destructive** JSON v1 interface (file-mutating commands like `delete`, `paste`, `move_to_peer`, `undo` are disallowed). Full specification: [docs/integration.md](docs/integration.md).

### Two Channels

1. **Command line (`iris.exe --api`)**:
   ```powershell
   [Console]::OutputEncoding = [Text.Encoding]::UTF8
   # Read windows, tabs, panes, and selection (use "selection":false for fast location-only polling)
   $state = .\iris.exe --api '{"v":1,"cmd":"state"}' | ConvertFrom-Json
   $state.windows.tabs.panes.location | Where-Object kind -eq 'folder' | Select-Object -ExpandProperty path

   # Read JSON request from stdin via "--api -"
   '{"v":1,"cmd":"open","path":"D:\\Work","new_tab":true,"select":["report.docx"]}' | .\iris.exe --api -
   ```
   Direct helpers: `iris.exe "D:\Folder"` and `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (Fast IPC for Hotkeys & Dialog Helpers)**:
   - Target window class: `ArkeWindow` (frontmost in Z-order is most recently used; popups use `ArkeWindow.Popup`).
   - Send `WM_COPYDATA` (`0x004A`, recommended via `SendMessageTimeoutW` + `SMTO_ABORTIFHUNG`) with `wParam = caller_hwnd`, `dwData = 0x454B5241` (`"ARKE"`), and UTF-8 JSON bytes. Iris synchronously sends back a `WM_COPYDATA` reply with `dwData = 0x454B5241`.
   ```ahk
   ArkeAsk(hwnd, req) {
       global Reply := ""
       sz := StrPut(req, "UTF-8") - 1, buf := Buffer(sz + 1), StrPut(req, buf, "UTF-8")
       cds := Buffer(A_PtrSize * 3, 0)
       NumPut("UPtr", 0x454B5241, cds, 0), NumPut("UInt", sz, cds, A_PtrSize), NumPut("Ptr", buf.Ptr, cds, A_PtrSize * 2)
       OnMessage(0x4A, OnReply)
       DllCall("SendMessageTimeoutW", "Ptr", hwnd, "UInt", 0x4A, "Ptr", A_ScriptHwnd, "Ptr", cds.Ptr, "UInt", 0x2, "UInt", 5000, "Ptr*", &r := 0)
       OnMessage(0x4A, OnReply, 0)
       return Reply
   }
   ```

| `cmd` | Parameters | Behavior |
| --- | --- | --- |
| `state` | `selection` (bool, default `true`) | Returns Z-ordered windows, tabs, panes, `location` (`folder`/`remote`/`search`/`home`/`recycle_bin`/`other`), and `selection`. |
| `open` | `path` (required), `new_tab` (bool), `select` (names) | Opens `path` (or selects the file in its parent folder) and focuses the window. |
| `run` | `id` (command palette ID) | Runs an allowed command in the active pane and replies `{"v":1,"ok":true}`. |
| `commands` | *(none)* | Lists localized `{ "id", "name" }` pairs accepted by `run`. |

## Plugin System (API v1)

Iris enables its sandboxed **API v1** plugin host by default (**Settings → Plugins**). Full protocol reference: [docs/plugins.md](docs/plugins.md) and SDK crate [crates/plugin-api](crates/plugin-api).

- **Two Sandboxed Runtimes**:
  - **Native (`runtime: "native"`)**: Static `.exe` (`x86_64`/`aarch64`) confined inside a Windows **AppContainer** and Job limits (128 MiB committed RAM, 20% CPU, 5s event deadline). Communicates via `iris_plugin_api::process` (`u32` little-endian length-prefixed stdin/stdout frames).
  - **WebAssembly (`runtime: "wasm"`)**: `wasm32-unknown-unknown` `.wasm` module (1 MiB binary cap, 8 MiB linear memory, fuel-metered Wasmi). Exports `memory`, `arke_plugin_alloc_v1`, `arke_plugin_event_v1`, `arke_plugin_free_v1` and imports `arke.request`.
- **Packaging & Security**: Package `plugin.json` + entry file at the root of an unencrypted `.zip` and install via **Settings → Plugins → Install** (copied to `%LOCALAPPDATA%\Iris\plugins\<id>`). Permissions (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` transforms, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) are approved by SHA-256 revision hash, with update and rollback support.
- **Developer Examples (`examples/`)**: [examples/batch-rename](examples/batch-rename/README.md) (Wasm live-preview form) and [examples/launcher](examples/launcher/README.md) (native AppContainer launcher SDK example — daily Iris use already includes built-in native launcher and batch rename).

## Keyboard Shortcuts

<details>
<summary>Core shortcuts (customizable under Settings → Keyboard shortcuts)</summary>

| Key | Action |
| --- | --- |
| `Alt+Space` | Open built-in Native Global Launcher |
| `Ctrl+T` | Go to folder (Omnibox: recent locations, open tabs, paths) |
| `Ctrl+Shift+P` | Command Palette (run any command by name) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | New window / Close tab or pane / Reopen closed tab |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Split panes: sync browsing / compare folders |
| `Tab` / `Alt+C` / `Alt+M` | Switch split pane / Copy / Move selection to other pane |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Search current folder / subfolders / This PC |
| `Space` | Quick Look |
| `F2` | Rename / Batch Rename (when multiple items are selected) |
| `Alt+Enter` | Properties (with size breakdown & SHA-256) |
| `Ctrl+Shift+N` | New folder |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo file operations |
| `Ctrl+H` / `Ctrl+,` | Toggle hidden items / Open Settings |

</details>

See [docs/keyboard.md](docs/keyboard.md) for the complete list.

## FAQ

<details>
<summary><b>Does AGPL-3.0 affect personal or company use?</b></summary>

No. Obligations apply only when you distribute modified builds of Iris or host it as a network service; normal personal or internal workplace use carries no distribution obligations.

</details>

<details>
<summary><b>How do I uninstall completely?</b></summary>

Open **Settings → About → Remove Iris from this computer** (or run `iris.exe --uninstall` with optional `--keep-settings` or `--quiet`). Installed copies can also be uninstalled from Windows Settings › Apps.

</details>

<details>
<summary><b>Why might Windows SmartScreen warn on first launch?</b></summary>

Release binaries are currently community-built without a paid Authenticode certificate, so new versions may trigger SmartScreen until reputation builds up. Every asset includes a `.sha256` checksum and a `.minisig` signature verified during in-app updates, and you can build directly from source.

</details>

<details>
<summary><b>Will there be a Linux or macOS version?</b></summary>

Not yet. While `crates/core` is largely platform-independent, the fast NTFS index, MFT service, shell integration, and AppContainer plugin sandbox rely heavily on Windows APIs.

</details>

## Build from Source

Requires Windows 10 or 11, Visual Studio (**Desktop development with C++** + Windows SDK; set `GPUI_FXC_PATH` to `fxc.exe` if needed), and Rust pinned in [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Full LTO distribution binary: `cargo build --locked --profile release -p iris-app --bin iris`
- Without the plugin host (explorer + native launcher only): append `--no-default-features`
- Run tests: `cargo nextest run --locked --workspace` (or `cargo test --locked --workspace`)

| Crate | Purpose |
| --- | --- |
| `crates/core` | Platform-independent listing, sorting, filtering, search, Pinyin, NTFS index engine |
| `crates/formats` | Office, Markdown, EXIF, PDF, encoding, and syntax highlighting parsers |
| `crates/app` | GPUI UI, built-in global launcher, plugin host runtime, Settings, Windows views |
| `crates/platform` | OS layer: file operations, Windows shell context menus, drives, fast Recycle Bin |
| `crates/ui` | Design system & GPUI components (themes, icons, animations, inputs, popups) |
| `crates/indexd` | Optional background Windows service reading NTFS MFT & USN Change Journal |
| `crates/plugin-api` | Shared API v1 types & subprocess transport helpers (`iris-plugin-api`) |
| `crates/remote` | Network share, SFTP, and WebDAV support |
| `crates/notes` | Changeset & changelog parser shared by What's New and `xtask` |
| `tools/xtask` | Release packaging, license generation, Minisign signing, and `app.yml` i18n tooling |

## Privacy, Credits & License

Iris sends **no telemetry**. Network connections only occur when opening your configured network/SFTP/WebDAV locations or checking GitHub Releases (hourly when enabled, or through your optional custom mirror/proxy route in **Settings → About → Updates**, strictly gated by Minisign signature verification).

**Credits**: Built upon [Koimsurai/Arke](https://github.com/Koimsurai/Arke), [Nyapurasu/Arke-Plugin-Host](https://github.com/Nyapurasu/Arke-Plugin-Host/tree/source/upstream-main), and the [Arke launcher branch](https://github.com/Nyapurasu/Arke/tree/b452b238141b8e242d93280a5df9a1b45b246a71), powered by Zed's [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui).

**License**: **[AGPL-3.0](LICENSE)**. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for attributions and crate licenses.
