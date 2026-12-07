# Plugins

Build the Windows host with `cargo build --locked -p iris-app`. The plugin host is enabled by default in Iris.
The `plugins` Cargo feature is optional. In a build that includes it, open
**Settings → Plugins** to install a plugin package, inspect its status, and manage
its settings. Select **Settings** on a plugin's row to open its own
settings window, styled by Arke using the current appearance. After installation,
review the requested permissions and decide whether to enable the plugin.
Arke offers **Restart now** or **Later** after the review when a restart is
needed. Choosing **Later** keeps the plugin enabled for the next startup.
The host checks every request against the saved approval
and returns `permission_denied` if access was not granted.

Package verification and plugin execution happen off the UI thread. Both
native and WebAssembly plugins start on demand by default. In
**Settings → Plugins → Installed plugins**, the user can enable
**Run in background** for an approved revision. This starts
that plugin with Arke and keeps it running while enabled. Package updates
and rollbacks require a fresh decision for the replacement revision.
Native plugins run in a restricted Windows AppContainer. WebAssembly
plugins run in an interpreter.

## Package

Use **Install** to select a `.zip` file. Both runtimes use
the same package format. Put `plugin.json` and the file named in its
`library` field directly at the root of the archive. Package those two
regular files using Store or Deflate without a password. The installed
list refreshes after package management operations.

Arke copies the verified manifest and entry file to
`%LOCALAPPDATA%\Arke\plugins\<id>`. IDs use lowercase ASCII letters, digits,
dots, hyphens and underscores. The entry is a single filename. Set
`runtime: "wasm"`, `architecture: "wasm32"` and a `.wasm` entry filename
for WebAssembly. Native packages use `runtime: "native"` (the legacy
default), their Windows target architecture, API version 1, and an `.exe` entry. Build
it as a single executable with its runtime linked statically where applicable.

```json
{
  "id": "org.example.launcher",
  "name": "Launcher",
  "version": "0.1.0",
  "author": "Example",
  "architecture": "x86_64",
  "runtime": "native",
  "api_version": 1,
  "library": "launcher.exe",
  "permissions": ["selection", "search", "enable_index", "open_search_settings", "file_media"],
  "commands": [
    { "id": "toggle", "label": "Open launcher", "tray": true },
    { "id": "inspect", "label": "Inspect selection", "context_menu": true, "toolbar": true }
  ],
  "settings": [
    { "id": "preview", "label": "Show preview", "type": "toggle", "default": true },
    {
      "id": "position",
      "label": "Position",
      "type": "choice",
      "default": "center",
      "choices": [
        { "value": "center", "label": "Center" },
        { "value": "top", "label": "Top" }
      ]
    },
    { "id": "prefix", "label": "Query prefix", "type": "text", "default": "" },
    { "id": "limit", "label": "Result limit", "type": "integer", "default": 40, "min": 1, "max": 1024 },
    { "id": "excluded", "label": "Excluded paths", "type": "path_list" },
    { "id": "show", "label": "Show launcher", "type": "button", "command": "toggle" }
  ]
}
```

A setting can have a `description`. Arke renders the controls in the plugin's
settings window. Selecting a matching result in Settings search opens that
window at the corresponding option. Values are saved by plugin ID and setting ID and
are passed to the plugin on initialization. Installing, updating, rolling back
and uninstalling reset package approval. Settings remain associated with the plugin ID.

### Settings presentation

Plugin and command names, setting labels and descriptions, choice labels,
group titles, and button captions accept either a string or a locale map such
as `{"en":"Search results","zh-CN":"搜索结果"}`. A locale map requires an
English entry. Arke checks the active locale, its base language, then English.

- The optional `settings_groups` array defines the order and grouping of rows.
  Each group has an `id`, an optional `title`, and a `rows` array of setting
  IDs. Unlisted settings appear afterward in their declaration order.
- Set `icon` to a built-in symbol. Supported values are `bolt`, `clock`,
  `eye_off`, `file`, `folder`, `font`, `open`, `plus`, `power`,
  `preview`, `restore`, `search`, `settings`, `sort`, `theme`,
  `view_list`, `window`, and `window_start`. The default is `settings`.
- A setting with `"visible_when": {"another_setting": true}` appears when
  all referenced settings match the listed values. Hiding a control preserves
  its saved value.
- Text and integer fields accept a localized `placeholder`. By default, text
  fields use the label and integer fields show an integer input hint.
- Text fields can define up to eight `insertions` such as
  `[{"label": "Original name", "text": "{name}"}]`. Arke renders localized
  buttons below the field. Clicking a button inserts its literal `text` at
  the caret or replaces selected text and updates the form's draft. Labels
  and insertion text are limited to 80 characters each and must fit on one line.
- Buttons accept a `caption`. Path lists accept `picker` (`any`, `file`,
  or `folder`) and a `remove_label`. A group row can be an object with
  `label`, optional `description` and `icon`, and an `actions` array with
  up to three button or single-picker path-list IDs. Arke renders these
  controls together and shows saved paths underneath.

Set `"command_form": {"command": "preview", "title": "Rename rules",
"submit": "Preview"}` to show these controls in a window opened by the
named file command. The command must be available from the file context menu
or toolbar. Forms accept toggles, choices, text
and integers, with the same groups and visibility rules as plugin settings.
For a form whose command has no file operation, Arke validates and saves the
draft on submit, then dispatches the command for the captured selection.
File commands for a form plugin receive a `form_values` object. Cancelling
discards the draft.

A form can also be attached to a command declared with
`"file_operation": "rename", "batch": true`. Arke sends `COMMAND` with
`form_values` and `rename_preview: {"window_id": ..., "revision": ...}` on
open and after valid edits. The preview event has no file-write invocation.
Reply with `rename_form_preview` and the same `window_id` and `revision`.
Supply ordered `rows` with a proposed `name` and optional `issue` of
`invalid`, `conflict`, or `unchanged`. An optional localized `message`
explains a blocked or incomplete preview. Arke displays the captured names
next to the proposals. The final button applies the names from the current,
complete preview through the host's file engine after rechecking permission
and selection. Changes to the draft invalidate the previous preview.

