import unittest
from unittest.mock import patch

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
