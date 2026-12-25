from __future__ import annotations

import os
import json
import re
import stat
import tempfile
import zipfile
import ctypes
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path, PurePosixPath


class InstallationError(ValueError):
    pass


@dataclass
class InstalledMod:
    dll_name: str
    name: str
    version: str
    description: str
    repository: str
    enabled: bool
    ini_path: Path | None
    offline_only: bool = False
    root_loader: bool = False
    author: str = ""


GAMES = {
    "Forza Horizon 2": ("fh2-mods", "Trinculo54/fh2-mod-platform"),
    "Forza Horizon 2 F&F": ("fh2-mods", "Trinculo54/fh2-mod-platform"),
    "Forza Horizon 3": ("fh3-mods", "Levilente/FH3_ModPlatform"),
}
EXTRA_OPTIONS_REPOSITORY = "RokkuDayo/ForzaHorizon2_ExtraOptions"
GAME_TITLE_IDS = {"Forza Horizon 2": "1A96545B", "Forza Horizon 3": "4CE1DFAB"}


@dataclass
class GameInfo:
    version: str
    azimuth_version: str
    cover_path: Path | None
    title_id: str = ""


def file_version(path: Path) -> str:
    if os.name != "nt" or not path.is_file():
        return ""
    api = ctypes.WinDLL("version", use_last_error=True)
    api.GetFileVersionInfoSizeW.argtypes = [ctypes.c_wchar_p, ctypes.c_void_p]
    api.GetFileVersionInfoSizeW.restype = ctypes.c_uint32
    api.GetFileVersionInfoW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
    api.GetFileVersionInfoW.restype = ctypes.c_int
    api.VerQueryValueW.argtypes = [
        ctypes.c_void_p, ctypes.c_wchar_p, ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(ctypes.c_uint),
    ]
    api.VerQueryValueW.restype = ctypes.c_int
    size = api.GetFileVersionInfoSizeW(str(path), None)
    if not size:
        error = ctypes.get_last_error()
        if error in (0, 193, 1812, 1813, 1814, 1815):
            return ""
        raise ctypes.WinError(error)
    data = ctypes.create_string_buffer(size)
    if not api.GetFileVersionInfoW(str(path), 0, size, data):
        raise ctypes.WinError(ctypes.get_last_error())
    value, length = ctypes.c_void_p(), ctypes.c_uint()
    if not api.VerQueryValueW(data, "\\", ctypes.byref(value), ctypes.byref(length)):
        raise ctypes.WinError(ctypes.get_last_error())
    if length.value < 52:
        raise ValueError(f"Incomplete file version resource: {path}")
    info = ctypes.cast(value, ctypes.POINTER(ctypes.c_uint32))
    if info[0] != 0xFEEF04BD:
        raise ValueError(f"Invalid file version resource: {path}")
    return ".".join(str(part) for word in (info[2], info[3]) for part in (word >> 16, word & 0xFFFF))


def read_game_info(root: Path, game: str) -> GameInfo:
    info = GameInfo("", file_version(root / "azimuth.exe"), None, GAME_TITLE_IDS.get(game, ""))
    titles = root / "data" / "titles"
    folders = [titles / info.title_id] if info.title_id else sorted(titles.glob("*"))
    for folder in folders:
        for art in sorted((folder / "art").glob("*"), key=lambda path: path.stat().st_mtime_ns, reverse=True):
            if not art.is_dir():
                continue
            manifest = art / "AppxManifest.xml"
            tile = art / "tile.png"
            if not manifest.is_file() and not tile.is_file():
                continue
            version, name = "", ""
            if manifest.is_file():
                try:
                    package = ET.parse(manifest).getroot()
                except ET.ParseError as error:
                    raise ValueError(f"Could not read game metadata {manifest}: {error}") from error
                for element in package.iter():
                    tag = element.tag.rsplit("}", 1)[-1]
                    if tag == "Identity":
                        version = element.get("Version", "")
                    elif tag == "DisplayName" and element.text:
                        name = element.text.casefold()
            if not info.title_id and not ("fast" in name and "furious" in name):
                continue
            info.title_id = folder.name
            info.version = version
            if tile.is_file():
                info.cover_path = tile
            return info
    return info