In **Settings → Plugins**, stop and disable the plugin, then choose **Update
from package** on its row and select the replacement ZIP. **Update from
folder** accepts the same files directly. The plugin row also contains
rollback and uninstall controls. Arke checks the package ID, runtime,
architecture and API version. It hashes the staged bytes and commits the active
and previous revision together. A failed update leaves the active revision
available. Use **Restore previous version** to select the previous verified
bytes. Arke also restores the previous revision if the updated plugin rejects
its first initialization or fails its native protocol handshake. The restored
package stays disabled until reviewed again. Restart Arke after approving a
different revision to register its commands.

`integer` accepts signed 32-bit numbers with inclusive `min` and `max`. The
default must be in that range. Press Enter or click Save to apply the value.
`path_list` stores an ordered JSON array of absolute Windows paths, selected
using the file and folder pickers. The default is an empty array. Lists
hold at most 64 unique paths, each at most 4096 UTF-8 bytes. Neither type is
recognized by host builds before their introduction.

### Permissions in Settings

The enable dialog lists all declared permissions supported by the runtime.
Confirming enables the plugin and grants them in one step. Cancel leaves
the existing settings intact. Arke ties approval to the SHA-256 identity
of the manifest and entry bytes. A different package needs a new review.
Existing approvals retain their grants until the user reviews them again.
Plugin settings and approvals stay in the local profile and are excluded
from Arke's portable settings backups.
Disabling a plugin blocks new host requests and releases its attached views.
The host checks access again before delivering search and media results,
and invalidates queued WebAssembly events from the prior grant. Disabling
does not undo completed operations.

| Manifest permission | Host access |
| --- | --- |
| `selection` | File context menu commands and their directory and selection paths. |
| `search` | Query indexed file paths and metadata with `search` and `cancel_search`. |
| `enable_index` | Persistently turn on global search indexing with `index_enable`. |
| `open_search_settings` | Open the host's Search settings. |
| `file_media` | Request file icons and thumbnails. Available to native executables. |
| `workspace_state` | Read or subscribe to the active window, tab and folder. Selection also requires `selection`. |
| `file_rename` | Rename user-selected files after a menu or toolbar invocation. |
| `file_copy` | Copy user-selected files to the other pane after an invocation. |
| `file_move` | Move user-selected files to the other pane after an invocation. |
| `file_read` | Read bytes from files explicitly selected for a transform command. |
| `file_export` | Create new files in the folder the user picks for that transform. |
| `show_confirmation` | Show an Arke confirmation dialog after a user invokes a plugin command. |
| `prompt_text` | Ask for single-line text in an Arke dialog after a user invokes a plugin command. |
| `show_notification` | Display a brief in-app notification without taking focus. |
| `plugin_views` | Open and update the plugin's sidebar panels and workspace tabs. |
| `index_picker` | Open an Arke popup for the user to find and choose indexed files or folders. |
| `global_shortcut` | Register a user-editable global shortcut for a manifest command. |
| `search_popup` | Open a search popup and receive its input and selection events. |
| `application_catalog` | List installed Windows applications and their launch identifiers. |
| `open_target` | Let the user open or reveal a file or application selected in a popup. |
| `desktop_actions` | Offer supported Windows tools and system actions for the user to select. |

### Native executable protocol

Use `iris_plugin_api::process`. The executable reads host frames on stdin
and writes plugin frames on stdout. Each frame starts with a little-endian
u32 length for the following tag byte and payload. Host frames are capped
at 1 MiB. Child JSON requests are capped at 64 KiB.

| Direction | Tag | Payload |
| --- | ---: | --- |
| Arke to plugin | 1 | HELLO, a little-endian u32 protocol version |
| Plugin to Arke | 1 | READY, the same version |
| Arke to plugin | 2 | EVENT, a little-endian u32 event ID and payload |
| Plugin to Arke | 2 | REQUEST, a UTF-8 JSON request |
| Arke to plugin | 3 | REQUEST_STATUS, a little-endian i32 enqueue status |
| Plugin to Arke | 3 | DONE, a little-endian i32 event completion status |

After HELLO/READY, Arke sends INIT with `request_id_base`. Use the base plus
a unique positive 32-bit counter for each request. The host sends one event
at a time. While handling that event, send each REQUEST and read its
REQUEST_STATUS before continuing. Finish the event with DONE and status
zero. Results arrive in later events. Stdout is reserved for the protocol.

Arke gives the handshake and each event five seconds. A native event can
submit up to 16 requests. Arke limits each
process to 128 MiB of committed memory, 20 percent CPU and one process per
job. It admits up to four plugin processes at a time. In on-demand mode
it sends SHUTDOWN after 30 seconds of inactivity. Disabling a plugin or
closing Arke ends its job. Host requests and asynchronous replies are tied
to the session that issued them.

### WebAssembly ABI

An on-demand WebAssembly instance shuts down after 30 seconds without
events, unless an open popup or file transform still needs it. Save
settings or persistent state through the host before an idle shutdown.

Use a binary Wasm module with one exported 32-bit linear memory `memory`
and the following exports. The host writes the event bytes into the
allocation, calls the event, then frees the allocation. The event values,
JSON and status codes match the native protocol.

```text
arke_plugin_alloc_v1(len: i32) -> i32
arke_plugin_event_v1(event: i32, ptr: i32, len: i32) -> i32
arke_plugin_free_v1(ptr: i32, len: i32)
```

