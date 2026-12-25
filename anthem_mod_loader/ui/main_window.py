from __future__ import annotations

import hashlib
import re
from html import escape
import json
import os
import subprocess
import tempfile
import zipfile
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlparse, quote, unquote
from datetime import datetime

from PySide6.QtCore import QObject, QRunnable, QSettings, QStandardPaths, QThreadPool, Qt, QUrl, Signal, QTimer, QBuffer, QIODevice, QSize
from PySide6.QtGui import QColor, QDesktopServices, QPixmap, QIcon, QMovie, QImageReader
from PySide6.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QDialog,
    QComboBox,
    QFileDialog,
    QHBoxLayout,
    QGridLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QScrollArea,
    QListWidget,
    QStackedWidget,
    QSplitter,
    QTabWidget,
    QTableWidget,
    QTableWidgetItem,
    QTextBrowser,
    QVBoxLayout,
    QWidget,
)

from .. import APP_NAME, APP_VERSION
from ..github import GitHubError, ReleaseUpdate, clear_release_cache, download_release, latest_release, has_newer_version
from ..logs import inspect_mod_health, latest_platform_log, read_log_excerpt
from ..platform import (
    InstallationError,
    InstalledMod,
    install_mod_archive,
    list_installed_mods,
    save_ini,
    set_mod_enabled,
    uninstall_mod,
    validate_azimuth,
    GAMES,
    loader_definitions,
    read_game_info,
    archive_conflicts,
    file_version,
    EXTRA_OPTIONS_REPOSITORY,
)
from ..registry import CatalogMod, ModRequirement, DEFAULT_REGISTRY_URL, RegistryError, fetch_catalog, fetch_website_requirements
from .. import theme
from ..protocol import parse_mod_link, register_protocol
from ..i18n import LANGUAGES, preferred_language, set_language, tr


MAX_COVER_BYTES = 25 * 1024 * 1024
MAX_COVER_CACHE_BYTES = 64 * 1024 * 1024


class WorkerSignals(QObject):
    finished = Signal(object, object)


class Worker(QRunnable):
    def __init__(self, function):
        super().__init__()
        self.function = function
        self.signals = WorkerSignals()

    def run(self):
        try:
            self.signals.finished.emit(self.function(), None)
        except (
            GitHubError,
            OSError,
            ValueError,
            RuntimeError,
            zipfile.BadZipFile,
            zipfile.LargeZipFile,
        ) as error:
            self.signals.finished.emit(None, error)
        except Exception as error:
            self.signals.finished.emit(None, error)


class IniEditor(QDialog):
    def __init__(self, path: Path, parent=None):
        super().__init__(parent)
        self.path = path
        self.setWindowTitle(tr('Edit {p0}', p0=path.name))
        self.resize(760, 540)
        self.editor = QPlainTextEdit()
        self.editor.setLineWrapMode(QPlainTextEdit.NoWrap)
        self.editor.setPlainText(path.read_text(encoding="utf-8-sig", errors="replace"))
        save = QPushButton(tr('Save'))
        save.setObjectName("primary")
        cancel = QPushButton(tr('Cancel'))
        save.clicked.connect(self._save)
        cancel.clicked.connect(self.reject)
        buttons = QHBoxLayout()
        buttons.addStretch(1)
        buttons.addWidget(cancel)
        buttons.addWidget(save)
        layout = QVBoxLayout(self)
        layout.addWidget(QLabel(tr('Editing the existing INI in place: {p0}', p0=path)))
        layout.addWidget(self.editor)
        layout.addLayout(buttons)

    def _save(self):
        try:
            save_ini(self.path, self.editor.toPlainText())
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, tr('Could not save INI'), str(error))
            return
        self.accept()


