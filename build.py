from __future__ import annotations

import hashlib
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

from anthem_mod_loader import APP_VERSION


ROOT = Path(__file__).resolve().parent
DIST = ROOT / "dist"
RELEASE = DIST / APP_VERSION / "Anthem Mod Loader"
ARCHIVE = DIST / f"AnthemModLoader-{APP_VERSION}-win64.zip"


def main() -> int:
    (ROOT / "build").mkdir(exist_ok=True)
    subprocess.run(
        [
            sys.executable,
            "-m",
            "PyInstaller",
            "--noconfirm",
            "--clean",
            "--windowed",
            "--onefile",
            "--icon",
            str(ROOT / "anthem_mod_loader" / "assets" / "anthem.ico"),
            "--add-data",
            str(ROOT / "anthem_mod_loader" / "assets") + ";anthem_mod_loader\\assets",
            "--distpath",
            str(RELEASE),
            "--name",
            "Anthem Mod Loader",
            "--specpath",
            "build",
            "run.py",
        ],
        cwd=ROOT,
        check=True,
    )
    shutil.copy2(ROOT / "README.md", RELEASE / "README.md")
    shutil.copy2(ROOT / "LICENSE", RELEASE / "LICENSE")
    shipped = ("Anthem Mod Loader.exe", "README.md", "LICENSE")
    if {path.name for path in RELEASE.iterdir()} != set(shipped) or any(
        not (RELEASE / name).is_file() for name in shipped
    ):
        raise RuntimeError("Release must contain only Anthem Mod Loader.exe, README.md and LICENSE.")

    with zipfile.ZipFile(ARCHIVE, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as bundle:
        for name in shipped:
            bundle.write(RELEASE / name, Path(RELEASE.name) / name)

    digest = hashlib.sha256(ARCHIVE.read_bytes()).hexdigest()
    (ARCHIVE.with_suffix(ARCHIVE.suffix + ".sha256")).write_text(
        f"{digest}  {ARCHIVE.name}\n", encoding="ascii"
    )
    print(f"Portable app folder: {RELEASE}")
    print(f"Portable bundle: {ARCHIVE}")
    print(f"SHA-256: {digest}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