The optional `arke.request(ptr: i32, len: i32) -> i32` import accepts the
same UTF-8 JSON as the native host. A module can call it up to eight times
while handling `INIT`, `COMMAND` or `SETTINGS_CHANGED`. Handle replies in a
later event. An affirmative `show_confirmation` or a submitted `prompt_text`
reply allows one follow-up request from its callback, subject to the usual
grants and invocation limits.
Worker replies in an active transform allow one follow-up within the
transform API.
The entry file is capped at 1 MiB and linear memory at 8 MiB.
The interpreter meters each callback, including its allocation and cleanup.

| Event | Payload |
| --- | --- |
| `INIT` | Object with `id`, `settings`, and `preferences`. Native sessions also receive `request_id_base`. Return `OK` on success. |
| `COMMAND` | Object with `id`, the command ID declared in the manifest. File commands also include `source` and `context`. Commands that offer rename, copy or move add `file_operation`, and transform commands add `file_transform`. A confirmation, text-prompt, or view grant adds a one-use `ui_invocation`. |
| `SETTINGS_CHANGED` | Object with the changed option's `id` and its new `value`. |
| `RESPONSE` | Object with the caller's request `id` and either `result` or `error`. |
| `SHUTDOWN` | JSON null. Release native windows and hotkeys, finish callbacks, and stop plugin work. This can follow a failed initialization. |
| `MEDIA_RESPONSE` | Binary bitmap. The layout is described below. |
| `WORKSPACE_CHANGED` | The current workspace snapshot, in the same form as the `workspace_state` result. |
| `POPUP_EVENT` | Query, pagination, activation, menu action, index status change or closure of a popup. |

ABI v1 can gain new request names and event types. Send `capabilities` to check
for optional requests before using them. Older ABI v1 hosts return `INVALID`
when this request is submitted and support the original requests (`ui_dispatch`,
`preferences`, `index_status`, `search`, and `cancel_search`).

Send UTF-8 JSON through the runtime request channel. Use unique unsigned request IDs
for the lifetime of the plugin instance. `OK` means the host copied and
enqueued the request. `INVALID` means malformed input or unavailable host.
`BUSY` means the host could not reserve queue or reply capacity. There are
eight pending requests per plugin and 64 host-wide. Up to 16 accepted
requests per plugin and 64 host-wide may wait for their final replies.
Each reply is bound to its original runtime session. If a reply exceeds
the frame limit or there is insufficient byte capacity, the host returns
`response_too_large` or `response_busy` using the reserved slot. For a write,
query the operation receipt before retrying. Closing a session discards
its outstanding replies.
One extra slot per plugin and eight across the host are available to cancel searches,
close previews or views, and unsubscribe from workspace updates. The host preserves
order within a plugin. When a cleanup request reaches the front of a plugin's queue,
it can go ahead of ordinary requests from other plugins, alternating with regular
dispatch. The host yields during sustained work.

Set `replace_pending: true` on consecutive searches or updates to the same
view when only the latest pending request matters. Both requests must opt in.
The superseded request receives `error: "superseded"` with its original ID.
These replies still count toward the queue limits. Other requests keep their
order, and work that has already started follows the usual cancellation rules.

| Operation | Request fields beyond `id` and `op` | Result |
| --- | --- | --- |
| `capabilities` | | Object with available `operations` for the runtime, `granted_operations` for this plugin, and `request_options`. File operations still check the current invocation and its specific grant. |
| `ui_dispatch` | | `null`. The plugin can use the reply as an acknowledgement. |
| `preferences` | | Object with `dark`, `language`, `font`, `ui_scale`, `open_folders_in_iris`, and `appearance`. Existing plugins may also read the `open_folders_in_arke` alias. |
| `index_status` | | Object with `status`, one of `disabled`, `building`, or `ready`. |
| `index_enable` | | Object with `accepted: true`. Enables Arke's global index persistently. Request this in response to the user's action and use `index_status` to check readiness. |
| `open_search_settings` | | Object with `opened: true`. Selects **Settings → Search** in Arke, opening a workspace window if needed. |
| `search` | `query`, `limit` from 1 to 1024, optional `similar` (default false), and `use_history` (default true) | When ready, object with `status`, `exact`, `similar`, and `may_have_more`. When indexing is disabled or building, returns that status. |
| `cancel_search` | `request_id` | Object with `cancelled`. A cancelled search emits no response. |
| `media` | `kind` (`icon` or `thumbnail`), `target`, `size` (1 to 256 physical pixels) | Success is a `MEDIA_RESPONSE` event. Failures use the usual JSON `RESPONSE` event. |
| `workspace_state` | | The current workspace snapshot. |
| `workspace_subscribe` | | The initial workspace snapshot, followed by `WORKSPACE_CHANGED` events when it changes. |
| `workspace_unsubscribe` | | Object with `unsubscribed`, true if a subscription was active. |
| `file_operation` | `invocation`, optional `operation_id`, `new_name` for single rename or `new_names` for batch rename | A reply with `operation_id`, `status`, `undo_available`, and `items` for opt-in batch commands. |
| `file_operation_status` | `operation_id` from a file command | The current phase or retained receipt for an authorized operation. |
| `file_transform_begin` | `invocation` from `COMMAND.file_transform` | Let the user pick an output folder and open the captured inputs. Returns a `session` and input names and sizes. |
| `file_transform` | `session`, `action` and action-specific fields | Work with bounded input chunks and one staged output. |
| `file_transform_close` | `session` | Close a transform and discard any uncommitted output. |
| `show_confirmation` | `invocation`, `title`, `body`, optional `confirm_label` and `danger` | Object with `confirmed`, sent after the dialog closes. |
| `prompt_text` | `invocation`, `title`, `body`, optional `confirm_label`, `initial_value`, `placeholder`, `max_length` | Object with `text`, a string on submit or null on cancel. |
| `rename_form_preview` | `window_id`, `revision`, `rows`, optional `message` | Object with `accepted: true` for the current, open rename form. |
| `show_notification` | `message` | Object with `accepted: true` after the host places the notice in a workspace window. |
| `open_view` | `invocation`, `placement` (`sidebar` or `tab`), `title`, `rows` | Object with `window_id` and `view_id`. |
| `update_view` | `window_id`, `view_id`, `title`, `rows` | Object with `updated: true`. |
| `close_view` | `window_id`, `view_id` | Object with `closed: true`. |
| `open_index_picker` | `invocation`, `limit` from 1 to 40, optional `similar`, `excluded_files_setting`, `excluded_folders_setting` | Object with `opened`. A second invocation from the same plugin closes the popup. |
| `open_popup` | `invocation`, `options`, optional `toggle` | Object with `opened` and a `view_id` when open. |
| `update_popup` | `view_id`, `revision`, `rows`, optional `append`, `has_more`, and `status` | Object with `accepted`. Replaces or appends a page of up to 64 rows. |
| `close_popup` | `view_id` | Object with `accepted`. |
| `applications` | | Object with `applications`, each with `id`, `label` and nullable `path`. |
| `displays` | | Object with `displays`, each with `id`, `name`, `number`, `width` and `height`. |
| `get_state` | | Plugin-owned JSON object or null. |
| `set_state` | `state`, a JSON object of up to 48 KiB or null to clear | Object with `saved`. |

