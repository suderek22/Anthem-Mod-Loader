# Anthem Mod Loader - Technical Specification

## Purpose

Provide a portable Windows desktop companion for FH2 Mod Platform installations. It manages files under a user-selected Azimuth directory and does not replace or modify Azimuth, the game, or the platform loader binaries.

## First-release scope

- Detect/select an Azimuth directory containing `azimuth.exe` and `fh2-mods`.
- List installed `.dll` mods, using `platform-mods.txt` for names, versions, descriptions, and GitHub repository metadata; show unknown DLLs rather than hiding them.
- Toggle a mod using the platform-native `fh2-mods\platform-disabled.txt` list. Changes take effect on the next game start.
- Edit a selected mod's adjacent `.ini` file in a text editor and save it in place.
- Read `platform.log` and session logs under `platform-logs`; identify each mod's last logged initialization outcome and expose relevant error/warning lines.
- Check GitHub releases for installed mods with a repository, provide per-mod and Update All actions when newer releases have downloadable ZIP assets, preserve existing INI files, and show successful versions immediately.
- Show a Mods Shop tab backed by `https://fh2mods.com/api/mods/v1?kind=all`. Follow pagination, display catalog details, and treat API failures or unknown response shapes as visible errors.
- Install shop packages from supported HTTPS FH2Mods or GitHub URLs. Copy all files beneath the package's `fh2-mods` directory, including nested resource folders, while excluding platform metadata and proxy DLLs.
- Uninstall a selected mod only after confirmation, removing its DLL, matching INI, and package resources recorded in an app-local manifest while leaving unrelated files and platform metadata untouched.
- Select FH2, FH2 F&F, or FH3 with independent per-game paths/version state. FH3 uses `fh3-mods` and its own platform repository; the shop is FH2-only.
- Discover/install/update root loaders next to Azimuth: FH2 platform DWrite, FH3 platform DINPUT8 (legacy DWrite when confirmed by the FH3 log), and Extra Options winmm. Preserve root INI files and synchronize bundled loader resources without applying the mod disabled-list mechanism to root loaders.
- Automatically refresh the shop and check mod/application releases at startup. Show the running application version and any release update link at bottom right; show successfully checked/updated mods as green Latest.
- A newer application release triggers a session-scoped popup offering to open its release page. The app's own startup check fetches fresh release metadata, while still respecting any server retry delay.
- Obtain GitHub release tags and ZIP links through public latest-release redirects and asset pages without REST API authentication or a GitHub CLI dependency. Cache successful checks per repository for one hour, allow fresh manual checks, and persist server-specified retry delays without serving expired metadata as current.
- Display catalog covers above the title, creation dates, and newest/oldest/name sorting; exclude launcher entries and omit the category/type columns.
- Play GIF covers up to 25 MiB with bounded decoding and an LRU decoded-image cache capped at 64 MiB; pause animation outside the shop.
- Display Author immediately after Version in both mod tables. Prefer public catalog author data for matched installed mods, cache it per installation, and use repository-owner metadata only as a fallback.
- Split Installed Mods into game information, mod list, and details/actions. Read local game art and AppxManifest versions from discovered art folders under the selected Azimuth's data/titles; read Azimuth's version resource. Never bundle game cover images or hardcode machine-specific paths/hash names/version strings.
- Add Play below game information: start the selected Azimuth executable with `--game=fh2 --skip-launcher` or `--game=fh3 --skip-launcher`, using its directory as the working directory. F&F Play remains disabled. A grey Open Azimuth button starts the launcher without arguments.
- Provide a How to? tab with simple usage instructions; always use the official catalog endpoint without a Settings override.
- Offer explicit current-user Windows registration for `fh2mods://fh2mods.com/mods/<slug>`. Resolve links through the FH2 catalog and reuse the confirmed, validated package installation flow. Forward links to the existing app using user-restricted local IPC and a process lock. Reject untrusted hosts, arbitrary paths, parameters, oversized input, and concurrent mod requests. Website buttons are out of scope until the website is updated.
- Preflight shop archives for all existing non-INI package destinations before writing files. Show Continue/Cancel with the complete conflict list; Continue overwrites DLLs and resources, Cancel changes nothing. Updates overwrite without conflict prompts; Update now starts directly. Preserve existing INIs.
- Preserve structured catalog requirements (dependency key, label, minimum version, required/optional), merging requirement details with dependency IDs. Show live dependency checks in shop and matched installed-mod details, including Azimuth's executable version, missing/disabled/old/unknown states. Requirement links select catalog rows or fall back to the corresponding FH2Mods page. Keep growing detail panels scrollable.
- Show shop Author and Latest version beside Created; render source links in the pink underlined theme and allow only HTTP(S) source links.
- Use DLL file properties when platform versions are unavailable. Extra Options' actual mod version comes from its versioned release ZIP name, not its Azimuth compatibility tag; its installed winmm version supersedes stale cached tag values.
- Verify selected shop/matched installed-mod requirements against the public website Requirements tab, since API snapshots can omit or lag behind website dependencies. Parse only visible requirement rows, preserve required/optional status and versions, reuse checks until catalog refresh, and discard obsolete callbacks. Bound HTTPS page downloads, validate slug/redirects, and report loading/failure instead of claiming an unverified empty list.
- Mark shop entries matching installed FH2 mods with a green checkmark/title, including disabled mods. Reuse catalog identity matching and refresh markers on installation, removal, catalog refresh, and game changes.
- Split Settings into left-side General, Appearance, Integrations, and Updates topics. Persist stable language/theme identifiers as JSON under the Windows user's application-data directory; migrate existing language, theme, game, installation paths, and per-install mod state from Windows QSettings on first run. Apply changes immediately and report save failures.
- Bundle English-fallback interface localization for English, Polish, French, German, Spanish, Chinese, Portuguese, Russian, and Ukrainian, including standard confirmation buttons and How to? instructions. Validate translated format placeholders. Leave mod metadata, logs, and upstream diagnostics unchanged.
- Use the supported system language when no language preference exists, falling back to English for other locales. Once saved, a language preference always overrides the system locale, including an explicit English selection.
- Default new installations to FH2Mods, using the website's midnight/pink palette, rounded surfaces, and outlined controls. Offer Classic and Rusty themes, retaining Classic's existing `default` settings identifier so saved choices survive upgrades. Apply saved colors before constructing widgets so dynamic links and status indicators use the same palette.

