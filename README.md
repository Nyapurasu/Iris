<p align="center"><img src="crates/app/assets/brand/iris-96.png" width="96" alt="Iris logo"></p>

<h1 align="center">Iris</h1>

<p align="center"><b>A fast, efficient, and elegant Windows file explorer.</b><br>
Built in Rust &amp; GPUI, combining a native global launcher, customizable gestures, smart batch renaming, and a sandboxed plugin system in one compact executable.<br>
<sub>Inspired by <a href="https://github.com/Koimsurai/Arke">Arke</a>, <a href="https://www.voidtools.com/">Everything</a>, and <a href="https://github.com/Flow-Launcher/Flow.Launcher">Flow Launcher</a>.</sub></p>

<p align="center">
  <a href="https://github.com/Nyapurasu/Iris/releases"><img src="https://img.shields.io/github/v/release/Nyapurasu/Iris?label=download" alt="Latest release"></a>
  <a href="https://github.com/Nyapurasu/Iris/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Nyapurasu/Iris/ci.yml?label=CI" alt="CI"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4" alt="Windows 10 and 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue" alt="AGPL-3.0"></a>
</p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.de.md">Deutsch</a> · <a href="README.es.md">Español</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.fr.md">Français</a> · <a href="README.ru.md">Русский</a></p>

<p align="center"><img src=".github/assets/icons-light.png" alt="Iris Explorer light theme with Mica sidebar, crisp thumbnail grid, and right-side Preview pane"></p>

## Why Iris

**One cohesive desktop workflow.** File browsing, a native `Alt+Space` global launcher, dual-pane comparison, and an API v1 plugin host live inside a single native application—no juggling separate background utilities or mismatched window styles.

**Instant search built for power users and multilingual workflows.** Iris keeps an NTFS filename index (with optional background MFT + USN Change Journal updates) paired with Chinese Pinyin and Shuangpin matching, `+` / `-` / `"exact phrase"` / regex-style query syntax, and a live preview pane right inside the launcher.

**Effortless navigation and gesture control.** Navigate with right-button mouse gestures (complete with a live visual trail HUD and customizable folder jumps), precision touchpad two-finger swipes (with reversible direction), Explorer-compatible marquee selection from unselected items, vertical pinned tabs, and split panes with bottom-right folder comparison toasts.

**Faster daily file work and clearer organization.** Batch rename files cleanly with Find/Replace, pure sequential numbering independent of original names, ISO 8601 date/time tokens, and photo EXIF metadata. Organize frequent locations using Chrome-style Favorites groups with custom per-group folder colors.

**Elegant, native, and respectful.** Hardware-accelerated GPUI rendering meets Light/Dark/Dim themes, translucent Mica/Acrylic materials, startup-cached Windows "New" context menu entries, 9 UI languages, optional portable mode (`portable.txt`), zero telemetry, and Minisign-verified automatic updates.

If Iris is useful to you, a ⭐ on GitHub helps other people find it.

## Features