### Appearance preferences

The preference snapshot is included in `INIT.preferences` and returned by the
`preferences` request. Query it again before drawing a plugin-owned window to
pick up any changes since initialization. A plugin can use its own styling or
follow the snapshot. Arke-rendered settings and views follow Arke's appearance
automatically.

- `dark` is the resolved light or dark mode
- `appearance.theme` is the selected mode: `system`, `light` or `dark`
- `appearance.material` is the selected backdrop: `solid`, `mica`, `mica_alt` or `acrylic`
- `appearance.effective_material` is the backdrop available to Arke under the current Windows and process settings, with `solid` as the fallback
- `appearance.accent` is the resolved accent as `#rrggbb`
- `appearance.density` is `compact`, `standard` or `comfortable`

On older hosts where `appearance` is absent, plugins can use a solid backdrop
and the existing `dark` preference.

### Indexed file picker

Declare `index_picker` and pass the `ui_invocation` from a user-triggered
command. The picker can open from the tray without a workspace window.
Arke renders the popup, queries its existing index and handles the selected
file or folder. The plugin receives only the open or closed state. It can
reference its own saved `path_list` settings for file and folder exclusions.
Arke applies those exclusions to a bounded set of ranked candidates.

Enter or click opens a result. Shift+Enter locates it in its containing folder.
Arke uses the user's folder-opening preference when navigating or revealing.
The popup can stay open while an on-demand native process exits. Disabling the
plugin closes its popup. When the index is disabled, the optional
`open_search_settings` permission makes a Search settings button available.

### Search popups and global shortcuts

Declare `search_popup` and pass the `ui_invocation` from a user-triggered
command. Define the title, placeholder, placement, visible rows and other
appearance options in `options`. Set `follow_material: false` for a solid
backdrop. Set `selection_only: true` to report selection to the plugin.

Arke sends `POPUP_EVENT` with `kind`, `view_id`, `revision`, `query`, and an
optional `row` ID. The plugin supplies the rows in its chosen order. Use
revision zero for initial rows and use the revision from later `query`
events. Append pages in response to `more`. Handle `index_changed` to refresh
index-backed results. Use `closed` to discard state for that popup. An
on-demand native process stays alive while its popup is open. Arke closes
the popup when that process exits or access is revoked.

Each row has a unique unsigned 32-bit ID within the query, label, detail,
optional file metadata and a typed target. See the [wire types](../crates/plugin-api/src/popup.rs)
for the JSON fields. Targets include callbacks, files, catalogued applications
and allowlisted Windows actions. Menu items use plugin-defined IDs. Arke
checks the applicable grants and opens targets after user interaction with
a visible row. Power and session-ending actions require a confirmation using
the host's own action label. The `file_media` grant enables previews.

Declare `global_shortcut: { "command": "toggle", "setting": "shortcut" }`
to route a configurable global shortcut to a manifest command. That setting
has `type: "shortcut"` and a default chord or an empty string for disabled.
An optional `enabled_setting` names a toggle that controls registration.
Arke sends `source: "hotkey"` and a `ui_invocation`. A `display` setting offers
the current display, the primary display and connected displays.

The [launcher package](../examples/launcher/README.md) uses these interfaces
to own its search, history, settings and result ordering.

### Arke confirmation dialogs

Declare `show_confirmation` in `permissions` and grant it in **Settings →
Plugins**. When the user invokes an approved plugin's toolbar, context menu,
tray or settings-button command, the host adds a `ui_invocation` to
`COMMAND`. Pass that value as `invocation` within 10 seconds. It can be used
once and belongs to the plugin and the workspace window associated with
the command. A newer command replaces the previous unused invocation.

```json
{
  "id": 12,
  "op": "show_confirmation",
  "invocation": 42,
  "title": "Apply changes?",
  "body": "Apply the selected naming rule to this item.",
  "confirm_label": "Apply"
}
```

The host uses its theme, UI scale, the plugin ID, and a localized Cancel
button. Cancel starts with focus. The title, body and custom button label are
plain text with limits of 80, 1024 and 32 Unicode characters respectively.
Only the body allows line breaks. The default confirm label is localized,
and the optional `danger` flag uses the host's destructive button style.

The result is `{ "confirmed": true }` when the user confirms. Cancel, Escape,
clicking outside, or closing the window returns `{ "confirmed": false }`.
Permission revocation removes the dialog and discards any pending response.
The dialog only returns the user's choice. It grants no additional file
access or other permissions.