def loader_definitions(game: str) -> list[tuple[str, str, str]]:
    platform_dll = "DINPUT8.dll" if game == "Forza Horizon 3" else "DWrite.dll"
    return [
        (platform_dll, "FH3 Mod Platform" if game == "Forza Horizon 3" else "FH2 Mod Platform", GAMES[game][1]),
        ("winmm.dll", "Extra Options", EXTRA_OPTIONS_REPOSITORY),
    ]


@dataclass
class InstallResult:
    installed: list[str]
    preserved_ini: list[str]
    files: list[str]
    removed_files: list[str]


def validate_azimuth(path: str | Path) -> Path:
    root = Path(path).expanduser().resolve()
    if not root.is_dir():
        raise InstallationError(f"Azimuth folder does not exist: {root}")
    if not (root / "azimuth.exe").is_file():
        raise InstallationError("Select the folder containing azimuth.exe.")
    return root


def _read_lines(path: Path) -> list[str]:
    if not path.is_file():
        return []
    return path.read_text(encoding="utf-8-sig", errors="replace").splitlines()


def read_metadata(mods_dir: Path) -> dict[str, tuple[str, str, str, str, bool]]:
    path = mods_dir / "platform-mods.txt"
    metadata: dict[str, tuple[str, str, str, str, bool]] = {}
    for line in _read_lines(path):
        if not line or line.startswith("#") or line.startswith("|"):
            continue
        fields = line.split("\t", 5)
        if len(fields) < 2 or not fields[0].lower().endswith(".dll"):
            continue
        fields += [""] * (6 - len(fields))
        dll, name, version, description, repository, offline_only = fields
        metadata[dll.casefold()] = (
            name or Path(dll).stem,
            version,
            description,
            repository,
            offline_only.strip() == "1",
        )
    return metadata


def disabled_mods(mods_dir: Path) -> set[str]:
    return {
        line.strip().casefold()
        for line in _read_lines(mods_dir / "platform-disabled.txt")
        if line.strip() and not line.lstrip().startswith("#")
    }


def list_installed_mods(azimuth_dir: str | Path, game: str = "Forza Horizon 2") -> list[InstalledMod]:
    root = Path(azimuth_dir).expanduser().resolve()
    mods_dir = root / GAMES[game][0]
    known = read_metadata(mods_dir)
    disabled = disabled_mods(mods_dir)
    result: list[InstalledMod] = []
    for dll in sorted(mods_dir.glob("*.dll"), key=lambda item: item.name.casefold()):
        values = known.get(dll.name.casefold())
        if values:
            name, version, description, repository, offline_only = values
        else:
            name, version, description, repository, offline_only = dll.stem, "", "", "", False
        if not version:
            version = file_version(dll)
            if version.count(".") == 3:
                version = version.removesuffix(".0")
        ini_path = next(
            (
                item
                for item in mods_dir.iterdir()
                if item.is_file() and item.suffix.casefold() == ".ini"
                and item.stem.casefold() == dll.stem.casefold()
            ),
            None,
        )
        result.append(
            InstalledMod(
                dll.name,
                name,
                version,
                description,
                repository,
                dll.name.casefold() not in disabled,
                ini_path,
                offline_only,
                author=repository.split("/", 1)[0] if repository else "",
            )
        )
    for dll_name, name, repository in loader_definitions(game):
        dll = root / dll_name
        if game == "Forza Horizon 3" and not dll.is_file() and (root / "DWrite.dll").is_file():
            # Legacy FH3 packages used DWrite; do not mistake a known FH2 loader for FH3.
            log = mods_dir / "platform.log"
            if log.is_file() and "loaded as dwrite.dll" in log.read_text(encoding="utf-8", errors="replace").casefold():
                dll = root / "DWrite.dll"
        if dll.is_file():
            ini = root / (("FH3_ExtraOptions.ini" if game == "Forza Horizon 3" else "FH2_ExtraOptions.ini") if dll_name == "winmm.dll" else f"{dll.stem}.ini")
            version = ""
            log = mods_dir / "platform.log"
            if dll_name != "winmm.dll" and log.is_file():
                match = re.search(r"FH[23] Mod Platform ([0-9.]+)", log.read_text(encoding="utf-8", errors="replace"))
                if match:
                    version = match.group(1)
            if not version:
                version = file_version(dll)
                if version.count(".") == 3:
                    version = version.removesuffix(".0")
            result.append(InstalledMod(dll.name, name, version, "Azimuth root loader", repository, True, ini if ini.is_file() else None, root_loader=True, author=repository.split("/", 1)[0]))
    return result


