# Anthem Mod Loader

I built Anthem Mod Loader as a portable companion for Azimuth and the Forza mod platforms. It puts installed mods, updates, INI settings, logs, and the FH2Mods shop in one place, so you do not have to manage every DLL by hand.

This is a standalone Windows app, not a replacement for Azimuth or an in-game mod. It does not include Azimuth, game files, or downloaded mods.

## What it does

- Lists installed mods, their versions, authors, and last-run initialization status.
- Enables or disables mods using the platform's native switch list.
- Edits mod INI files directly and uninstalls mods with their tracked resources.
- Checks GitHub releases, updates individual mods, or updates all available mods together.
- Browses the FH2Mods catalog with search, sorting, covers, and animated GIFs up to 25 MiB.
- Marks already-installed shop mods with a green checkmark.
- Shows dependency requirements and checks for missing, disabled, or outdated dependencies.
- Reads platform logs and shows relevant warnings/errors for the selected mod.
- Launches FH2 or FH3 directly, or opens the Azimuth launcher.

## Requirements for the portable EXE

- **Windows 10 or Windows 11, 64-bit (x64).** The current build is tested on Windows 11; it is not a Linux, macOS, or native ARM64 build.
- A writable Windows temporary directory with enough free space to unpack the bundled runtime at startup.
- Write access to your selected Azimuth/mod folders and your Windows user's application-data/settings locations.
- Enough disk space for the extracted app, downloaded ZIPs, and installed mod resources.
- An internet connection with outbound HTTPS for the shop, downloads, and update checks. Local mod/INI/log management can be used offline.
- Your own working Azimuth installation and compatible game data to manage or launch a game.

**You do not need to install Python, PySide6, .NET, GitHub CLI, or sign in to GitHub.** The portable build includes its Python, Qt, and supporting runtimes. Administrator rights are not required for normal use.

From 0.4.0, the app is a **single self-contained EXE**: no `_internal` folder needs to be kept beside it. At startup, PyInstaller unpacks the embedded runtime/assets into a temporary folder and normally removes it on exit. This can make the first launch slower. Preferences and caches still use your Windows user's application-data/settings locations.

If startup fails, check free space and permissions in your Windows temporary directory and whether security software quarantined the downloaded EXE. Use releases you trust; the app is not currently code-signed.

The mod manager's requirements are separate from Azimuth's and the game's hardware/runtime requirements.

## Download and install

