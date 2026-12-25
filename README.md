# Anthem Mod Loader

A portable desktop companion for FH2 Mod Platform installations. It can list installed mods, manage the platform's native enable switches, edit adjacent mod INI files, inspect platform logs, check GitHub releases, and browse/install catalog ZIP packages when the FH2Mods registry is available.

## Run from source

1. Install Python 3.12 or later.
2. Run `python -m pip install -r requirements.txt`.
3. Run `python run.py`.
4. Select the Azimuth folder containing `azimuth.exe` and choose your game.

The app uses PySide6 and follows Car Pack Studio's dark Qt look. Mod enable changes are written to `fh2-mods\platform-disabled.txt` and take effect the next time the game starts. INI edits update the existing file in place.

At startup, the app refreshes the FH2 shop, checks installed-mod releases, and freshly checks its own GitHub release version. A newer app version triggers a popup offering to open its release page, once per detected version during that app session. Its version and update link are also displayed in the bottom-right corner. The shop shows mods only, cover photos, and recorded creation dates; use the sort selector or click the Mod/Created headers to sort.

Shop covers support animated GIFs up to 25 MiB. Animation pauses outside the shop and stops when the selection changes; downloaded cover data uses a bounded in-memory cache. Both mod tables show Author after Version. Installed-mod authors use catalog data when matched, retain it locally, and otherwise fall back to the GitHub repository owner when available.

Already-installed FH2 mods have a green checkmark/title in the shop. This reflects the connected installation, including disabled mods, and refreshes after installation or removal.

## Language and appearance

Settings has a left-side topic selector: **General**, **Appearance**, **Integrations**, and **Updates**. General offers English, Polish, French, German, Spanish, and Chinese. Interface text and confirmation buttons use bundled AI-generated translations; missing translations fall back to English. Mod names, descriptions, logs, and upstream diagnostic details are not machine-translated.

