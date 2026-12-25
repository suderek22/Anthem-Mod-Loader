# Anthem Mod Loader

A portable desktop companion for FH2 Mod Platform installations. It can list installed mods, manage the platform's native enable switches, edit adjacent mod INI files, inspect platform logs, check GitHub releases, and browse/install catalog ZIP packages when the FH2Mods registry is available.

## Run from source

1. Install Python 3.12 or later.
2. Run `python -m pip install -r requirements.txt`.
3. Run `python run.py`.
4. Select the Azimuth folder containing `azimuth.exe` and `fh2-mods`.

The app uses PySide6 and follows Car Pack Studio's dark Qt look. Mod enable changes are written to `fh2-mods\platform-disabled.txt` and take effect the next time the game starts. INI edits update the existing file in place.

## Portable Windows build

Run `python build.py`. The folder `dist\Anthem Mod Loader` contains the standalone `Anthem Mod Loader.exe` and its bundled runtime. The build also creates a portable ZIP and SHA-256 checksum in `dist`. Copy the complete folder to another location to use the app.

## Mod management and safety

- The selected Azimuth directory is the only install managed by the app.
- Uninstall removes only the selected mod DLL and matching INI.
- Update archives are limited to the selected mod DLL; an existing INI is preserved.
- Shop packages are restricted to mod DLL/INI payloads in `fh2-mods`; the Azimuth loader/proxy DLLs are excluded.
- Archive paths are checked before installation. The app does not elevate, change game assets, alter saves, or distribute Azimuth or the game.

The requested registry endpoint (`https://fh2mods.com/api/registry/v1`) returned HTTP 410 during development. The shop reports this failure directly instead of inventing catalog entries; the endpoint can be changed in Settings when FH2Mods publishes a replacement.

## Tests

Run `python -m unittest discover -s tests -v`.
