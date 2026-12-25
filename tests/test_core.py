from __future__ import annotations

import tempfile
import unittest
import zipfile
from pathlib import Path

from anthem_mod_loader.github import has_newer_version
from anthem_mod_loader.logs import inspect_mod_health
from anthem_mod_loader.platform import (
    InstalledMod,
    install_mod_archive,
    list_installed_mods,
    set_mod_enabled,
    uninstall_mod,
)


class PlatformTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.mods = self.root / "fh2-mods"
        self.mods.mkdir()
        (self.root / "azimuth.exe").write_bytes(b"")
        (self.mods / "Sample.dll").write_bytes(b"old")
        (self.mods / "Sample.ini").write_text("[sample]\nvalue=1\n", encoding="utf-8")
        (self.mods / "platform-mods.txt").write_text(
            "# metadata\nSample.dll\tSample Mod\t1.2.0\tA description\tsuderek22/Sample\t0\n",
            encoding="utf-8",
        )

    def test_discovery_and_platform_native_toggle_preserve_comments(self):
        (self.mods / "platform-disabled.txt").write_text(
            "# user comment\nOther.dll\n", encoding="utf-8"
        )
        mods = list_installed_mods(self.root)
        self.assertEqual(mods[0].name, "Sample Mod")
        self.assertEqual(mods[0].version, "1.2.0")
        self.assertTrue(mods[0].enabled)

        set_mod_enabled(self.mods, "Sample.dll", enabled=False)
        self.assertIn("sample.dll", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8").casefold())
        self.assertIn("# user comment", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8"))
        self.assertFalse(list_installed_mods(self.root)[0].enabled)
        set_mod_enabled(self.mods, "Sample.dll", enabled=True)
        self.assertNotIn("sample.dll", (self.mods / "platform-disabled.txt").read_text(encoding="utf-8").casefold())

    def test_uninstall_removes_only_matching_ini_and_clears_native_disable_entry(self):
        (self.mods / "platform-disabled.txt").write_text("sample.dll\nKeep.dll\n", encoding="utf-8")
        (self.mods / "Keep.ini").write_text("keep", encoding="utf-8")
        removed = uninstall_mod(self.mods, "Sample.dll")
        self.assertEqual({path.name for path in removed}, {"Sample.dll", "Sample.ini"})
        self.assertTrue((self.mods / "Keep.ini").exists())
        self.assertEqual((self.mods / "platform-disabled.txt").read_text(encoding="utf-8"), "Keep.dll\n")

    def test_log_health_reports_explicit_failure_and_success(self):
        log = self.mods / "platform.log"
        mod = list_installed_mods(self.root)[0]
        log.write_text("12:00:00.000 [Sample Mod] registered successfully\n", encoding="utf-8")
        self.assertEqual(inspect_mod_health(log, mod).status, "OK")
        log.write_text("12:00:00.000 [Sample Mod] error: initialization failed\n", encoding="utf-8")
        health = inspect_mod_health(log, mod)
        self.assertEqual(health.status, "WARNING")
        self.assertIn("initialization failed", health.excerpts[0])

    def test_log_health_ignores_normal_resource_failures_and_zero_error_diagnostics(self):
        log = self.mods / "platform.log"
        mod = list_installed_mods(self.root)[0]
        log.write_text(
            "12:00:00.000 [Sample Mod] registered successfully\n"
            "12:00:01.000 [Sample Mod] diag resource-failedD: asset missing\n"
            "12:00:02.000 [Sample Mod] hooked instruction for diag resource failure A\n"
            "12:00:03.000 [Sample Mod] diag complete error=0\n",
            encoding="utf-8",
        )
        self.assertEqual(inspect_mod_health(log, mod).status, "OK")

    def test_archive_install_updates_only_selected_dll_and_preserves_ini(self):
        archive = self.root / "sample.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("release/Sample.dll", b"new")
            output.writestr("release/Sample.ini", b"[sample]\nvalue=2\n")
            output.writestr("release/README.txt", b"readme")
        result = install_mod_archive(archive, self.mods, "Sample.dll", overwrite_dll=True)
        self.assertEqual(result.installed, ["Sample.dll"])
        self.assertEqual(result.preserved_ini, ["Sample.ini"])
        self.assertEqual((self.mods / "Sample.dll").read_bytes(), b"new")
        self.assertIn("value=1", (self.mods / "Sample.ini").read_text(encoding="utf-8"))

    def test_archive_path_traversal_and_ambiguous_dlls_are_rejected(self):
        traversal = self.root / "traversal.zip"
        with zipfile.ZipFile(traversal, "w") as output:
            output.writestr("../outside.dll", b"bad")
            output.writestr("Sample.dll", b"new")
        with self.assertRaisesRegex(ValueError, "Unsafe relative path"):
            install_mod_archive(traversal, self.mods, overwrite_dll=True)

        ambiguous = self.root / "ambiguous.zip"
        with zipfile.ZipFile(ambiguous, "w") as output:
            output.writestr("One.dll", b"one")
            output.writestr("Two.dll", b"two")
        with self.assertRaisesRegex(ValueError, "multiple mod DLLs"):
            install_mod_archive(ambiguous, self.mods)

    def test_platform_proxy_dll_is_never_installed_from_archive(self):
        archive = self.root / "proxy.zip"
        with zipfile.ZipFile(archive, "w") as output:
            output.writestr("DWrite.dll", b"proxy")
        with self.assertRaisesRegex(ValueError, "installable mod DLL"):
            install_mod_archive(archive, self.mods)


class ReleaseTests(unittest.TestCase):
    def test_version_comparison_handles_v_prefix_and_zero_padding(self):
        self.assertTrue(has_newer_version("v1.3.0", "1.2"))
        self.assertFalse(has_newer_version("1.2.0", "v1.2"))
        self.assertFalse(has_newer_version("1.1.9", "1.2.0"))


if __name__ == "__main__":
    unittest.main()