An unavailable workspace returns `window_unavailable`, including a tray
command when only the tray is running. An already open dialog can return
`dialog_busy`. Other errors are `invalid_ui_invocation`,
`invalid_confirmation` and `permission_denied`.

### Text prompts and in-app notifications

`prompt_text` uses the same `ui_invocation`, workspace and cancellation rules
as `show_confirmation`. It has its own permission. One command can present
one dialog. The prompt uses Arke's single-line text editor, with the initial
value selected. It supports standard editing and input methods. The default
limit is 256 Unicode characters, configurable from 1 to 1024. The optional
placeholder accepts up to 80 characters. Arke allows submission of an empty
string, preserves whitespace in submitted text, and sends no editing events
or cancelled input to the plugin. Invalid prompt content returns
`invalid_text_prompt`; invalid user input keeps the dialog open for correction.
This is a plain-text field for values such as names, labels and filters.

```json
{ "id": 13, "op": "prompt_text", "invocation": 42, "title": "Name the filter", "body": "Choose a label for this filter.", "initial_value": "Reports", "max_length": 40 }
```

`show_notification` requires its own saved grant. Arke places a plain-text
message of up to 180 characters in the last-used workspace, labels it with
the plugin ID, and closes it after five seconds. The user can also close it.
The notification leaves focus where it is and works without a dialog
invocation. There is one active plugin notice per workspace and a ten-second
cooldown per plugin. Extra requests return `notification_busy` or
`notification_rate_limited`. Invalid text returns `invalid_notification`.
Closing the window or revoking the permission removes the notice. A request
with no open workspace returns `window_unavailable`.

### Sidebar panels and workspace tabs

After the user grants `plugin_views`, call `open_view` with the one-use
`ui_invocation` from a command. Use the returned pair of IDs to replace a
view's content or close it. A plugin can update or close only views it
created. A revoked grant closes its views. Views live for the workspace
session. Arke does not restore plugin tabs from a saved session.

```json
{
  "id": 14,
  "op": "open_view",
  "invocation": 43,
  "placement": "sidebar",
  "title": "Inspector",
  "rows": [
    { "kind": "text", "text": "Report is ready." },
    { "kind": "button", "label": "Refresh", "command": "refresh" }
  ]
}
```

Arke renders plain-text rows and command buttons in its own theme. Each
button names a command in the plugin manifest. Clicking it emits
`COMMAND` with `source: "view"`, `window_id` and `view_id`. A sidebar
panel is visible in the full sidebar and the expanded hover drawer.
The host displays up to four panels and four plugin tabs per workspace.
A view accepts up to 40 rows, with a title of up to 80 characters,
text rows up to 600 characters and button labels up to 48 characters.

Open errors include `invalid_ui_invocation`, `window_unavailable`,
`dialog_busy`, `view_limit`, `invalid_plugin_view` and
`unknown_view_command`. Updating or closing an unknown view in a live
window returns `view_not_found`. Users can close panels or tabs directly.

### Context menu and toolbar commands

Declare `context_menu: true` for the file context menu or `toolbar: true`
for the pane toolbar. Arke groups commands under **Plugins** with their
plugin names. Each manifest can contribute up to 32 distinct file commands;
each menu displays up to 128 commands. A saved `selection` grant is required.

An explicit invocation sends the owning plugin a `COMMAND` event with
`source: "context_menu"` or `source: "toolbar"`. The `context` contains:

- `window_id`, the opaque ID of the owner window in this Arke session.
- `directory`, the pane's directory, or `null` for search results.
- `selection`, an ordered array of objects with string `path` and boolean
  `directory` fields. The folder background has an empty selection.

The snapshot is captured for the opened menu. Browsing, opening the menu
and highlighting rows leave the plugin idle. Arke rechecks enablement on
invocation. This surface supports absolute Windows paths, including UNC
shares. It is hidden for virtual targets, paths that cannot be represented
without loss in JSON, selections over 256 items or paths totaling over
256 KiB of UTF-8. The event contains paths and types only.

### Workspace state

Enable the plugin's `workspace_state` permission to read the active tab
and pane of Arke's last-used open workspace window. Requests and events use
the same shape:

```json
{
  "workspace": {
    "window_id": 31,
    "active_tab": 0,
    "tab_count": 2,
    "active_pane": 1,
    "location": { "kind": "folder", "path": "C:\\Work" },
    "selection": ["C:\\Work\\notes.txt"],
    "selection_truncated": false
  }
}
```

Indices are zero-based. `workspace` is null when no eligible window has
published its state. Location kinds are `folder`, `search`, `remote`,
`home`, `recycle_bin` and `other`. The path is null for locations without
an exposed Windows path, including remote URLs and whole-PC search. The
host excludes window handles and search text. Selection fields require
the separate `selection` grant and omit unsupported paths. They are
limited to 256 paths and 64 KiB of UTF-8 path text.

Each plugin can keep one subscription. Arke coalesces changes over 50 ms
and delivers the latest snapshot when the payload changes, without polling.
Wasm delivery uses the bounded event queue. Use `workspace_state` to read
the latest snapshot on demand. Disabling the plugin or revoking workspace
access removes the subscription. A selection grant change updates the
fields in subsequent snapshots.

### Host-managed file operations

Declare a file command with `file_operation: "rename"`, `"copy"` or `"move"`
and request `selection` plus the corresponding `file_rename`, `file_copy`
or `file_move` permission. The user manages each grant in Plugin settings.
Arke labels the menu row with the operation.

```json
{
  "permissions": ["selection", "file_rename"],
  "commands": [
    { "id": "normalize", "label": "Normalize filename", "toolbar": true, "file_operation": "rename" }
  ]
}
```

