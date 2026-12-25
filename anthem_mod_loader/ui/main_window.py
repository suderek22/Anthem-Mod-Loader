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
        self.setWindowTitle(f"Edit {path.name}")
        self.resize(760, 540)
        self.editor = QPlainTextEdit()
        self.editor.setLineWrapMode(QPlainTextEdit.NoWrap)
        self.editor.setPlainText(path.read_text(encoding="utf-8-sig", errors="replace"))
        save = QPushButton("Save")
        save.setObjectName("primary")
        cancel = QPushButton("Cancel")
        save.clicked.connect(self._save)
        cancel.clicked.connect(self.reject)
        buttons = QHBoxLayout()
        buttons.addStretch(1)
        buttons.addWidget(cancel)
        buttons.addWidget(save)
        layout = QVBoxLayout(self)
        layout.addWidget(QLabel(f"Editing the existing INI in place: {path}"))
        layout.addWidget(self.editor)
        layout.addLayout(buttons)

    def _save(self):
        try:
            save_ini(self.path, self.editor.toPlainText())
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, "Could not save INI", str(error))
            return
        self.accept()


class MainWindow(QMainWindow):
    def __init__(self, install_dir: str | Path | None = None, prompt_for_install: bool = True, automatic_checks: bool = True):
        super().__init__()
        self.settings = QSettings("suderek22", "AnthemModLoader")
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
        self.path_edit.setPlaceholderText("Select the folder containing azimuth.exe and fh2-mods")
        self.path_edit.returnPressed.connect(self.apply_installation)
        browse = QPushButton("Browse…")
        browse.clicked.connect(self.choose_installation)
        apply_path = QPushButton("Connect")
        apply_path.clicked.connect(self.apply_installation)
        path_row.addWidget(self.path_edit, 1)
        path_row.addWidget(browse)
        path_row.addWidget(apply_path)
        layout.addLayout(path_row)

        self.tabs = QTabWidget()
        self.tabs.addTab(self._mods_page(), "Installed Mods")
        self.tabs.addTab(self._shop_page(), "Mods Shop")
        self.tabs.addTab(self._logs_page(), "Platform Log")
        self.tabs.addTab(self._settings_page(), "Settings")
        self.tabs.addTab(self._help_page(), "How to?")
        self.tabs.currentChanged.connect(self._cover_tab_changed)
        layout.addWidget(self.tabs, 1)
        self.setCentralWidget(root_widget)
        self.statusBar().showMessage("Choose your Azimuth installation to get started.")
        self.app_version_label = QLabel(f"v{APP_VERSION}")
        self.app_version_label.setOpenExternalLinks(True)
        self.statusBar().addPermanentWidget(self.app_version_label)

    def _mods_page(self) -> QWidget:
        page = QWidget()
        outer = QVBoxLayout(page)
        toolbar = QHBoxLayout()
        install_loader = QPushButton("Install loader")
        install_loader.clicked.connect(self.install_loader)
        toolbar.addWidget(install_loader)
        self.mod_count = QLabel("No installation connected")
        refresh = QPushButton("Refresh")
        refresh.clicked.connect(self.refresh_all)
        check_all = QPushButton("Check all updates")
        check_all.clicked.connect(lambda: self.check_all_updates(force_refresh=True))
        self.update_all_button = QPushButton("Update all")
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
        game_layout.addWidget(QLabel("Game"))
        self.game_select = QComboBox()
        self.game_select.addItems(list(GAMES))
        self.game_select.setCurrentText(self.game)
        self.game_select.currentTextChanged.connect(self._change_game)
        game_layout.addWidget(self.game_select)
        self.game_cover = QLabel("No installation connected")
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
        self.play_button = QPushButton("Play")
        self.play_button.setObjectName("primary")
        self.play_button.setEnabled(False)
        self.play_button.clicked.connect(self.play_game)
        game_layout.addWidget(self.play_button)
        self.azimuth_button = QPushButton("Open Azimuth")
        self.azimuth_button.setEnabled(False)
        self.azimuth_button.clicked.connect(self.open_azimuth)
        game_layout.addWidget(self.azimuth_button)
        game_layout.addStretch(1)
        split.addWidget(game_info)
        self.mod_table = QTableWidget(0, 5)
        self.mod_table.setHorizontalHeaderLabels(["Mod", "Version", "Author", "Last run", "Update"])
        self.mod_table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.mod_table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.mod_table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.mod_table.verticalHeader().setVisible(False)
        self.mod_table.horizontalHeader().setSectionResizeMode(0, QHeaderView.Stretch)
        self.mod_table.itemSelectionChanged.connect(self._select_mod)
        split.addWidget(self.mod_table)

        details = QWidget()
        details_layout = QVBoxLayout(details)
        self.mod_title = QLabel("Select a mod")
        self.mod_title.setStyleSheet("font-size: 16pt; font-weight: 600;")
        self.mod_title.setWordWrap(True)
        self.mod_version = QLabel("")
        self.mod_version.setWordWrap(True)
        self.mod_desc = QLabel("Installed mods and unmanaged DLLs will be listed here.")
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
        self.toggle_button = QPushButton("Disable")
        self.toggle_button.clicked.connect(self.toggle_selected_mod)
        self.ini_button = QPushButton("Edit INI")
        self.ini_button.clicked.connect(self.edit_selected_ini)
        self.check_button = QPushButton("Check updates")
        self.check_button.clicked.connect(self.check_selected_update)
        self.update_button = QPushButton("Update now")
        self.update_button.setObjectName("primary")
        self.update_button.clicked.connect(self.update_selected_mod)
        self.uninstall_button = QPushButton("Uninstall")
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
        toolbar.addWidget(QLabel("Catalog from fh2mods.com"))
        self.shop_status = QLabel("Registry catalog has not been loaded.")
        self.shop_status.setWordWrap(True)
        refresh = QPushButton("Refresh catalog")
        refresh.clicked.connect(self.refresh_catalog)
        website = QPushButton("Open FH2Mods")
        website.clicked.connect(lambda: QDesktopServices.openUrl(QUrl("https://fh2mods.com/mods")))
        toolbar.addWidget(refresh)
        toolbar.addWidget(website)
        layout.addLayout(toolbar)
        layout.addWidget(self.shop_status)
        self.shop_search = QLineEdit()
        self.shop_search.setPlaceholderText("Search mods, author, category, or summary…")
        self.shop_search.textChanged.connect(self._filter_shop)
        layout.addWidget(self.shop_search)
        self.shop_sort = QComboBox()
        self.shop_sort.addItems(["Newest first", "Oldest first", "Name A–Z", "Name Z–A"])
        self.shop_sort.currentIndexChanged.connect(self._sort_catalog)
        layout.addWidget(self.shop_sort)
        split = QSplitter(Qt.Horizontal)
        self.shop_table = QTableWidget(0, 4)
        self.shop_table.setHorizontalHeaderLabels(["Mod", "Version", "Author", "Created"])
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
        self.shop_title = QLabel("Select a catalog mod")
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
        self.shop_open_button = QPushButton("View on FH2Mods")
        self.shop_open_button.clicked.connect(self.open_catalog_page)
        self.install_button = QPushButton("Download and install")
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
        self.log_source = QLabel("No log selected")
        refresh = QPushButton("Refresh log")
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
        layout = QVBoxLayout(page)
        protocol_note = QLabel(
            "Register fh2mods:// links for this Windows user to open mods in this app. "
            "No administrator rights are needed. Register again if you move the portable app. "
            "Website download buttons will be added later."
        )
        protocol_note.setWordWrap(True)
        layout.addWidget(protocol_note)
        register = QPushButton("Register FH2Mods links")
        register.clicked.connect(self.register_mod_links)
        layout.addWidget(register, 0, Qt.AlignLeft)
        cache_note = QLabel(
            "GitHub updates use public release pages: no token or GitHub CLI is needed. "
            "Mod startup checks reuse release data for one hour. Manual checks and the app's startup check fetch fresh data."
        )
        cache_note.setWordWrap(True)
        layout.addWidget(cache_note)
        clear_cache = QPushButton("Clear cached GitHub checks")
        clear_cache.clicked.connect(self._clear_release_cache)
        layout.addWidget(clear_cache, 0, Qt.AlignLeft)
        notes = QLabel(
            "The manager reads the platform's native platform-disabled.txt switch list. "
            "Enable/disable changes apply at the next game launch. INI edits are saved directly to fh2-mods. "
            "Uninstall removes the selected mod DLL, its matching INI, and tracked package resources."
        )
        notes.setWordWrap(True)
        layout.addWidget(notes)
        layout.addStretch(1)
        return page

    def _help_page(self) -> QWidget:
        page = QWidget()
        layout = QVBoxLayout(page)
        help_text = QTextBrowser()
        help_text.setHtml(
            "<h2>How to use Anthem Mod Loader</h2>"
            "<h3>1. Connect your game</h3>"
            "<p>Choose your game on Installed Mods. Browse to the folder containing azimuth.exe, "
            "then click Connect. Each game remembers its own folder.</p>"
            "<p><b>Play</b> starts FH2 or FH3 directly, skipping the launcher. F&amp;F Play support "
            "is coming later. <b>Open Azimuth</b> opens the launcher without game arguments.</p>"
            "<h3>2. Manage installed mods</h3>"
            "<p>Select a mod to enable/disable it, edit its INI, check updates, or uninstall it. "
            "Changes apply on the next game launch. Existing INIs are preserved during updates. "
            "Use Install loader if the platform is missing, and Update all for available mod updates.</p>"
            "<h3>3. Download mods</h3>"
            "<p>Mods Shop is for FH2 only. Search or sort the catalog, select a mod, and click "
            "Download and install. Review the destination and confirm. If package files already exist, "
            "Continue replaces them; Cancel leaves them untouched. INIs are preserved. Update now replaces "
            "files without an extra overwrite prompt. Close the game before replacing mod files.</p>"
            "<p>Requirements at the bottom show installed, missing, disabled, or outdated dependencies "
            "and their minimum versions. Click a requirement to select it in the shop or open its FH2Mods page.</p>"
            "<h3>4. Open website links</h3>"
            "<p>In Settings, click Register FH2Mods links once for this Windows user. A link such as "
            "fh2mods://fh2mods.com/mods/tire-smoke-color opens this app, selects FH2, and asks you to "
            "confirm installation from the catalog. Website buttons will be delivered later. "
            "Keep the complete portable app folder; register again after moving it.</p>"
            "<h3>5. Troubleshooting and updates</h3>"
            "<p>Last run indicates a mod's logged status. Select it for warning/error excerpts, or read "
            "Platform Log for more details. Startup refreshes the shop and checks mod/app updates. "
            "The app version is at bottom right; a newer app release offers to open its download page. "
            "GitHub checks need no account or CLI. Settings can clear cached checks, but server retry delays still apply.</p>"
        )
        layout.addWidget(help_text)
        return page

    def register_mod_links(self):
        try:
            register_protocol()
        except OSError as error:
            self._show_error("Could not register FH2Mods links", error)
            return
        QMessageBox.information(self, "FH2Mods links registered", "FH2Mods links will open this app. Register again if you move it.")

    def _launch_azimuth(self, arguments: list[str]):
        try:
            if not self.root:
                raise InstallationError("Select an Azimuth installation first.")
            root = validate_azimuth(self.root)
            subprocess.Popen([str(root / "azimuth.exe"), *arguments], cwd=str(root))
        except (OSError, InstallationError) as error:
            self._show_error("Could not start Azimuth", error)
            return
        self.statusBar().showMessage("Azimuth started.", 5000)

    def play_game(self):
        game_id = {"Forza Horizon 2": "fh2", "Forza Horizon 3": "fh3"}.get(self.game)
        if not game_id:
            QMessageBox.information(self, "Play unavailable", "Direct Play support for F&F will be delivered later. Use Open Azimuth.")
            return
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, "Install in progress", "Wait for the current installation to finish before playing.")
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
            self._show_error("Invalid FH2Mods link", error)
            return
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            QMessageBox.warning(self, "Request in progress", "Wait for the current mod request to finish, then open the link again.")
            return
        self.game_select.setCurrentText("Forza Horizon 2")
        if not self.root:
            self.choose_installation()
        if not self.root:
            QMessageBox.warning(self, "Installation required", "Connect your FH2 Azimuth folder, then open the link again.")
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
            QMessageBox.warning(self, "Mod not found", f"The FH2 catalog does not contain '{slug}'.")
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
            self, "Select Azimuth installation", self.path_edit.text() or str(Path.home())
        )
        if folder:
            self.path_edit.setText(os.path.normpath(folder))
            self.apply_installation()

    def _mods_dir(self) -> Path:
        if not self.root:
            raise InstallationError("Select an Azimuth installation first.")
        return self.root / GAMES[self.game][0]

    def _change_game(self, game: str):
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            self.game_select.blockSignals(True)
            self.game_select.setCurrentText(self.game)
            self.game_select.blockSignals(False)
            QMessageBox.warning(self, "Request in progress", "Wait for the current mod request or installation to finish.")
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
                self.app_version_label.setText(f"v{APP_VERSION} · Update check failed")
                self.app_version_label.setToolTip(str(error))
            elif result:
                self.app_version_label.setText(
                    f'v{APP_VERSION} · <a href="https://github.com/suderek22/Anthem-Mod-Loader/releases/latest">'
                    f'Update {result.version}</a>'
                )
                if self._notified_app_version != result.version:
                    self._notified_app_version = result.version
                    answer = QMessageBox.question(
                        self,
                        "Anthem Mod Loader update available",
                        f"Anthem Mod Loader {result.version} is available.\n"
                        f"You are running {APP_VERSION}.\n\nOpen the release download page?",
                        QMessageBox.Yes | QMessageBox.No,
                        QMessageBox.No,
                    )
                    if answer == QMessageBox.Yes:
                        QDesktopServices.openUrl(QUrl("https://github.com/suderek22/Anthem-Mod-Loader/releases/latest"))
            else:
                self.app_version_label.setText(f"v{APP_VERSION} · Latest")
        self._start_worker(
            lambda: latest_release("suderek22/Anthem-Mod-Loader", APP_VERSION, force_refresh=True),
            complete,
            "Checking Anthem Mod Loader version…",
            context_bound=False,
        )

    def install_loader(self):
        if not self.root:
            QMessageBox.warning(self, "No installation", "Connect an Azimuth folder first.")
            return
        choices = loader_definitions(self.game)
        dialog = QDialog(self)
        dialog.setWindowTitle("Install Azimuth loader")
        layout = QVBoxLayout(dialog)
        choice = QComboBox()
        choice.addItems([f"{name} ({dll})" for dll, name, _ in choices])
        layout.addWidget(choice)
        layout.addWidget(QLabel("Installs next to azimuth.exe. Existing INI files are preserved."))
        button = QPushButton("Download and install")
        button.clicked.connect(dialog.accept)
        layout.addWidget(button)
        if dialog.exec() != QDialog.Accepted:
            return
        dll, name, repository = choices[choice.currentIndex()]
        mod = InstalledMod(dll, name, "", "", repository, True, None, root_loader=True)
        def complete(update, error):
            if error:
                self._show_error("Loader download failed", error)
            elif update:
                self._run_updates([(mod, update)])
        self._start_worker(lambda: latest_release(repository, None), complete, f"Finding {name} release…")

    def apply_installation(self):
        if getattr(self, "_installing", False) or self._pending_mod_slug or self._handling_mod_link:
            QMessageBox.warning(self, "Request in progress", "Wait for the current mod request or installation to finish.")
            return
        try:
            self.root = validate_azimuth(self.path_edit.text())
        except (InstallationError, OSError) as error:
            self.root = None
            QMessageBox.warning(self, "Invalid Azimuth folder", str(error))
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
        self.play_button.setToolTip("F&F Play support is coming later." if self.game == "Forza Horizon 2 F&F" else "")
        self.azimuth_button.setEnabled(bool(self.root))
        self.game_cover.clear()
        self.game_version.setText("Game version: Unknown")
        self.azimuth_version.setText("Azimuth version: Unknown")
        self.game_title_id.setText("")
        if not self.root:
            self.game_cover.setText("No installation connected")
            return
        try:
            info = read_game_info(self.root, self.game)
        except (OSError, ValueError) as error:
            self.game_cover.setText("Could not read game information")
            self.statusBar().showMessage(str(error), 12000)
            return
        self.game_version.setText(f"Game version: {info.version or 'Unknown'}")
        self.azimuth_version.setText(f"Azimuth version: {info.azimuth_version or 'Unknown'}")
        self.game_title_id.setText(f"Title: {info.title_id}" if info.title_id else "")
        if info.cover_path:
            pixmap = QPixmap(str(info.cover_path))
            if pixmap.isNull():
                self.game_cover.setText("Game cover could not be decoded")
                self.statusBar().showMessage(f"Could not decode game cover: {info.cover_path}", 10000)
            else:
                self.game_cover.setPixmap(pixmap.scaled(220, 260, Qt.KeepAspectRatio, Qt.SmoothTransformation))
        else:
            self.game_cover.setText("No cached game cover available")

    def refresh_mods(self):
        if not self.root:
            self.mods = []
            self.mod_table.setRowCount(0)
            self.mod_count.setText("No installation connected")
            self._show_mod(None)
            self._refresh_requirements()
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
        log_path = latest_platform_log(self._mods_dir())
        self.mod_table.setRowCount(len(self.mods))
        for row, mod in enumerate(self.mods):
            health = inspect_mod_health(log_path, mod)
            state = {"OK": "✓ OK", "WARNING": "! Warning", "CHECK": "! Check", "UNKNOWN": "? No data", "OFF": "Off"}[
                health.status
            ]
            update = self.updates.get(mod.dll_name.casefold())
            update_text = f"New {update.version}" if update else (
                "Latest" if mod.dll_name.casefold() in self.latest_mods else ("Check" if mod.repository else "—")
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
                    item.setToolTip(f"Version {update.version} is available.")
                elif column == 4 and update_text == "Latest":
                    item.setForeground(QColor(theme.GREEN))
                self.mod_table.setItem(row, column, item)
            self.mod_table.item(row, 0).setData(Qt.UserRole, mod.dll_name)
        self.mod_table.resizeColumnsToContents()
        for column, maximum in ((1, 90), (2, 130), (3, 90), (4, 120)):
            self.mod_table.setColumnWidth(column, min(self.mod_table.columnWidth(column), maximum))
        self.mod_count.setText(f"{len(self.mods)} mod/loader DLL(s) · {self.game}")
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
        self.statusBar().showMessage(f"Loaded {len(self.mods)} mod DLL(s).", 5000)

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
        self.mod_title.setText(mod.name if mod else "Select a mod")
        self.mod_version.setText(
            f"{mod.dll_name}  ·  {mod.version or 'version unknown'}" if mod else ""
        )
        self.mod_desc.setText(
            (mod.description or "No platform metadata description is available.")
            if mod
            else "Installed mods and unmanaged DLLs will be listed here."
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
            self.toggle_button.setText("Disable" if mod.enabled else "Enable")
            self.ini_button.setText("Edit INI" if mod.ini_path else "No INI")
            self.ini_button.setToolTip(str(mod.ini_path) if mod.ini_path else "")
            if update:
                self.update_note.setText(f"Version {update.version} is available ({update.asset_name}).")
            else:
                self.update_note.setText("")
        else:
            self.mod_health.setText("")
            self.mod_health.setStyleSheet("")
            self.toggle_button.setText("Disable")
            self.ini_button.setText("Edit INI")
            self.ini_button.setToolTip("")
            self.update_note.setText("")
        catalog_mod = self._catalog_for_installed(mod) if mod else None
        if catalog_mod:
            self._ensure_requirements(catalog_mod)
        self.mod_requirements.setText(
            self._catalog_requirements_html(catalog_mod) if catalog_mod
            else ("Requirements: no catalog metadata available." if mod else "")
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
            f"Checking {mod.name} requirements on FH2Mods…", context_bound=False,
        )

    def _catalog_requirements_html(self, mod: CatalogMod) -> str:
        error = self._requirements_errors.get(mod.slug)
        pending = mod.slug in self._requirements_pending
        if not mod.requirements and (error or pending):
            text = "Requirements: checking the FH2Mods website…" if pending else "Requirements could not be verified."
        else:
            text = self._requirements_html(mod.requirements)
        if error:
            text += f'<br><span style="color: {theme.ORANGE};">{escape(error)} API requirements may be incomplete. Refresh the catalog to retry.</span>'
        elif pending and mod.requirements:
            text += "<br>Checking the FH2Mods website; API requirements may be incomplete."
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
            return "Not checked: connect your Azimuth installation", theme.FG_DIM
        version = ""
        if requirement.key.casefold() == "azimuth":
            try:
                version = file_version(self.root / "azimuth.exe")
            except (OSError, ValueError) as error:
                self.statusBar().showMessage(str(error), 12000)
                return f"Could not read version: {error}", theme.ORANGE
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
                    return "Optional: not installed", theme.FG_DIM
                return ("Missing" if not matches else "Cannot identify installed dependency"), theme.ORANGE
            installed = matches[0]
            version = self._installed_version(installed)
            if not installed.enabled:
                return "Disabled: enable this dependency before playing", theme.ORANGE
        if requirement.version:
            minimum = re.fullmatch(r"(?:>=\s*|[vV])?(\d+(?:\.\d+)*)(?:\+)?", requirement.version.strip())
            if not minimum:
                return f"Cannot verify version constraint '{requirement.version}'", theme.ORANGE
            if not re.fullmatch(r"[vV]?\d+(?:\.\d+)*", version):
                return "Installed version unknown", theme.ORANGE
            if has_newer_version(minimum.group(1), version):
                return f"Too old: installed {version}; minimum {minimum.group(1)}", theme.ORANGE
        if not version and requirement.key.casefold() == "azimuth":
            return "Installed version unknown", theme.ORANGE
        return f"OK: installed {version or 'version unknown'}", theme.GREEN

    def _requirements_html(self, requirements: tuple[ModRequirement, ...]) -> str:
        if not requirements:
            return "Requirements: none listed."
        lines = ["<b>Requirements</b>"]
        for requirement in requirements:
            text = requirement.label
            if requirement.version:
                text += f" (minimum {requirement.version})"
            if not requirement.required:
                text += " [optional]"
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
            QMessageBox.warning(self, "Invalid requirement", "The catalog dependency does not have a valid mod slug.")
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
                QMessageBox.warning(self, "Could not open requirement", "Windows could not open the FH2Mods dependency page.")

    def toggle_selected_mod(self):
        mod = self._selected_mod()
        if not mod or not self.root or mod.root_loader:
            return
        try:
            set_mod_enabled(self._mods_dir(), mod.dll_name, not mod.enabled)
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, "Could not change mod state", str(error))
            return
        self.refresh_mods()
        self.statusBar().showMessage("Mod state saved; the change takes effect on the next game start.", 7000)

    def edit_selected_ini(self):
        mod = self._selected_mod()
        if not mod or not mod.ini_path:
            return
        if IniEditor(mod.ini_path, self).exec() == QDialog.Accepted:
            self.statusBar().showMessage(f"Saved {mod.ini_path.name}.", 5000)

    def check_selected_update(self):
        mod = self._selected_mod()
        if not mod or not mod.repository:
            QMessageBox.information(self, "No update source", "This mod has no GitHub repository in platform metadata.")
            return

        def check():
            return mod.dll_name, latest_release(mod.repository, self._installed_version(mod), force_refresh=True)

        def complete(result, error):
            if error:
                self._show_error("Update check failed", error)
                return
            dll_name, update = result
            if update:
                self.latest_mods.discard(dll_name.casefold())
                self.updates[dll_name.casefold()] = update
                self.statusBar().showMessage(f"{update.version} is available for {mod.name}.", 8000)
            else:
                self.latest_mods.add(dll_name.casefold())
                self.updates.pop(dll_name.casefold(), None)
                self.statusBar().showMessage(f"{mod.name} is up to date.", 6000)
            self._show_mod(self._selected_mod())
            self.refresh_mods()

        self._start_worker(check, complete, f"Checking GitHub releases for {mod.name}…")

    def check_all_updates(self, force_refresh: bool = False):
        targets = [mod for mod in self.mods if mod.repository]
        if not targets:
            self.statusBar().showMessage("No installed mods have a GitHub repository configured.", 6000)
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
                self._show_error("Update check failed", error)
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
            text = f"Checked {len(found)} repository-backed mod(s); {update_count} update(s) available."
            if failures:
                text += " " + " ".join(failures[:3])
            self.statusBar().showMessage(text, 15000)

        self._start_worker(check, complete, f"Checking {len(targets)} GitHub repositories…")

    def update_all_mods(self):
        targets = [mod for mod in self.mods if mod.repository]
        if not targets:
            self.statusBar().showMessage("No installed mods have a GitHub repository configured.", 6000)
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
                self._show_error("Update check failed", error)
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
                        f"No updates found; {len(failures)} repository check(s) failed. "
                        + " ".join(failures[:3])
                    )
                else:
                    text = "All repository-backed mods are up to date."
                self.statusBar().showMessage(text, 15000)
                return
            summary = "\n".join(f"{mod.name}: {update.version}" for mod, update in available[:12])
            if len(available) > 12:
                summary += f"\n…and {len(available) - 12} more"
            answer = QMessageBox.question(
                self,
                "Update all mods",
                f"{len(available)} update(s) are available:\n\n{summary}\n\n"
                "Download and install all available updates now? Existing INI files will be preserved.",
                QMessageBox.Yes | QMessageBox.No,
                QMessageBox.No,
            )
            if answer == QMessageBox.Yes:
                self._run_updates(available)
            elif failures:
                self.statusBar().showMessage(
                    f"Found {len(available)} update(s); {len(failures)} repository check(s) failed.",
                    12000,
                )

        self._start_worker(check, complete, f"Checking updates for {len(targets)} installed mods…")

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
            self.statusBar().showMessage("An installation is already running.", 6000)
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
                self._show_error("Could not install mod updates", error)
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
                    f"Update successful: {names}. Restart the game to load the updated files."
                    + (
                        " The legacy DWrite.dll was left untouched; review it before launching FH3."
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
                    f"Updated {len(successes)} mod(s); {len(failures)} update(s) failed.",
                    15000,
                )
                QMessageBox.warning(self, "Some updates failed", detail)
            elif successes:
                self.statusBar().showMessage(
                    f"Successfully updated {len(successes)} mod(s).", 10000
                )
            else:
                self.statusBar().showMessage("No updates were installed.", 8000)

        count = len(updates)
        self._start_worker(
            install_updates,
            complete,
            f"Downloading and installing {count} mod update(s)…",
        )

    def uninstall_selected_mod(self):
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, "Install in progress", "Wait for the current installation to finish.")
            return
        mod = self._selected_mod()
        if not mod or not self.root:
            return
        files = mod.dll_name + (f" and {mod.ini_path.name}" if mod.ini_path else "")
        answer = QMessageBox.warning(
            self,
            "Uninstall mod",
            f"Remove {files} and this manager's tracked resources from {self.root if mod.root_loader else self._mods_dir()}?\n"
            "This cannot be undone.",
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
            QMessageBox.critical(self, "Could not uninstall mod", str(error))
            return
        self.updates.pop(mod.dll_name.casefold(), None)
        self.latest_mods.discard(mod.dll_name.casefold())
        self.version_overrides.pop(mod.dll_name.casefold(), None)
        self.mod_overrides.pop(mod.dll_name.casefold(), None)
        self._save_install_state()
        self.selected_dll = None
        self.refresh_all()
        self.statusBar().showMessage(f"Removed {', '.join(path.name for path in removed)}.", 7000)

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
                    self._show_error("Could not open FH2Mods link", error)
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
            self.shop_status.setText(f"Loaded {len(self.catalog)} FH2 mods.")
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

        self._start_worker(lambda: fetch_catalog(DEFAULT_REGISTRY_URL), complete, "Contacting FH2Mods registry…", context_bound=False)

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
            for column, value in enumerate((mod.name, mod.version or "—", mod.author or "—", mod.published_at[:10] or "Unknown")):
                self.shop_table.setItem(row, column, QTableWidgetItem(value))
            self.shop_table.item(row, 3).setToolTip(mod.published_at or "Creation date not recorded by FH2Mods.")
        self.shop_table.blockSignals(False)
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

    def _select_catalog_mod(self):
        row = self.shop_table.currentRow()
        mod = self.catalog[row] if 0 <= row < len(self.catalog) else None
        self.shop_title.setText(mod.name if mod else "Select a catalog mod")
        self.shop_title.setTextFormat(Qt.PlainText)
        self.shop_created.setText(f"Created: {mod.published_at[:10] or 'Unknown'}" if mod else "")
        if mod:
            self.shop_created.setText(
                f"Created: {mod.published_at[:10] or 'Unknown'}  ·  "
                f"Author: {mod.author or 'Unknown'}  ·  Latest version: {mod.version or 'Unknown'}"
            )
        self.shop_created.setTextFormat(Qt.PlainText)
        self.shop_created.setWordWrap(True)
        self._stop_cover()
        if mod and mod.cover_url:
            self._load_cover(mod.cover_url)
        else:
            self.shop_cover.setText("No cover available")
        self.shop_description.setText(mod.description if mod else "")
        self.shop_description.setTextFormat(Qt.PlainText)
        source_url = (mod.source_url or (f"https://github.com/{mod.repository}" if mod.repository else "")) if mod else ""
        parsed = urlparse(source_url)
        if parsed.scheme in {"https", "http"} and parsed.hostname and not parsed.username and not parsed.password:
            self.shop_repository.setText("Source: " + theme.link(source_url, source_url.removeprefix("https://")))
        else:
            self.shop_repository.setText("Source: not listed")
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
                self.shop_cover.setText("Cover animation buffer could not be opened.")
                return
            movie = QMovie(buffer, b"gif", self)
            self._cover_buffer = buffer
            self._cover_movie = movie
            if not movie.isValid() or not movie.jumpToFrame(0):
                self._stop_cover()
                self.shop_cover.setText("GIF cover could not be decoded.")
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
                    self.shop_cover.setText(f"GIF cover playback failed: {message}")
            movie.error.connect(failed)
            self.shop_cover.setMovie(movie)
            movie.start()
            movie.setPaused(self.tabs.currentIndex() != 1)
        else:
            pixmap = QPixmap()
            if not pixmap.loadFromData(data):
                self.shop_cover.setText("Cover image could not be decoded.")
                return
            self.shop_cover.setPixmap(pixmap.scaled(520, 250, Qt.KeepAspectRatio, Qt.SmoothTransformation))

    def closeEvent(self, event):
        if getattr(self, "_installing", False):
            QMessageBox.warning(self, "Install in progress", "Wait for the current installation to finish before closing the app.")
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
        self.shop_cover.setText("Loading cover…")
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
        self._start_worker(download, complete, "Loading mod cover…", context_bound=False)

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
            QMessageBox.warning(self, "Unavailable package", "This catalog entry does not have a safe HTTPS ZIP download URL.")
            return
        answer = QMessageBox.question(
            self,
            "Install catalog mod",
            f"Download and install {mod.name} into {root if loader else mods_dir}?\n"
            + (
                "This root loader and its bundled resources will be installed beside azimuth.exe. Existing INIs are preserved."
                if loader else
                "Mod DLLs and all files under the archive's fh2-mods folder will be installed. Platform metadata and proxy DLLs are excluded."
            ),
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return
        if getattr(self, "_installing", False):
            self.statusBar().showMessage("An installation is already running.", 6000)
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
                self._show_error("Could not install catalog mod", error)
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
                f"Installed {mod.name}: {len(result.files)} package file(s). Restart the game to load it.",
                9000,
            )

        def prepared(result, error):
            if error:
                self._installing = False
                self._show_error("Could not prepare catalog mod", error)
                return
            archive, conflicts = result
            if conflicts and not self._confirm_overwrite(mod.name, conflicts):
                archive.unlink(missing_ok=True)
                self._installing = False
                self.statusBar().showMessage("Installation cancelled; existing files were not changed.", 6000)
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

            self._start_worker(install, complete, f"Installing {mod.name}…")

        self._start_worker(prepare, prepared, f"Downloading {mod.name}…")

    def _confirm_overwrite(self, name: str, conflicts: list[str]) -> bool:
        dialog = QMessageBox(self)
        dialog.setWindowTitle("Mod files already exist")
        dialog.setIcon(QMessageBox.Warning)
        dialog.setText(f"{len(conflicts)} package file(s) for {name} already exist.")
        dialog.setInformativeText("Continue to overwrite these files? Existing INI files will be preserved.")
        dialog.setDetailedText("\n".join(conflicts))
        proceed = dialog.addButton("Continue", QMessageBox.AcceptRole)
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
            self.log_source.setText("No Azimuth installation connected")
            self.log_text.setPlainText("")
            return
        log_path = latest_platform_log(self._mods_dir())
        if not log_path:
            self.log_source.setText("No platform.log or session log found")
            self.log_text.setPlainText("Start the game through Azimuth with FH2 Mod Platform installed to create a log.")
            return
        self.log_source.setText(f"Showing {log_path}")
        self.log_text.setPlainText(read_log_excerpt(log_path))
        self.log_text.verticalScrollBar().setValue(self.log_text.verticalScrollBar().maximum())

    def _install_state_key(self) -> str:
        if not self.root:
            raise InstallationError("Select an Azimuth installation first.")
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
                f"Could not read cached versions for this install: {error}", 12000
            )
            return
        if not isinstance(state, dict):
            self.version_overrides = {}
            self.mod_overrides = {}
            self.statusBar().showMessage("Cached install state is invalid; using platform metadata.", 10000)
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
                self._show_error("Could not clear GitHub checks", error)
            else:
                self.statusBar().showMessage("Cached GitHub checks cleared. Server retry delays are still respected.", 8000)
        self._start_worker(clear_release_cache, complete, "Clearing cached GitHub checks…", context_bound=False)

    def _selected_mod(self) -> InstalledMod | None:
        row = self.mod_table.currentRow()
        return self.mods[row] if 0 <= row < len(self.mods) else None

    def _show_error(self, title: str, error: Exception):
        QMessageBox.warning(self, title, str(error))
        self.statusBar().showMessage(str(error), 10000)