## Runtime and packaging

- Source development requires stable Rust for `x86_64-pc-windows-msvc`, Visual Studio Build Tools with the C++ x64 workload, and the Windows SDK. `Cargo.toml` and `Cargo.lock` define the native application dependencies.
- Windows 10/11 x64 desktop UI; build a native Rust executable with statically linked MSVC runtime, no service, installer, elevation, Python, Qt, or .NET runtime requirement. No adjacent runtime folder is required. Online features need outbound HTTPS; managing a game needs a working Azimuth installation and write access to managed files.
- Embed file/product version `0.5.0`, author/company `suderek22`, application description, and icon in the Windows executable version resource.
- The Windows `build.ps1` runs target tests, builds the release executable, executes `--smoke-test`, validates executable properties, and produces a release folder and ZIP containing exactly `Anthem Mod Loader.exe`, `README.md`, and `LICENSE`, plus a SHA-256 file. Reject unexpected release-folder entries.
- Keep persistent preferences, caches, and protocol registration in user-specific Windows locations. Forward protocol links to the installed executable.
- Preserve existing FH2Mods colors, rounded surfaces, and interaction patterns in the native egui UI; keep this project independent of Car Pack Studio source files.

## Components

- `src/core.rs`: installation validation, metadata parsing, disabled-list updates, safe archive management, INI access, and uninstall.
- `src/logs.rs`: session-log selection, per-mod outcome/error extraction, and useful excerpts.
- `src/github.rs`: release lookup, semantic version comparison, safe archive validation, and update installation.
- `src/registry.rs`: HTTP catalog client, cover downloads, and website requirement parsing.
- `src/protocol.rs`: strict mod-link parsing, current-user Windows registration, and single-instance named-pipe forwarding.
- `src/settings.rs` and `assets/translations.json`: settings persistence/migration, language selection, validated translations, and English fallback.
- `src/ui.rs` and `src/ui/`: native egui app shell, installed-mods view, shop, settings, log viewer, and INI editor.

## Data and safety invariants

- The selected Azimuth directory is the sole authority for managed paths; never infer paths by editing DLLs or game assets.
- `platform-disabled.txt` is the platform's native enable switch: one DLL filename per line, case-insensitive. Preserve unrelated entries and comments when changing it.
- Do not alter `platform-mods.txt`, saves, game assets, or logs during ordinary mod management. Loader/proxy DLLs may be replaced only by explicit root-loader installation/update.
- Only install archives after validating every destination remains under the selected Azimuth directory; preserve supported nested package resources, refuse ambiguous or unsafe payloads, and report failures to the user.
- Never overwrite an existing mod INI during update. Track manager-installed package paths per mod so later updates remove stale bundled resources and uninstall removes only the selected mod's tracked files.
- Log health is based on the most recent available platform session log, not the age of `platform.log` alone; absence of an explicit error is not proof that a mod initialized successfully.

## Initial acceptance checks

- Discover all platform-managed mods and unmanaged DLLs in `azi_test1\fh2-mods`.
- Toggle one mod off/on and verify the matching line in `platform-disabled.txt` without changing other lines.
- Edit/save/reload an INI file.
- Surface the test installation's per-mod log excerpts and distinguish explicit errors from no recorded failure.
- Run GitHub release checks for a repository-backed mod and reject an unsafe ZIP path.
- Load all pages from the FH2Mods catalog API and install a package containing nested `fh2-mods` resources without replacing an existing INI.
- Start the GUI offscreen and run focused unit tests for parsing, toggle preservation, log classification, version comparison, and archive path validation.