def set_mod_enabled(mods_dir: Path, dll_name: str, enabled: bool) -> None:
    if Path(dll_name).name != dll_name or not dll_name.casefold().endswith(".dll"):
        raise ValueError("A mod toggle must use a DLL filename.")
    if not (mods_dir / dll_name).is_file():
        raise FileNotFoundError(mods_dir / dll_name)
    path = mods_dir / "platform-disabled.txt"
    lines = _read_lines(path)
    preserved = [line for line in lines if line.strip() and line.lstrip().startswith("#")]
    entries: dict[str, str] = {}
    for line in lines:
        item = line.strip()
        if item and not item.startswith("#"):
            entries.setdefault(item.casefold(), item)
    key = dll_name.casefold()
    if enabled:
        entries.pop(key, None)
    else:
        entries[key] = dll_name.lower()
    updated = preserved + sorted(entries.values(), key=str.casefold)
    if not preserved and not path.exists():
        updated.insert(0, "# DLLs in fh2-mods turned off on the MODS tab; the platform doesn't load them.")
    text = "\n".join(updated) + ("\n" if updated else "")
    _atomic_write(path, text.encode("utf-8"))


def save_ini(path: Path, text: str) -> None:
    if path.suffix.casefold() != ".ini" or not path.is_file():
        raise ValueError("Only an existing mod INI file can be edited.")
    _atomic_write(path, text.encode("utf-8"))


def uninstall_mod(mods_dir: Path, dll_name: str, manifest_dir: Path | None = None, ini_path: Path | None = None) -> list[Path]:
    if Path(dll_name).name != dll_name or not dll_name.casefold().endswith(".dll"):
        raise ValueError("A mod uninstall must use a DLL filename.")
    dll = mods_dir / dll_name
    if not dll.is_file():
        raise FileNotFoundError(dll)
    if (mods_dir / "platform-disabled.txt").exists():
        set_mod_enabled(mods_dir, dll_name, enabled=True)
    owned = _read_asset_manifest(manifest_dir, dll_name) if manifest_dir else set()
    candidates = {PurePosixPath(dll_name)}
    ini = next(
        (
            item
            for item in mods_dir.iterdir()
            if item.is_file() and item.suffix.casefold() == ".ini"
            and item.stem.casefold() == Path(dll_name).stem.casefold()
        ),
        None,
    )
    if ini:
        candidates.add(PurePosixPath(ini.name))
    if ini_path:
        if ini_path.parent.resolve() != mods_dir.resolve() or ini_path.suffix.casefold() != ".ini":
            raise ValueError("The selected INI must be adjacent to the mod DLL.")
        candidates.add(PurePosixPath(ini_path.name))
    candidates.update(PurePosixPath(item) for item in owned)
    removed: list[Path] = []
    for relative in sorted(candidates, key=lambda item: (len(item.parts), str(item).casefold())):
        target = _safe_target_path(mods_dir, relative)
        if target.is_file():
            target.unlink()
            removed.append(target)
        _remove_empty_parents(target.parent, mods_dir)
    if manifest_dir:
        manifest = _manifest_path(manifest_dir, dll_name)
        manifest.unlink(missing_ok=True)
    return removed


