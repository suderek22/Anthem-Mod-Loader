# Anthem Mod Manager

I built Anthem Mod Manager as a portable companion for Azimuth and the Forza mod platforms. It puts installed mods, updates, INI settings, logs, and mod shops in one place, so you do not have to manage every DLL by hand.

This is a standalone Windows app, not a replacement for Azimuth or an in-game mod. It does not include Azimuth, game files, or downloaded mods.

## What it does

- Lists installed mods, their versions, authors, and last-run initialization status.
- Enables or disables mods using the platform's native switch list.
- Edits mod INI files directly and uninstalls mods with their tracked resources.
- Checks GitHub releases, updates individual mods, or updates all available mods together.
- Browses the FH2Mods catalog with search, sorting, covers, and animated GIFs up to 25 MiB.
- Marks already-installed shop mods with a green checkmark.
- Shows dependency requirements and checks for missing, disabled, or outdated dependencies.
- Saves per-game, per-installation mod profiles with INI settings and imports or exports them as JSON.
- Offers to install verified required dependencies before installing an FH2Mods catalog mod.
- Reads platform logs and shows relevant warnings/errors for the selected mod. The Platform Log tab can copy the bounded log excerpt to the clipboard.
- Launches FH2, FH2 F&F, or FH3 directly, or opens the Azimuth launcher.
- Loads optional native plugins that can extend the interface and add compatible Azimuth games.

## Requirements for the portable EXE

- **Windows 10 or Windows 11, 64-bit (x64).** The current build is tested on Windows 11; it is not a Linux, macOS, or native ARM64 build.
- Write access to your selected Azimuth/mod folders and your Windows user's application-data/settings locations.
- Enough disk space for downloaded ZIPs and installed mod resources.
- An internet connection with outbound HTTPS for the shop, downloads, and update checks. Local mod/INI/log management can be used offline.
- Your own working Azimuth installation and compatible game data to manage or launch a game.

**You do not need to install Python, PySide6, .NET, GitHub CLI, or sign in to GitHub.** The app is built in Rust and uses Windows' native graphics and system APIs. Administrator rights are not required for normal use.

From 0.5.0, the app is a native Rust **single EXE**: it does not unpack a runtime or require Python, Qt, .NET, or the Visual C++ redistributable. Preferences and caches use your Windows user's application-data folders.

Use releases you trust; the app is not currently code-signed.

The mod manager's requirements are separate from Azimuth's and the game's hardware/runtime requirements.

## Download and install