<table>
  <tr>
    <td width="50%"><img src=".github/assets/launcher-application.png" alt="Iris Native Global Launcher searching applications with Alt+1 to Alt+8 quick shortcuts"></td>
    <td width="50%"><img src=".github/assets/launcher-file.png" alt="Iris Native Global Launcher searching indexed files with live media preview and metadata"></td>
  </tr>
  <tr>
    <td><b>Native Global Launcher — Applications (`Alt+Space`):</b> Launches installed apps instantly with `Alt+1`–`Alt+8` quick shortcuts, keyboard navigation, and large icon preview—all built in without plugins.</td>
    <td><b>Native Global Launcher — Instant File &amp; Media Preview:</b> Search indexed files across your drives and inspect rich video/image/document previews with timestamps and file size inline.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/batch%20rename.png" alt="Iris Batch Rename dialog showing Find &amp; Replace, Sequential mode, Date/Time formats, EXIF tokens, and live before/after preview"></td>
    <td width="50%"><img src=".github/assets/%E6%94%B6%E8%97%8F%E5%88%86%E7%BB%84.png" alt="Iris Home page showcasing colored custom favorite groups and drive cards"></td>
  </tr>
  <tr>
    <td><b>Enhanced Batch Rename (`F2`):</b> Switch seamlessly between Find &amp; Replace and Sequential numbering; insert ISO 8601 dates or photo EXIF camera/lens/resolution tokens with real-time preview.</td>
    <td><b>Custom Colored Favorites Groups:</b> Organize folders into Chrome-style bookmark groups on Home and in the sidebar, with per-group custom folder colors and JSON import/export.</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/context-menu.png" alt="Iris dark theme Details view with multi-selection statistics and crisp context menu"></td>
    <td width="50%"><img src=".github/assets/icons-light.png" alt="Iris light theme Icons view with frosted Mica sidebar and right-side Preview pane"></td>
  </tr>
  <tr>
    <td><b>Fast Context Menu &amp; Dark Theme:</b> Quick Cut/Copy/Batch rename/Delete action bar, startup-cached Windows "New" submenu items, and a multi-selection type/size summary pane.</td>
    <td><b>Frosted Light Theme &amp; Preview Pane:</b> Crisp high-DPI thumbnails paired with an adjustable Preview pane (kept visible even in split mode) showing full image dimensions and timestamps.</td>
  </tr>
</table>

### Interactive Search & Gesture Demos

<p align="center"><b>Instant File &amp; Index Search</b></p>
<p align="center"><img src=".github/assets/Search.gif" alt="Iris instant file search, filtering, and result navigation demo"></p>

<p align="center"><b>Right-Button Mouse Gestures &amp; Visual HUD</b></p>
<p align="center"><img src=".github/assets/%E9%BC%A0%E6%A0%87%E6%89%8B%E5%8A%BF.gif" alt="Iris right-button mouse gesture trail and visual HUD action indicator demo"></p>

**Browsing, Marquee & Gestures**
- Three views: Details (inline folder expansion, multi-column sorting, reordered columns, link targets, and collapsible grouping), Icons (scalable up to 256 px with `Ctrl+Wheel`), and Columns (adjustable widths). Every folder remembers its own layout and sort order.
- Explorer-compatible marquee selection: left-dragging on an unselected item starts a selection box cleanly instead of accidentally dragging the item; right-dragging performs mouse gestures when enabled, or opens a right-button marquee box when mouse gestures are disabled.
- Unified **Settings → Gestures**: configure **right-button mouse gestures** (with visual HUD feedback and customizable actions such as Back, Forward, Up, Refresh, or jumping directly to a favorite folder) alongside **precision touchpad two-finger swipes** (with direction inversion toggle).
- Vertical pinned tabs, saved workspaces, side-by-side split view (with full Preview pane support and bottom-right folder comparison notifications), collapsible sidebar (`Ctrl+B`), `80%`–`150%` UI zoom, and command palette (`Ctrl+Shift+P`).

**Native Global Launcher (`Alt+Space`)**
- Integrated directly into Iris and highlighted in the animated Setup Guide. Remains reachable anytime while Iris runs in the background tray, with configurable hotkeys, result sources, and search scope under **Settings → Launcher**.

**Search, Pinyin & Shuangpin**
- Type-ahead search scoped to current folder, subfolders, or This PC, supporting fuzzy matching, PDF/Office content search, and `+` / `-` / `"exact phrase"` / regex-style query filtering.
- Full Chinese Pinyin and initials filename indexing out of the box, plus selectable Shuangpin layouts in **Settings → Search → Pinyin input**.

**File Engine, Properties & Favorites**
- Asynchronous per-disk file queue with progress cards, pause/resume, undo/redo, copy verification, "Move to new folder", and custom Properties (`Alt+Enter`) with fast folder-space breakdown and SHA-256 verification.
- Chrome-style **Settings → Favorites** manager to search, reorder, rename, assign custom colors per user-created group, and import/export JSON backups.