def _atomic_write(path: Path, contents: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(contents)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temp_name, path)
    except Exception:
        try:
            os.unlink(temp_name)
        except FileNotFoundError:
            pass
        raise


def _safe_archive_parts(name: str) -> tuple[str, ...]:
    normalized = name.replace("\\", "/")
    path = PurePosixPath(normalized)
    if path.is_absolute() or re.match(r"^[A-Za-z]:", normalized):
        raise ValueError(f"Unsafe absolute path in archive: {name}")
    if any(
        part in ("..", ".")
        or ":" in part
        or part.endswith((" ", "."))
        for part in path.parts
    ):
        raise ValueError(f"Unsafe relative path in archive: {name}")
    return path.parts


_PLATFORM_FILES = {
    "platform-disabled.txt",
    "platform-online.txt",
    "platform-mods.txt",
    "platform-seen.txt",
    "platform-session.json",
    "platform.log",
    "platform-tables.txt",
    "platform-db.txt",
    "platform-files.txt",
    "platform-language.ini",
}
_PROXY_DLLS = {"dwrite.dll", "d3dcompiler_47.dll", "winmm.dll", "dinput8.dll"}


def _manifest_path(manifest_dir: Path, dll_name: str) -> Path:
    import hashlib

    digest = hashlib.sha256(dll_name.casefold().encode("utf-8")).hexdigest()
    return manifest_dir / f"{digest}.json"


def _read_asset_manifest(manifest_dir: Path, dll_name: str) -> set[str]:
    path = _manifest_path(manifest_dir, dll_name)
    if not path.is_file():
        return set()
    try:
        payload = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise ValueError(f"Could not read the managed-file manifest for {dll_name}: {error}") from error
    if (
        not isinstance(payload, dict)
        or not isinstance(payload.get("dll"), str)
        or payload["dll"].casefold() != dll_name.casefold()
    ):
        raise ValueError(f"The managed-file manifest for {dll_name} is invalid.")
    files = payload.get("files")
    if not isinstance(files, list) or any(not isinstance(item, str) for item in files):
        raise ValueError(f"The managed-file manifest for {dll_name} is invalid.")
    result = set()
    for item in files:
        parts = _safe_archive_parts(item)
        if parts:
            result.add(PurePosixPath(*parts).as_posix())
    return result


def _safe_target_path(mods_dir: Path, relative: PurePosixPath) -> Path:
    parts = _safe_archive_parts(relative.as_posix())
    if not parts:
        raise ValueError("An empty package path is not valid.")
    root = mods_dir.resolve()
    target = mods_dir.joinpath(*parts)
    if not target.resolve(strict=False).is_relative_to(root):
        raise ValueError(f"Managed file path escapes fh2-mods: {relative}")
    return target


def _remove_empty_parents(start: Path, root: Path) -> None:
    current = start
    while current != root and current.is_relative_to(root):
        try:
            current.rmdir()
        except OSError:
            break
        current = current.parent