When invoked for a single regular file directly in a listed drive folder,
Arke adds `file_operation: { "invocation": ..., "operation_id": ..., "kind": ..., "destination": ... }`
to `COMMAND`. Rename takes a single Windows filename and has a null
destination. Copy and move use the other pane's currently open drive
folder. Invoke `file_operation` with the supplied invocation ID within
10 seconds. The invocation authorizes one write for that plugin and is
replaced by a new file-operation invocation for the same plugin. Once an
operation is accepted, resubmitting it returns its status. Keep the
`operation_id` if you need to query the same receipt after Arke restarts.
The host rechecks the saved grants and the selected file and destination.
This interface requires Arke to run with a verified non-elevated process
token.

```json
{ "id": 1, "op": "file_operation", "invocation": 42, "new_name": "notes.txt" }
```

Copy and move omit `new_name`. Request errors include
`invalid_file_invocation` (expired, consumed or missing scope),
`permission_denied`, `file_context_changed` and `invalid_file_operation`.

Set `batch: true` alongside `file_operation` in the manifest to support
1–32 selected regular files in the same displayed drive folder.
The command includes `file_operation.batch: true`. Batch rename uses
`new_names`, an array ordered like `context.selection`. Each element is
one new Windows filename. The host rejects duplicate destinations and
targets that are another selected source. Copy and move apply to the
entire captured selection and share the other pane as their destination.
The original single-file command and `new_name` still work.

```json
{ "id": 2, "op": "file_operation", "invocation": 51, "new_names": ["January.txt", "February.txt"] }
```

Batch results carry `items` in selection order. Each item contains
`source`, `status` and `destination`. The destination is the actual
path when Windows reports one, including when the copy engine picks
another name during conflict handling. Item status is `done`, `failed`,
`skipped`, `cancelled`, `not_processed` if the dialog was cancelled
before starting the job, or `not_reported`
when the engine provided no final item outcome. Unknown destinations are
null. The job's aggregate status and undo availability are still returned.

Arke runs the job through its existing file-operation backend, including
conflict dialogs, applicable progress and undo, and the file-extension
warning. The reply reports `done`, `cancelled`, `failed` or
`no_recorded_change` and whether undo was recorded. A skipped conflict
can yield `no_recorded_change`. Arke records the write intent before
the file worker runs and saves the result before sending completion. The
receipt is scoped to the approved package and file permission. At most
one write per plugin and two across the host can be active.

Status queries can return `awaiting_commit`, `committing`, `published` or
`needs_reconciliation`. When a staged copy was interrupted around
publication, its recorded file ID is checked at the temporary and
destination paths. The query reports individual item states and uses
`published` when each intended copy can be identified at its destination.
Unresolved writes are retained and never retried automatically.
The journal retains up to 512 receipts. It persists publication verified
by file identity and may reclaim verified receipts even when no plugin
queries them. For ambiguous operations, **Settings → Plugins → File
operations to review** lets the user locate the receipt and mark it
reviewed after checking the files. This records `reviewed` without
modifying the source or destination. Live writers hold an exclusive
receipt claim until they finish. `file_journal_unavailable` or a `journal_unavailable`
result means Arke could not establish the required journal state.

Ordinary local files copied to free destinations, including names chosen
with Keep both, are staged, flushed, and published with a same-volume
rename that refuses to overwrite a newly occupied destination.
Replacement and move requests continue through Arke's file engine with
its item-level results and undo support.

### File transforms

Both native and Wasm plugins can read selected files by chunks, convert the
data with their own code, and export the results. For example, a plugin can
decode a PNG, encode WebP, and publish the new file using Arke's write
journal. Declare a file command and request these permissions in the
plugin manifest:

```json
{
  "permissions": ["selection", "file_read", "file_export"],
  "commands": [
    { "id": "convert", "label": "Convert to WebP", "context_menu": true,
      "file_operation": "transform", "batch": true }
  ]
}
```

Use the one-use `file_transform.invocation` within ten seconds. Arke shows
a folder picker and rechecks the original selection. The returned
`sources` array lists the pinned files in selection order with `name`
and `size` in bytes. The plugin addresses each file by its zero-based
index. The chosen folder stays fixed for the session.
Cancelling the folder picker returns `status: "cancelled"`.

```json
{ "id": 1, "op": "file_transform_begin", "invocation": 42 }
```

Send one request at a time and wait for each reply. All actions below use
`op: "file_transform"`, the returned `session` and a request `id`.

| Action | Additional fields | Reply result |
| --- | --- | --- |
| `read` | `source`, `offset`, `length` (bytes) | `hex` data, the next `offset` and `eof`. |
| `output` | `source`, `name` (one filename) | An `operation_id` for the new staged output. Use the selected file most closely associated with the output. |
| `write` | `operation_id`, `offset`, `hex` | The next `offset`. Writes append at the current offset. |
| `commit` | `operation_id`, expected final `size` in bytes | `operation_id`, `status`, and on settled results the `destination` and `size`. |
| `discard` | `operation_id` | Releases the staged output and its bytes. |

Arke validates the output length, flushes the staged file and records
its file identity before atomic publication on the selected volume.
A successful commit returns `done`. An occupied destination returns
`destination_exists` and preserves the existing file. Use another leaf
name for a new output. After a lost reply, query the `operation_id` with
`file_operation_status`. A session may publish several files, with a
separate receipt for each file.

The initial defaults are 32 selected local regular files, one staged
output at a time, 32 outputs, and a cumulative 64 MiB each for reads
and writes per session. Chunks carry up to 24 KiB of decoded data
(`MAX_TRANSFORM_CHUNK` in the SDK). Wasm converters may use smaller
chunks to stay within the callback fuel budget. At most one plugin write
or transform per plugin and two across the host can be active. A
transform closes after 30 seconds between commands, after ten minutes
of worker time, or when the owning window closes or permission is revoked.
Closing discards the staged output and leaves published outputs available.
Native runtime limits and Wasm memory and execution limits still apply.

