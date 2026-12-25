from __future__ import annotations

import os
import re
import tempfile
import zipfile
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


@dataclass
class InstallResult:
    installed: list[str]
    preserved_ini: list[str]


def validate_azimuth(path: str | Path) -> Path:
    root = Path(path).expanduser().resolve()
    if not root.is_dir():
        raise InstallationError(f"Azimuth folder does not exist: {root}")
    if not (root / "azimuth.exe").is_file():
        raise InstallationError("Select the folder containing azimuth.exe.")
    if not (root / "fh2-mods").is_dir():
        raise InstallationError("This Azimuth folder does not contain an fh2-mods folder.")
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


def list_installed_mods(azimuth_dir: str | Path) -> list[InstalledMod]:
    root = Path(azimuth_dir).expanduser().resolve()
    mods_dir = root / "fh2-mods"
    if not mods_dir.is_dir():
        raise InstallationError(f"Missing mod folder: {mods_dir}")
    known = read_metadata(mods_dir)
    disabled = disabled_mods(mods_dir)
    result: list[InstalledMod] = []
    for dll in sorted(mods_dir.glob("*.dll"), key=lambda item: item.name.casefold()):
        values = known.get(dll.name.casefold())
        if values:
            name, version, description, repository, offline_only = values
        else:
            name, version, description, repository, offline_only = dll.stem, "", "", "", False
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
            )
        )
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


def uninstall_mod(mods_dir: Path, dll_name: str) -> list[Path]:
    if Path(dll_name).name != dll_name or not dll_name.casefold().endswith(".dll"):
        raise ValueError("A mod uninstall must use a DLL filename.")
    dll = mods_dir / dll_name
    if not dll.is_file():
        raise FileNotFoundError(dll)
    if (mods_dir / "platform-disabled.txt").exists():
        set_mod_enabled(mods_dir, dll_name, enabled=True)
    removed = [dll]
    dll.unlink()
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
        ini.unlink()
        removed.append(ini)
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


def _archive_basename(name: str) -> str | None:
    normalized = name.replace("\\", "/")
    path = PurePosixPath(normalized)
    if path.is_absolute() or re.match(r"^[A-Za-z]:", normalized):
        raise ValueError(f"Unsafe absolute path in archive: {name}")
    if any(part in ("..", ".") for part in path.parts):
        raise ValueError(f"Unsafe relative path in archive: {name}")
    basename = path.name
    if basename.casefold().endswith((".dll", ".ini")):
        return basename
    return None


def install_mod_archive(
    archive_path: Path,
    mods_dir: Path,
    required_dll: str | None = None,
    overwrite_dll: bool = False,
) -> InstallResult:
    if required_dll and (Path(required_dll).name != required_dll or not required_dll.casefold().endswith(".dll")):
        raise ValueError("The requested mod must be a DLL filename.")
    with zipfile.ZipFile(archive_path) as archive:
        payload: dict[str, tuple[zipfile.ZipInfo, str]] = {}
        expanded_size = 0
        for info in archive.infolist():
            if info.is_dir():
                continue
            expanded_size += info.file_size
            if info.file_size > 200 * 1024 * 1024 or expanded_size > 200 * 1024 * 1024:
                raise ValueError("Archive expands beyond the 200 MiB safety limit.")
            basename = _archive_basename(info.filename)
            if basename is None:
                continue
            if basename.casefold() in {"dwrite.dll", "d3dcompiler_47.dll", "winmm.dll"}:
                continue
            key = basename.casefold()
            if key in payload:
                raise ValueError(f"Archive contains duplicate managed filename: {basename}")
            payload[key] = (info, basename)

        dlls = {key: item for key, item in payload.items() if item[1].casefold().endswith(".dll")}
        if required_dll:
            requested = required_dll.casefold()
            if requested not in dlls:
                raise ValueError(f"Archive does not contain {required_dll}.")
            dlls = {requested: dlls[requested]}
        if not dlls:
            raise ValueError("Archive does not contain an installable mod DLL.")
        if len(dlls) != 1:
            raise ValueError("Archive contains multiple mod DLLs; select a specific mod package.")

        selected: dict[str, tuple[zipfile.ZipInfo, str]] = dict(dlls)
        for key, (info, name) in payload.items():
            if name.casefold().endswith(".ini") and Path(name).stem.casefold() in {
                Path(item[1]).stem.casefold() for item in dlls.values()
            }:
                selected[key] = (info, name)
        targets = {key: mods_dir / item[1] for key, item in selected.items()}
        for key, target in targets.items():
            is_dll = key in dlls
            if target.exists() and is_dll and not overwrite_dll:
                raise FileExistsError(f"{target.name} is already installed.")
        mods_dir.mkdir(parents=True, exist_ok=True)
        staged: list[tuple[Path, Path, bool]] = []
        preserved_ini: list[str] = []
        try:
            for key, (info, _) in selected.items():
                target = targets[key]
                if target.exists() and target.suffix.casefold() == ".ini":
                    preserved_ini.append(target.name)
                    continue
                fd, temp_name = tempfile.mkstemp(prefix=f".{target.name}.", suffix=".tmp", dir=mods_dir)
                temp_path = Path(temp_name)
                staged.append((temp_path, target, key in dlls))
                with os.fdopen(fd, "wb") as stream, archive.open(info) as source:
                    while chunk := source.read(1024 * 1024):
                        stream.write(chunk)
            for temp_path, target, _ in staged:
                os.replace(temp_path, target)
        except Exception:
            for temp_path, _, _ in staged:
                temp_path.unlink(missing_ok=True)
            raise
        return InstallResult(
            installed=[target.name for _, target, is_dll in staged if is_dll],
            preserved_ini=preserved_ini,
        )
