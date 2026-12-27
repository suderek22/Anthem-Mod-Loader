# Creating a plugin

The versioned interface is described in
[plugin_specification.md](plugin_specification.md). The example source is
[`plugins\hello-plugin\hello.c`](../plugins/hello-plugin/hello.c), and its
header is [`plugins\sdk\anthem_plugin.h`](../plugins/sdk/anthem_plugin.h).
The example demonstrates a tab, persisted settings, requirement panels,
buttons/actions, a theme, a font, a language, and a dummy game. The dummy
game uses `hello-mods` and has no launch command. Its GitHub repository
`example/hello-plugin` is a placeholder, so update checks will fail until
you publish and configure your own repository.

From an x64 Visual Studio developer command prompt, build the example:

```bat
cl /nologo /LD plugins\hello-plugin\hello.c /Fe:plugin.dll
```

Place the resulting `plugin.dll` in its own folder under
`%APPDATA%\AnthemModLoader\plugins`, then restart the launcher. The launcher
loads native plugins automatically; use only trusted DLLs. The sample stores
its checkbox under `%APPDATA%\AnthemModLoader\plugin-data\hello-plugin`.

## Implement the entry point

Include `anthem_plugin.h`, export `anthem_plugin_v1`, and return a descriptor
whose strings and callback remain valid while the DLL is loaded. Supply a
unique lowercase plugin ID, display name, author, version, GitHub repository
(`owner/repository`, or an empty string), and description. Keep the descriptor
and response buffers alive as described in the specification.

For a `contributions` request, return a JSON object listing what your plugin
provides. For example:

```json
{
  "tabs": [{"id": "editor", "label": "My editor"}],
  "settings": [{"id": "options", "label": "My options"}],
  "actions": [{"id": "inspect", "label": "Inspect", "surface": "installed_context"}]
}
```

For a `render` request, return host-rendered widgets. For example:

```json
{"widgets":[
  {"type":"heading","text":"My editor"},
  {"type":"button","id":"load","label":"Load"},
  {"type":"checkbox","id":"option","label":"Example","value":false}
]}
```

For formatted release notes, a `{"type":"markdown","text":"..."}` widget
renders CommonMark with clickable HTTP/HTTPS links in compatible launcher
builds. Do not rely on HTML execution or non-web link schemes.

The host sends `event` requests when a widget changes and `action` requests
when an action is clicked. Return `{}` for success, optionally with a `status`
message, or `{"error":"explanation"}` on failure. Callbacks run on the UI
thread: do long work asynchronously and avoid blocking it. The launcher passes
the current game, installation root, and selected mod to relevant surfaces.
Persist your own settings under `plugin-data\<plugin-id>` rather than in the
managed package directory. The Hello Plugin demonstrates loading and
atomically saving a checkbox.

## Building the included Rust plugins

The changelog and calculator plugins use the small Rust ABI helper in
`plugins\sdk-rust`. From an x64 Visual Studio developer command prompt with
Rust installed, run:

```bat
cargo build --release --target x86_64-pc-windows-msvc -p anthem-changelog-plugin -p anthem-calculator-plugin
```

Copy `target\x86_64-pc-windows-msvc\release\anthem_changelog_plugin.dll` to
`%APPDATA%\AnthemModLoader\plugins\FH2Mods Changelog\plugin.dll`, and copy
`anthem_calculator_plugin.dll` from the same release directory to
`%APPDATA%\AnthemModLoader\plugins\Calculator\plugin.dll`. Restart the
launcher. These plugins require a launcher build supporting the `select` and
`button_row` widgets. Their repository fields are empty until releases are
published, so the launcher's GitHub update and report buttons are unavailable.

To contribute an Azimuth game, add for example:

```json
{"games":[{"id":"my-game","name":"My Game","mods_folder":"my-game-mods",
  "title_id":"12345678","command_id":"my-game"}]}
```

Use the real Azimuth title and command IDs, and provide a compatible mod
platform for that game's folder. Omit `command_id` if direct launch is not
supported. Do not claim an existing built-in game's title, folder or command.

## Publishing

To publish updates, attach a ZIP to a GitHub release with `plugin.dll` at the
archive root and a release tag matching the DLL descriptor version. See the
specification for update validation, file ownership, settings, and backups.