1. Open [Releases](https://github.com/suderek22/Anthem-Mod-Loader/releases/latest).
2. Download `AnthemModManager-<version>-win64.zip`, not GitHub's source-code archive.
3. Extract the ZIP to a writable folder. It contains only `Anthem Mod Manager.exe`, `README.md`, and `LICENSE`.
4. Run `Anthem Mod Manager.exe`.
5. Choose your game, browse to the folder containing `azimuth.exe`, and click **Connect**.

There is no installer, and you do not need to copy this app into `fh2-mods`. The EXE can run by itself; README and LICENSE are included as documentation. To update the manager, close it and replace it with the new release. On first launch, version 0.5.0 migrates existing language, theme, game, installation paths, and per-install mod metadata from the previous Windows-user settings.

Starting with 0.7.3, the executable is named `Anthem Mod Manager.exe`. When
upgrading from an older release, remove the old `Anthem Mod Loader.exe` after
installing the new one. Existing settings and plugin data remain in place.

## Games and loaders

| Game | Installed-mod folder | Shop | Direct Play |
| --- | --- | --- | --- |
| Forza Horizon 2 | `fh2-mods` | Yes | Yes |
| Forza Horizon 2 F&F | `fh2ff-mods` | Yes | Yes |
| Forza Horizon 3 | `fh3-mods` | Yes | Yes |

Each game keeps its own selected installation and cached mod state. **Play** starts Azimuth with `--game=fh2`, `--game=fh2-ff`, or `--game=fh3` and `--skip-launcher`. Add the game in Azimuth first. **Open Azimuth** opens the launcher without those arguments.

Use **Install loader** if the platform or Extra Options is missing. Loader downloads work for each selected game independently of the FH2/Fast & Furious shop. Root loaders are installed beside `azimuth.exe`, not inside the mod folder:

- [FH2 Mod Platform](https://github.com/Trinculo54/fh2-mod-platform): `DWrite.dll`.
- [Extra Options](https://github.com/RokkuDayo/ForzaXboxOne_ExtraOptions): `winmm.dll`.
- [FH3 Mod Platform](https://github.com/Levilente/FH3_ModPlatform): `DINPUT8.dll` in current releases. Legacy DWrite installations are recognized when confirmed by the FH3 log.

Recognized root loaders are always downloaded from their official GitHub releases, including when selected in the shop; a catalog-provided package URL is not used for root installation.

Root loaders cannot be disabled through the platform's per-mod switch list. Game covers and version information are read from your local Azimuth data; no game art is bundled.

## Plugins

The **Plugins** tab manages native DLL plugins stored in
`%APPDATA%\AnthemModLoader\plugins\<folder>\plugin.dll`. Plugins execute with
the launcher's full permissions; install only plugins you trust. Enable or
disable changes take effect after restarting. **Settings > Plugins** opens the
plugins folder and shows settings contributed by installed plugins. Opening
this settings page loads disabled plugins for their settings only; their
native code still runs with the launcher's permissions. Their other
contributions remain disabled.

Browse available plugins from the thelapboard.com catalog, or drop a plugin
folder or ZIP onto the Plugins page to install it. Catalog installs download
the latest ZIP from the listed GitHub repository after confirmation. The launcher
validates the package separately and offers to restart; existing plugins are
not overwritten. Installed plugins appear first in the default list, with
available plugins below them. The launcher also offers to restart after
enabling, disabling, or scheduling a plugin for removal. A plugin becomes
active after restarting the launcher.

Plugins may add tabs, actions, requirement panels, themes, fonts, languages,
and compatible Azimuth games. Plugin games keep separate paths, mod state,
and profiles; they do not automatically gain access to the FH2Mods shop or
built-in FH2/FH3 loaders. If a selected game provider is unavailable, choose
an available game before reconnecting.

Plugins with GitHub repositories can check and stage updates. Automatic
download is opt-in, either globally or per plugin, and off by default;
updates install after a restart. Disabled plugins are updated only after they
are enabled. The Plugins tab supports searching, sorting, expanding details,
and scheduling removal after confirmation. Removal deletes the plugin folder
on restart but preserves settings stored separately under `plugin-data`.
Previous
plugin folders are retained in
`%APPDATA%\AnthemModLoader\plugin-update-backups`; these backups can contain
personal settings.

Two additional plugins can be built from this repository: **FH2Mods
Changelog** displays release notes below shop requirements (three releases by
default; configurable from one to five in Settings > Plugins), and
**Calculator** adds a four-function calculator tab. The changelog plugin
requests public FH2Mods data, caches results for the current session, and
respects the service's rate limit. See the creation guide for build and
installation steps.
They require a launcher build supporting the `select` and `button_row` widgets.

The [plugin specification](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/plugin_specification.md) and
[creation guide](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/plugin_creation.md) describe the versioned C
interface and the Hello Plugin example.

## Managing mods

Select a mod on **Installed Mods** to enable/disable it, edit its INI, check for updates, or uninstall it. Enable/disable changes apply on the next game launch. INI edits save directly to the existing file.

Right-click an installed mod to enable or disable it, check for updates, uninstall it, or reveal its folder in File Explorer. Root loaders cannot be disabled, and update checks require a GitHub repository.

When enough space is available, the game tile switches to its 16:9 splash artwork if present. **Report a bug** requires a platform log and a GitHub repository. It prepares an editable local draft with hardware details and log excerpts, including the latest crash text if present (which may be unrelated). Memory is shown in MB, each log is limited to its final 12 KiB, and WMI may underreport GPU memory. Review and remove sensitive information before copying the draft. The FH2Mods author issue form is opened when the mod is listed in the catalog; otherwise, use the GitHub issue form. Reports are copied for review and are never submitted automatically.

Drag a local `.dll` or `.zip` onto the Installed Mods list to install it into the selected game's mod folder. Drop one file at a time. ZIPs must contain one installable mod DLL; bundled matching INIs and resources are handled like shop packages. Existing files are listed before replacement, and existing INIs are preserved. The original dropped file is never moved or deleted.

Updates preserve existing INIs, replace the selected DLL, and synchronize bundled resources, including nested folders such as HonkHonk sound banks. A successful update immediately refreshes the displayed version and shows **Latest**.

Close the game before installing, updating, or uninstalling mods. When a new shop installation would overwrite existing package files, the app lists the conflicts: **Continue** replaces them; **Cancel** changes nothing. Updates overwrite package files without that warning, while preserving INIs. Uninstall removes the selected DLL, matching INI, and resources tracked by the manager, not unrelated files.

Downloads and archive destinations are validated. The manager does not edit saves or distribute game data. Back up anything important before changing your installation.

Each mod ZIP is limited to 512 MiB downloaded and 1 GiB expanded, with at most 4,096 entries; these limits apply per package, not to an install-all batch. Local DLLs remain limited to 200 MiB. Mod folders must be inside the selected Azimuth installation; they and package resource folders cannot be junctions or symbolic links.

Catalog downloads also support public Google Drive file links and large-file download confirmation pages without signing in. ZIPs use the same archive validation; standalone Drive DLLs (up to 200 MiB) use the same installation and conflict handling. Private files, download quotas, unsafe-file warnings, and unsupported confirmation pages are reported as errors.

## Mod profiles

Open **Profiles** on Installed Mods to save, update, apply, delete, import, or export profiles. Each profile is scoped to the connected installation and selected game, and contains installed DLL names, enabled states, and existing per-mod INI contents. Applying a profile disables installed mods not listed in it and restores saved INIs; root loaders cannot be disabled. Close the game first.

Import and export use JSON and do not include mod DLLs. Missing mods are shown after import; for FH2, available catalog matches can be installed individually or with **Install all**. If a missing DLL is not recognized, use **Link catalog mod...**, search for its actual catalog entry, and select it. Search receives focus automatically and stays open while you click or type; selecting a mod or clicking outside closes the popup. This saves the association in the profile and includes it in exports; it does not install anything until you choose Install or Install all. Only link entries you know correspond to that DLL. Profile controls, confirmations, and status messages use the selected application language. Install all checks required dependencies and shows the install plan and unavailable mods for confirmation; conflicts require separate confirmation. If a package fails or a conflict is declined, independent packages continue, while mods requiring that package are skipped. The final summary shows installed, failed, and skipped counts and reasons. Apply the profile again after installing them. Exports include INI contents, which may contain personal settings; review them before sharing.

## Mods Shop and requirements

The shop reads the official [FH2Mods](https://fh2mods.com/) catalog for FH2 and Fast & Furious, showing mods marked for the selected game. Older entries without game tags default to FH2 compatibility and use the legacy Fast & Furious support flag. Fast & Furious files are installed to `fh2ff-mods`. If a supported mod package has only an `fh2-mods` folder, its files and resources are installed into `fh2ff-mods` instead; a dedicated `fh2ff-mods` folder takes precedence. Dependencies not marked as supported require manual review. Root loaders remain beside `azimuth.exe`. Search or sort by name/creation date or **Most popular**, select a mod, inspect its details, then click **Download and install**. FH2Mods download counts load in the background and are cached locally.

The FH3 shop reads names, GitHub links, and covers from [thelapboard.com](https://thelapboard.com/api/collections/fh3_mods/records). Repository descriptions, owners, and versions come from public GitHub pages without using account credentials and are cached for one hour. FH3 download counts are unavailable and displayed as zero. The FH3 catalog does not provide dependency information, so check the mod's GitHub project and install required dependencies manually before confirming installation. FH3 releases are installed into `fh3-mods` from a binary ZIP or standalone DLL; source ZIPs are excluded. If a release has multiple possible binary packages, install the correct one manually. Errors retrieving catalog or GitHub information are shown in the shop.

Choose **List** or **Tiles** in the shop or Appearance settings. Tiles show covers, names and authors; a green check marks installed mods. Select a tile for its full details, or hover over it and use the download icon to start the normal confirmation and dependency checks.

Use the category filter beside sorting to show mods in a category available for the selected game. It works together with search in both views. Known category labels are translated and searchable in either language; new labels from FH2Mods remain in their original language until translations are available.

Requirement checks also appear for matched installed mods. Click a dependency to select its shop entry or open its FH2Mods page. Missing, disabled, outdated, and unknown versions are shown separately; an unknown version is not treated as compatible.

Because the API can omit dependencies, the app verifies the selected mod's public Requirements page in the background. Results are reused until catalog refresh. Loading/failure messages are shown instead of incorrectly claiming that an unverified mod has no requirements.

Packages with multiple mod DLLs and no specified primary DLL cannot be installed automatically; install those packages manually.

When installing an FH2 catalog mod, the app checks required dependencies recursively and asks before installing or enabling them. Optional dependencies are not installed automatically. Unavailable or unverifiable requirements are reported; if the check fails, you may cancel or explicitly install without it. Existing file conflicts still require separate confirmation.

## Language and appearance

Without a saved language preference, the app starts in your supported system language: English, Polish, French, German, Spanish, Chinese, Portuguese, Russian, or Ukrainian. Other system languages fall back to English. Once you select a language, it always takes priority over the system language.

**FH2Mods** is the default theme. **Classic**, **Rusty**, **Steam 2003**, **XONE**, **X360**, **Acrylic**, and **Frutiger Aero** offer alternative appearances; existing saved choices are preserved. Acrylic and Frutiger Aero use Windows transparency; Frutiger Aero adds teal glass gradients and glossy panels. If the effect cannot be changed, the app reports the error and restores the previous glass theme or FH2Mods.

Open **Settings** using the gear at the top right, then select **General** for language or **Appearance** for theme, shop view, and the optional zebra pattern on mod tables. Changes apply immediately and are saved automatically. **About** offers version copying, update checks, GitHub links, community links, credits, and the license. Bug reports open an editable GitHub issue with the app version, operating system, and architecture prefilled. Missing translations fall back to English; mod descriptions, names, logs, and upstream diagnostic details are kept as provided.

Select **Custom** in Appearance to adjust background and panel opacity (0–100%), the accent and background colours, and primary, secondary, success, warning and error text colours. Use a colour picker or enter a six-digit RGB hex value with an optional `#`. Text, images and accents remain opaque. Custom values are applied and saved immediately and remain available when switching themes.

## Update checks and troubleshooting

Startup refreshes the shop, checks installed-mod updates, and checks for a new version of this app. A newer app release offers to open its download page. The current version is shown at bottom right.

GitHub checks use public release pages, not the anonymous REST API release quota, and need no account or CLI. Successful mod checks are cached for one hour; manual checks and the application's own startup check fetch fresh metadata. GitHub can still throttle public requests: the app shows the retry time and respects it across restarts. Log displays and mod-health checks examine at most the last 2 MiB of a log and indicate when earlier content was omitted.

Use **Settings > Updates > Clear cached GitHub checks** for unwanted or invalid release metadata. This does not remove GitHub's retry delay. **Platform Log**, last-run status, and **How to?** provide more troubleshooting information. A missing log is not proof that a mod initialized successfully.

## FH2Mods website links

In **Settings > Integrations**, click **Register FH2Mods links** to register the protocol for your Windows user. A link such as `fh2mods://fh2mods.com/mods/tire-smoke-color` opens the app, selects FH2, and asks you to confirm installation. Links are forwarded to the existing instance if it is already running.

Registration records the current EXE path; register again after moving it. Only official catalog slugs are accepted; links cannot supply arbitrary commands, paths, or download URLs. Website download-button integration is planned separately.

## Run from source and build

Source development requires stable Rust for `x86_64-pc-windows-msvc`, Visual Studio Build Tools with the C++ x64 workload, and the Windows SDK. From the repository root:

```powershell
cargo run
```

Run the Windows-target tests and produce the release EXE, release folder, ZIP, and SHA-256 file:

```powershell
cargo test --target x86_64-pc-windows-msvc
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
```

`build.ps1` runs tests, builds the native release EXE, runs its `--smoke-test`, validates the embedded version `0.7.3` and author `suderek22` properties, and packages exactly `Anthem Mod Manager.exe`, `README.md`, and `LICENSE`. Runtime assets and the Visual C++ runtime are embedded or statically linked; build output is not committed.

## Contributing

See [contribution.md](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/contribution.md) for branch names, PR expectations, tests, and release workflow. **External contributors' PRs need at least one approving review from a different person.** The sole maintainer can merge their own PRs after validation without a separate reviewer.

Technical details are in [TECHNICAL_SPEC.md](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/TECHNICAL_SPEC.md). These developer documents remain in the repository and are not shipped in the release ZIP.
