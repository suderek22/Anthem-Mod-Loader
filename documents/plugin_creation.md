# Creating an Anthem Mod Manager plugin

This guide walks through the current plugin interface using the three examples
in this repository. For the complete contract and validation rules, see the
[plugin specification](plugin_specification.md).

## 1. Understand what a plugin is

A plugin is a **trusted Windows x64 native DLL** named `plugin.dll`, placed in
its own folder:

```text
%APPDATA%\AnthemModLoader\plugins\
  My Plugin\
    plugin.dll
    ...optional resources...
```

The launcher loads enabled plugins at startup. They run with the launcher's
permissions, can read and write files or use the network, and can crash the
launcher. Install only trusted plugins. Disabled plugins are still loaded when
the user opens Settings > Plugins so their settings can be displayed; only
their other contributions remain disabled.

The interface is a versioned **C ABI** with UTF-8 JSON messages. You can use C,
C++, Rust, or another language that can produce a Windows x64 native DLL with
the exact exported C ABI, calling convention, struct layout, and memory
lifetimes. A source file or script alone is not a plugin; languages requiring a
runtime need their own compatible native bridge and runtime dependencies.
Only the C and Rust examples are provided and tested here.

The included examples are:

| Example | Language | What to learn |
| --- | --- | --- |
| [Hello Plugin](../plugins/hello-plugin/hello.c) | C | Descriptor, contributions, settings, actions, theme, font, language and example game. |
| [Calculator](../plugins/calculator/src/lib.rs) | Rust | A tab, `button_row`, events and in-memory state. |
| [Changelog](../plugins/changelog/src/lib.rs) | Rust | Shop requirements panel, `select` setting, persistence and background HTTP work. |

