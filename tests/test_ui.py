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

from PySide6.QtCore import QLocale, QSettings, QTimer, Qt
from PySide6.QtWidgets import QApplication, QMessageBox
from PySide6.QtGui import QImage
from PySide6.QtGui import QMovie
from PySide6.QtTest import QTest

from anthem_mod_loader.github import ReleaseUpdate
from anthem_mod_loader.registry import CatalogMod, ModRequirement
from anthem_mod_loader.platform import InstalledMod
from anthem_mod_loader.ui.main_window import MainWindow, MAX_COVER_BYTES
from anthem_mod_loader import theme
from anthem_mod_loader.i18n import LANGUAGES, set_language, tr


class WindowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = QApplication.instance() or QApplication([])

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        settings = QSettings(str(self.root / "settings.ini"), QSettings.IniFormat)
        settings.setValue("language", "en")
        settings.setValue("theme", "default")
        settings_patch = patch("anthem_mod_loader.ui.main_window.QSettings", return_value=settings)
        settings_constructor = settings_patch.start()
        settings_constructor.NoError = QSettings.NoError
        self.addCleanup(settings_patch.stop)
        self.requirements_patch = patch.object(MainWindow, "_ensure_requirements")
        self.requirements_patch.start()
        self.addCleanup(self.requirements_patch.stop)
        self.addCleanup(set_language, "en")
        self.addCleanup(theme.apply, self.app, "default")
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

    def test_shop_installed_indicator_tracks_installation_and_uninstall(self):
        self.window.catalog = [
            CatalogMod("Sample", "", "", "", "", "Sample.dll", slug="sample"),
            CatalogMod("Other", "", "", "", "", "Other.dll", slug="other"),
        ]
        self.window._sort_catalog()
        row = next(i for i, mod in enumerate(self.window.catalog) if mod.slug == "sample")
        item = self.window.shop_table.item(row, 0)
        self.assertEqual(item.text(), "✓ Sample")
        self.assertEqual(item.foreground().color().name(), theme.GREEN.lower())
        self.assertIn("Installed", item.toolTip())
        other = next(i for i, mod in enumerate(self.window.catalog) if mod.slug == "other")
        self.assertEqual(self.window.shop_table.item(other, 0).text(), "Other")
        with patch("anthem_mod_loader.ui.main_window.QMessageBox.warning", return_value=QMessageBox.Yes):
            self.window.uninstall_selected_mod()
        self.assertEqual(item.text(), "Sample")
        self.assertEqual(item.toolTip(), "")
        (self.root / "fh2-mods" / "Sample.dll").write_bytes(b"installed")
        self.window.refresh_mods()
        self.assertEqual(item.text(), "✓ Sample")
        self.window.game = "Forza Horizon 3"
        self.window._mark_installed_catalog()
        self.assertEqual(item.text(), "Sample")

    def test_settings_topics_and_saved_preferences_survive_restart(self):
        self.assertEqual(
            [self.window.settings_topics.item(i).text() for i in range(4)],
            ["General", "Appearance", "Integrations", "Updates"],
        )
        for row in range(4):
            self.window.settings_topics.setCurrentRow(row)
            self.assertEqual(self.window.settings_stack.currentIndex(), row)
        self.window.language_select.setCurrentIndex(self.window.language_select.findData("pl"))
        self.window.theme_select.setCurrentIndex(self.window.theme_select.findData("fh2mods"))
        with patch("anthem_mod_loader.ui.main_window.QMessageBox.information") as notice:
            self.window.save_preferences()
        self.assertIn("Restart", notice.call_args.args[2])
        self.assertEqual(self.window.tabs.tabText(0), "Installed Mods")
        saved = QSettings(str(self.root / "settings.ini"), QSettings.IniFormat)
        with patch("anthem_mod_loader.ui.main_window.QSettings", return_value=saved):
            restarted = MainWindow(self.root, prompt_for_install=False, automatic_checks=False)
        self.addCleanup(restarted.close)
        self.assertEqual(restarted.tabs.tabText(0), "Zainstalowane mody")
        self.assertEqual(restarted.language_select.currentData(), "pl")
        self.assertEqual(restarted.theme_select.currentData(), "fh2mods")
        self.assertEqual(theme.BG, "#0b0f16")
        self.assertEqual(theme.ACCENT, "#f40072")
        self.assertIn("border-radius: 16px", self.app.styleSheet())
        theme.apply(self.app, "default")
        self.assertEqual(theme.BG, "#2B2D30")
        self.assertEqual(theme.ACCENT, "#ff007d")
        self.assertEqual(self.window.theme_select.itemText(0), "Classic")

    def test_initial_defaults_use_system_language_and_fh2mods(self):
        self.window.settings.remove("language")
        self.window.settings.remove("theme")
        with patch("anthem_mod_loader.i18n.QLocale.system", return_value=QLocale("pl_PL")):
            fresh = MainWindow(self.root, prompt_for_install=False, automatic_checks=False)
        self.addCleanup(fresh.close)
        self.assertEqual(fresh.tabs.tabText(0), "Zainstalowane mody")
        self.assertEqual(fresh.language_select.currentData(), "pl")
        self.assertEqual(fresh.theme_select.currentData(), "fh2mods")
        self.assertEqual(theme.ACCENT, "#f40072")
        with patch("anthem_mod_loader.ui.main_window.QMessageBox.information"):
            fresh.save_preferences()
        with patch("anthem_mod_loader.i18n.QLocale.system", return_value=QLocale("de_DE")):
            restarted = MainWindow(self.root, prompt_for_install=False, automatic_checks=False)
        self.addCleanup(restarted.close)
        self.assertEqual(restarted.language_select.currentData(), "pl")
        self.assertEqual(restarted.tabs.tabText(0), "Zainstalowane mody")

    def test_supported_languages_translate_ui_and_dialog_buttons(self):
        expected = {
            "en": "Installed Mods", "pl": "Zainstalowane mody", "fr": "Mods installés",
            "de": "Installierte Mods", "es": "Mods instalados", "zh": "已安装模组",
        }
        for code in LANGUAGES:
            with self.subTest(language=code):
                self.window.settings.setValue("language", code)
                translated = MainWindow(self.root, prompt_for_install=False, automatic_checks=False)
                try:
                    self.assertEqual(translated.tabs.tabText(0), expected[code])
                    self.assertEqual(translated.mod_count.text(), tr("{p0} mod/loader DLL(s) · {p1}", p0=1, p1="Forza Horizon 2"))
                    dialog = QMessageBox(translated)
                    dialog.setStandardButtons(QMessageBox.Yes | QMessageBox.No | QMessageBox.Cancel)
                    self.assertEqual(dialog.button(QMessageBox.Yes).text().replace("&", ""), tr("Yes"))
                    self.assertEqual(dialog.button(QMessageBox.Cancel).text().replace("&", ""), tr("Cancel"))
                    self.assertIn("English", [translated.language_select.itemText(i) for i in range(6)])
                finally:
                    translated.close()

    def test_preferences_save_failure_is_reported(self):
        with patch.object(self.window.settings, "status", return_value=QSettings.AccessError), patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.warning"
        ) as warning, patch("anthem_mod_loader.ui.main_window.QMessageBox.information") as success:
            self.window.save_preferences()
        self.assertEqual(warning.call_args.args[1], "Could not save preferences")
        success.assert_not_called()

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

    def test_catalog_existing_resources_require_continue_and_preserve_ini(self):
        mod = CatalogMod("Sample", "", "2.0", "https://fh2mods.com/api/mods/sample/download", "", "Sample.dll", slug="sample")
        self.window.catalog = [mod]
        self.window._sort_catalog()
        bank = self.root / "fh2-mods" / "HonkHonk" / "sound.bank"
        bank.parent.mkdir()
        bank.write_bytes(b"old bank")
        ini = self.root / "fh2-mods" / "Sample.ini"
        ini.write_text("custom=1")
        downloads = []
        def download(url, destination):
            downloads.append(destination)
            with zipfile.ZipFile(destination, "w") as output:
                output.writestr("fh2-mods/Sample.dll", b"new dll")
                output.writestr("fh2-mods/Sample.ini", b"default")
                output.writestr("fh2-mods/HonkHonk/sound.bank", b"new bank")
        for proceed in (False, True):
            with self.subTest(proceed=proceed), patch.object(
                self.window, "_start_worker", side_effect=self.run_worker
            ), patch.object(self.window, "_download_catalog_asset", side_effect=download), patch(
                "anthem_mod_loader.ui.main_window.QMessageBox.question", return_value=QMessageBox.Yes
            ), patch.object(self.window, "_confirm_overwrite", return_value=proceed) as confirm:
                self.window.install_catalog_selection()
            self.assertEqual(set(confirm.call_args.args[1]), {"Sample.dll", "HonkHonk/sound.bank"})
            self.assertEqual(bank.read_bytes(), b"new bank" if proceed else b"old bank")
            self.assertEqual((self.root / "fh2-mods" / "Sample.dll").read_bytes(), b"new dll" if proceed else b"old")
            self.assertEqual(ini.read_text(), "custom=1")
            self.assertFalse(downloads[-1].exists())
            self.assertFalse(self.window._installing)

    def test_overwrite_warning_has_continue_and_cancel_default(self):
        observed = []
        def click_continue():
            dialog = self.app.activeModalWidget()
            observed.append(dialog.defaultButton().text())
            next(button for button in dialog.buttons() if button.text() == "Continue").click()
        QTimer.singleShot(0, click_continue)
        self.assertTrue(self.window._confirm_overwrite("Sample", ["Sample.dll"]))
        self.assertEqual(observed, ["Cancel"])

    def test_update_now_overwrites_without_confirmation(self):
        mod = self.window.mods[0]
        self.window.updates[mod.dll_name.casefold()] = ReleaseUpdate("owner/repo", "v2.0", "2.0", "", "")
        with patch.object(self.window, "_run_updates") as update, patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.question"
        ) as prompt, patch.object(self.window, "_confirm_overwrite") as overwrite:
            self.window.update_selected_mod()
        update.assert_called_once()
        prompt.assert_not_called()
        overwrite.assert_not_called()

    def test_window_cannot_close_between_package_preflight_and_install(self):
        self.window.show()
        self.window._installing = True
        try:
            with patch("anthem_mod_loader.ui.main_window.QMessageBox.warning") as warning:
                self.assertFalse(self.window.close())
            warning.assert_called_once()
        finally:
            self.window._installing = False
        self.assertTrue(self.window.close())

    def test_shop_details_show_metadata_and_clickable_themed_source(self):
        mod = CatalogMod("Radio", "", "0.3.2", "", "owner/radio", "", published_at="2026-12-17",
                         author="Creator <One>", source_url="https://github.com/owner/radio")
        self.window.catalog = [mod]
        self.window._sort_catalog()
        self.assertIn("Created: 2026-12-17", self.window.shop_created.text())
        self.assertIn("Author: Creator <One>", self.window.shop_created.text())
        self.assertIn("Latest version: 0.3.2", self.window.shop_created.text())
        self.assertEqual(self.window.shop_created.textFormat(), Qt.PlainText)
        self.assertEqual(self.window.shop_repository.textFormat(), Qt.RichText)
        self.assertTrue(self.window.shop_repository.openExternalLinks())
        self.assertIn('href="https://github.com/owner/radio"', self.window.shop_repository.text())
        self.assertIn("#ff007d", self.window.shop_repository.text())

    def test_requirement_checks_missing_old_satisfied_disabled_and_unknown(self):
        target = CatalogMod("Dependency", "", "2.0", "", "owner/dependency", "Dependency.dll", slug="dependency")
        self.window.catalog = [target]
        requirement = ModRequirement("dependency", "Dependency", "2.0+")
        self.assertIn("Missing", self.window._requirement_status(requirement)[0])
        dependency = InstalledMod("Dependency.dll", "Dependency", "1.9", "", "owner/dependency", True, None)
        self.window.mods.append(dependency)
        self.assertIn("Too old", self.window._requirement_status(requirement)[0])
        dependency.version = "2.0.0"
        self.assertIn("OK", self.window._requirement_status(requirement)[0])
        dependency.enabled = False
        self.assertIn("Disabled", self.window._requirement_status(requirement)[0])
        dependency.enabled = True
        dependency.version = ""
        self.assertIn("unknown", self.window._requirement_status(requirement)[0])
        self.window.root = None
        self.assertIn("Not checked", self.window._requirement_status(requirement)[0])

    def test_requirements_display_for_installed_mod_and_navigate_or_fallback(self):
        requirements = (ModRequirement("dependency", "Dependency", "2.0"), ModRequirement("azimuth", "Azimuth", "1.0.4"))
        mod = CatalogMod("Sample", "", "", "", "", "Sample.dll", slug="sample", requirements=requirements)
        target = CatalogMod("Dependency", "", "", "", "", "Dependency.dll", slug="dependency")
        self.window.catalog = [mod, target]
        self.window._sort_catalog()
        with patch("anthem_mod_loader.ui.main_window.file_version", return_value="1.0.4.0"):
            self.window._show_mod(self.window.mods[0])
        self.assertIn("minimum 2.0", self.window.mod_requirements.text())
        self.assertIn("Missing", self.window.mod_requirements.text())
        self.assertIn("OK: installed 1.0.4.0", self.window.mod_requirements.text())
        self.window.shop_search.setText("Sample")
        self.window.mod_requirements.linkActivated.emit("requirement:dependency")
        self.assertEqual(self.window.tabs.currentIndex(), 1)
        self.assertEqual(self.window.catalog[self.window.shop_table.currentRow()].slug, "dependency")
        self.assertEqual(self.window.shop_search.text(), "")
        with patch("anthem_mod_loader.ui.main_window.QDesktopServices.openUrl", return_value=True) as browser:
            self.window.open_requirement("requirement:azimuth")
        self.assertEqual(browser.call_args.args[0].toString(), "https://fh2mods.com/mods/azimuth")

    def test_website_requirements_fill_empty_api_and_are_cached_until_refresh(self):
        self.requirements_patch.stop()
        mod = CatalogMod("FH2 ANNA EngineControl", "", "", "", "", "Sample.dll", slug="fh2-anna-enginecontrol")
        requirements = (
            ModRequirement("fh2-mod-platform", "fh2 mod platform", "2.9.3"),
            ModRequirement("fh2-anna", "FH2 ANNA", "1.2.6"),
            ModRequirement("fh2-nitrosystem", "FH2 NitroSystem", "2.0.2", False),
        )
        self.window.catalog = [mod]
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.fetch_website_requirements", return_value=requirements
        ) as fetch:
            self.window._sort_catalog()
            self.window._select_catalog_mod()
            self.window._show_mod(self.window.mods[0])
            fetch.assert_called_once_with("fh2-anna-enginecontrol")
            self.assertEqual(mod.requirements, requirements)
            self.assertIn("minimum 2.9.3", self.window.shop_requirements.text())
            self.assertIn("minimum 1.2.6", self.window.mod_requirements.text())
            self.assertIn("[optional]", self.window.shop_requirements.text())
            with patch("anthem_mod_loader.ui.main_window.fetch_catalog", return_value=[mod]):
                self.window.refresh_catalog()
            self.assertEqual(fetch.call_count, 2)

    def test_pending_and_failed_website_check_never_claim_no_requirements(self):
        self.requirements_patch.stop()
        mod = CatalogMod("Engine", "", "", "", "", "", slug="engine")
        self.window.catalog = [mod]
        callbacks = []
        with patch.object(self.window, "_start_worker", side_effect=lambda function, callback, *args, **kwargs: callbacks.append(callback)):
            self.window._sort_catalog()
        self.assertIn("checking", self.window.shop_requirements.text())
        self.assertNotIn("none listed", self.window.shop_requirements.text())
        callbacks[0](None, RuntimeError("offline"))
        self.assertIn("offline", self.window.shop_requirements.text())
        self.assertIn("could not be verified", self.window.shop_requirements.text())
        self.assertNotIn("none listed", self.window.shop_requirements.text())

    def test_stale_website_check_does_not_replace_refreshed_catalog(self):
        self.requirements_patch.stop()
        mod = CatalogMod("Engine", "", "", "", "", "", slug="engine")
        self.window.catalog = [mod]
        callbacks = []
        with patch.object(self.window, "_start_worker", side_effect=lambda function, callback, *args, **kwargs: callbacks.append(callback)):
            self.window._sort_catalog()
        self.window._catalog_revision += 1
        callbacks[0]((ModRequirement("old", "Old"),), None)
        self.assertEqual(mod.requirements, ())

    def test_extra_options_file_version_replaces_bad_cached_tag_and_shows_latest(self):
        (self.root / "winmm.dll").write_bytes(b"loader")
        self.window.version_overrides["winmm.dll"] = "Azimuth_v1.0.4"
        self.window.mod_overrides["winmm.dll"] = {"version": "Azimuth_v1.0.4"}
        with patch("anthem_mod_loader.platform.file_version", return_value="0.6.1.0"):
            self.window.refresh_mods()
        extra = next(mod for mod in self.window.mods if mod.dll_name == "winmm.dll")
        self.assertEqual(extra.version, "0.6.1")
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.latest_release", return_value=None
        ) as latest, patch("anthem_mod_loader.platform.file_version", return_value="0.6.1.0"):
            self.window.check_all_updates()
        self.assertTrue(any(call.args[1] == "0.6.1" for call in latest.call_args_list))
        row = next(index for index, mod in enumerate(self.window.mods) if mod.dll_name == "winmm.dll")
        self.assertEqual(self.window.mod_table.item(row, 1).text(), "0.6.1")
        self.assertEqual(self.window.mod_table.item(row, 4).text(), "Latest")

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

    def test_play_uses_selected_game_arguments_and_launcher_has_none(self):
        for game, identifier in (("Forza Horizon 2", "fh2"), ("Forza Horizon 3", "fh3")):
            with self.subTest(game=game):
                self.window.game = game
                self.window.refresh_game_info()
                self.assertTrue(self.window.play_button.isEnabled())
                with patch("anthem_mod_loader.ui.main_window.subprocess.Popen") as launch:
                    self.window.play_button.click()
                    launch.assert_called_once_with(
                        [str(self.root / "azimuth.exe"), f"--game={identifier}", "--skip-launcher"],
                        cwd=str(self.root),
                    )
        with patch("anthem_mod_loader.ui.main_window.subprocess.Popen") as launch:
            self.window.azimuth_button.click()
        launch.assert_called_once_with([str(self.root / "azimuth.exe")], cwd=str(self.root))
        self.window.game = "Forza Horizon 2 F&F"
        self.window.refresh_game_info()
        self.assertFalse(self.window.play_button.isEnabled())
        self.assertTrue(self.window.azimuth_button.isEnabled())
        self.window.root = None
        self.window.refresh_game_info()
        self.assertFalse(self.window.play_button.isEnabled())
        self.assertFalse(self.window.azimuth_button.isEnabled())

    def test_launch_failure_is_reported(self):
        with patch("anthem_mod_loader.ui.main_window.subprocess.Popen", side_effect=OSError("blocked")), patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.warning"
        ) as warning:
            self.window.play_game()
        self.assertIn("blocked", warning.call_args.args[2])

    def test_settings_ignore_old_endpoint_and_help_tab_exists(self):
        self.window.settings.setValue("registry_url", "https://fh2mods.com/api/registry/v1")
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
            "anthem_mod_loader.ui.main_window.fetch_catalog", return_value=[]
        ) as fetch:
            self.window.refresh_catalog()
        fetch.assert_called_once_with("https://fh2mods.com/api/mods/v1?kind=all")
        self.assertFalse(hasattr(self.window, "registry_edit"))
        self.assertEqual(self.window.tabs.tabText(4), "How to?")

    def test_mod_link_installs_matching_catalog_package_and_resources(self):
        self.window.catalog = [
            CatalogMod("Other", "", "", "", "", "", slug="other"),
            CatalogMod("Tire Smoke Color", "", "1.2", "https://fh2mods.com/api/mods/tire-smoke-color/download",
                       "", "Smoke.dll", slug="tire-smoke-color"),
        ]
        self.window._sort_catalog()
        def download(url, destination):
            with zipfile.ZipFile(destination, "w") as archive:
                archive.writestr("fh2-mods/Smoke.dll", b"smoke")
                archive.writestr("fh2-mods/smoke/colors.json", b'{"color":"pink"}')
        with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch.object(
            self.window, "_download_catalog_asset", side_effect=download
        ), patch("anthem_mod_loader.ui.main_window.QMessageBox.question", return_value=QMessageBox.Yes) as prompt:
            self.window.handle_mod_link("fh2mods://fh2mods.com/mods/tire-smoke-color")
        prompt.assert_called_once()
        self.assertIn("Tire Smoke Color", prompt.call_args.args[2])
        self.assertEqual((self.root / "fh2-mods" / "Smoke.dll").read_bytes(), b"smoke")
        self.assertTrue((self.root / "fh2-mods" / "smoke" / "colors.json").exists())
        self.assertIsNone(self.window._pending_mod_slug)
        self.assertEqual(self.window.tabs.currentIndex(), 1)

    def test_mod_link_waits_for_catalog_and_blocks_game_change(self):
        callbacks = []
        with patch.object(self.window, "_start_worker", side_effect=lambda function, callback, *args, **kwargs: callbacks.append(callback)):
            self.window.refresh_catalog()
            self.window.handle_mod_link("fh2mods://fh2mods.com/mods/tire-smoke-color")
        with patch("anthem_mod_loader.ui.main_window.QMessageBox.warning") as warning:
            self.window.game_select.setCurrentText("Forza Horizon 3")
        warning.assert_called_once()
        self.assertEqual(self.window.game, "Forza Horizon 2")
        mod = CatalogMod("Smoke", "", "", "", "", "", slug="tire-smoke-color")
        with patch.object(self.window, "install_catalog_selection") as install:
            callbacks[0]([mod], None)
        install.assert_called_once()
        self.assertIsNone(self.window._pending_mod_slug)
        self.assertFalse(self.window._catalog_loading)

    def test_mod_link_rejects_unknown_slug_and_catalog_failure(self):
        self.window.catalog = [CatalogMod("Other", "", "", "", "", "", slug="other")]
        self.window._sort_catalog()
        with patch.object(self.window, "install_catalog_selection") as install, patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.warning"
        ) as warning:
            self.window.handle_mod_link("fh2mods://fh2mods.com/mods/missing")
            self.assertIn("missing", warning.call_args.args[2])
            self.window.catalog = []
            with patch.object(self.window, "_start_worker", side_effect=self.run_worker), patch(
                "anthem_mod_loader.ui.main_window.fetch_catalog", side_effect=RuntimeError("offline")
            ):
                self.window.handle_mod_link("fh2mods://fh2mods.com/mods/missing")
            self.assertIn("offline", warning.call_args.args[2])
        install.assert_not_called()
        self.assertIsNone(self.window._pending_mod_slug)

    def test_mod_link_does_not_download_when_confirmation_declined(self):
        self.window.catalog = [CatalogMod("Smoke", "", "", "", "owner/repo", "", slug="smoke")]
        self.window._sort_catalog()
        with patch("anthem_mod_loader.ui.main_window.QMessageBox.question", return_value=QMessageBox.No), patch.object(
            self.window, "_start_worker"
        ) as worker:
            self.window.handle_mod_link("fh2mods://fh2mods.com/mods/smoke")
        worker.assert_not_called()
        self.assertFalse(self.window._handling_mod_link)

    def test_mod_link_switches_from_fh3_and_uses_fh2_installation(self):
        self.window.game = "Forza Horizon 3"
        self.window.game_select.blockSignals(True)
        self.window.game_select.setCurrentText(self.window.game)
        self.window.game_select.blockSignals(False)
        self.window.settings.setValue("azimuth_dir/Forza Horizon 2", str(self.root))
        self.window.catalog = [CatalogMod("Smoke", "", "", "", "", "", slug="smoke")]
        self.window._sort_catalog()
        with patch.object(self.window, "check_all_updates"), patch.object(self.window, "install_catalog_selection") as install:
            self.window.handle_mod_link("fh2mods://fh2mods.com/mods/smoke")
        self.assertEqual(self.window.game, "Forza Horizon 2")
        self.assertEqual(self.window.root, self.root)
        install.assert_called_once()

    def test_invalid_link_and_missing_installation_are_reported(self):
        with patch.object(self.window, "install_catalog_selection") as install, patch(
            "anthem_mod_loader.ui.main_window.QMessageBox.warning"
        ) as warning:
            self.window.handle_mod_link("fh2mods://evil.com/mods/smoke")
            self.assertEqual(warning.call_args.args[1], "Invalid FH2Mods link")
            self.window.root = None
            with patch.object(self.window, "choose_installation"):
                self.window.handle_mod_link("fh2mods://fh2mods.com/mods/smoke")
            self.assertEqual(warning.call_args.args[1], "Installation required")
        install.assert_not_called()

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
