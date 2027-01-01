# Plugin interface v1

Plugins are trusted native Windows x64 DLLs. They execute with the launcher's
permissions, can access user files and the network, and can crash the launcher.
Install plugins only from sources you trust. A plugin is loaded automatically
at startup from `%APPDATA%\AnthemModLoader\plugins\<folder>\plugin.dll`, unless
that folder is disabled in the launcher. Disabled plugins are loaded when
Settings > Plugins is opened, solely to display their settings; this still
executes native code with the launcher's permissions. Their other contributions
remain disabled. Enable/disable changes require a restart. Plugin resources may
be kept alongside the DLL.

On the Plugins page, drop a plugin folder or ZIP to install it. The package
must contain `plugin.dll` at its root, optionally inside one enclosing folder,
and may contain resource files. The launcher validates the plugin in a separate
process before installing it and offers to restart; otherwise the plugin is
initialized on the next launch. Existing plugin IDs or destination folders are
never overwritten. Archives and folders cannot contain links, unsafe paths,
more than 4096 entries, or more than 512 MiB of files.

## ABI

`plugins\sdk\anthem_plugin.h` defines the versioned C ABI. Export
`anthem_plugin_v1`, returning a pointer to a descriptor valid until the DLL is
unloaded. The descriptor contains its size, ABI version, ID, name, author,
version, GitHub `owner/repository` (or an empty string), description, and
callback. Strings are NUL-terminated UTF-8. IDs use lowercase ASCII letters,
digits, and hyphens. The callback receives a NUL-terminated UTF-8 JSON request
and returns a NUL-terminated UTF-8 JSON response. The response remains valid
until the next callback. Calls currently occur on the UI thread, so callbacks
must return promptly. Do not unwind exceptions across the ABI.

ABI v1 descriptor fields and documented request and response meanings are
compatibility commitments. New optional JSON fields and contributions may be
added without changing existing fields; plugins should ignore unknown request
fields. Breaking ABI changes require a new version and entry point.

The callback must return an object. Return `{"error":"description"}` to report
an error. Host requests and plugin responses are limited to 1 MiB.

## Implemented contributions

For `{"method":"contributions"}`, return arrays named `tabs`, `settings`,
`actions`, `panels`, `themes`, `fonts`, `languages`, and `games`. The first two contain objects with `id` and `label`.
Actions and panels additionally specify a `surface`.

The host requests panel contents using `{"method":"render","surface":...,
"panel":...,"context":...}`. Return `{"widgets":[...]}`. Supported widget
types are `heading` and `label` (`text`); `button` (`id`, `label`); `checkbox`
(`id`, `label`, `value`); `text_input` (`id`, `label`, `value`); and
`separator`. An interaction invokes `{"method":"event","surface":...,
"panel":...,"id":...,"value":...,"context":...}`. Return an object,
optionally containing a `status` string. The plugin owns its widget state.

The host also supports `select` (`id`, `label`, `value`, and `options`, each
with string `id` and `label`) and `button_row` (`buttons`, each with `id` and
`label`). A select event carries the chosen option ID as its value. A render
response may request another frame with `repaint_after_ms` (100–60000 ms).
These additions require a launcher build that supports them; older v1 builds
will report an unknown widget. Background work must keep its DLL loaded until
its threads have stopped, including when a plugin is unloaded.

The `markdown` widget takes a `text` string and renders CommonMark formatting,
including hyperlinks. Only HTTP and HTTPS links without embedded credentials
can be opened. Raw HTML tags and comments are skipped rather than rendered;
surrounding text and code examples remain visible. This widget requires a
launcher build that supports it.

Starting with **0.7.4**, ABI v1 also supports:

- `columns`: `id`, `left` and `right` widget arrays. Fills the remaining panel
  space with resizable panes, initially 42%/58%. The right pane scrolls.
  Put this widget last in a panel; tables on either side scroll independently.
- `table`: `id`, `columns` (objects with `id` and `label`), `rows` (objects with
  string `id` and a `cells` string array), and optional `selected` row ID.
  Column headings stay above the scrollable, striped rows. Clicking a row or
  using Up/Down invokes an event with the table ID and the row ID as `value`.
  Three-column tables allocate 15%/62%/23% to place, name and time; other
  tables divide width equally. Long cells are clipped with a full-row tooltip.
  There must be 1–16 columns, at most 4096 rows, unique nonempty row IDs,
  and exactly one cell per column.