1. Open [Releases](https://github.com/suderek22/Anthem-Mod-Loader/releases/latest).
2. Download `AnthemModLoader-<version>-win64.zip`, not GitHub's source-code archive.
3. Extract the ZIP to a writable folder. It contains only `Anthem Mod Loader.exe`, `README.md`, and `LICENSE`.
4. Run `Anthem Mod Loader.exe`.
5. Choose your game, browse to the folder containing `azimuth.exe`, and click **Connect**.

There is no installer, and you do not need to copy this app into `fh2-mods`. The EXE can run by itself; README and LICENSE are included as documentation. To update the manager, close it and replace it with the new release. Language, theme, and per-game paths are stored for your Windows user. If upgrading from 0.3.x, extracting 0.4.0 into a new folder avoids keeping the old `_internal` folder, which 0.4.0 does not use.

## Games and loaders

| Game | Installed-mod folder | Shop | Direct Play |
| --- | --- | --- | --- |
| Forza Horizon 2 | `fh2-mods` | Yes | Yes |
| Forza Horizon 2 F&F | `fh2-mods` | No | Not yet; use Open Azimuth |
| Forza Horizon 3 | `fh3-mods` | No | Yes |

Each game keeps its own selected installation and cached mod state. **Play** starts Azimuth with `--game=fh2 --skip-launcher` or `--game=fh3 --skip-launcher`. **Open Azimuth** opens the launcher without those arguments.

Use **Install loader** if the platform or Extra Options is missing. Root loaders are installed beside `azimuth.exe`, not inside the mod folder:

- [FH2 Mod Platform](https://github.com/Trinculo54/fh2-mod-platform): `DWrite.dll`.
- [Extra Options](https://github.com/RokkuDayo/ForzaHorizon2_ExtraOptions): `winmm.dll`.
- [FH3 Mod Platform](https://github.com/Levilente/FH3_ModPlatform): `DINPUT8.dll` in current releases. Legacy DWrite installations are recognized when confirmed by the FH3 log.

Root loaders cannot be disabled through the platform's per-mod switch list. Game covers and version information are read from your local Azimuth data; no game art is bundled.

## Managing mods

Select a mod on **Installed Mods** to enable/disable it, edit its INI, check for updates, or uninstall it. Enable/disable changes apply on the next game launch. INI edits save directly to the existing file.

Updates preserve existing INIs, replace the selected DLL, and synchronize bundled resources, including nested folders such as HonkHonk sound banks. A successful update immediately refreshes the displayed version and shows **Latest**.

Close the game before installing, updating, or uninstalling mods. When a new shop installation would overwrite existing package files, the app lists the conflicts: **Continue** replaces them; **Cancel** changes nothing. Updates overwrite package files without that warning, while preserving INIs. Uninstall removes the selected DLL, matching INI, and resources tracked by the manager, not unrelated files.

Downloads and archive destinations are validated. The manager does not edit saves or distribute game data. Back up anything important before changing your installation.

## Mods Shop and requirements

The shop is for FH2 only and reads the official [FH2Mods](https://fh2mods.com/) catalog. Search or sort by name/creation date, select a mod, inspect its version, author, source, and requirements, then click **Download and install**.

Requirement checks also appear for matched installed mods. Click a dependency to select its shop entry or open its FH2Mods page. Missing, disabled, outdated, and unknown versions are shown separately; an unknown version is not treated as compatible.

Because the API can omit dependencies, the app verifies the selected mod's public Requirements page in the background. Results are reused until catalog refresh. Loading/failure messages are shown instead of incorrectly claiming that an unverified mod has no requirements.

## Language and appearance

Without a saved language preference, the app starts in your supported system language: English, Polish, French, German, Spanish, or Chinese. Other system languages fall back to English. Once you save a language, it always takes priority over the system language.

**FH2Mods** is the default theme. **Classic** is the original Car Pack Studio-inspired look; existing saved choices are preserved.

Open **Settings**, select **General** for language or **Appearance** for theme, click **Save preferences**, and restart. Settings also has **Integrations** and **Updates** sections. Missing translations fall back to English; mod descriptions, names, logs, and upstream diagnostic details are kept as provided.

## Update checks and troubleshooting

Startup refreshes the shop, checks installed-mod updates, and checks for a new version of this app. A newer app release offers to open its download page. The current version is shown at bottom right.

GitHub checks use public release pages, not the anonymous REST API release quota, and need no account or CLI. Successful mod checks are cached for one hour; manual checks and the application's own startup check fetch fresh metadata. GitHub can still throttle public requests: the app shows the retry time and respects it across restarts.

Use **Settings > Updates > Clear cached GitHub checks** for unwanted or invalid release metadata. This does not remove GitHub's retry delay. **Platform Log**, last-run status, and **How to?** provide more troubleshooting information. A missing log is not proof that a mod initialized successfully.

## FH2Mods website links

In **Settings > Integrations**, click **Register FH2Mods links** to register the protocol for your Windows user. A link such as `fh2mods://fh2mods.com/mods/tire-smoke-color` opens the app, selects FH2, and asks you to confirm installation. Links are forwarded to the existing instance if it is already running.

Register again after moving the EXE. Registration points to the persistent EXE, not its temporary unpacked runtime. Only official catalog slugs are accepted; links cannot supply arbitrary commands, paths, or download URLs. Website download-button integration is planned separately.

## Run from source and build

Source development needs Python 3.12 or later on Windows. From the repository root:

```powershell
python -m venv .venv
.\.venv\Scripts\Activate.ps1
python -m pip install -r documents\requirements.txt
python run.py
```

Run tests and build the portable app:

```powershell
python -m unittest discover -s tests -v
python build.py
```

Build output is in `dist\<version>\Anthem Mod Loader`, containing only the single-file EXE, README, and LICENSE. A ZIP with those three files and a local SHA-256 checksum are created in `dist`. Runtime/assets are embedded with PyInstaller's one-file mode. Build output is not committed.

## Contributing

See [contribution.md](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/contribution.md) for branch names, PR expectations, tests, and release workflow. **External contributors' PRs need at least one approving review from a different person.** The sole maintainer can merge their own PRs after validation without a separate reviewer.

Technical details are in [TECHNICAL_SPEC.md](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/TECHNICAL_SPEC.md); source/build dependencies are in [requirements.txt](https://github.com/suderek22/Anthem-Mod-Loader/blob/main/documents/requirements.txt). These developer documents remain in the repository and are not shipped in the release ZIP.