def _package_payload(
    archive: zipfile.ZipFile,
    required_dll: str | None,
    root_loader: bool = False,
    mod_folder: str = "fh2-mods",
) -> tuple[dict[str, tuple[zipfile.ZipInfo, PurePosixPath, bool]], str]:
    files: dict[str, tuple[zipfile.ZipInfo, PurePosixPath, bool]] = {}
    root_dlls: dict[str, tuple[zipfile.ZipInfo, PurePosixPath, bool]] = {}
    expanded_size = 0
    for info in archive.infolist():
        if info.is_dir():
            continue
        expanded_size += info.file_size
        if info.file_size > 200 * 1024 * 1024 or expanded_size > 200 * 1024 * 1024:
            raise ValueError("Archive expands beyond the 200 MiB safety limit.")
        if info.flag_bits & 0x1:
            raise ValueError("Encrypted mod archives are not supported.")
        if stat.S_ISLNK(info.external_attr >> 16):
            raise ValueError(f"Symbolic links are not allowed in mod archives: {info.filename}")
        parts = _safe_archive_parts(info.filename)
        if not parts:
            continue
        companion = root_loader and parts[-1].casefold() == "d3dcompiler_47.dll"
        if parts[-1].casefold() in _PROXY_DLLS and not (root_loader and parts[-1].casefold() == (required_dll or "").casefold()) and not companion:
            continue
        folded = [part.casefold() for part in parts]
        if root_loader:
            if (required_dll or "").casefold() == "winmm.dll" and "mods" in folded:
                relative = PurePosixPath(*parts[folded.index("mods"):])
            elif mod_folder in folded:
                relative = PurePosixPath(*parts[folded.index(mod_folder):])
                if relative.name.casefold() in _PLATFORM_FILES and relative.suffix.casefold() != ".ini":
                    continue
            elif parts[-1].casefold() == (required_dll or "").casefold() or companion or (
                len(parts) <= 2 and parts[-1].casefold().endswith(".ini")
            ):
                relative = PurePosixPath(parts[-1])
            else:
                continue
            key = relative.as_posix().casefold()
            if key in files:
                raise ValueError(f"Archive contains duplicate package path: {relative}")
            entry = (info, relative, len(relative.parts) == 1 and relative.name.casefold() == (required_dll or "").casefold())
            files[key] = entry
            if entry[2]:
                root_dlls[key] = entry
        elif mod_folder in folded:
            marker = folded.index(mod_folder)
            relative_parts = parts[marker + 1 :]
            if not relative_parts:
                continue
            if len(relative_parts) == 1 and relative_parts[0].casefold() in _PLATFORM_FILES:
                continue
            relative = PurePosixPath(*relative_parts)
            is_primary = len(relative_parts) == 1 and relative.suffix.casefold() == ".dll"
            key = relative.as_posix().casefold()
            entry = (info, relative, is_primary)
            if key in files:
                raise ValueError(f"Archive contains duplicate fh2-mods path: {relative}")
            files[key] = entry
            if is_primary:
                root_dlls[relative.name.casefold()] = entry
        elif len(parts) <= 2 and Path(parts[-1]).suffix.casefold() in {".dll", ".ini"}:
            relative = PurePosixPath(parts[-1])
            is_primary = relative.suffix.casefold() == ".dll"
            key = relative.as_posix().casefold()
            entry = (info, relative, is_primary)
            if key in files:
                raise ValueError(f"Archive contains duplicate package path: {relative}")
            files[key] = entry
            if is_primary:
                root_dlls[relative.name.casefold()] = entry

    if required_dll:
        primary_key = required_dll.casefold()
        if primary_key not in root_dlls:
            raise ValueError(f"Archive does not contain {required_dll} at the fh2-mods root.")
    else:
        if not root_dlls:
            raise ValueError("Archive does not contain an installable mod DLL.")
        if len(root_dlls) > 1:
            raise ValueError("Archive contains multiple mod DLLs; specify the target DLL.")
        primary_key = next(iter(root_dlls))

    primary = root_dlls[primary_key]
    primary_stem = Path(primary[1].name).stem.casefold()
    selected: dict[str, tuple[zipfile.ZipInfo, PurePosixPath, bool]] = {}
    for key, entry in files.items():
        info, relative, is_primary = entry
        is_nested_asset = len(relative.parts) > 1 and mod_folder in [
            part.casefold() for part in _safe_archive_parts(info.filename)
        ]
        is_related_ini = relative.suffix.casefold() == ".ini" and Path(relative.name).stem.casefold() == primary_stem
        if root_loader or key == primary_key or is_nested_asset or is_related_ini or (
            mod_folder in [part.casefold() for part in _safe_archive_parts(info.filename)]
            and not is_primary
        ):
            selected[key] = entry
    if primary_key not in selected:
        selected[primary_key] = primary
    return selected, primary[1].name