- `image`: `id`, `data` (standard base64 PNG/JPEG/WebP image bytes) and `alt`.
  Images retain aspect ratio and fit the pane width without upscaling.
  Decoded textures are cached by ID and content. Encoded data is limited to
  700,000 characters and dimensions to 2048x2048; invalid images report errors.

Layouts are limited to eight nesting levels and 4096 widgets; the existing
1 MiB JSON response limit still applies. These are additive widgets, not a new
ABI. Earlier launchers cannot render them. See the standalone
[The Lapboard plugin](https://github.com/suderek22/AML-thelapboard) for a live
two-pane leaderboard using background API requests and thumbnails.

Action surfaces are `installed_toolbar`, `installed_game`, `installed_detail`,
`installed_context`, `installed_requirements`, `shop_context`, and
`shop_requirements`. A button click invokes `{"method":"action","surface":...,
"id":...,"context":...}`. Requirement panels support
`installed_requirements` and `shop_requirements`. Context includes the current
game and installation root, and the selected mod where applicable.

Themes contain `id`, `label`, `colors`, and optional `layout` (`standard`,
`compact`, or `spacious`). `colors` uses the Custom theme fields `opacity`
(0–100), `accent`, `background`, `text`, `secondary_text`, `success_text`,
`warning_text`, and `error_text`; RGB colours are arrays of three bytes.
Omitted color fields use the Custom theme defaults. Layout changes control
spacing and installed-mod pane proportions.

Languages contain `id`, `label`, and a `translations` object mapping English
strings to translated strings. Missing entries fall back to English; format
placeholders such as `{p0}` must be preserved.
These contributions add launcher languages; plugin-generated labels and widget
text are not automatically translated, and the selected launcher language is
not currently passed to plugins. Plugins can provide and persist their own
language choice as described in the creation guide.

Fonts contain `id`, `label`, and either `file` (a relative path to a TTF/OTF
file in the plugin folder) or `builtin` (`monospace` or `proportional`). Font
files must be valid and at most 32 MiB. Theme, font, and language IDs use
lowercase ASCII letters, digits, and hyphens; the launcher namespaces them
by plugin ID and preserves selections across restarts.

Games contain `id`, `name`, `mods_folder`, `title_id`, and optional
`command_id`. IDs, folder names, and commands use lowercase ASCII letters,
digits, and hyphens; title IDs are eight hexadecimal digits. Built-in title
IDs, mod folders, and launch commands are reserved, as are collisions between
plugin games. A game is displayed in the main game selector with a separately
saved Azimuth path, installation manifests, and profiles. Its mod folder uses
the launcher's existing platform metadata and `platform-disabled.txt` format;
plugin authors must supply a compatible mod platform. Local DLL/ZIP installs,
mod management, logs, and profiles operate on that folder. If `command_id` is
provided, Play invokes Azimuth with `--game=<command_id>`; otherwise Play is
disabled. The FH2Mods shop and built-in FH2/FH3 loader installers are not
assumed to support plugin games. If a selected provider is unavailable, the
launcher requires an explicit game selection before connecting an installation.

Plugins with a GitHub repository can check for a newer ZIP release and open
its release page. A release ZIP must contain `plugin.dll` at its root and may
include resources relative to that root. Its descriptor ID and repository must
match the installed plugin and its version must match the release tag (with
an optional `v` prefix). The release asset must belong to that repository.

Manual updates and opt-in automatic downloads are staged while the launcher is
running and installed on restart. Automatic updates may be enabled globally or
per plugin; both are off by default. A disabled plugin is not executed for
update validation and its update remains staged until it is enabled and restarted.
Update failures appear in the Plugins tab, and an uninstalled staged update
can be discarded there.

Files not present in the ZIP are preserved. The first update cannot overwrite
existing resource files other than `plugin.dll`; subsequent updates may replace
files previously installed by the updater only if they have not been modified.
Keep writable plugin settings outside the package, preferably under
`%APPDATA%\AnthemModLoader\plugin-data\<plugin-id>`. Previous plugin folders
are retained under `%APPDATA%\AnthemModLoader\plugin-update-backups\<plugin-id>`.
Backups can contain user data and are not deleted automatically.

## Not implemented yet

The FH2Mods plugin catalog is not implemented because no public plugin catalog
endpoint is currently documented.
