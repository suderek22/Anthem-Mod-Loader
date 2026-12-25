from __future__ import annotations

import os
import io
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

os.environ["QT_QPA_PLATFORM"] = "offscreen"

from PySide6.QtCore import QSettings
from PySide6.QtWidgets import QApplication
from PySide6.QtGui import QImage

from anthem_mod_loader.github import ReleaseUpdate
from anthem_mod_loader.registry import CatalogMod
from anthem_mod_loader.ui.main_window import MainWindow


class WindowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = QApplication.instance() or QApplication([])

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        settings = QSettings(str(self.root / "settings.ini"), QSettings.IniFormat)
        settings_patch = patch("anthem_mod_loader.ui.main_window.QSettings", return_value=settings)
        settings_patch.start()
        self.addCleanup(settings_patch.stop)
        (self.root / "azimuth.exe").touch()
        (self.root / "fh2-mods").mkdir()
        (self.root / "fh2-mods" / "Sample.dll").write_bytes(b"old")
        self.window = MainWindow(self.root, prompt_for_install=False, automatic_checks=False)
        self.addCleanup(self.window.close)

    def run_worker(self, function, callback, message, **kwargs):
        try:
            result = function()
        except Exception as error:
            callback(None, error)
        else:
            callback(result, None)

    def test_shop_excludes_launcher_and_sorts_creation_dates(self):
        catalog = [
            CatalogMod("Older", "", "", "", "", "", slug="older", published_at="2025-01-01T00:00:00Z"),
            CatalogMod("Launcher", "", "", "", "", "", kind="launcher"),
            CatalogMod("Newest", "", "", "", "", "", slug="newest", published_at="2026-01-01T00:00:00Z"),
            CatalogMod("Unknown", "", "", "", "", "", slug="unknown"),
        ]
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.fetch_catalog", return_value=catalog
        ):
            self.window.refresh_catalog()
        self.assertEqual([mod.name for mod in self.window.catalog], ["Newest", "Older", "Unknown"])
        self.assertEqual(self.window.shop_table.columnCount(), 3)
        self.assertEqual(self.window.shop_table.item(0, 2).text(), "2026-01-01")
        self.window.shop_sort.setCurrentIndex(1)
        self.assertEqual([mod.name for mod in self.window.catalog], ["Older", "Newest", "Unknown"])

    def test_successful_update_immediately_shows_version_and_latest(self):
        mod = self.window.mods[0]
        update = ReleaseUpdate("owner/repo", "v2.0", "2.0", "https://github.com/asset.zip", "asset.zip")
        def download(release, destination):
            with zipfile.ZipFile(destination, "w") as archive:
                archive.writestr("Sample.dll", b"updated")
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.download_release", side_effect=download
        ):
            self.window._run_updates([(mod, update)])
        self.assertEqual(self.window.mod_table.item(0, 1).text(), "2.0")
        self.assertEqual(self.window.mod_table.item(0, 3).text(), "Latest")
        self.assertIn("Update successful", self.window.update_message.text())
        self.assertEqual((self.root / "fh2-mods" / "Sample.dll").read_bytes(), b"updated")

    def test_startup_runs_all_three_checks(self):
        with patch.object(self.window, "refresh_catalog") as catalog, patch.object(
            self.window, "check_all_updates"
        ) as mods, patch.object(self.window, "check_app_update") as app:
            self.window._startup_checks()
        catalog.assert_called_once()
        mods.assert_called_once()
        app.assert_called_once()

    def test_cover_is_downloaded_decoded_and_cached(self):
        image = QImage(40, 20, QImage.Format_RGB32)
        image.fill(0xFF007D)
        path = self.root / "cover.png"
        image.save(str(path))
        url = "https://media.refil.cc/fh2mods/images/cover.png"
        mod = CatalogMod("Covered", "", "", "", "", "", slug="covered", cover_url=url)
        self.window.catalog = [mod]
        response = io.BytesIO(path.read_bytes())
        response.geturl = lambda: url
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.urllib.request.urlopen", return_value=response
        ) as request:
            self.window._sort_catalog()
            self.window._select_catalog_mod()
        self.assertFalse(self.window.shop_cover.pixmap().isNull())
        request.assert_called_once()


if __name__ == "__main__":
    unittest.main()