def archive_conflicts(
    archive_path: Path,
    mods_dir: Path,
    required_dll: str | None = None,
    root_loader: bool = False,
    mod_folder: str = "fh2-mods",
) -> list[str]:
    with zipfile.ZipFile(archive_path) as archive:
        selected, _ = _package_payload(archive, required_dll, root_loader, mod_folder)
        return [
            relative.as_posix()
            for _, relative, _ in selected.values()
            if (target := _safe_target_path(mods_dir, relative)).exists()
            and target.suffix.casefold() != ".ini"
        ]


def install_mod_archive(
    archive_path: Path,
    mods_dir: Path,
    required_dll: str | None = None,
    overwrite_dll: bool = False,
    manifest_dir: Path | None = None,
    root_loader: bool = False,
    mod_folder: str = "fh2-mods",
) -> InstallResult:
    if required_dll and (Path(required_dll).name != required_dll or not required_dll.casefold().endswith(".dll")):
        raise ValueError("The requested mod must be a DLL filename.")
    with zipfile.ZipFile(archive_path) as archive:
        selected, primary_dll = _package_payload(archive, required_dll, root_loader, mod_folder)
        previous = _read_asset_manifest(manifest_dir, primary_dll) if manifest_dir else set()
        targets = {
            key: _safe_target_path(mods_dir, entry[1])
            for key, entry in selected.items()
        }
        for key, target in targets.items():
            if not target.exists() or target.suffix.casefold() == ".ini":
                continue
            if not overwrite_dll:
                raise FileExistsError(f"{target.relative_to(mods_dir)} is already present in fh2-mods.")
        mods_dir.mkdir(parents=True, exist_ok=True)
        staged: list[tuple[Path, Path, str]] = []
        preserved_ini: list[str] = []
        owned: set[str] = set()
        if manifest_dir:
            for item in previous:
                if PurePosixPath(item).suffix.casefold() == ".ini":
                    target = _safe_target_path(mods_dir, PurePosixPath(item))
                    if target.is_file():
                        owned.add(item)
        try:
            for key, (info, relative, _) in selected.items():
                target = targets[key]
                if target.exists() and target.suffix.casefold() == ".ini":
                    rel_name = relative.as_posix()
                    preserved_ini.append(rel_name)
                    if rel_name in previous:
                        owned.add(rel_name)
                    continue
                target.parent.mkdir(parents=True, exist_ok=True)
                if not target.parent.resolve().is_relative_to(mods_dir.resolve()):
                    raise ValueError(f"Package destination escapes fh2-mods: {relative}")
                fd, temp_name = tempfile.mkstemp(prefix=f".{target.name}.", suffix=".tmp", dir=target.parent)
                temp_path = Path(temp_name)
                staged.append((temp_path, target, relative.as_posix()))
                with os.fdopen(fd, "wb") as stream, archive.open(info) as source:
                    while chunk := source.read(1024 * 1024):
                        stream.write(chunk)
                        if stream.tell() > 200 * 1024 * 1024:
                            raise ValueError("An archive file expands beyond the 200 MiB safety limit.")
                owned.add(relative.as_posix())
            for temp_path, target, _ in staged:
                os.replace(temp_path, target)
            if manifest_dir:
                for stale in sorted(previous - owned, key=str.casefold):
                    target = _safe_target_path(mods_dir, PurePosixPath(stale))
                    if target.is_file():
                        target.unlink()
                    _remove_empty_parents(target.parent, mods_dir)
                manifest_dir.mkdir(parents=True, exist_ok=True)
                manifest = {"dll": primary_dll, "files": sorted(owned, key=str.casefold)}
                _atomic_write(
                    _manifest_path(manifest_dir, primary_dll),
                    json.dumps(manifest, indent=2).encode("utf-8"),
                )
        except Exception:
            for temp_path, _, _ in staged:
                temp_path.unlink(missing_ok=True)
            raise
        return InstallResult(
            installed=[primary_dll],
            preserved_ini=preserved_ini,
            files=[relative for _, _, relative in staged],
            removed_files=sorted(previous - owned, key=str.casefold),
        )