class MainWindow(QMainWindow):
    def __init__(self, install_dir: str | Path | None = None, prompt_for_install: bool = True, automatic_checks: bool = True):
        super().__init__()
        self.settings = QSettings("suderek22", "AnthemModLoader")
        self.language = preferred_language(self.settings)
        set_language(self.language)
        self.theme_name = self.settings.value("theme", "fh2mods", type=str)
        if self.theme_name not in theme.THEMES:
            self.theme_name = "fh2mods"
        theme.apply(QApplication.instance(), self.theme_name)
        self.pool = QThreadPool.globalInstance()
        self.root: Path | None = None
        self.mods: list[InstalledMod] = []
        self.selected_dll: str | None = None
        self.updates: dict[str, ReleaseUpdate] = {}
        self.latest_mods: set[str] = set()
        self._notified_app_version: str | None = None
        self._pending_mod_slug: str | None = None
        self._handling_mod_link = False
        self._catalog_loading = False
        self._catalog_revision = 0
        self._requirements_pending: set[str] = set()
        self._requirements_checked: set[str] = set()
        self._requirements_errors: dict[str, str] = {}
        self.game = self.settings.value("game", "Forza Horizon 2", type=str)
        if self.game not in GAMES:
            self.game = "Forza Horizon 2"
        self._cover_cache: dict[str, bytes] = {}
        self._cover_pending: set[str] = set()
        self._cover_movie: QMovie | None = None
        self._cover_buffer: QBuffer | None = None
        self.catalog: list[CatalogMod] = []
        self.version_overrides: dict[str, str] = {}
        self.mod_overrides: dict[str, dict[str, str]] = {}
        self._workers: list[Worker] = []

        self.setWindowTitle(f"{APP_NAME} {APP_VERSION}")
        self.setWindowIcon(QIcon(str(Path(__file__).resolve().parent.parent / "assets" / "anthem.ico")))
        self.resize(1180, 760)
        self._build_ui()
        self._load_preferences(install_dir)
        if self.root:
            self.refresh_all()
        elif prompt_for_install:
            self.choose_installation()
        if automatic_checks:
            QTimer.singleShot(0, self._startup_checks)

    def _build_ui(self):
        root_widget = QWidget()
        layout = QVBoxLayout(root_widget)
        layout.setContentsMargins(12, 10, 12, 8)
        layout.setSpacing(8)

        path_row = QHBoxLayout()
        path_row.addWidget(QLabel("Azimuth"))
        self.path_edit = QLineEdit()
        self.path_edit.setPlaceholderText(tr('Select the folder containing azimuth.exe and fh2-mods'))
        self.path_edit.returnPressed.connect(self.apply_installation)
        browse = QPushButton(tr('Browse…'))
        browse.clicked.connect(self.choose_installation)
        apply_path = QPushButton(tr('Connect'))
        apply_path.clicked.connect(self.apply_installation)
        path_row.addWidget(self.path_edit, 1)
        path_row.addWidget(browse)
        path_row.addWidget(apply_path)
        layout.addLayout(path_row)

        self.tabs = QTabWidget()
        self.tabs.addTab(self._mods_page(), tr('Installed Mods'))
        self.tabs.addTab(self._shop_page(), tr('Mods Shop'))
        self.tabs.addTab(self._logs_page(), tr('Platform Log'))
        self.tabs.addTab(self._settings_page(), tr('Settings'))
        self.tabs.addTab(self._help_page(), tr('How to?'))
        self.tabs.currentChanged.connect(self._cover_tab_changed)
        layout.addWidget(self.tabs, 1)
        self.setCentralWidget(root_widget)
        self.statusBar().showMessage(tr('Choose your Azimuth installation to get started.'))
        self.app_version_label = QLabel(f"v{APP_VERSION}")
        self.app_version_label.setOpenExternalLinks(True)
        self.statusBar().addPermanentWidget(self.app_version_label)

    def _mods_page(self) -> QWidget:
        page = QWidget()
        outer = QVBoxLayout(page)
        toolbar = QHBoxLayout()
        install_loader = QPushButton(tr('Install loader'))
        install_loader.clicked.connect(self.install_loader)
        toolbar.addWidget(install_loader)
        self.mod_count = QLabel(tr('No installation connected'))
        refresh = QPushButton(tr('Refresh'))
        refresh.clicked.connect(self.refresh_all)
        check_all = QPushButton(tr('Check all updates'))
        check_all.clicked.connect(lambda: self.check_all_updates(force_refresh=True))
        self.update_all_button = QPushButton(tr('Update all'))
        self.update_all_button.setObjectName("primary")
        self.update_all_button.clicked.connect(self.update_all_mods)
        toolbar.addWidget(self.mod_count, 1)
        toolbar.addWidget(self.update_all_button)
        toolbar.addWidget(check_all)
        toolbar.addWidget(refresh)
        outer.addLayout(toolbar)
        self.update_message = QLabel("")
        self.update_message.setWordWrap(True)
        self.update_message.setStyleSheet(f"color: {theme.GREEN};")
        self.update_message.hide()
        outer.addWidget(self.update_message)

        split = QSplitter(Qt.Horizontal)
        self.installed_split = split
        game_info = QWidget()
        game_layout = QVBoxLayout(game_info)
        game_layout.addWidget(QLabel(tr('Game')))
        self.game_select = QComboBox()
        self.game_select.addItems(list(GAMES))
        self.game_select.setCurrentText(self.game)
        self.game_select.currentTextChanged.connect(self._change_game)
        game_layout.addWidget(self.game_select)
        self.game_cover = QLabel(tr('No installation connected'))
        self.game_cover.setAlignment(Qt.AlignCenter)
        self.game_cover.setMinimumHeight(200)
        game_layout.addWidget(self.game_cover)
        self.game_version = QLabel("")
        self.azimuth_version = QLabel("")
        self.game_title_id = QLabel("")
        for label in (self.game_version, self.azimuth_version, self.game_title_id):
            label.setWordWrap(True)
            label.setTextFormat(Qt.PlainText)
            game_layout.addWidget(label)
        self.play_button = QPushButton(tr('Play'))
        self.play_button.setObjectName("primary")
        self.play_button.setEnabled(False)
        self.play_button.clicked.connect(self.play_game)
        game_layout.addWidget(self.play_button)
        self.azimuth_button = QPushButton(tr('Open Azimuth'))
        self.azimuth_button.setEnabled(False)
        self.azimuth_button.clicked.connect(self.open_azimuth)
        game_layout.addWidget(self.azimuth_button)
        game_layout.addStretch(1)
        split.addWidget(game_info)
        self.mod_table = QTableWidget(0, 5)
        self.mod_table.setHorizontalHeaderLabels([tr('Mod'), tr('Version'), tr('Author'), tr('Last run'), tr('Update')])
        self.mod_table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.mod_table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.mod_table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.mod_table.verticalHeader().setVisible(False)
        self.mod_table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.mod_table.itemSelectionChanged.connect(self._select_mod)
        split.addWidget(self.mod_table)

        details = QWidget()
        details_layout = QVBoxLayout(details)
        self.mod_title = QLabel(tr('Select a mod'))
        self.mod_title.setStyleSheet("font-size: 16pt; font-weight: 600;")
        self.mod_title.setWordWrap(True)
        self.mod_version = QLabel("")
        self.mod_version.setWordWrap(True)
        self.mod_desc = QLabel(tr('Installed mods and unmanaged DLLs will be listed here.'))
        self.mod_desc.setWordWrap(True)
        self.mod_health = QLabel("")
        self.mod_health.setWordWrap(True)
        self.mod_health.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.mod_repo = QLabel("")
        self.mod_repo.setOpenExternalLinks(True)
        self.mod_repo.setWordWrap(True)
        self.update_note = QLabel("")
        self.update_note.setWordWrap(True)
        self.update_note.setTextInteractionFlags(Qt.TextSelectableByMouse)
        details_layout.addWidget(self.mod_title)
        details_layout.addWidget(self.mod_version)
        details_layout.addWidget(self.mod_desc)
        details_layout.addWidget(self.mod_repo)
        details_layout.addWidget(self.mod_health)
        details_layout.addWidget(self.update_note)
        actions = QGridLayout()
        self.toggle_button = QPushButton(tr('Disable'))
        self.toggle_button.clicked.connect(self.toggle_selected_mod)
        self.ini_button = QPushButton(tr('Edit INI'))
        self.ini_button.clicked.connect(self.edit_selected_ini)
        self.check_button = QPushButton(tr('Check updates'))
        self.check_button.clicked.connect(self.check_selected_update)
        self.update_button = QPushButton(tr('Update now'))
        self.update_button.setObjectName("primary")
        self.update_button.clicked.connect(self.update_selected_mod)
        self.uninstall_button = QPushButton(tr('Uninstall'))
        self.uninstall_button.clicked.connect(self.uninstall_selected_mod)
        for index, button in enumerate((self.toggle_button, self.ini_button, self.check_button, self.update_button, self.uninstall_button)):
            button.setEnabled(False)
            actions.addWidget(button, index // 2, index % 2)
        details_layout.addLayout(actions)
        details_layout.addStretch(1)
        self.mod_requirements = QLabel("")
        self.mod_requirements.setWordWrap(True)
        self.mod_requirements.linkActivated.connect(self.open_requirement)
        details_layout.addWidget(self.mod_requirements)
        details_scroll = QScrollArea()
        details_scroll.setWidgetResizable(True)
        details_scroll.setWidget(details)
        split.addWidget(details_scroll)
        split.setSizes([230, 530, 370])
        split.setCollapsible(0, False)
        outer.addWidget(split, 1)
        return page

    def _shop_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        toolbar = QHBoxLayout()
        toolbar.addWidget(QLabel(tr('Catalog from fh2mods.com')))
        self.shop_status = QLabel(tr('Registry catalog has not been loaded.'))
        self.shop_status.setWordWrap(True)
        refresh = QPushButton(tr('Refresh catalog'))
        refresh.clicked.connect(self.refresh_catalog)
        website = QPushButton(tr('Open FH2Mods'))
        website.clicked.connect(lambda: QDesktopServices.openUrl(QUrl("https://fh2mods.com/mods")))
        toolbar.addWidget(refresh)
        toolbar.addWidget(website)
        layout.addLayout(toolbar)
        layout.addWidget(self.shop_status)
        self.shop_search = QLineEdit()
        self.shop_search.setPlaceholderText(tr('Search mods, author, category, or summary…'))
        self.shop_search.textChanged.connect(self._filter_shop)
        layout.addWidget(self.shop_search)
        self.shop_sort = QComboBox()
        self.shop_sort.addItems([tr('Newest first'), tr('Oldest first'), tr('Name A–Z'), tr('Name Z–A')])
        self.shop_sort.currentIndexChanged.connect(self._sort_catalog)
        layout.addWidget(self.shop_sort)
        split = QSplitter(Qt.Horizontal)
        self.shop_table = QTableWidget(0, 4)
        self.shop_table.setHorizontalHeaderLabels([tr('Mod'), tr('Version'), tr('Author'), tr('Created')])
        self.shop_table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.shop_table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.shop_table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.shop_table.verticalHeader().setVisible(False)
        self.shop_table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.shop_table.itemSelectionChanged.connect(self._select_catalog_mod)
        self.shop_table.horizontalHeader().sectionClicked.connect(
            lambda column: self.shop_sort.setCurrentIndex(
                (3 if self.shop_sort.currentIndex() == 2 else 2) if column == 0
                else (1 if self.shop_sort.currentIndex() == 0 else 0)
            ) if column in (0, 3) else None
        )
        split.addWidget(self.shop_table)
        info = QWidget()
        info_layout = QVBoxLayout(info)
        self.shop_cover = QLabel()
        self.shop_cover.setAlignment(Qt.AlignCenter)
        self.shop_cover.setMinimumHeight(180)
        self.shop_cover.setMaximumHeight(260)
        info_layout.addWidget(self.shop_cover)
        self.shop_title = QLabel(tr('Select a catalog mod'))
        self.shop_title.setStyleSheet("font-size: 16pt; font-weight: 600;")
        self.shop_description = QLabel("")
        self.shop_description.setWordWrap(True)
        self.shop_description.setTextFormat(Qt.PlainText)
        self.shop_repository = QLabel("")
        self.shop_repository.setOpenExternalLinks(True)
        self.shop_repository.setTextFormat(Qt.RichText)
        self.shop_requirements = QLabel("")
        self.shop_requirements.setWordWrap(True)
        self.shop_requirements.linkActivated.connect(self.open_requirement)
        self.shop_open_button = QPushButton(tr('View on FH2Mods'))
        self.shop_open_button.clicked.connect(self.open_catalog_page)
        self.install_button = QPushButton(tr('Download and install'))
        self.install_button.setObjectName("primary")
        self.install_button.setEnabled(False)
        self.install_button.clicked.connect(self.install_catalog_selection)
        info_layout.addWidget(self.shop_title)
        self.shop_created = QLabel("")
        info_layout.addWidget(self.shop_created)
        info_layout.addWidget(self.shop_description)
        info_layout.addWidget(self.shop_repository)
        info_layout.addWidget(self.shop_open_button)
        info_layout.addWidget(self.install_button)
        info_layout.addStretch(1)
        info_layout.addWidget(self.shop_requirements)
        info_scroll = QScrollArea()
        info_scroll.setWidgetResizable(True)
        info_scroll.setWidget(info)
        split.addWidget(info_scroll)
        split.setSizes([480, 650])
        layout.addWidget(split, 1)
        return page

    def _logs_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        toolbar = QHBoxLayout()
        self.log_source = QLabel(tr('No log selected'))
        refresh = QPushButton(tr('Refresh log'))
        refresh.clicked.connect(self.refresh_log)
        toolbar.addWidget(self.log_source, 1)
        toolbar.addWidget(refresh)
        layout.addLayout(toolbar)
        self.log_text = QPlainTextEdit()
        self.log_text.setReadOnly(True)
        self.log_text.setLineWrapMode(QPlainTextEdit.NoWrap)
        layout.addWidget(self.log_text, 1)
        return page

    def _settings_page(self) -> QWidget:
        page = QWidget()
        outer = QVBoxLayout(page)
        columns = QHBoxLayout()
        self.settings_topics = QListWidget()
        self.settings_topics.addItems([tr("General"), tr("Appearance"), tr("Integrations"), tr("Updates")])
        self.settings_topics.setMaximumWidth(190)
        self.settings_stack = QStackedWidget()
        self.settings_topics.currentRowChanged.connect(self.settings_stack.setCurrentIndex)
        columns.addWidget(self.settings_topics)
        columns.addWidget(self.settings_stack, 1)
        outer.addLayout(columns, 1)
        general = QWidget()
        general_layout = QVBoxLayout(general)
        general_layout.addWidget(QLabel(tr("Language")))
        self.language_select = QComboBox()
        for code, label in LANGUAGES.items():
            self.language_select.addItem(label, code)
        self.language_select.setCurrentIndex(self.language_select.findData(self.language))
        general_layout.addWidget(self.language_select)
        general_layout.addWidget(QLabel(tr("English is always used when a translation is unavailable.")))
        notes = QLabel(
            tr("The manager reads the platform's native platform-disabled.txt switch list. Enable/disable changes apply at the next game launch. INI edits are saved directly to fh2-mods. Uninstall removes the selected mod DLL, its matching INI, and tracked package resources.")
        )
        notes.setWordWrap(True)
        general_layout.addWidget(notes)
        general_layout.addStretch(1)
        self.settings_stack.addWidget(general)
        appearance = QWidget()
        appearance_layout = QVBoxLayout(appearance)
        appearance_layout.addWidget(QLabel(tr("Theme")))
        self.theme_select = QComboBox()
        self.theme_select.addItem(tr("Classic"), "default")
        self.theme_select.addItem("FH2Mods", "fh2mods")
        self.theme_select.setCurrentIndex(self.theme_select.findData(self.theme_name))
        appearance_layout.addWidget(self.theme_select)
        theme_note = QLabel(tr("FH2Mods uses the website's midnight surfaces, pink accents, rounded panels and outlined controls."))
        theme_note.setWordWrap(True)
        appearance_layout.addWidget(theme_note)
        appearance_layout.addStretch(1)
        self.settings_stack.addWidget(appearance)
        integrations = QWidget()
        layout = QVBoxLayout(integrations)
        protocol_note = QLabel(
            tr('Register fh2mods:// links for this Windows user to open mods in this app. No administrator rights are needed. Register again if you move the portable app. Website download buttons will be added later.')
        )
        protocol_note.setWordWrap(True)
        layout.addWidget(protocol_note)
        register = QPushButton(tr('Register FH2Mods links'))
        register.clicked.connect(self.register_mod_links)
        layout.addWidget(register, 0, Qt.AlignLeft)
        layout.addStretch(1)
        self.settings_stack.addWidget(integrations)
        updates = QWidget()
        layout = QVBoxLayout(updates)
        cache_note = QLabel(
            tr("GitHub updates use public release pages: no token or GitHub CLI is needed. Mod startup checks reuse release data for one hour. Manual checks and the app's startup check fetch fresh data.")
        )
        cache_note.setWordWrap(True)
        layout.addWidget(cache_note)
        clear_cache = QPushButton(tr('Clear cached GitHub checks'))
        clear_cache.clicked.connect(self._clear_release_cache)
        layout.addWidget(clear_cache, 0, Qt.AlignLeft)
        layout.addStretch(1)
        self.settings_stack.addWidget(updates)
        self.settings_topics.setCurrentRow(0)
        restart_note = QLabel(tr("Save your preferences, then restart the app to apply language and theme changes."))
        restart_note.setWordWrap(True)
        outer.addWidget(restart_note)
        save = QPushButton(tr("Save preferences"))
        save.setObjectName("primary")
        save.clicked.connect(self.save_preferences)
        outer.addWidget(save, 0, Qt.AlignRight)
        return page

    def save_preferences(self):
        self.settings.setValue("language", self.language_select.currentData())
        self.settings.setValue("theme", self.theme_select.currentData())
        self.settings.sync()
        if self.settings.status() != QSettings.NoError:
            self._show_error(tr("Could not save preferences"), OSError(tr("Windows could not save the application preferences.")))
            return
        QMessageBox.information(self, tr("Preferences saved"), tr("Restart the app to apply your language and theme."))

    def _help_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        help_text = QTextBrowser()
        sections = [
            (tr('1. Connect your game'), tr('Choose your game on Installed Mods, browse to the folder containing azimuth.exe and click Connect. Play starts FH2/FH3 directly; Open Azimuth opens the launcher. F&F direct Play is coming later.')),
            (tr('2. Manage installed mods'), tr('Select a mod to enable or disable it, edit its INI, check updates or uninstall it. Changes apply on the next game launch. Updates preserve INIs. Use Install loader for a missing platform and Update all for available updates.')),
            (tr('3. Download mods'), tr('Mods Shop is for FH2 only. Search or sort, select a mod, then download and install it. Continue replaces existing package files; Cancel leaves them untouched. Close the game before replacing files. Requirements show missing, disabled or outdated dependencies; click them to open their shop entry or website.')),
            (tr('4. Open website links'), tr('In Settings, register FH2Mods links for your Windows user. A link such as fh2mods://fh2mods.com/mods/tire-smoke-color selects FH2 and asks you to confirm installation. Keep the complete portable folder and register again after moving it.')),
            (tr('5. Troubleshooting and updates'), tr('Last run and Platform Log show initialization status and errors. Startup checks the shop and mod/app updates. The app version is at bottom right. GitHub needs no account or CLI; clear cached checks in Settings if needed. Server retry delays still apply.')),
        ]
        help_text.setHtml(
            f"<h2>{escape(tr('How to use Anthem Mod Loader'))}</h2>"
            + "".join(f"<h3>{escape(title)}</h3><p>{escape(body)}</p>" for title, body in sections)
        )
        layout.addWidget(help_text)
        return page

    def register_mod_links(self):
        try:
            register_protocol()
        except OSError as error:
            self._show_error(tr('Could not register FH2Mods links'), error)
            return
        QMessageBox.information(self, tr('FH2Mods links registered'), tr('FH2Mods links will open this app. Register again if you move it.'))

    def _launch_azimuth(self, arguments: list[str]):
        try:
            if not self.root:
                raise InstallationError(tr('Select an Azimuth installation first.'))
            root = validate_azimuth(self.root)
            subprocess.Popen([str(root / "azimuth.exe"), *arguments], cwd=str(root))
        except (OSError, InstallationError) as error:
            self._show_error(tr('Could not start Azimuth'), error)
            return
        self.statusBar().showMessage(tr('Azimuth started.'), 5000)

    def play_game(self):
        game_id = {"Forza Horizon 2": "fh2", "Forza Horizon 3": "fh3"}.get(self.game)
        if not game_id:
            QMessageBox.information(self, tr('Play unavailable'), tr('Direct Play support for F&F will be delivered later. Use Open Azimuth.'))
            return
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, tr('Install in progress'), tr('Wait for the current installation to finish before playing.'))
            return
        self._launch_azimuth([f"--game={game_id}", "--skip-launcher"])

    def open_azimuth(self):
        self._launch_azimuth([])

    def handle_mod_link(self, url: str):
        self.showNormal()
        self.raise_()
        self.activateWindow()
        if not url:
            return
        try:
            slug = parse_mod_link(url)
        except ValueError as error:
            self._show_error(tr('Invalid FH2Mods link'), error)
            return
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            QMessageBox.warning(self, tr('Request in progress'), tr('Wait for the current mod request to finish, then open the link again.'))
            return
        self.game_select.setCurrentText("Forza Horizon 2")
        if not self.root:
            self.choose_installation()
        if not self.root:
            QMessageBox.warning(self, tr('Installation required'), tr('Connect your FH2 Azimuth folder, then open the link again.'))
            return
        self.tabs.setTabEnabled(1, True)
        self.tabs.setCurrentIndex(1)
        self._pending_mod_slug = slug
        if self._catalog_loading:
            return
        if self.catalog:
            self._install_pending_link()
        else:
            self.refresh_catalog()

    def _install_pending_link(self):
        slug = self._pending_mod_slug
        self._pending_mod_slug = None
        row = next((index for index, mod in enumerate(self.catalog) if mod.slug == slug), None)
        if row is None:
            QMessageBox.warning(self, tr('Mod not found'), tr("The FH2 catalog does not contain '{p0}'.", p0=slug))
            return
        self.shop_search.clear()
        self.shop_table.selectRow(row)
        self._handling_mod_link = True
        try:
            self.install_catalog_selection()
        finally:
            self._handling_mod_link = False

    def _load_preferences(self, install_dir: str | Path | None):
        value = str(install_dir or self.settings.value(f"azimuth_dir/{self.game}", self.settings.value("azimuth_dir", "", type=str), type=str)).strip()
        self.path_edit.setText(value)
        if value:
            try:
                self.root = validate_azimuth(value)
                self.path_edit.setText(str(self.root))
                self._load_install_state()
            except InstallationError:
                self.root = None

    def _start_worker(self, function, callback, message: str, context_bound: bool = True):
        worker = Worker(function)
        self._workers.append(worker)
        context = (self.root, self.game)

        def finished(result, error):
            if worker in self._workers:
                self._workers.remove(worker)
            if not context_bound or context == (self.root, self.game):
                callback(result, error)

        worker.signals.finished.connect(finished)
        self.statusBar().showMessage(message)
        self.pool.start(worker)

    def choose_installation(self):
        folder = QFileDialog.getExistingDirectory(
            self, tr('Select Azimuth installation'), self.path_edit.text() or str(Path.home())
        )
        if folder:
            self.path_edit.setText(os.path.normpath(folder))
            self.apply_installation()

    def _mods_dir(self) -> Path:
        if not self.root:
            raise InstallationError(tr('Select an Azimuth installation first.'))
        return self.root / GAMES[self.game][0]

    def _change_game(self, game: str):
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            self.game_select.blockSignals(True)
            self.game_select.setCurrentText(self.game)
            self.game_select.blockSignals(False)
            QMessageBox.warning(self, tr('Request in progress'), tr('Wait for the current mod request or installation to finish.'))
            return
        self.game = game
        self.settings.setValue("game", game)
        self.root = None
        self.updates.clear()
        self.latest_mods.clear()
        self.selected_dll = None
        self._load_preferences(None)
        self.tabs.setTabEnabled(1, game == "Forza Horizon 2")
        self.refresh_all()
        if self.root:
            self.check_all_updates()

    def _startup_checks(self):
        self.tabs.setTabEnabled(1, self.game == "Forza Horizon 2")
        self.refresh_catalog()
        if self.root:
            self.check_all_updates()
        self.check_app_update()

    def check_app_update(self):
        def complete(result, error):
            if error:
                self.app_version_label.setText(tr('v{p0} · Update check failed', p0=APP_VERSION))
                self.app_version_label.setToolTip(str(error))
            elif result:
                self.app_version_label.setText(
                    f'v{APP_VERSION} · <a href="https://github.com/suderek22/Anthem-Mod-Loader/releases/latest">'
                    f'{escape(tr("Update {p0}", p0=result.version))}</a>'
                )
                if self._notified_app_version != result.version:
                    self._notified_app_version = result.version
                    answer = QMessageBox.question(
                        self,
                        tr('Anthem Mod Loader update available'),
                        tr('Anthem Mod Loader {p0} is available.\nYou are running {p1}.\n\nOpen the release download page?', p0=result.version, p1=APP_VERSION),
                        QMessageBox.Yes | QMessageBox.No,
                        QMessageBox.No,
                    )
                    if answer == QMessageBox.Yes:
                        QDesktopServices.openUrl(QUrl("https://github.com/suderek22/Anthem-Mod-Loader/releases/latest"))
            else:
                self.app_version_label.setText(tr('v{p0} · Latest', p0=APP_VERSION))
        self._start_worker(
            lambda: latest_release("suderek22/Anthem-Mod-Loader", APP_VERSION, force_refresh=True),
            complete,
            tr('Checking Anthem Mod Loader version…'),
            context_bound=False,
        )

    def install_loader(self):
        if not self.root:
            QMessageBox.warning(self, tr('No installation'), tr('Connect an Azimuth folder first.'))
            return
        choices = loader_definitions(self.game)
        dialog = QDialog(self)
        dialog.setWindowTitle(tr('Install Azimuth loader'))
        layout = QVBoxLayout(dialog)
        choice = QComboBox()
        choice.addItems([f"{name} ({dll})" for dll, name, _ in choices])
        layout.addWidget(choice)
        layout.addWidget(QLabel(tr('Installs next to azimuth.exe. Existing INI files are preserved.')))
        button = QPushButton(tr('Download and install'))
        button.clicked.connect(dialog.accept)
        layout.addWidget(button)
        if dialog.exec() != QDialog.Accepted:
            return
        dll, name, repository = choices[choice.currentIndex()]
        mod = InstalledMod(dll, name, "", "", repository, True, None, root_loader=True)
        def complete(update, error):
            if error:
                self._show_error(tr('Loader download failed'), error)
            elif update:
                self._run_updates([(mod, update)])
        self._start_worker(lambda: latest_release(repository, None), complete, tr('Finding {p0} release…', p0=name))

    def apply_installation(self):
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            QMessageBox.warning(self, tr('Request in progress'), tr('Wait for the current mod request or installation to finish.'))
            return
        try:
            self.root = validate_azimuth(self.path_edit.text())
        except (InstallationError, OSError) as error:
            self.root = None
            QMessageBox.warning(self, tr('Invalid Azimuth folder'), str(error))
            return
        self.path_edit.setText(str(self.root))
        self.settings.setValue("azimuth_dir", str(self.root))
        self.settings.setValue(f"azimuth_dir/{self.game}", str(self.root))
        self.updates.clear()
        self.latest_mods.clear()
        self._load_install_state()
        self.refresh_all()

    def refresh_all(self):
        self.refresh_mods()
        self.refresh_log()
        self.refresh_game_info()

    def refresh_game_info(self):
        self.play_button.setEnabled(bool(self.root) and self.game != "Forza Horizon 2 F&F")
        self.play_button.setToolTip(tr('F&F Play support is coming later.') if self.game == "Forza Horizon 2 F&F" else "")
        self.azimuth_button.setEnabled(bool(self.root))
        self.game_cover.clear()
        self.game_version.setText(tr('Game version: Unknown'))
        self.azimuth_version.setText(tr('Azimuth version: Unknown'))
        self.game_title_id.setText("")
        if not self.root:
            self.game_cover.setText(tr('No installation connected'))
            return
        try:
            info = read_game_info(self.root, self.game)
        except (OSError, ValueError) as error:
            self.game_cover.setText(tr('Could not read game information'))
            self.statusBar().showMessage(str(error), 12000)
            return
        self.game_version.setText(tr('Game version: {p0}', p0=info.version or tr('Unknown')))
        self.azimuth_version.setText(tr('Azimuth version: {p0}', p0=info.azimuth_version or tr('Unknown')))
        self.game_title_id.setText(tr('Title: {p0}', p0=info.title_id) if info.title_id else "")
        if info.cover_path:
            pixmap = QPixmap(str(info.cover_path))
            if pixmap.isNull():
                self.game_cover.setText(tr('Game cover could not be decoded'))
                self.statusBar().showMessage(tr('Could not decode game cover: {p0}', p0=info.cover_path), 10000)
            else:
                self.game_cover.setPixmap(pixmap.scaled(220, 260, Qt.KeepAspectRatio, Qt.SmoothTransformation))
        else:
            self.game_cover.setText(tr('No cached game cover available'))

    def refresh_mods(self):
        if not self.root:
            self.mods = []
            self.mod_table.setRowCount(0)
            self.mod_count.setText(tr('No installation connected'))
            self._show_mod(None)
            self._refresh_requirements()
            self._mark_installed_catalog()
            return
        try:
            self.mods = list_installed_mods(self.root, self.game)
        except (InstallationError, OSError, ValueError) as error:
            self.statusBar().showMessage(str(error), 8000)
            return
        for mod in self.mods:
            key = mod.dll_name.casefold()
            cached = self.mod_overrides.get(key, {})
            if mod.name == Path(mod.dll_name).stem:
                mod.name = cached.get("name", mod.name)
            if not mod.description:
                mod.description = cached.get("description", "")
            if not mod.repository:
                mod.repository = cached.get("repository", "")
            if mod.repository.casefold() == EXTRA_OPTIONS_REPOSITORY.casefold() and mod.version:
                self.version_overrides.pop(key, None)
                cached["version"] = mod.version
            else:
                mod.version = self.version_overrides.get(key, cached.get("version") or mod.version)
            mod.author = cached.get("author", mod.author)
            if self.game == "Forza Horizon 2":
                matches = [
                    item for item in self.catalog if (
                        mod.repository and item.repository.casefold() == mod.repository.casefold()
                    ) or (not mod.repository and item.name.casefold() == mod.name.casefold())
                ]
                if len(matches) == 1 and matches[0].author:
                    mod.author = matches[0].author
                    self.mod_overrides.setdefault(key, {})["author"] = mod.author
        self._refresh_requirements()
        self._mark_installed_catalog()
        log_path = latest_platform_log(self._mods_dir())
        self.mod_table.setRowCount(len(self.mods))
        for row, mod in enumerate(self.mods):
            health = inspect_mod_health(log_path, mod)
            state = {"OK": tr('✓ OK'), "WARNING": tr('! Warning'), "CHECK": tr('! Check'), "UNKNOWN": tr('? No data'), "OFF": tr('Off')}[
                health.status
            ]
            update = self.updates.get(mod.dll_name.casefold())
            update_text = tr('New {p0}', p0=update.version) if update else (
                tr('Latest') if mod.dll_name.casefold() in self.latest_mods else (tr('Check') if mod.repository else "—")
            )
            for column, text in enumerate((mod.name, mod.version or "—", mod.author or "—", state, update_text)):
                item = QTableWidgetItem(text)
                if column == 3:
                    color = {
                        "OK": theme.GREEN,
                        "WARNING": theme.RED,
                        "CHECK": theme.ORANGE,
                        "UNKNOWN": theme.FG_DIM,
                        "OFF": theme.FG_DIM,
                    }[health.status]
                    item.setForeground(QColor(color))
                    item.setToolTip(health.summary)
                if column == 4 and update:
                    item.setForeground(QColor(theme.ORANGE))
                    item.setToolTip(tr('Version {p0} is available.', p0=update.version))
                elif column == 4 and update_text == tr('Latest'):
                    item.setForeground(QColor(theme.GREEN))
                self.mod_table.setItem(row, column, item)
            self.mod_table.item(row, 0).setData(Qt.UserRole, mod.dll_name)
        self.mod_table.resizeColumnsToContents()
        for column, maximum in ((1, 90), (2, 130), (3, 90), (4, 120)):
            self.mod_table.setColumnWidth(column, min(self.mod_table.columnWidth(column), maximum))
        self.mod_count.setText(tr('{p0} mod/loader DLL(s) · {p1}', p0=len(self.mods), p1=self.game))
        if self.selected_dll:
            match = next((i for i, mod in enumerate(self.mods) if mod.dll_name.casefold() == self.selected_dll.casefold()), None)
            if match is not None:
                self.mod_table.selectRow(match)
                self._show_mod(self.mods[match])
                return
        if self.mods:
            self.mod_table.selectRow(0)
        else:
            self._show_mod(None)
        self.statusBar().showMessage(tr('Loaded {p0} mod DLL(s).', p0=len(self.mods)), 5000)

    def _select_mod(self):
        row = self.mod_table.currentRow()
        if row < 0 or row >= len(self.mods):
            self._show_mod(None)
            return
        mod = self.mods[row]
        self.selected_dll = mod.dll_name
        self._show_mod(mod)

    def _show_mod(self, mod: InstalledMod | None):
        available = mod is not None
        for button in (self.toggle_button, self.check_button, self.uninstall_button):
            button.setEnabled(available)
        self.toggle_button.setEnabled(bool(mod and not mod.root_loader))
        self.ini_button.setEnabled(bool(available and mod.ini_path))
        update = self.updates.get(mod.dll_name.casefold()) if mod else None
        self.update_button.setEnabled(bool(update))
        self.mod_title.setText(mod.name if mod else tr('Select a mod'))
        self.mod_version.setText(
            f"{mod.dll_name}  ·  {mod.version or tr('version unknown')}" if mod else ""
        )
        self.mod_desc.setText(
            (mod.description or tr('No platform metadata description is available.'))
            if mod
            else tr('Installed mods and unmanaged DLLs will be listed here.')
        )
        self.mod_desc.setTextFormat(Qt.PlainText)
        if mod and mod.repository:
            self.mod_repo.setText(
                theme.link(f"https://github.com/{mod.repository}", f"github.com/{mod.repository}")
            )
        else:
            self.mod_repo.setText("")
        if mod:
            log_path = latest_platform_log(self._mods_dir()) if self.root else None
            health = inspect_mod_health(log_path, mod)
            color = {"OK": theme.GREEN, "WARNING": theme.RED, "CHECK": theme.ORANGE, "UNKNOWN": theme.FG_DIM, "OFF": theme.FG_DIM}[health.status]
            detail = health.summary
            if health.excerpts:
                detail += "\n\n" + "\n".join(health.excerpts)
            self.mod_health.setText(f"{health.status}: {detail}")
            self.mod_health.setStyleSheet(f"color: {color};")
            self.toggle_button.setText(tr('Disable') if mod.enabled else tr('Enable'))
            self.ini_button.setText(tr('Edit INI') if mod.ini_path else tr('No INI'))
            self.ini_button.setToolTip(str(mod.ini_path) if mod.ini_path else "")
            if update:
                self.update_note.setText(tr('Version {p0} is available ({p1}).', p0=update.version, p1=update.asset_name))
            else:
                self.update_note.setText("")
        else:
            self.mod_health.setText("")
            self.mod_health.setStyleSheet("")
            self.toggle_button.setText(tr('Disable'))
            self.ini_button.setText(tr('Edit INI'))
            self.ini_button.setToolTip("")
            self.update_note.setText("")
        catalog_mod = self._catalog_for_installed(mod) if mod else None
        if catalog_mod:
            self._ensure_requirements(catalog_mod)
        self.mod_requirements.setText(
            self._catalog_requirements_html(catalog_mod) if catalog_mod
            else (tr('Requirements: no catalog metadata available.') if mod else "")
        )

    def _ensure_requirements(self, mod: CatalogMod):
        if not mod.slug or mod.slug in self._requirements_pending or mod.slug in self._requirements_checked:
            return
        self._requirements_pending.add(mod.slug)
        revision = self._catalog_revision

        def complete(requirements, error):
            if revision != self._catalog_revision:
                return
            self._requirements_pending.discard(mod.slug)
            self._requirements_checked.add(mod.slug)
            if error:
                self._requirements_errors[mod.slug] = str(error)
                self.statusBar().showMessage(f"{mod.name}: {error}", 12000)
            else:
                for requirement in requirements:
                    if not requirement.key:
                        keys = {item.key for item in mod.requirements if item.label.casefold() == requirement.label.casefold() and item.key}
                        keys.update(item.slug for item in self.catalog if item.name.casefold() == requirement.label.casefold() and item.slug)
                        if len(keys) == 1:
                            requirement.key = next(iter(keys))
                mod.requirements = requirements
            self._refresh_requirements()
            self._show_mod(self._selected_mod())

        self._start_worker(
            lambda: fetch_website_requirements(mod.slug), complete,
            tr('Checking {p0} requirements on FH2Mods…', p0=mod.name), context_bound=False,
        )

    def _catalog_requirements_html(self, mod: CatalogMod) -> str:
        error = self._requirements_errors.get(mod.slug)
        pending = mod.slug in self._requirements_pending
        if not mod.requirements and (error or pending):
            text = tr('Requirements: checking the FH2Mods website…') if pending else tr('Requirements could not be verified.')
        else:
            text = self._requirements_html(mod.requirements)
        if error:
            note = tr("API requirements may be incomplete. Refresh the catalog to retry.")
            text += f'<br><span style="color: {theme.ORANGE};">{escape(error)} {escape(note)}</span>'
        elif pending and mod.requirements:
            text += "<br>" + escape(tr("Checking the FH2Mods website; API requirements may be incomplete."))
        return text

    def _catalog_for_installed(self, mod: InstalledMod) -> CatalogMod | None:
        slug = self.mod_overrides.get(mod.dll_name.casefold(), {}).get("slug", "")
        for match in (
            lambda item: bool(slug and item.slug == slug),
            lambda item: bool(mod.repository and item.repository.casefold() == mod.repository.casefold()),
            lambda item: bool(item.dll_name and item.dll_name.casefold() == mod.dll_name.casefold()),
            lambda item: item.name.casefold() == mod.name.casefold(),
        ):
            candidates = [item for item in self.catalog if match(item)]
            if len(candidates) == 1:
                return candidates[0]
        return None

    def _requirement_status(self, requirement: ModRequirement) -> tuple[str, str]:
        if not self.root:
            return tr('Not checked: connect your Azimuth installation'), theme.FG_DIM
        version = ""
        if requirement.key.casefold() == "azimuth":
            try:
                version = file_version(self.root / "azimuth.exe")
            except (OSError, ValueError) as error:
                self.statusBar().showMessage(str(error), 12000)
                return tr('Could not read version: {p0}', p0=error), theme.ORANGE
        else:
            target = next((item for item in self.catalog if item.slug == requirement.key), None)
            repository = target.repository if target else {
                "extra-options": EXTRA_OPTIONS_REPOSITORY,
                "fh2-mod-platform": GAMES["Forza Horizon 2"][1],
                "fh3-mod-platform": GAMES["Forza Horizon 3"][1],
            }.get(requirement.key.casefold(), "")
            matches = [
                mod for mod in self.mods
                if (repository and mod.repository.casefold() == repository.casefold())
                or (target and target.dll_name and mod.dll_name.casefold() == target.dll_name.casefold())
                or (bool(requirement.key) and self.mod_overrides.get(mod.dll_name.casefold(), {}).get("slug") == requirement.key)
                or mod.name.casefold() == (target.name if target else requirement.label).casefold()
            ]
            if len(matches) != 1:
                if not matches and not requirement.required:
                    return tr('Optional: not installed'), theme.FG_DIM
                return (tr('Missing') if not matches else tr('Cannot identify installed dependency')), theme.ORANGE
            installed = matches[0]
            version = self._installed_version(installed)
            if not installed.enabled:
                return tr('Disabled: enable this dependency before playing'), theme.ORANGE
        if requirement.version:
            minimum = re.fullmatch(r"(?:>=\s*|[vV])?(\d+(?:\.\d+)*)(?:\+)?", requirement.version.strip())
            if not minimum:
                return tr("Cannot verify version constraint '{p0}'", p0=requirement.version), theme.ORANGE
            if not re.fullmatch(r"[vV]?\d+(?:\.\d+)*", version):
                return tr('Installed version unknown'), theme.ORANGE
            if has_newer_version(minimum.group(1), version):
                return tr('Too old: installed {p0}; minimum {p1}', p0=version, p1=minimum.group(1)), theme.ORANGE
        if not version and requirement.key.casefold() == "azimuth":
            return tr('Installed version unknown'), theme.ORANGE
        return tr('OK: installed {p0}', p0=version or tr('version unknown')), theme.GREEN

    def _requirements_html(self, requirements: tuple[ModRequirement, ...]) -> str:
        if not requirements:
            return tr('Requirements: none listed.')
        lines = [tr('<b>Requirements</b>')]
        for requirement in requirements:
            text = requirement.label
            if requirement.version:
                text += tr(' (minimum {p0})', p0=requirement.version)
            if not requirement.required:
                text += tr(' [optional]')
            status, color = self._requirement_status(requirement)
            label = theme.link(f"requirement:{quote(requirement.key, safe='')}", text) if requirement.key else escape(text)
            lines.append(f'{label}<br><span style="color: {color};">{escape(status)}</span>')
        return "<br>".join(lines)

    def _refresh_requirements(self):
        row = self.shop_table.currentRow()
        if 0 <= row < len(self.catalog):
            self.shop_requirements.setText(self._catalog_requirements_html(self.catalog[row]))

    def open_requirement(self, link: str):
        if not link.startswith("requirement:"):
            return
        key = unquote(link.removeprefix("requirement:"))
        if not re.fullmatch(r"[a-zA-Z0-9_.-]+", key):
            QMessageBox.warning(self, tr('Invalid requirement'), tr('The catalog dependency does not have a valid mod slug.'))
            return
        row = next((index for index, mod in enumerate(self.catalog) if mod.slug == key), None)
        if row is not None and self.game == "Forza Horizon 2":
            self.tabs.setTabEnabled(1, True)
            self.tabs.setCurrentIndex(1)
            self.shop_search.clear()
            self.shop_table.selectRow(row)
            self.shop_table.scrollToItem(self.shop_table.item(row, 0))
        else:
            if not QDesktopServices.openUrl(QUrl(f"https://fh2mods.com/mods/{quote(key, safe='')}")):
                QMessageBox.warning(self, tr('Could not open requirement'), tr('Windows could not open the FH2Mods dependency page.'))

    def toggle_selected_mod(self):
        mod = self._selected_mod()
        if not mod or not self.root or mod.root_loader:
            return
        try:
            set_mod_enabled(self._mods_dir(), mod.dll_name, not mod.enabled)
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, tr('Could not change mod state'), str(error))
            return
        self.refresh_mods()
        self.statusBar().showMessage(tr('Mod state saved; the change takes effect on the next game start.'), 7000)

    def edit_selected_ini(self):
        mod = self._selected_mod()
        if not mod or not mod.ini_path:
            return
        if IniEditor(mod.ini_path, self).exec() == QDialog.Accepted:
            self.statusBar().showMessage(tr('Saved {p0}.', p0=mod.ini_path.name), 5000)

    def check_selected_update(self):
        mod = self._selected_mod()
        if not mod or not mod.repository:
            QMessageBox.information(self, tr('No update source'), tr('This mod has no GitHub repository in platform metadata.'))
            return

        def check():
            return mod.dll_name, latest_release(mod.repository, self._installed_version(mod), force_refresh=True)

        def complete(result, error):
            if error:
                self._show_error(tr('Update check failed'), error)
                return
            dll_name, update = result
            if update:
                self.latest_mods.discard(dll_name.casefold())
                self.updates[dll_name.casefold()] = update
                self.statusBar().showMessage(tr('{p0} is available for {p1}.', p0=update.version, p1=mod.name), 8000)
            else:
                self.latest_mods.add(dll_name.casefold())
                self.updates.pop(dll_name.casefold(), None)
                self.statusBar().showMessage(tr('{p0} is up to date.', p0=mod.name), 6000)
            self._show_mod(self._selected_mod())
            self.refresh_mods()

        self._start_worker(check, complete, tr('Checking GitHub releases for {p0}…', p0=mod.name))

    def check_all_updates(self, force_refresh: bool = False):
        targets = [mod for mod in self.mods if mod.repository]
        if not targets:
            self.statusBar().showMessage(tr('No installed mods have a GitHub repository configured.'), 6000)
            return

        def check():
            results, failures = {}, []
            for mod in targets:
                try:
                    results[mod.dll_name.casefold()] = latest_release(
                        mod.repository, self._installed_version(mod), force_refresh=force_refresh
                    )
                except GitHubError as error:
                    failures.append(f"{mod.name}: {error}")
            return results, failures

        def complete(result, error):
            if error:
                self._show_error(tr('Update check failed'), error)
                return
            found, failures = result
            self.updates.update({key: value for key, value in found.items() if value})
            for key, value in found.items():
                if value is None:
                    self.updates.pop(key, None)
                    self.latest_mods.add(key)
                else:
                    self.latest_mods.discard(key)
            self.refresh_mods()
            update_count = sum(value is not None for value in found.values())
            text = tr('Checked {p0} repository-backed mod(s); {p1} update(s) available.', p0=len(found), p1=update_count)
            if failures:
                text += " " + " ".join(failures[:3])
            self.statusBar().showMessage(text, 15000)

        self._start_worker(check, complete, tr('Checking {p0} GitHub repositories…', p0=len(targets)))

    def update_all_mods(self):
        targets = [mod for mod in self.mods if mod.repository]
        if not targets:
            self.statusBar().showMessage(tr('No installed mods have a GitHub repository configured.'), 6000)
            return

        def check():
            results, failures, latest = [], [], []
            for mod in targets:
                try:
                    update = latest_release(mod.repository, self._installed_version(mod))
                    if update:
                        results.append((mod, update))
                    else:
                        latest.append(mod.dll_name.casefold())
                except GitHubError as error:
                    failures.append(f"{mod.name}: {error}")
            return results, failures, latest

        def complete(result, error):
            if error:
                self._show_error(tr('Update check failed'), error)
                return
            available, failures, latest = result
            self.latest_mods.update(latest)
            self.updates = {mod.dll_name.casefold(): update for mod, update in available}
            for mod, _ in available:
                self.latest_mods.discard(mod.dll_name.casefold())
            self.refresh_mods()
            if not available:
                if failures:
                    text = (
                        tr('No updates found; {p0} repository check(s) failed. ', p0=len(failures))
                        + " ".join(failures[:3])
                    )
                else:
                    text = tr('All repository-backed mods are up to date.')
                self.statusBar().showMessage(text, 15000)
                return
            summary = "\n".join(f"{mod.name}: {update.version}" for mod, update in available[:12])
            if len(available) > 12:
                summary += tr('\n…and {p0} more', p0=len(available) - 12)
            answer = QMessageBox.question(
                self,
                tr('Update all mods'),
                tr('{p0} update(s) are available:\n\n{p1}\n\nDownload and install all available updates now? Existing INI files will be preserved.', p0=len(available), p1=summary),
                QMessageBox.Yes | QMessageBox.No,
                QMessageBox.No,
            )
            if answer == QMessageBox.Yes:
                self._run_updates(available)
            elif failures:
                self.statusBar().showMessage(
                    tr('Found {p0} update(s); {p1} repository check(s) failed.', p0=len(available), p1=len(failures)),
                    12000,
                )

        self._start_worker(check, complete, tr('Checking updates for {p0} installed mods…', p0=len(targets)))

    def update_selected_mod(self):
        mod = self._selected_mod()
        update = self.updates.get(mod.dll_name.casefold()) if mod else None
        if not mod or not update or not self.root:
            return
        self._run_updates([(mod, update)])

    def _run_updates(self, updates: list[tuple[InstalledMod, ReleaseUpdate]]):
        root = self.root
        if not root:
            return
        mods_dir = self._mods_dir()
        mod_folder = GAMES[self.game][0]
        loaders = loader_definitions(self.game)
        manifest_dir = self._manifest_dir()
        if getattr(self, "_installing", False):
            self.statusBar().showMessage(tr('An installation is already running.'), 6000)
            return
        self._installing = True

        def install_updates():
            successes, failures = [], []
            for mod, update in updates:
                fd, archive_name = tempfile.mkstemp(prefix="anthem-mod-update-", suffix=".zip")
                os.close(fd)
                archive = Path(archive_name)
                try:
                    download_release(update, archive)
                    result = install_mod_archive(
                        archive,
                        root if mod.root_loader else mods_dir,
                        next(
                            (dll for dll, _, repo in loaders if mod.root_loader and repo.casefold() == mod.repository.casefold()),
                            mod.dll_name,
                        ),
                        overwrite_dll=True,
                        manifest_dir=manifest_dir / "loaders" if mod.root_loader else manifest_dir,
                        root_loader=mod.root_loader,
                        mod_folder=mod_folder,
                    )
                    successes.append((mod, update, result))
                except (
                    GitHubError,
                    OSError,
                    ValueError,
                    RuntimeError,
                    zipfile.BadZipFile,
                    zipfile.LargeZipFile,
                ) as error:
                    failures.append((mod.name, str(error)))
                finally:
                    archive.unlink(missing_ok=True)
            return successes, failures

        def complete(result, error):
            self._installing = False
            if error:
                self._show_error(tr('Could not install mod updates'), error)
                return
            successes, failures = result
            for mod, update, installed in successes:
                key = installed.installed[0].casefold()
                self.version_overrides[key] = update.version
                cached = self.mod_overrides.setdefault(key, {})
                cached["version"] = update.version
                self.updates.pop(mod.dll_name.casefold(), None)
                self.latest_mods.add(key)
            if successes:
                self._save_install_state()
                names = ", ".join(f"{mod.name} {update.version}" for mod, update, _ in successes)
                self.update_message.setText(
                    tr('Update successful: {p0}. Restart the game to load the updated files.', p0=names)
                    + (
                        tr(' The legacy DWrite.dll was left untouched; review it before launching FH3.')
                        if any(mod.dll_name.casefold() != installed.installed[0].casefold() for mod, _, installed in successes)
                        else ""
                    )
                )
                self.update_message.show()
                self.tabs.setCurrentIndex(0)
                self.refresh_all()
                self._show_mod(self._selected_mod())
            if failures:
                detail = "\n".join(f"{name}: {message}" for name, message in failures)
                self.statusBar().showMessage(
                    tr('Updated {p0} mod(s); {p1} update(s) failed.', p0=len(successes), p1=len(failures)),
                    15000,
                )
                QMessageBox.warning(self, tr('Some updates failed'), detail)
            elif successes:
                self.statusBar().showMessage(
                    tr('Successfully updated {p0} mod(s).', p0=len(successes)), 10000
                )
            else:
                self.statusBar().showMessage(tr('No updates were installed.'), 8000)

        count = len(updates)
        self._start_worker(
            install_updates,
            complete,
            tr('Downloading and installing {p0} mod update(s)…', p0=count),
        )

    def uninstall_selected_mod(self):
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, tr('Install in progress'), tr('Wait for the current installation to finish.'))
            return
        mod = self._selected_mod()
        if not mod or not self.root:
            return
        files = mod.dll_name + (tr(' and {p0}', p0=mod.ini_path.name) if mod.ini_path else "")
        answer = QMessageBox.warning(
            self,
            tr('Uninstall mod'),
            tr("Remove {p0} and this manager's tracked resources from {p1}?\nThis cannot be undone.", p0=files, p1=self.root if mod.root_loader else self._mods_dir()),
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return
        try:
            removed = uninstall_mod(
                self.root if mod.root_loader else self._mods_dir(),
                mod.dll_name,
                self._manifest_dir() / "loaders" if mod.root_loader else self._manifest_dir(),
                ini_path=mod.ini_path,
            )
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, tr('Could not uninstall mod'), str(error))
            return
        self.updates.pop(mod.dll_name.casefold(), None)
        self.latest_mods.discard(mod.dll_name.casefold())
        self.version_overrides.pop(mod.dll_name.casefold(), None)
        self.mod_overrides.pop(mod.dll_name.casefold(), None)
        self._save_install_state()
        self.selected_dll = None
        self.refresh_all()
        self.statusBar().showMessage(tr('Removed {p0}.', p0=', '.join((path.name for path in removed))), 7000)

    def refresh_catalog(self):
        if self._catalog_loading:
            return
        self._catalog_loading = True

        def complete(result, error):
            self._catalog_loading = False
            if error:
                self.catalog = []
                self.shop_table.setRowCount(0)
                self.shop_status.setText(str(error))
                self.shop_status.setStyleSheet(f"color: {theme.ORANGE};")
                self.install_button.setEnabled(False)
                if self._pending_mod_slug:
                    self._pending_mod_slug = None
                    self._show_error(tr('Could not open FH2Mods link'), error)
                return
            self.catalog = [mod for mod in result if mod.kind == "mod"]
            self._catalog_revision += 1
            self._requirements_pending.clear()
            self._requirements_checked.clear()
            self._requirements_errors.clear()
            self.refresh_mods()
            if self.root and self.game == "Forza Horizon 2":
                self._save_install_state()
            self._sort_catalog()
            self.shop_status.setText(tr('Loaded {p0} FH2 mods.', p0=len(self.catalog)))
            self.shop_status.setStyleSheet(f"color: {theme.GREEN};")
            self._filter_shop(self.shop_search.text())
            if self.catalog:
                first_visible = next(
                    (row for row in range(len(self.catalog)) if not self.shop_table.isRowHidden(row)),
                    None,
                )
                if first_visible is not None:
                    self.shop_table.selectRow(first_visible)
            if self._pending_mod_slug:
                self._install_pending_link()

        self._start_worker(lambda: fetch_catalog(DEFAULT_REGISTRY_URL), complete, tr('Contacting FH2Mods registry…'), context_bound=False)

    def _sort_catalog(self):
        selected = self.catalog[self.shop_table.currentRow()].slug if 0 <= self.shop_table.currentRow() < len(self.catalog) else ""
        mode = self.shop_sort.currentIndex()
        if mode < 2:
            def timestamp(mod):
                try:
                    return datetime.fromisoformat(mod.published_at.replace("Z", "+00:00")).timestamp()
                except ValueError:
                    return None
            dated = [(timestamp(mod), mod) for mod in self.catalog]
            known = [(date, mod) for date, mod in dated if date is not None]
            known.sort(key=lambda pair: pair[0], reverse=mode == 0)
            self.catalog = [mod for _, mod in known] + [mod for date, mod in dated if date is None]
        else:
            self.catalog.sort(key=lambda mod: mod.name.casefold(), reverse=mode == 3)
        self.shop_table.blockSignals(True)
        self.shop_table.setRowCount(len(self.catalog))
        for row, mod in enumerate(self.catalog):
            for column, value in enumerate((mod.name, mod.version or "—", mod.author or "—", mod.published_at[:10] or tr('Unknown'))):
                self.shop_table.setItem(row, column, QTableWidgetItem(value))
            self.shop_table.item(row, 3).setToolTip(mod.published_at or tr('Creation date not recorded by FH2Mods.'))
        self.shop_table.blockSignals(False)
        self._mark_installed_catalog()
        self.shop_table.resizeColumnsToContents()
        for column, maximum in ((1, 90), (2, 140), (3, 110)):
            self.shop_table.setColumnWidth(column, min(self.shop_table.columnWidth(column), maximum))
        self._filter_shop(self.shop_search.text())
        row = next((i for i, mod in enumerate(self.catalog) if mod.slug == selected and not self.shop_table.isRowHidden(i)), None)
        if row is None:
            row = next((i for i in range(len(self.catalog)) if not self.shop_table.isRowHidden(i)), None)
        if row is not None:
            self.shop_table.selectRow(row)
        self._select_catalog_mod()

    def _mark_installed_catalog(self):
        installed_catalog = (
            [self._catalog_for_installed(mod) for mod in self.mods]
            if self.game == "Forza Horizon 2" else []
        )
        for row, catalog_mod in enumerate(self.catalog):
            item = self.shop_table.item(row, 0)
            if item is None:
                continue
            installed = any(candidate is catalog_mod for candidate in installed_catalog)
            item.setText(f"✓ {catalog_mod.name}" if installed else catalog_mod.name)
            item.setForeground(QColor(theme.GREEN if installed else theme.FG))
            item.setToolTip(tr("✓ OK — Installed") if installed else "")

    def _select_catalog_mod(self):
        row = self.shop_table.currentRow()
        mod = self.catalog[row] if 0 <= row < len(self.catalog) else None
        self.shop_title.setText(mod.name if mod else tr('Select a catalog mod'))
        self.shop_title.setTextFormat(Qt.PlainText)
        self.shop_created.setText(tr('Created: {p0}', p0=mod.published_at[:10] or tr('Unknown')) if mod else "")
        if mod:
            self.shop_created.setText(
                tr('Created: {p0}  ·  Author: {p1}  ·  Latest version: {p2}', p0=mod.published_at[:10] or tr('Unknown'), p1=mod.author or tr('Unknown'), p2=mod.version or tr('Unknown'))
            )
        self.shop_created.setTextFormat(Qt.PlainText)
        self.shop_created.setWordWrap(True)
        self._stop_cover()
        if mod and mod.cover_url:
            self._load_cover(mod.cover_url)
        else:
            self.shop_cover.setText(tr('No cover available'))
        self.shop_description.setText(mod.description if mod else "")
        self.shop_description.setTextFormat(Qt.PlainText)
        source_url = (mod.source_url or (f"https://github.com/{mod.repository}" if mod.repository else "")) if mod else ""
        parsed = urlparse(source_url)
        if parsed.scheme in {"https", "http"} and parsed.hostname and not parsed.username and not parsed.password:
            self.shop_repository.setText(tr('Source: ') + theme.link(source_url, source_url.removeprefix("https://")))
        else:
            self.shop_repository.setText(tr('Source: not listed'))
        if mod:
            self._ensure_requirements(mod)
        self.shop_requirements.setText(self._catalog_requirements_html(mod) if mod else "")
        self.shop_open_button.setEnabled(bool(mod and mod.canonical_url))
        self.install_button.setEnabled(
            bool(mod and (mod.download_url or mod.repository) and self.root and self.game == "Forza Horizon 2")
        )

    def _stop_cover(self):
        self.shop_cover.clear()
        if self._cover_movie:
            self._cover_movie.stop()
            self._cover_movie.deleteLater()
            self._cover_movie = None
        if self._cover_buffer:
            self._cover_buffer.close()
            self._cover_buffer.deleteLater()
            self._cover_buffer = None

    def _cover_tab_changed(self, index: int):
        if self._cover_movie:
            self._cover_movie.setPaused(index != 1)

    def _show_cover(self, data: bytes):
        self._stop_cover()
        if data.startswith((b"GIF87a", b"GIF89a")):
            buffer = QBuffer(self)
            buffer.setData(data)
            if not buffer.open(QIODevice.ReadOnly):
                buffer.deleteLater()
                self.shop_cover.setText(tr('Cover animation buffer could not be opened.'))
                return
            movie = QMovie(buffer, b"gif", self)
            self._cover_buffer = buffer
            self._cover_movie = movie
            if not movie.isValid() or not movie.jumpToFrame(0):
                self._stop_cover()
                self.shop_cover.setText(tr('GIF cover could not be decoded.'))
                return
            movie.setScaledSize(movie.frameRect().size().scaled(QSize(520, 250), Qt.KeepAspectRatio))
            def failed(error):
                if self._cover_movie is movie:
                    # Qt's GIF reader can emit UnknownError at normal end-of-loop before rewinding.
                    if (
                        error == QImageReader.UnknownError and movie.frameCount() > 0
                        and movie.currentFrameNumber() == movie.frameCount() - 1
                    ):
                        return
                    message = movie.lastErrorString()
                    self._stop_cover()
                    self.shop_cover.setText(tr('GIF cover playback failed: {p0}', p0=message))
            movie.error.connect(failed)
            self.shop_cover.setMovie(movie)
            movie.start()
            movie.setPaused(self.tabs.currentIndex() != 1)
        else:
            pixmap = QPixmap()
            if not pixmap.loadFromData(data):
                self.shop_cover.setText(tr('Cover image could not be decoded.'))
                return
            self.shop_cover.setPixmap(pixmap.scaled(520, 250, Qt.KeepAspectRatio, Qt.SmoothTransformation))

    def closeEvent(self, event):
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, tr('Install in progress'), tr('Wait for the current installation to finish before closing the app.'))
            event.ignore()
            return
        self._stop_cover()
        super().closeEvent(event)

    def _load_cover(self, url: str):
        if url in self._cover_cache:
            data = self._cover_cache.pop(url)
            self._cover_cache[url] = data
            self._show_cover(data)
            return
        self.shop_cover.setText(tr('Loading cover…'))
        if url in self._cover_pending:
            return
        self._cover_pending.add(url)
        def download():
            parsed = urlparse(url)
            allowed = {"media.refil.cc", "fh2mods.com", "www.fh2mods.com", "i.imgur.com", "images.unsplash.com", "raw.githubusercontent.com", "github.com", "user-images.githubusercontent.com", "private-user-images.githubusercontent.com", "gitee.com", "img.itch.zone"}
            if parsed.scheme != "https" or parsed.hostname not in allowed:
                raise RegistryError("Cover uses an unsupported image host.")
            request = urllib.request.Request(url, headers={"User-Agent": "Anthem-Mod-Loader/0.2"})
            try:
                with urllib.request.urlopen(request, timeout=20) as response:
                    final = urlparse(response.geturl())
                    if final.scheme != "https" or final.hostname not in allowed:
                        raise RegistryError("Cover redirected to an unsupported image host.")
                    data = response.read(MAX_COVER_BYTES + 1)
                    if len(data) > MAX_COVER_BYTES:
                        raise RegistryError("Cover exceeds the 25 MiB limit.")
                    return data
            except (urllib.error.URLError, TimeoutError) as error:
                raise RegistryError(f"Could not download cover: {error}") from error
        def complete(data, error):
            self._cover_pending.discard(url)
            row = self.shop_table.currentRow()
            current = self.catalog[row].cover_url if 0 <= row < len(self.catalog) else ""
            if error:
                if current == url:
                    self.shop_cover.setText(str(error))
            else:
                self._cover_cache[url] = data
                while sum(len(item) for item in self._cover_cache.values()) > MAX_COVER_CACHE_BYTES:
                    del self._cover_cache[next(iter(self._cover_cache))]
                if current == url:
                    self._show_cover(data)
        self._start_worker(download, complete, tr('Loading mod cover…'), context_bound=False)

    def _filter_shop(self, query: str):
        needle = query.strip().casefold()
        for row, mod in enumerate(self.catalog):
            haystack = " ".join((mod.name, mod.author, mod.category, mod.description, *(str(item) for item in mod.requirements))).casefold()
            self.shop_table.setRowHidden(row, needle not in haystack)

    def open_catalog_page(self):
        row = self.shop_table.currentRow()
        if not 0 <= row < len(self.catalog):
            return
        url = self.catalog[row].canonical_url
        parsed = urlparse(url)
        if parsed.scheme == "https" and parsed.hostname == "fh2mods.com":
            QDesktopServices.openUrl(QUrl(url))

    def install_catalog_selection(self):
        row = self.shop_table.currentRow()
        if not 0 <= row < len(self.catalog) or not self.root:
            return
        mod = self.catalog[row]
        if self.game != "Forza Horizon 2":
            return
        root = self.root
        mods_dir = root / "fh2-mods"
        manifest_dir = self._manifest_dir()
        loader = next((definition for definition in loader_definitions(self.game) if definition[2].casefold() == mod.repository.casefold()), None)
        if mod.download_url and not self._safe_catalog_url(mod.download_url) and not mod.repository:
            QMessageBox.warning(self, tr('Unavailable package'), tr('This catalog entry does not have a safe HTTPS ZIP download URL.'))
            return
        answer = QMessageBox.question(
            self,
            tr('Install catalog mod'),
            tr('Download and install {p0} into {p1}?\n', p0=mod.name, p1=root if loader else mods_dir)
            + (
                tr('This root loader and its bundled resources will be installed beside azimuth.exe. Existing INIs are preserved.')
                if loader else
                tr("Mod DLLs and all files under the archive's fh2-mods folder will be installed. Platform metadata and proxy DLLs are excluded.")
            ),
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return
        if getattr(self, "_installing", False):
            self.statusBar().showMessage(tr('An installation is already running.'), 6000)
            return
        self._installing = True

        def prepare():
            fd, archive_name = tempfile.mkstemp(prefix="anthem-mod-shop-", suffix=".zip")
            os.close(fd)
            archive = Path(archive_name)
            try:
                if mod.download_url and self._safe_catalog_url(mod.download_url):
                    self._download_catalog_asset(mod.download_url, archive)
                elif mod.repository:
                    release = latest_release(mod.repository, None)
                    if not release:
                        raise RegistryError("No downloadable ZIP release is available for this catalog entry.")
                    download_release(release, archive)
                else:
                    raise RegistryError("This catalog entry has no usable package or GitHub repository.")
                conflicts = archive_conflicts(
                    archive,
                    root if loader else mods_dir,
                    loader[0] if loader else mod.dll_name or None,
                    root_loader=bool(loader),
                )
                return archive, conflicts
            except Exception:
                archive.unlink(missing_ok=True)
                raise

        def complete(result, error):
            self._installing = False
            if error:
                self._show_error(tr('Could not install catalog mod'), error)
                return
            key = result.installed[0].casefold()
            self.mod_overrides[key] = {
                "name": mod.name,
                "description": mod.description,
                "repository": mod.repository,
                "version": mod.version,
                "author": mod.author,
                "slug": mod.slug,
            }
            if mod.version:
                self.version_overrides[key] = mod.version
            self._save_install_state()
            self.refresh_all()
            self.statusBar().showMessage(
                tr('Installed {p0}: {p1} package file(s). Restart the game to load it.', p0=mod.name, p1=len(result.files)),
                9000,
            )

        def prepared(result, error):
            if error:
                self._installing = False
                self._show_error(tr('Could not prepare catalog mod'), error)
                return
            archive, conflicts = result
            if conflicts and not self._confirm_overwrite(mod.name, conflicts):
                archive.unlink(missing_ok=True)
                self._installing = False
                self.statusBar().showMessage(tr('Installation cancelled; existing files were not changed.'), 6000)
                return

            def install():
                try:
                    return install_mod_archive(
                        archive,
                        root if loader else mods_dir,
                        loader[0] if loader else mod.dll_name or None,
                        overwrite_dll=True,
                        manifest_dir=manifest_dir / "loaders" if loader else manifest_dir,
                        root_loader=bool(loader),
                    )
                finally:
                    archive.unlink(missing_ok=True)

            self._start_worker(install, complete, tr('Installing {p0}…', p0=mod.name))

        self._start_worker(prepare, prepared, tr('Downloading {p0}…', p0=mod.name))

    def _confirm_overwrite(self, name: str, conflicts: list[str]) -> bool:
        dialog = QMessageBox(self)
        dialog.setWindowTitle(tr('Mod files already exist'))
        dialog.setIcon(QMessageBox.Warning)
        dialog.setText(tr('{p0} package file(s) for {p1} already exist.', p0=len(conflicts), p1=name))
        dialog.setInformativeText(tr('Continue to overwrite these files? Existing INI files will be preserved.'))
        dialog.setDetailedText("\n".join(conflicts))
        proceed = dialog.addButton(tr('Continue'), QMessageBox.AcceptRole)
        cancel = dialog.addButton(QMessageBox.Cancel)
        dialog.setDefaultButton(cancel)
        dialog.setEscapeButton(cancel)
        dialog.exec()
        return dialog.clickedButton() == proceed

    @staticmethod
    def _safe_catalog_url(url: str) -> bool:
        try:
            parsed = urlparse(url)
            if parsed.scheme != "https":
                return False
            if parsed.hostname in {"fh2mods.com", "www.fh2mods.com"}:
                return parsed.path.startswith("/api/mods/") and parsed.path.endswith("/download")
            return parsed.hostname in {
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
            } and parsed.path.casefold().endswith(".zip")
        except ValueError:
            return False

    @staticmethod
    def _download_catalog_asset(url: str, destination: Path):
        import urllib.error
        import urllib.request

        request = urllib.request.Request(url, headers={"User-Agent": "Anthem-Mod-Loader/0.1"})
        try:
            with urllib.request.urlopen(request, timeout=45) as response:
                final = urlparse(response.geturl())
                if final.scheme != "https" or final.hostname not in {
                    "fh2mods.com",
                    "www.fh2mods.com",
                    "github.com",
                    "objects.githubusercontent.com",
                    "release-assets.githubusercontent.com",
                }:
                    raise RegistryError("The catalog download redirected to an unsupported host.")
                content_length = response.headers.get("Content-Length")
                if content_length and int(content_length) > 200 * 1024 * 1024:
                    raise RegistryError("The catalog archive exceeds the 200 MiB safety limit.")
                data = response.read(200 * 1024 * 1024 + 1)
                if len(data) > 200 * 1024 * 1024:
                    raise RegistryError("The catalog archive exceeds the 200 MiB safety limit.")
        except (urllib.error.URLError, TimeoutError) as error:
            raise RegistryError(f"Could not download the catalog archive: {error}") from error
        destination.write_bytes(data)

    def refresh_log(self):
        if not self.root:
            self.log_source.setText(tr('No Azimuth installation connected'))
            self.log_text.setPlainText("")
            return
        log_path = latest_platform_log(self._mods_dir())
        if not log_path:
            self.log_source.setText(tr('No platform.log or session log found'))
            self.log_text.setPlainText(tr('Start the game through Azimuth with FH2 Mod Platform installed to create a log.'))
            return
        self.log_source.setText(tr('Showing {p0}', p0=log_path))
        self.log_text.setPlainText(read_log_excerpt(log_path))
        self.log_text.verticalScrollBar().setValue(self.log_text.verticalScrollBar().maximum())

    def _install_state_key(self) -> str:
        if not self.root:
            raise InstallationError(tr('Select an Azimuth installation first.'))
        path = (str(self.root).casefold() + ("" if self.game == "Forza Horizon 2" else "|" + self.game)).encode("utf-8")
        return hashlib.sha256(path).hexdigest()[:24]

    def _load_install_state(self):
        if not self.root:
            self.version_overrides = {}
            self.mod_overrides = {}
            return
        key = self._install_state_key()
        raw = self.settings.value(f"install_state/{key}", "{}", type=str)
        try:
            state = json.loads(raw)
        except json.JSONDecodeError as error:
            self.version_overrides = {}
            self.mod_overrides = {}
            self.statusBar().showMessage(
                tr('Could not read cached versions for this install: {p0}', p0=error), 12000
            )
            return
        if not isinstance(state, dict):
            self.version_overrides = {}
            self.mod_overrides = {}
            self.statusBar().showMessage(tr('Cached install state is invalid; using platform metadata.'), 10000)
            return
        versions = state.get("versions", {})
        overrides = state.get("mods", {})
        self.version_overrides = (
            {key.casefold(): value for key, value in versions.items() if isinstance(key, str) and isinstance(value, str)}
            if isinstance(versions, dict)
            else {}
        )
        self.mod_overrides = (
            {
                key.casefold(): value
                for key, value in overrides.items()
                if isinstance(key, str)
                and isinstance(value, dict)
                and all(isinstance(field, str) and isinstance(text, str) for field, text in value.items())
            }
            if isinstance(overrides, dict)
            else {}
        )

    def _save_install_state(self):
        if not self.root:
            return
        state = {"versions": self.version_overrides, "mods": self.mod_overrides}
        self.settings.setValue(f"install_state/{self._install_state_key()}", json.dumps(state))
        self.settings.sync()

    def _manifest_dir(self) -> Path:
        key = self._install_state_key()
        base = Path(QStandardPaths.writableLocation(QStandardPaths.AppLocalDataLocation))
        return base / "install-manifests" / key

    def _installed_version(self, mod: InstalledMod) -> str:
        return self.version_overrides.get(mod.dll_name.casefold(), mod.version)

    def _clear_release_cache(self):
        def complete(result, error):
            if error:
                self._show_error(tr('Could not clear GitHub checks'), error)
            else:
                self.statusBar().showMessage(tr('Cached GitHub checks cleared. Server retry delays are still respected.'), 8000)
        self._start_worker(clear_release_cache, complete, tr('Clearing cached GitHub checks…'), context_bound=False)

    def _selected_mod(self) -> InstalledMod | None:
        row = self.mod_table.currentRow()
        return self.mods[row] if 0 <= row < len(self.mods) else None

    def _show_error(self, title: str, error: Exception):
        QMessageBox.warning(self, title, str(error))
        self.statusBar().showMessage(str(error), 10000)