**Native Windows Integration**
- Startup-cached Windows Explorer **"New"** context menu entries, extended ISO 8601 and Windows regional short/long date/time formats, optional **always display sizes in KB**, isolated third-party shell extensions, full Narrator/NVDA UI Automation support, and **9 UI languages** (English, 简体中文, 繁體中文, 日本語, Deutsch, Español, Português (Brasil), Français, Русский).

## Install & Portable Mode

Download from [Releases](https://github.com/Nyapurasu/Iris/releases). Portable and installer builds share the exact same features and store configuration in `%APPDATA%\Iris` (caches/indexes/plugins in `%LOCALAPPDATA%\Iris`):

- **Portable single executable** `iris-<version>.exe` (`iris-<version>-arm64.exe` for ARM64): run anywhere without installation. Place an empty `portable.txt` beside `iris.exe` to store all settings, indexes, and plugins in an adjacent `data\` folder.
- **Installer** `iris-<version>-setup.exe` (`iris-<version>-arm64-setup.exe` for ARM64): per-user install by default (no UAC needed), or all-users into `Program Files` with Start Menu and Windows Settings › Apps integration.
- **In-app updates**: Release builds check [Nyapurasu/Iris](https://github.com/Nyapurasu/Iris/releases) and verify every downloaded binary and changelog against Iris's built-in Minisign public key (`update_sig.rs`).

<details>
<summary><b>Optional background search service</b></summary>

Under **Settings → Search → Live updates**, you can install a lightweight Windows service (requires administrator approval) that reads only the NTFS Master File Table and USN Change Journal—never file contents—and can be disabled and removed from the same switch.

</details>

## Search Syntax

Press `Ctrl+F` (`Ctrl+Shift+F` for subfolders, `Ctrl+K` for This PC). Combine `+`, `-`, `"exact phrase"`, regex-style terms, and Pinyin/Shuangpin with filters directly in the query:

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

Launchers, dialog jump helpers, and automation scripts (ALTRun, Listary, AutoHotkey, PowerShell, etc.) can read open panes/selections, navigate folders, or trigger UI commands through one **local-only, non-destructive** JSON v1 interface (file-mutating commands like `delete`, `paste`, `copy_to_peer`, `undo` are disallowed). Full specification: [docs/integration.md](docs/integration.md).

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
   Direct CLI helpers: `iris.exe "D:\Folder"` and `iris.exe --search "keyword"`.

2. **`WM_COPYDATA` (Low-latency IPC for Hotkeys & Dialog Helpers)**:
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
- **Packaging & Security**: Put `plugin.json` and the entry file at the root of an unencrypted `.zip` archive and install via **Settings → Plugins → Install** (deployed to `%LOCALAPPDATA%\Iris\plugins\<id>`). Requested permissions (`selection`, `workspace_state`, `search`, `file_media`, `file_rename`/`copy`/`move`, `file_read`/`export` transforms, `open_view`, `open_popup`, `global_shortcut`, `show_confirmation`, `prompt_text`, `show_notification`, `get_state`/`set_state`) are reviewed once and pinned by SHA-256 revision hash, with update and rollback support.

## Keyboard Shortcuts

<details>
<summary>Core shortcuts (customizable under Settings → Keyboard shortcuts)</summary>

| Key | Action |
| --- | --- |
| `Alt+Space` | Open Native Global Launcher |
| `Ctrl+T` | Go to folder (Omnibox: recent locations, open tabs, paths) |
| `Ctrl+Shift+P` | Command Palette (run any command by name) |
| `Ctrl+N` / `Ctrl+W` / `Ctrl+Shift+T` | New window / Close tab or pane / Reopen closed tab |
| `Ctrl+Shift+S` / `Ctrl+Shift+D` | Split panes: sync browsing / compare folders |
| `Tab` / `Alt+C` / `Alt+M` | Switch split pane / Copy / Move selection to other pane |
| `Ctrl+F` / `Ctrl+Shift+F` / `Ctrl+K` | Search current folder / subfolders / This PC |
| `Space` | Quick Look |
| `F2` | Rename / Batch Rename (when multiple items are selected) |
| `Alt+Enter` | Properties (with folder-space breakdown & SHA-256) |
| `Ctrl+Shift+N` | New folder |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo file operations |
| `Ctrl+H` / `Ctrl+,` | Toggle hidden items / Open Settings |

</details>

See [docs/keyboard.md](docs/keyboard.md) for the complete list.

## FAQ

<details>
<summary><b>Does AGPL-3.0 affect personal or workplace use?</b></summary>

No. Obligations apply only when you distribute modified builds of Iris or host it as a network service; normal personal or internal company use carries no distribution obligations.

</details>

<details>
<summary><b>How do I uninstall completely?</b></summary>

Open **Settings → About → Remove Iris from this computer** (or run `iris.exe --uninstall` with optional `--keep-settings` or `--quiet`). Installed copies can also be removed from Windows Settings › Apps.

</details>

<details>
<summary><b>Why might Windows SmartScreen warn on first launch?</b></summary>

Release binaries do not yet carry a paid Authenticode certificate, so newly published executables may trigger SmartScreen until reputation builds up. Every asset includes a `.sha256` checksum and a `.minisig` signature verified during in-app updates, and you can build directly from source.

</details>

<details>
<summary><b>Will there be a Linux or macOS version?</b></summary>

Not yet. While `crates/core` is largely platform-independent, the NTFS index, shell integration, and AppContainer plugin sandbox rely on Windows APIs.

</details>

## Build from Source

Requires Windows 10 or 11, Visual Studio (**Desktop development with C++** + Windows SDK; set `GPUI_FXC_PATH` to `fxc.exe` if needed), and Rust pinned in [rust-toolchain.toml](rust-toolchain.toml) (`1.100.0`).

```powershell
cargo build --locked --profile release-fast -p iris-app
.\target\release-fast\iris.exe
```

- Full LTO release binary: `cargo build --locked --profile release -p iris-app --bin iris`
- Without the plugin host (explorer + native launcher only): append `--no-default-features`
- Run tests: `cargo nextest run --locked --workspace` (or `cargo test --locked --workspace`)

| Crate | Purpose |
| --- | --- |
| `crates/core` | Platform-independent listing, sorting, filtering, search, Pinyin, NTFS index engine |
| `crates/formats` | Office, Markdown, EXIF, PDF, encoding, and syntax highlighting parsers |
| `crates/app` | GPUI UI, native global launcher, plugin host runtime, Settings, Windows views |
| `crates/platform` | OS layer: file operations, Windows shell context menus, drives, fast Recycle Bin |
| `crates/ui` | Design system & GPUI components (themes, icons, animations, inputs, popups) |
| `crates/indexd` | Optional background Windows service reading NTFS MFT & USN Change Journal |
| `crates/plugin-api` | Shared API v1 types & subprocess transport helpers (`iris-plugin-api`) |
| `crates/remote` | Network share, SFTP, and WebDAV support |
| `crates/notes` | Changeset & changelog parser shared by What's New and `xtask` |
| `tools/xtask` | Release packaging, license generation, Minisign signing, and `app.yml` i18n tooling |

## Privacy, Credits & License

Iris sends **no telemetry**. Network connections only occur when opening your configured network/SFTP/WebDAV locations or checking GitHub Releases (hourly when enabled, or through your optional custom mirror/proxy route in **Settings → About → Updates**, strictly gated by Minisign signature verification).

**Credits**: Based on and grateful to [Arke](https://github.com/Koimsurai/Arke).

**License**: **[AGPL-3.0](LICENSE)**. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for third-party notices and crate licenses.
