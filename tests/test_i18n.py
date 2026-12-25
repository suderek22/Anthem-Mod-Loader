import unittest
import tempfile
from pathlib import Path
from unittest.mock import patch

from PySide6.QtCore import QLocale, QSettings

from anthem_mod_loader import i18n


class TranslationTests(unittest.TestCase):
    def tearDown(self):
        i18n.set_language("en")

    def test_unsupported_language_and_missing_translation_fall_back_to_english(self):
        i18n.set_language("unknown")
        self.assertEqual(i18n.tr("Update {p0}", p0="1.2"), "Update 1.2")
        i18n.set_language("pl")
        self.assertEqual(i18n.tr("Untranslated message: {value}", value="detail"), "Untranslated message: detail")
        with patch.object(i18n, "_translations", {"Update {p0}": ["", "", "", "", ""]}):
            self.assertEqual(i18n.tr("Update {p0}", p0="1.2"), "Update 1.2")

    def test_invalid_translation_placeholders_are_reported(self):
        with patch.object(i18n, "_translations", None), patch(
            "anthem_mod_loader.i18n.Path.read_text",
            return_value='{"Version {value}": ["Wersja", "Version", "Version", "Versión", "版本"]}',
        ):
            with self.assertRaisesRegex(ValueError, "placeholders differ"):
                i18n.set_language("pl")

    def test_system_language_handles_supported_regions_and_english_fallback(self):
        with tempfile.TemporaryDirectory() as temp:
            settings = QSettings(str(Path(temp) / "settings.ini"), QSettings.IniFormat)
            for locale, expected in {
                "pl_PL": "pl", "fr_CA": "fr", "de_AT": "de", "es_MX": "es",
                "zh_TW": "zh", "en_GB": "en", "it_IT": "en", "C": "en",
            }.items():
                with self.subTest(locale=locale), patch(
                    "anthem_mod_loader.i18n.QLocale.system", return_value=QLocale(locale)
                ):
                    self.assertEqual(i18n.preferred_language(settings), expected)

    def test_saved_language_overrides_system_language_including_english(self):
        with tempfile.TemporaryDirectory() as temp:
            settings = QSettings(str(Path(temp) / "settings.ini"), QSettings.IniFormat)
            with patch("anthem_mod_loader.i18n.QLocale.system") as system:
                for saved, expected in (("en", "en"), ("fr", "fr"), ("invalid", "en")):
                    settings.setValue("language", saved)
                    self.assertEqual(i18n.preferred_language(settings), expected)
                system.assert_not_called()

    def test_system_ui_language_takes_priority_over_regional_format(self):
        with tempfile.TemporaryDirectory() as temp:
            settings = QSettings(str(Path(temp) / "settings.ini"), QSettings.IniFormat)
            with patch("anthem_mod_loader.i18n.QLocale.system") as system:
                system.return_value.name.return_value = "de_DE"
                system.return_value.uiLanguages.return_value = ["fr-CA", "en-US"]
                self.assertEqual(i18n.preferred_language(settings), "fr")
                system.return_value.uiLanguages.return_value = ["it-IT", "fr-CA"]
                self.assertEqual(i18n.preferred_language(settings), "en")
                system.return_value.uiLanguages.return_value = []
                self.assertEqual(i18n.preferred_language(settings), "de")