The bundled Changelog is an earlier example that displays release notes as
plain labels. The maintained [standalone Changelog](https://github.com/suderek22/AML-Changelog)
uses the `markdown` widget, link detection and GitHub updates. Do not assume
the bundled sample and the standalone release are identical.

The standalone [The Lapboard](https://github.com/suderek22/AML-thelapboard)
plugin requires AML 0.7.4 and demonstrates the additive `columns`, `table`
and `image` widgets: a selectable car leaderboard beside a thumbnail and
player times. Older plugins retain their existing ABI and behavior.

## 2. Build and try the examples

You need the Windows x64 Visual C++ build tools. For the Rust examples, also
install Rust with the `x86_64-pc-windows-msvc` target. Run these commands from
the repository root in an **x64 Native Tools Command Prompt for Visual
Studio**.

Build Hello Plugin:

```bat
cl /nologo /LD plugins\hello-plugin\hello.c /Fe:plugin.dll
```

Build the Rust examples:

```bat
cargo test --target x86_64-pc-windows-msvc -p anthem-calculator-plugin -p anthem-changelog-plugin
cargo build --release --target x86_64-pc-windows-msvc -p anthem-calculator-plugin -p anthem-changelog-plugin
```

The Rust outputs are
`target\x86_64-pc-windows-msvc\release\anthem_calculator_plugin.dll` and
`anthem_changelog_plugin.dll`. Create a separate folder for each example
under `%APPDATA%\AnthemModLoader\plugins` and copy its output into that folder
as `plugin.dll`. Do not overwrite another plugin or a running DLL. For
example:

```text
%APPDATA%\AnthemModLoader\plugins\
  Hello Plugin\plugin.dll
  Calculator\plugin.dll
  FH2Mods Changelog\plugin.dll
```

Restart the launcher. Open **Plugins** to check discovery and use the gear >
**Plugins** to see plugin settings. Hello's game is only a dummy entry and
does not launch a game. Its `example/hello-plugin` repository is a
placeholder, so update checks will fail. The bundled Rust examples have empty
repository fields and do not support update checks until configured.

Alternatively, drag a plugin folder or ZIP onto the Plugins page. The launcher
validates it in a separate process and offers to restart. A declined restart
leaves the plugin inactive until the next launch. An existing plugin ID or
destination folder is not overwritten.

## 3. Implement the DLL and descriptor

The C header is [anthem_plugin.h](../plugins/sdk/anthem_plugin.h); the Rust
examples use [sdk-rust](../plugins/sdk-rust/src/lib.rs). Export
`anthem_plugin_v1`, returning a pointer to a descriptor with:

- The descriptor size and ABI version `1`.
- A unique plugin ID using lowercase ASCII letters, digits and hyphens.
- Name, author, version, description, and GitHub `owner/repository` or an
  empty string if no repository is available.
- An `invoke` callback accepting a NUL-terminated UTF-8 JSON request and
  returning a NUL-terminated UTF-8 JSON response object.

The descriptor, its strings and callback must remain valid while the DLL is
loaded. The response buffer must remain valid until the next callback. Do not
let exceptions or panics cross the C ABI. Requests and responses are limited
to 1 MiB. The Rust helper handles JSON conversion, response lifetime and
panic-to-error conversion; it is an example helper, not a separate runtime.

See the end of `hello.c` for a C descriptor and export, or `DESCRIPTOR`,
`invoke` and `anthem_plugin_v1` in the Calculator for Rust. Hello matches
request strings with `strstr` only as a minimal demonstration; a real plugin
should parse JSON instead of depending on key order or formatting.

## 4. Declare contributions

At load time the host calls:

```json
{"method":"contributions"}
```

Return an object with the arrays you need; omit the others. For example:

```json
{
  "tabs": [{"id": "editor", "label": "My editor"}],
  "settings": [{"id": "options", "label": "My options"}],
  "actions": [
    {"id": "inspect", "label": "Inspect", "surface": "installed_context"}
  ],
  "panels": [
    {"id": "details", "label": "Details", "surface": "shop_requirements"}
  ]
}
```

IDs identify contributions within the plugin; use distinct IDs within each
kind and surface. Labels and other contributions are read at load time, so
changes to these require reloading the plugin. Available contributions:

| Array | Purpose |
| --- | --- |
| `tabs` | Add a top-level launcher tab. |
| `settings` | Add a section under Settings > Plugins. |
| `actions` | Add buttons or context-menu commands at the surfaces below. |
| `panels` | Add host-rendered content under installed-mod or shop requirements. |
| `themes` | Add a colour palette and standard, compact or spacious layout. |
| `fonts` | Add a bundled font file or a built-in font family. |
| `languages` | Add a selectable language for the launcher's own strings. |
| `games` | Add a compatible Azimuth game and its separate mod folder. |

Action surfaces are `installed_toolbar`, `installed_game`,
`installed_detail`, `installed_context`, `installed_requirements`,
`shop_context`, and `shop_requirements`. Panel surfaces are
`installed_requirements` and `shop_requirements`. The Hello example declares
each surface; the Changelog declares a `shop_requirements` panel.

## 5. Render a panel and handle events

The host asks a plugin to render a contributed tab, settings section or
requirements panel. It supplies the surface and panel ID from the
contribution:

```json
{"method":"render","surface":"tab","panel":"editor","context":null}
```

Return host-rendered widgets:

```json
{"widgets":[
  {"type":"heading","text":"My editor"},
  {"type":"label","text":"Choose an option"},
  {"type":"checkbox","id":"enabled","label":"Enable feature","value":false},
  {"type":"select","id":"mode","label":"Mode","value":"one",
   "options":[{"id":"one","label":"One"},{"id":"two","label":"Two"}]},
  {"type":"button","id":"run","label":"Run"}
]}
```

Supported widgets are `heading` and `label` (`text`), `markdown` (`text`),
`separator`, `button` (`id`, `label`), `checkbox` (`id`, `label`, `value`),
`text_input` (`id`, `label`, `value`), `select` (`id`, `label`, `value`,
`options` with string `id` and `label`), and `button_row` (`buttons` with
`id` and `label`). IDs for interactive widgets should be unique within the
panel. The Calculator shows `button_row`; the bundled Changelog shows
`select`. Newer widgets require a launcher build that implements them.

On interaction the host sends an `event`, including the same surface, panel
and context, the widget `id`, and `value`. Buttons send `null`, checkboxes
send a boolean, and text inputs and selects send a string:

```json
{"method":"event","surface":"tab","panel":"editor",
 "id":"enabled","value":true,"context":null}
```

Actions instead receive `{"method":"action","surface":"...","id":"...",
"context":...}`. Return `{}` for success, `{"status":"Done"}` to display a
status message, or `{"error":"Explanation"}` for failure. The plugin owns
its state and must return the current values on each render. A render
response may include `repaint_after_ms` from 100 to 60000 for asynchronous
work.

For installed-mod and shop surfaces, `context` can contain `game`, `root`
(which can be null) and the selected `mod` where relevant. Check fields
before using them: tabs and settings currently receive `null`, and toolbar
or game actions do not necessarily have a selected mod. See the Changelog's
`handler` for reading `context.mod.slug` and the Calculator's `handler` for
routing button events.

The callback runs on the UI thread. Return promptly; perform network, file
scanning and other long operations on a worker and request a later repaint.
Keep the DLL loaded while its worker threads execute. The Changelog example
pins its module before starting a fetch, rate-limits requests, and reports
failures in the panel.

The `markdown` widget supports CommonMark, including lists, formatting and
HTTP/HTTPS links without embedded credentials. HTML markup and comments are
not rendered or executed; text outside tags and code examples remain visible.
Do not rely on arbitrary HTML, non-web links, or automatic remote image
loading.

## 6. Save settings and ship resources

Package read-only resources beside `plugin.dll`. For example:

```text
My Plugin\
  plugin.dll
  fonts\MyFont.ttf
  data\defaults.json
  translations\pl.json
```

For fonts, the host resolves a relative path from the plugin folder:

```json
{"fonts":[{"id":"my-font","label":"My Font","file":"fonts/MyFont.ttf"}]}
```

Alternatively use `{"id":"mono","label":"Monospace","builtin":"monospace"}`
or `builtin: "proportional"`. Supply exactly one of `file` and `builtin`.
Font files must be valid TTF/OTF files no larger than 32 MiB and remain inside
the plugin folder.

For your own files, resolve paths relative to **your DLL's directory**, not
the process working directory. In Windows native code, obtain the module
containing one of your own symbols with `GetModuleHandleExW` and
`GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS`, then obtain its path with
`GetModuleFileNameW`; check errors and length limits. The host does not pass
the package directory in render requests. Read and parse your own JSON,
images or other files in plugin code; v1 does not provide a general image
widget or arbitrary embedded native UI.

Keep writable configuration outside the package at
`%APPDATA%\AnthemModLoader\plugin-data\<plugin-id>`. Hello stores a checkbox
there; Changelog stores its release count and atomically replaces the
settings file. Check and report file errors. Package resources may be replaced
during an update, while the updater preserves separately stored settings.

## 7. Translate your plugin's text

There are two different mechanisms:

1. **Your plugin's UI text:** v1 currently displays contribution labels and
   widget strings exactly as the plugin returns them. It does **not** pass the
   launcher's selected language to the plugin or automatically translate
   plugin-provided strings. Ship translation files as resources or embed
   strings in your DLL, offer your own language `select` in plugin settings,
   persist that choice in `plugin-data`, and return translated widget text
   from `render`. Provide a fallback for missing entries. Since contribution
   labels are read at load time, restart is needed to refresh them after a
   plugin-owned language change.
2. **An additional launcher language:** return a `languages` contribution.
   The user selects it in the launcher's General settings. It translates
   launcher-owned strings, not plugin widget strings, and does not add
   translations to an existing built-in language:

```json
{"languages":[{
  "id":"my-language",
  "label":"My Language",
  "translations":{"Settings":"Translated settings","Game version: {p0}":"Translated version: {p0}"}
}]}
```

Keys are the exact English launcher strings. Missing or empty translations
fall back to English. Preserve all placeholders such as `{p0}` exactly; an
invalid placeholder set rejects the contribution. The Hello example includes
a small language contribution, not a complete translation. Plugin language
IDs are namespaced by plugin ID.

## 8. Themes and games

Hello demonstrates a theme with `colors` and `layout`. The layout can be
`standard`, `compact` or `spacious`; colours use `opacity`, `accent`,
`background`, `text`, `secondary_text`, `success_text`, `warning_text` and
`error_text`. RGB values are arrays of three bytes, and opacity is 0–100.
Unspecified fields use Custom theme defaults.

A game contribution can look like:

```json
{"games":[{"id":"my-game","name":"My Game","mods_folder":"my-game-mods",
  "title_id":"12345678","command_id":"my-game"}]}
```

Use the real Azimuth title and command IDs and provide a compatible mod
platform for the folder. Omit `command_id` if direct launch is unsupported.
Do not reuse built-in or another plugin's game IDs, title IDs, mod folders or
launch commands. Plugin games do not automatically get the FH2Mods shop or
built-in loader installers. See the specification for validation rules.

## 9. Package and publish

1. Test discovery, every contribution and error handling. Restart to verify
   persistent settings, enabling/disabling and resource paths.
2. Put `plugin.dll` and all required resources at the ZIP root. Folder/ZIP
   installation also permits one enclosing folder. Do not include writable
   user settings or secrets. The package must not contain links or unsafe
   paths and is limited to 4096 entries and 512 MiB.
3. If publishing GitHub updates, set the descriptor repository to your real
   `owner/repository`, make a release and attach the ZIP. Its tag must match
   the DLL version, optionally with a `v` prefix. The ZIP asset must belong to
   that repository, and the DLL's ID and repository must match the installed
   plugin.
4. Test updating from an older package. The launcher stages updates and
   installs them on restart; automatic download is opt-in. The first update
   cannot overwrite pre-existing resource files, and later updates replace
   only unmodified files previously managed by the updater. See the
   specification for backups and disabled-plugin behavior.

The FH2Mods plugin catalog API is not implemented yet; publishing a GitHub
release does not automatically add the plugin to a catalog.