### Indexed search

Each hit has `path`, `directory`, `size` in bytes, and
`modified_unix_seconds` (null if unknown). A search replaces the plugin's
previous pending search. Arke uses its current local and configured network
indexes and the same matching behavior as the Explorer search. `similar` is
null when fuzzy matching did not run. A larger limit re-runs the query to get
more candidates. A serialized result is limited to 256 KiB and sets
`may_have_more` if the limit is reached. Search has a two-second deadline.

### Icons and thumbnails

A media target is an absolute file path (`{"kind":"path","path":"C:\\Work\\cover.png"}`)
or a Windows Shell item (`{"kind":"shell","name":"shell:RecycleBinFolder"}`).
Shell items support icons. Path thumbnails include supported images, PDFs and
videos. Path requests honor Arke's network-thumbnail setting and skip cloud
placeholders. Icons are capped at 64 pixels on the longest side. Thumbnails
use Arke's existing size buckets and can be larger than the requested size.
Media requests and embedded preview reads time out after three seconds.
An automatic preview declines whole-file content larger than 64 MiB.
Text previews and seek-based video and audio previews use their own readers.
Queued search, media and nonempty preview selections expire after
250 milliseconds with `deadline_exceeded`. Video and PDF thumbnail
requests that need a decoder use an individually bounded helper process.

A `MEDIA_RESPONSE` begins with a 16-byte little-endian header: the request ID
(`u64`), width (`u32`), and height (`u32`). The rest is tightly packed BGRA8,
straight alpha, top row first. The `iris-plugin-api` crate provides
`MediaResponse::decode`. The bitmap is borrowed for the length of the callback.

Arke reuses its decoded cache when available and its compressed thumbnail cache
for supported files. Keep track of visible items in the plugin and request
media as needed. At most three requests per plugin and four total can be in
flight. An excess request returns `media_busy` and may be retried after an
outstanding result. Other errors include `invalid_media`, `media_unavailable`,
`media_policy`, `media_placeholder`, and `media_unsupported`.

### Preview scope

Native plugins can request file icons and thumbnails. Search popups can use
the host's read-only preview for the selected file. Host-rendered previews
follow the network-thumbnail policy and leave cloud placeholders untouched.
The existing [Integration API](integration.md) also documents opening and
revealing files for external programs.

## Host acceptance checks

- Build and check the default target and the `plugins` target.
- With plugin loading off, start Arke with a test profile and check that it
  does not create or scan the plugin installation directory.
- Install, enable, and restart with a compatible executable. Close the last main
  window, invoke the plugin's tray command, and verify its callback.
- Change a plugin option in Arke Settings and verify the change reaches the
  plugin and persists over a restart.
- Launch a native fixture in a sandbox and check its handshake, request
  replies, idle exit, crash handling and event timeout.
- Compare tray-only CPU, private working set, and thread count against the
  same upstream commit using the same build profile. Measure a loaded
  plugin separately from an empty host.

To run the opt-in Windows boundary test, use an x64 Visual Studio developer
shell from the workspace root. Build the fixture under `target` and run
the test with a standard Windows account.

```powershell
New-Item -ItemType Directory -Force target | Out-Null
cl /nologo /O2 /MT crates\app\tests\fixtures\native_plugin.c /Fotarget\native-plugin.obj /Fetarget\native-plugin.exe /link advapi32.lib ws2_32.lib
$env:ARKE_PLUGIN_SANDBOX_FIXTURE = (Resolve-Path target\native-plugin.exe).Path
$env:ARKE_PLUGIN_OUTSIDE = "parent-environment-probe"
cargo nextest run -p iris-app --features plugins --run-ignored ignored-only -E "test(native_process_isolated_handshake_idle_crash_and_timeout)"
```

## Development plan

1. File commands are available in the context menu and toolbar. The
   workspace reader and opt-in events cover active windows, tabs,
   locations and permitted selections. Add theme, language, scale and
   index status events when a plugin needs them.
2. Rename, copy and move support regular files with separate saved grants,
   explicit invocation, and opt-in batch outcomes. Define authorization
   for broader destinations when a plugin needs them.
3. Search popups and shortcut recording are available to plugins. The
   separately packaged launcher owns its results, ranking and settings.
   Evaluate cursor support and candidate-side filters with large indexes.
4. Declarative sidebar panels and tabs support text and command buttons.
   Design additional controls and preview providers with a working
   third-party consumer. Consider virtual directory providers once a plugin needs to
   enumerate and read data that the existing file system cannot represent.
5. Plan package updates independently of distribution. Check package and
   host compatibility, stage replacement until the plugin is stopped, and
   retain a version for rollback. Store integration is deferred.

Keep each feature in a separate increment. Prefer existing host services
and versioned interfaces. Test both feature configurations and verify
that unsupported manifest versions are rejected.

### Scheduling and native process isolation

- The shared request dispatcher waits for work when idle. During a burst it
  yields after eight requests or 2 ms of accumulated handler time, whichever
  comes first. It checks this budget between requests.
- Cancellation and close calls have reserved capacity and priority across
  plugins. Search and view updates support opting in to pending replacement.
- The native runtime starts on demand in a supervised Windows AppContainer.
  The per-plugin residency option keeps a process running. Arke owns
  package verification, request approvals and declarative UI.
- Share hotkeys, popup rendering, and file previews across plugins through
  host interfaces. Measure cold activation, tray-only resource use and
  responsiveness in release builds.

### Resource budgets and remaining work

Charge both guest work and work the host performs on the guest's behalf.
Take capacity before starting a request and release it after the worker has
actually stopped and its temporary resources have been reclaimed. Use
separate budgets for foreground commands and background work. Keep reserved
capacity for close, cancel and shutdown.

