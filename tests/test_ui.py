from __future__ import annotations

import os
import io
import tempfile
import unittest
import zipfile
import base64
from pathlib import Path
from unittest.mock import patch

os.environ["QT_QPA_PLATFORM"] = "offscreen"

from PySide6.QtCore import QSettings
from PySide6.QtWidgets import QApplication, QMessageBox
from PySide6.QtGui import QImage
from PySide6.QtGui import QMovie
from PySide6.QtTest import QTest

from anthem_mod_loader.github import ReleaseUpdate
from anthem_mod_loader.registry import CatalogMod
from anthem_mod_loader.ui.main_window import MainWindow, MAX_COVER_BYTES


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
            CatalogMod("Newest", "", "", "", "", "", slug="newest", published_at="2026-01-01T00:00:00Z", author="Creator"),
            CatalogMod("Unknown", "", "", "", "", "", slug="unknown"),
        ]
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.fetch_catalog", return_value=catalog
        ):
            self.window.refresh_catalog()
        self.assertEqual([mod.name for mod in self.window.catalog], ["Newest", "Older", "Unknown"])
        self.assertEqual(self.window.shop_table.columnCount(), 4)
        self.assertEqual(self.window.shop_table.item(0, 2).text(), "Creator")
        self.assertEqual(self.window.shop_table.item(0, 3).text(), "2026-01-01")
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
        self.assertEqual(self.window.mod_table.item(0, 4).text(), "Latest")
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

    def test_application_update_prompts_once_and_can_open_release(self):
        release = ReleaseUpdate(
            "suderek22/Anthem-Mod-Loader", "v0.3.0", "0.3.0",
            "https://github.com/suderek22/Anthem-Mod-Loader/releases/download/v0.3.0/app.zip", "app.zip",
        )
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.APP_VERSION", "0.2.1"
        ), patch(
            "anthem_mod_loader.ui.main_window.latest_release", return_value=release
        ) as check, patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.question", return_value=QMessageBox.Yes
        ) as prompt, patch(
            "anthem_mod_loader.ui.main_window.QDesktopServices.openUrl"
        ) as browser:
            self.window.check_app_update()
            self.window.check_app_update()
        check.assert_called_with("suderek22/Anthem-Mod-Loader", "0.2.1", force_refresh=True)
        prompt.assert_called_once()
        self.assertIn("0.3.0", prompt.call_args.args[2])
        self.assertIn("0.2.1", prompt.call_args.args[2])
        browser.assert_called_once()
        self.assertEqual(browser.call_args.args[0].toString(), "https://github.com/suderek22/Anthem-Mod-Loader/releases/latest")

    def test_current_application_does_not_prompt(self):
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.latest_release", return_value=None
        ), patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.question"
        ) as prompt:
            self.window.check_app_update()
        prompt.assert_not_called()
        self.assertIn("Latest", self.window.app_version_label.text())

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

    def test_catalog_author_populates_installed_mods_and_is_cached(self):
        catalog = [CatalogMod("Sample", "", "", "", "", "", author="Sample Creator")]
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.fetch_catalog", return_value=catalog
        ):
            self.window.refresh_catalog()
        self.assertEqual(self.window.mod_table.item(0, 2).text(), "Sample Creator")
        self.window.catalog = []
        self.window._load_install_state()
        self.window.refresh_mods()
        self.assertEqual(self.window.mod_table.item(0, 2).text(), "Sample Creator")

    def test_game_pane_reads_selected_title_cover_and_versions(self):
        art = self.root / "data" / "titles" / "4CE1DFAB" / "art" / "arbitrary-device-hash"
        art.mkdir(parents=True)
        image = QImage(40, 40, QImage.Format_RGB32)
        image.fill(0xFF007D)
        image.save(str(art / "tile.png"))
        (art / "AppxManifest.xml").write_text(
            '<Package><Identity Version="2.3.4.5"/><Properties><DisplayName>Forza Horizon 3</DisplayName></Properties></Package>',
            encoding="utf-8",
        )
        self.window.settings.setValue("azimuth_dir/Forza Horizon 3", str(self.root))
        with patch("anthem_mod_loader.platform.file_version", return_value="1.0.4"):
            self.window.game_select.setCurrentText("Forza Horizon 3")
        self.assertEqual(self.window.installed_split.count(), 3)
        self.assertEqual(self.window.game_version.text(), "Game version: 2.3.4.5")
        self.assertEqual(self.window.azimuth_version.text(), "Azimuth version: 1.0.4")
        self.assertFalse(self.window.game_cover.pixmap().isNull())
        self.assertEqual(self.window.game_title_id.text(), "Title: 4CE1DFAB")
        self.window.settings.setValue("azimuth_dir/Forza Horizon 2", str(self.root))
        with patch("anthem_mod_loader.platform.file_version", return_value="1.0.4"), patch.object(
            self.window, "_start_worker"
        ):
            self.window.game_select.setCurrentText("Forza Horizon 2")
        self.assertTrue(self.window.game_cover.pixmap().isNull())
        self.assertEqual(self.window.game_version.text(), "Game version: Unknown")

    def animated_gif(self):
        return base64.b64decode(
            "R0lGODlhAgACAIEAAP8AfQAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQAAwAAACwAAAAAAgAC"
            "AAAIBgABCAQQEAAh+QQBAwABACwAAAAAAgACAIEAEf8AAAAAAAAAAAAIBgABCAQQEAA7"
        )

    def test_gif_cover_animates_and_stops_when_replaced(self):
        self.window.tabs.setCurrentIndex(1)
        self.window._show_cover(self.animated_gif())
        movie = self.window._cover_movie
        self.assertIsNotNone(movie)
        self.assertEqual(movie.state(), QMovie.Running)
        self.window.tabs.setCurrentIndex(0)
        self.assertEqual(movie.state(), QMovie.Paused)
        self.window.tabs.setCurrentIndex(1)
        frames = []
        movie.frameChanged.connect(frames.append)
        QTest.qWait(120)
        self.assertIn(0, frames)
        self.assertIn(1, frames)
        self.window._show_cover(b"invalid image")
        count = len(frames)
        QTest.qWait(60)
        self.assertEqual(len(frames), count)
        self.assertIsNone(self.window._cover_movie)
        self.assertIsNone(self.window._cover_buffer)

    def test_cover_download_accepts_25_mib_and_rejects_one_extra_byte(self):
        url = "https://media.refil.cc/cover.gif"
        self.window.catalog = [CatalogMod("Gif", "", "", "", "", "", cover_url=url)]
        self.window.shop_table.blockSignals(True)
        self.window.shop_table.setRowCount(1)
        self.window.shop_table.selectRow(0)
        self.window.shop_table.blockSignals(False)
        for size in (MAX_COVER_BYTES, MAX_COVER_BYTES + 1):
            with self.subTest(size=size):
                self.window._cover_cache.clear()
                gif = self.animated_gif()
                response = io.BytesIO(gif + bytes(size - len(gif)))
                response.geturl = lambda: url
                with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
                    "anthem_mod_loader.ui.main_window.urllib.request.urlopen", return_value=response
                ), patch.object(self.window, "_show_cover") as show:
                    self.window._load_cover(url)
                if size == MAX_COVER_BYTES:
                    self.assertEqual(len(show.call_args.args[0]), MAX_COVER_BYTES)
                    self.window.tabs.setCurrentIndex(1)
                    self.window._show_cover(show.call_args.args[0])
                    self.assertEqual(self.window._cover_movie.state(), QMovie.Running)
                    self.assertEqual(self.window._cover_movie.frameCount(), 2)
                    self.window._stop_cover()
                    self.app.processEvents()
                else:
                    show.assert_not_called()
                    self.assertIn("25 MiB limit", self.window.shop_cover.text())


if __name__ == "__main__":
    unittest.main()
