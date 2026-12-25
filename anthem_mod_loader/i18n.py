from __future__ import annotations

import json
from pathlib import Path
from string import Formatter
from PySide6.QtCore import QCoreApplication, QLocale, QSettings, QTranslator


LANGUAGES = {"en": "English", "pl": "Polski", "fr": "Français", "de": "Deutsch", "es": "Español", "zh": "中文"}
_language = "en"
_translations: dict[str, list[str]] | None = None
_qt_translator: QTranslator | None = None


def preferred_language(settings: QSettings) -> str:
    if settings.contains("language"):
        language = settings.value("language", "en", type=str)
    else:
        locale = QLocale.system()
        languages = locale.uiLanguages()
        language = languages[0].partition("-")[0] if languages else locale.name().partition("_")[0]
    return language if language in LANGUAGES else "en"


class _StandardButtons(QTranslator):
    def isEmpty(self):
        return False

    def translate(self, context, sourceText, disambiguation=None, n=-1):
        source = sourceText.replace("&", "")
        if source in {"Yes", "No", "Save", "Cancel", "Continue", "Close", "Open", "OK"}:
            return tr(source)
        return sourceText


def set_language(language: str) -> None:
    global _language, _translations, _qt_translator
    _language = language if language in LANGUAGES else "en"
    if _translations is None:
        data = json.loads((Path(__file__).parent / "assets" / "translations.json").read_text(encoding="utf-8"))
        if not isinstance(data, dict):
            raise ValueError("Invalid application translation catalog.")
        formatter = Formatter()
        for source, values in data.items():
            if not isinstance(source, str) or not isinstance(values, list) or len(values) != 5 or any(not isinstance(value, str) for value in values):
                raise ValueError("Invalid application translation entry.")
            fields = {field for _, field, _, _ in formatter.parse(source) if field is not None}
            for value in values:
                if value and {field for _, field, _, _ in formatter.parse(value) if field is not None} != fields:
                    raise ValueError(f"Translation placeholders differ for: {source}")
        _translations = data
    app = QCoreApplication.instance()
    if app is not None and _qt_translator is None:
        _qt_translator = _StandardButtons()
        app.installTranslator(_qt_translator)


def tr(source: str, **values) -> str:
    text = source
    if _language != "en" and _translations:
        translations = _translations.get(source)
        if translations:
            text = translations[list(LANGUAGES).index(_language) - 1] or source
    return text.format(**values) if values else text
