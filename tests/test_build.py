import hashlib
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import build


class BuildTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.release = self.root / "dist" / "0.4.0" / "Anthem Mod Loader"
        self.archive = self.root / "dist" / "AnthemModLoader-0.4.0-win64.zip"
        (self.root / "README.md").write_text("Usage instructions", encoding="utf-8")
        (self.root / "LICENSE").write_text("Project license", encoding="utf-8")
        paths = patch.multiple(
            build, ROOT=self.root, DIST=self.root / "dist",
            RELEASE=self.release, ARCHIVE=self.archive,
        )
        paths.start()
        self.addCleanup(paths.stop)

    def compile(self, command, **kwargs):
        self.assertIn("--onefile", command)
        destination = Path(command[command.index("--distpath") + 1])
        destination.mkdir(parents=True)
        (destination / "Anthem Mod Loader.exe").write_bytes(b"MZtest")

    def test_release_ships_only_executable_readme_and_license(self):
        with patch("build.subprocess.run", side_effect=self.compile):
            self.assertEqual(build.main(), 0)
        with zipfile.ZipFile(self.archive) as archive:
            self.assertEqual(set(archive.namelist()), {
                "Anthem Mod Loader/Anthem Mod Loader.exe",
                "Anthem Mod Loader/README.md",
                "Anthem Mod Loader/LICENSE",
            })
            self.assertEqual(archive.read("Anthem Mod Loader/LICENSE"), b"Project license")
        expected = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        self.assertEqual(self.archive.with_suffix(".zip.sha256").read_text().split()[0], expected)

    def test_unexpected_runtime_folder_prevents_release_packaging(self):
        def compile_with_leftovers(command, **kwargs):
            self.compile(command, **kwargs)
            (self.release / "_internal").mkdir()
        with patch("build.subprocess.run", side_effect=compile_with_leftovers):
            with self.assertRaisesRegex(RuntimeError, "Release must contain only"):
                build.main()
        self.assertFalse(self.archive.exists())