| Resource | Initial defaults to validate |
| --- | --- |
| Native guest | One process per session, four running guests and 128 MiB of committed memory per guest. A shared Windows Job limits native guests and isolated thumbnail helpers to 40% of available CPU, with each child Job limited to half of that quota. |
| Wasm guest | 8 MiB of linear memory per instance with a 32 MiB shared admission budget that reserves the maximum per instance. Interpreter and module overhead still need separate measurement. |
| Requests and replies | Eight pending requests per plugin and 64 total, with a cleanup reserve. Each message direction has a 4 MiB per-plugin and 16 MiB total queued-payload budget. Search replies are serialized on a worker and limited to 256 KiB. |
| Host file and media work | One isolated thumbnail helper and one file write per plugin, two total in each pool, and 128 MiB of committed memory per isolated helper. A common byte budget for incremental readers and temporary space, and transfer throttling, remain open. |

Validate the defaults on release builds and under the Windows launch
environments Arke supports. CPU rates in nested jobs are relative to their
parent. Arke's UI process stays outside the plugin and helper jobs.

### Timeout and cancellation contract

Requests remain associated with their originating plugin session and view
through the existing routing. Search and media use queue timestamps for
their deadlines. Open host prompts, pickers, popups and active file work
hold a scoped lease that suspends the idle timeout until they finish.
Embedded previews are cancelled when the selection or
window changes. A native callback has an independent five-second deadline.
Staged copies request cooperative cancellation after 30 seconds without
progress. Extending that deadline to transfers through the Windows shell
engine remains open.

- Expiry while queued removes the request before it runs.
- Expiry or window closure discards late results from an abandoned read.
  A synchronous worker holds its permit until it actually exits.
- An unresponsive video or PDF thumbnail helper is terminated through its
  own Job. It runs one request at a time. Further decoder isolation and
  a common cooperative cancellation grace period remain open.
- An unresponsive native protocol callback ends that plugin session only.
  Invalidate its pending events and UI invocations, and settle its host
  requests using the operation-specific cancellation rules.
- A write in its commit phase is reconciled by the host. A deadline may
  stop the caller from waiting for the reply while the host records the
  actual outcome.

### Additional file commit work

Extend staging and file-identity recovery to replacement and cross-volume
moves. For a replacement, bind the conflict decision to the verified
destination before publication. For a cross-volume move, establish the
destination's commit before removing the source. If source removal fails,
record the partial outcome. Exercise interruption at each commit phase.

### Verified native image cache

On first activation of an approved package revision, publish a verified
execution image keyed by the digest of its manifest and executable.
Subsequent activations launch the cached image directly. The installed
package and guarded cache files are verified before launch. Verification
and staging run under a bounded set of digest-based locks. Only staging
directory registration, eviction and publication take the global catalog
lock. A warm launch avoids that lock.

Each launch gets its own AppContainer, inner Job and working directory.
The sandbox gets a per-launch read and execute grant on the image, which
is revoked on process exit. Guards pin active images during use. The
cache evicts idle images by least recent use within 1 GiB and 128 entries.
An invalid cache entry is rebuilt from the approved package.

### Porting the host

Use `iris_plugin_api::request` for typed request and response envelopes,
operation names, permission metadata, and error codes. The host uses
the same types for dispatch and capability discovery. Windows CI checks
the default workspace build and the optional plugin host separately.
The Explorer transfer callback connects the regular file engine to the
plugin journal inside the plugin module.

Reuse the admission and
deadline policy under `plugins/limits.rs`, the receipt and staging
adapter under `plugins/file_operations`, and the revision cache under
`plugins/package/runtime_image.rs`. Windows handle pinning, per-session
ACLs, Jobs and single-file publication belong to
`crates/platform/src/windows/plugins`. The transform session under
`plugins/file_operations/transform` owns scoping, quotas and receipts.
Its platform adapter owns input handles and staged publication. On
another Arke version, connect
the host to that version's Explorer prompts and worker hooks, search and
preview services, and settings and tray entry points. The base application
can be built with the plugin feature disabled.

Acceptance checks include deadline expiry at each phase, one helper
failing while another plugin keeps working, interruption on both sides
of a file commit, and repeat launch of the same approved package without
another executable copy. Repeat use after an update, rollback and a
cancelled launch, and measure cold activation and idle resource use with
release builds on the same machine.

## Security assessment

- **WebAssembly isolation.** Guest code runs as interpreted instructions
  in separate linear memory, with execution, allocation and request limits.
  It sees only explicitly linked host services. The interpreter, host
  parser and host operations remain part of the trusted code. This is
  language isolation within the Arke process. OS process isolation can be
  added to further contain runtime defects.
- **Native isolation.** Arke starts a no-capability Windows AppContainer
  with a verified private image, a minimal environment containing Windows
  and sandbox directory paths, and an explicit list of standard I/O
  handles. It attaches a kill-on-close job
  before resuming the executable. Windows controls access to the system
  resources available to AppContainers. Arke controls access to host
  services through the package approval and permission checks.
- **Loading safeguards.** Package selection rejects reparse points on the
  package folder, manifest and executable. Native launch requires a
  verified non-elevated Arke process. It fails closed if confinement cannot
  be set up.
- **Package identity.** The SHA-256 digest identifies the exact approved
  manifest and entry bytes. Publisher verification is a distribution concern.
- **Workspace and file context.** Static file commands send bounded
  selection snapshots on invocation. Ongoing selection updates require a
  separate workspace grant and a subscription. File mutations require an
  operation-specific saved grant and a single-use invocation tied to the
  selected files and the other pane for transfers. Paths come from Arke's
  panes, and file commands keep the usual Windows filesystem semantics.
- **Availability.** Host request and native event queues are bounded.
  Native protocol timeouts end stalled processes. WebAssembly callbacks
  have interpreter resource budgets.