Appearance offers **Default** (the original Car Pack Studio-inspired style) and **FH2Mods** (the website's midnight surfaces, pink accents, rounded panels, and outlined controls). The native Qt theme follows the website's palette and styling without downloading website assets.

Choose your language/theme, click **Save preferences**, then restart the app. Both preferences are saved for the current Windows user and restored at startup.

Shop details show Author and Latest version beside Created, with clickable pink, underlined source links. Requirements at the bottom include minimum versions and checks against the connected installation: OK, missing, disabled, too old, or version unknown. These checks also appear in the selected installed mod's details when it is matched to a catalog entry. Click a requirement to select its shop entry (clearing the search filter), or open its FH2Mods page if it is not available in the shop. Azimuth requirements use the executable's file version; unsupported version constraints are reported as unverified, not satisfied.

The public API can lag behind the website and omit dependencies (including EngineControl's). On selecting a shop entry or a matched installed mod, the app verifies its public FH2Mods Requirements tab in the background, using the visible requirement rows rather than compatibility notes or suggested mods. These results retain minimum versions and required/optional flags and are reused until the catalog is refreshed. Loading and lookup failures are shown explicitly: an unavailable lookup is never treated as proof that the mod has no requirements. Catalog refresh allows another attempt.

## Game selection and root loaders

Choose Forza Horizon 2, Forza Horizon 2 F&F, or Forza Horizon 3 on Installed Mods. Paths and cached versions are kept per game. FH2 and F&F use `fh2-mods`; FH3 uses `fh3-mods`. The shop installs only for FH2.

Installed Mods has three panes: game selection/information, installed-mod list, and mod details/actions. The game pane reads the Azimuth executable's version resource and the cached game's AppxManifest version. Game covers are not bundled: they come from `data\titles\<title ID>\art\<discovered folder>\tile.png` beneath the selected Azimuth installation. FH2 uses title `1A96545B`, FH3 uses `4CE1DFAB`, and F&F is identified by its cached manifest display name. Missing local metadata is shown as Unknown rather than assuming an installed game or version.

The manager also discovers root loaders beside `azimuth.exe`: Extra Options (`winmm.dll`), FH2 Mod Platform (`DWrite.dll`), and FH3 Mod Platform (`DINPUT8.dll` in current releases; legacy DWrite installs are recognized when confirmed by the FH3 log). Their downloads and updates go to the Azimuth root, not the mod DLL folder. Use **Install loader** to download a missing platform or Extra Options. Root loaders cannot be toggled through the platform's per-mod disabled list.

The generated application icon is used by the portable executable, main window, and dialogs; a matching favicon is bundled with the app assets.

Under game information, **Play** starts the selected installation's `azimuth.exe` with `--game=fh2 --skip-launcher` or `--game=fh3 --skip-launcher`. F&F direct Play is disabled pending future support. The grey **Open Azimuth** button opens the same executable without arguments. Launches use the selected installation as their working directory; no machine-specific paths are assumed.

The **How to?** tab provides instructions for connecting games, managing mods, downloading packages, reading logs, and checking updates. Settings no longer offers a registry endpoint override; the shop always uses the official catalog.

## FH2Mods website links

In Settings, click **Register FH2Mods links** to register the `fh2mods` URL protocol for the current Windows user (no elevation). Keep the complete portable app folder and register again after moving it. Source registration points to the current Python executable and this checkout's `run.py`; portable registration points to the running EXE.

The future website button should link to `fh2mods://fh2mods.com/mods/<catalog-slug>`, for example `fh2mods://fh2mods.com/mods/tire-smoke-color`. No website changes are included here.

Opening a link starts the app or forwards it to the already-running instance, selects FH2, loads the catalog if needed, and selects the matching mod. Connect an FH2 Azimuth folder if prompted, then confirm the existing download/install dialog. The URL cannot supply a download address, installation path, or executable command: only an official catalog slug is accepted. Normal package validation, INI preservation, and resource tracking apply. Missing mods, catalog failures, and concurrent requests are reported explicitly; downloads do not begin if confirmation is declined.

## Portable Windows build

Run `python build.py`. The folder `dist\<version>\Anthem Mod Loader` contains the standalone `Anthem Mod Loader.exe` and its bundled runtime. The build also creates a portable ZIP and SHA-256 checksum in `dist`. Copy the complete folder to another location to use the app.

## GitHub update checks

Updates use GitHub's public latest-release redirect and release asset pages, not the REST API's 60-request/hour anonymous quota. No GitHub CLI, account, token, or bundled credentials are needed.

Successful release checks are cached locally for one hour and shared across mods from the same repository. Startup and Update All reuse this cache; manual **Check updates** and **Check all updates** fetch fresh data. Settings includes **Clear cached GitHub checks**. GitHub can still temporarily limit public website requests; the app reports the retry time and respects it across restarts rather than repeatedly requesting blocked resources. Cache data is never presented as a fresh check after it expires.

The application's own startup version check bypasses the one-hour release cache so a newly published update can trigger its notification immediately. Server retry delays are still respected.

## Development workflow

Development commits are pushed to `release_v1-dev`, not `main`. Build portable distributions locally with `python build.py`. The maintainer manually creates pull requests, merges them, and publishes GitHub releases.

## Mod management and safety

- The selected Azimuth directory is the only install managed by the app.
- Uninstall removes the selected mod DLL, its matching INI, and resources tracked from its installed packages.
- Updates preserve existing INI files, replace the selected mod DLL, synchronize package resources, and immediately update the displayed version. Update All checks repository-backed mods and installs selected available releases together.
- Shop installation checks the downloaded package before changing files. If any non-INI package files already exist, a warning lists them and offers **Continue** to replace them or **Cancel** to leave them untouched. This includes nested resources such as HonkHonk sound banks. **Update now** runs directly without another confirmation; updates overwrite package files without conflict warnings. Existing INIs remain preserved in both cases.
- Shop packages can include any files beneath their `fh2-mods` directory, including nested resource folders; platform metadata and proxy DLLs are excluded. The manager tracks these files so updates remove stale package assets and uninstall cleans up those resources.
- Archive paths are checked before installation. The app does not elevate, change game assets, alter saves, or distribute Azimuth or the game.

The shop reads `https://fh2mods.com/api/mods/v1?kind=all`, follows the API's pagination, and reports catalog failures directly. Package download and installation are limited to HTTPS URLs from FH2Mods or supported GitHub release hosts.

Installed DLL versions fall back to Windows file properties when platform metadata does not provide a version. Extra Options uses its `winmm.dll` file version rather than stale cached release tags. Its GitHub tag `Azimuth_v1.0.4` describes the supported launcher, not the mod: update checks extract the actual Extra Options version (for example `0.6.1`) from the release package name.

## Tests

Run `python -m unittest discover -s tests -v`.
