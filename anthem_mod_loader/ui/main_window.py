from __future__ import annotations

import os
import tempfile
from pathlib import Path
from urllib.parse import urlparse

from PySide6.QtCore import QObject, QRunnable, QSettings, QThreadPool, Qt, QUrl, Signal
from PySide6.QtGui import QColor, QDesktopServices
from PySide6.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QDialog,
    QFileDialog,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMessageBox,
    QPlainTextEdit,
    QPushButton,
    QSplitter,
    QTabWidget,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from .. import APP_NAME, APP_VERSION
from ..github import GitHubError, ReleaseUpdate, download_release, latest_release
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
)
from ..registry import CatalogMod, DEFAULT_REGISTRY_URL, RegistryError, fetch_catalog
from .. import theme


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
    def __init__(self, install_dir: str | Path | None = None, prompt_for_install: bool = True):
        super().__init__()
        self.settings = QSettings("suderek22", "AnthemModLoader")
        self.pool = QThreadPool.globalInstance()
        self.root: Path | None = None
        self.mods: list[InstalledMod] = []
        self.selected_dll: str | None = None
        self.updates: dict[str, ReleaseUpdate] = {}
        self.catalog: list[CatalogMod] = []
        self._workers: list[Worker] = []

        self.setWindowTitle(f"{APP_NAME} {APP_VERSION}")
        self.resize(1180, 760)
        self._build_ui()
        self._load_preferences(install_dir)
        if self.root:
            self.refresh_all()
        elif prompt_for_install:
            self.choose_installation()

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
        layout.addWidget(self.tabs, 1)
        self.setCentralWidget(root_widget)
        self.statusBar().showMessage("Choose your Azimuth installation to get started.")

    def _mods_page(self) -> QWidget:
        page = QWidget()
        outer = QVBoxLayout(page)
        toolbar = QHBoxLayout()
        self.mod_count = QLabel("No installation connected")
        refresh = QPushButton("Refresh")
        refresh.clicked.connect(self.refresh_all)
        check_all = QPushButton("Check all updates")
        check_all.clicked.connect(self.check_all_updates)
        toolbar.addWidget(self.mod_count, 1)
        toolbar.addWidget(check_all)
        toolbar.addWidget(refresh)
        outer.addLayout(toolbar)

        split = QSplitter(Qt.Horizontal)
        self.mod_table = QTableWidget(0, 4)
        self.mod_table.setHorizontalHeaderLabels(["Mod", "Version", "Last run", "Update"])
        self.mod_table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.mod_table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.mod_table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.mod_table.verticalHeader().setVisible(False)
        self.mod_table.horizontalHeader().setStretchLastSection(True)
        self.mod_table.itemSelectionChanged.connect(self._select_mod)
        split.addWidget(self.mod_table)

        details = QWidget()
        details_layout = QVBoxLayout(details)
        self.mod_title = QLabel("Select a mod")
        self.mod_title.setStyleSheet("font-size: 16pt; font-weight: 600;")
        self.mod_version = QLabel("")
        self.mod_desc = QLabel("Installed mods and unmanaged DLLs will be listed here.")
        self.mod_desc.setWordWrap(True)
        self.mod_health = QLabel("")
        self.mod_health.setWordWrap(True)
        self.mod_health.setTextInteractionFlags(Qt.TextSelectableByMouse)
        self.mod_repo = QLabel("")
        self.mod_repo.setOpenExternalLinks(True)
        self.update_note = QLabel("")
        self.update_note.setWordWrap(True)
        self.update_note.setTextInteractionFlags(Qt.TextSelectableByMouse)
        details_layout.addWidget(self.mod_title)
        details_layout.addWidget(self.mod_version)
        details_layout.addWidget(self.mod_desc)
        details_layout.addWidget(self.mod_repo)
        details_layout.addWidget(self.mod_health)
        details_layout.addWidget(self.update_note)
        actions = QHBoxLayout()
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
        for button in (self.toggle_button, self.ini_button, self.check_button, self.update_button, self.uninstall_button):
            button.setEnabled(False)
            actions.addWidget(button)
        details_layout.addLayout(actions)
        details_layout.addStretch(1)
        split.addWidget(details)
        split.setSizes([430, 700])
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
        split = QSplitter(Qt.Horizontal)
        self.shop_table = QTableWidget(0, 2)
        self.shop_table.setHorizontalHeaderLabels(["Mod", "Version"])
        self.shop_table.setSelectionBehavior(QAbstractItemView.SelectRows)
        self.shop_table.setSelectionMode(QAbstractItemView.SingleSelection)
        self.shop_table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.shop_table.verticalHeader().setVisible(False)
        self.shop_table.horizontalHeader().setStretchLastSection(True)
        self.shop_table.itemSelectionChanged.connect(self._select_catalog_mod)
        split.addWidget(self.shop_table)
        info = QWidget()
        info_layout = QVBoxLayout(info)
        self.shop_title = QLabel("Select a catalog mod")
        self.shop_title.setStyleSheet("font-size: 16pt; font-weight: 600;")
        self.shop_description = QLabel("")
        self.shop_description.setWordWrap(True)
        self.shop_repository = QLabel("")
        self.shop_repository.setOpenExternalLinks(True)
        self.install_button = QPushButton("Download and install")
        self.install_button.setObjectName("primary")
        self.install_button.setEnabled(False)
        self.install_button.clicked.connect(self.install_catalog_selection)
        info_layout.addWidget(self.shop_title)
        info_layout.addWidget(self.shop_description)
        info_layout.addWidget(self.shop_repository)
        info_layout.addWidget(self.install_button)
        info_layout.addStretch(1)
        split.addWidget(info)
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
        layout.addWidget(QLabel("FH2Mods registry endpoint"))
        self.registry_edit = QLineEdit(
            self.settings.value("registry_url", DEFAULT_REGISTRY_URL, type=str)
        )
        layout.addWidget(self.registry_edit)
        save = QPushButton("Save settings")
        save.clicked.connect(self.save_preferences)
        layout.addWidget(save, 0, Qt.AlignLeft)
        notes = QLabel(
            "The manager reads the platform's native platform-disabled.txt switch list. "
            "Enable/disable changes apply at the next game launch. INI edits are saved directly to fh2-mods. "
            "Uninstall removes only the selected mod DLL and its matching INI."
        )
        notes.setWordWrap(True)
        layout.addWidget(notes)
        layout.addStretch(1)
        return page

    def _load_preferences(self, install_dir: str | Path | None):
        value = str(install_dir or self.settings.value("azimuth_dir", "", type=str)).strip()
        self.path_edit.setText(value)
        self.registry_edit.setText(self.settings.value("registry_url", DEFAULT_REGISTRY_URL, type=str))
        if value:
            try:
                self.root = validate_azimuth(value)
                self.path_edit.setText(str(self.root))
            except InstallationError:
                self.root = None

    def _start_worker(self, function, callback, message: str):
        worker = Worker(function)
        self._workers.append(worker)

        def finished(result, error):
            if worker in self._workers:
                self._workers.remove(worker)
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

    def apply_installation(self):
        try:
            self.root = validate_azimuth(self.path_edit.text())
        except (InstallationError, OSError) as error:
            self.root = None
            QMessageBox.warning(self, "Invalid Azimuth folder", str(error))
            return
        self.path_edit.setText(str(self.root))
        self.settings.setValue("azimuth_dir", str(self.root))
        self.refresh_all()

    def refresh_all(self):
        self.refresh_mods()
        self.refresh_log()

    def refresh_mods(self):
        if not self.root:
            self.mods = []
            self.mod_table.setRowCount(0)
            self.mod_count.setText("No installation connected")
            self._show_mod(None)
            return
        try:
            self.mods = list_installed_mods(self.root)
        except (InstallationError, OSError) as error:
            self.statusBar().showMessage(str(error), 8000)
            return
        log_path = latest_platform_log(self.root / "fh2-mods")
        self.mod_table.setRowCount(len(self.mods))
        for row, mod in enumerate(self.mods):
            health = inspect_mod_health(log_path, mod)
            state = {"OK": "✓ OK", "WARNING": "! Warning", "CHECK": "! Check", "UNKNOWN": "? No data", "OFF": "Off"}[
                health.status
            ]
            update = self.updates.get(mod.dll_name.casefold())
            update_text = f"New {update.version}" if update else ("Check" if mod.repository else "—")
            for column, text in enumerate((mod.name, mod.version or "—", state, update_text)):
                item = QTableWidgetItem(text)
                if column == 2:
                    color = {
                        "OK": theme.GREEN,
                        "WARNING": theme.RED,
                        "CHECK": theme.ORANGE,
                        "UNKNOWN": theme.FG_DIM,
                        "OFF": theme.FG_DIM,
                    }[health.status]
                    item.setForeground(QColor(color))
                    item.setToolTip(health.summary)
                if column == 3 and update:
                    item.setForeground(QColor(theme.ORANGE))
                    item.setToolTip(f"Version {update.version} is available.")
                self.mod_table.setItem(row, column, item)
            self.mod_table.item(row, 0).setData(Qt.UserRole, mod.dll_name)
        self.mod_table.resizeColumnsToContents()
        self.mod_count.setText(f"{len(self.mods)} mod DLL(s) in {self.root / 'fh2-mods'}")
        if self.selected_dll:
            match = next((i for i, mod in enumerate(self.mods) if mod.dll_name.casefold() == self.selected_dll.casefold()), None)
            if match is not None:
                self.mod_table.selectRow(match)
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
        self.ini_button.setEnabled(bool(available and mod.ini_path))
        update = self.updates.get(mod.dll_name.casefold()) if mod else None
        self.update_button.setEnabled(bool(update))
        self.mod_title.setText(mod.name if mod else "Select a mod")
        self.mod_version.setText(
            f"{mod.dll_name}  ·  {mod.version or 'version unknown'}" if mod else ""
        )
        self.mod_desc.setText(
            mod.description or "No platform metadata description is available." if mod else "Installed mods and unmanaged DLLs will be listed here."
        )
        if mod and mod.repository:
            self.mod_repo.setText(
                f'<a href="https://github.com/{mod.repository}">github.com/{mod.repository}</a>'
            )
        else:
            self.mod_repo.setText("")
        if mod:
            log_path = latest_platform_log(self.root / "fh2-mods") if self.root else None
            health = inspect_mod_health(log_path, mod)
            color = {"OK": theme.GREEN, "WARNING": theme.RED, "CHECK": theme.ORANGE, "UNKNOWN": theme.FG_DIM, "OFF": theme.FG_DIM}[health.status]
            detail = health.summary
            if health.excerpts:
                detail += "\n\n" + "\n".join(health.excerpts)
            self.mod_health.setText(f"{health.status}: {detail}")
            self.mod_health.setStyleSheet(f"color: {color};")
            self.toggle_button.setText("Disable" if mod.enabled else "Enable")
            self.ini_button.setText(f"Edit {mod.ini_path.name}" if mod.ini_path else "No INI")
            if update:
                self.update_note.setText(f"Version {update.version} is available ({update.asset_name}).")
            else:
                self.update_note.setText("")
        else:
            self.mod_health.setText("")
            self.mod_health.setStyleSheet("")
            self.toggle_button.setText("Disable")
            self.ini_button.setText("Edit INI")
            self.update_note.setText("")

    def toggle_selected_mod(self):
        mod = self._selected_mod()
        if not mod or not self.root:
            return
        try:
            set_mod_enabled(self.root / "fh2-mods", mod.dll_name, not mod.enabled)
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
            return mod.dll_name, latest_release(mod.repository, mod.version)

        def complete(result, error):
            if error:
                self._show_error("Update check failed", error)
                return
            dll_name, update = result
            if update:
                self.updates[dll_name.casefold()] = update
                self.statusBar().showMessage(f"{update.version} is available for {mod.name}.", 8000)
            else:
                self.updates.pop(dll_name.casefold(), None)
                self.statusBar().showMessage(f"{mod.name} is up to date.", 6000)
            self._show_mod(self._selected_mod())
            self.refresh_mods()

        self._start_worker(check, complete, f"Checking GitHub releases for {mod.name}…")

    def check_all_updates(self):
        targets = [mod for mod in self.mods if mod.repository]
        if not targets:
            self.statusBar().showMessage("No installed mods have a GitHub repository configured.", 6000)
            return

        def check():
            results, failures = {}, []
            for mod in targets:
                try:
                    results[mod.dll_name.casefold()] = latest_release(mod.repository, mod.version)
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
            self.refresh_mods()
            update_count = sum(value is not None for value in found.values())
            text = f"Checked {len(found)} repository-backed mod(s); {update_count} update(s) available."
            if failures:
                text += " " + " ".join(failures[:3])
            self.statusBar().showMessage(text, 15000)

        self._start_worker(check, complete, f"Checking {len(targets)} GitHub repositories…")

    def update_selected_mod(self):
        mod = self._selected_mod()
        update = self.updates.get(mod.dll_name.casefold()) if mod else None
        if not mod or not update or not self.root:
            return
        answer = QMessageBox.question(
            self,
            "Install mod update",
            f"Download {update.tag} and replace {mod.dll_name}?\n"
            "The existing INI is preserved. Only the selected mod DLL is updated.",
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return

        def update_mod():
            fd, archive_name = tempfile.mkstemp(prefix="anthem-mod-update-", suffix=".zip")
            os.close(fd)
            archive = Path(archive_name)
            try:
                download_release(update, archive)
                return install_mod_archive(archive, self.root / "fh2-mods", mod.dll_name, overwrite_dll=True)
            finally:
                archive.unlink(missing_ok=True)

        def complete(result, error):
            if error:
                self._show_error("Could not install update", error)
                return
            self.updates.pop(mod.dll_name.casefold(), None)
            self.refresh_all()
            self.statusBar().showMessage(f"Updated {mod.name} to {update.version}. Restart the game to load it.", 10000)

        self._start_worker(update_mod, complete, f"Downloading {update.asset_name}…")

    def uninstall_selected_mod(self):
        mod = self._selected_mod()
        if not mod or not self.root:
            return
        files = mod.dll_name + (f" and {mod.ini_path.name}" if mod.ini_path else "")
        answer = QMessageBox.warning(
            self,
            "Uninstall mod",
            f"Remove {files} from {self.root / 'fh2-mods'}?\nThis cannot be undone.",
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return
        try:
            removed = uninstall_mod(self.root / "fh2-mods", mod.dll_name)
        except (OSError, ValueError) as error:
            QMessageBox.critical(self, "Could not uninstall mod", str(error))
            return
        self.updates.pop(mod.dll_name.casefold(), None)
        self.selected_dll = None
        self.refresh_all()
        self.statusBar().showMessage(f"Removed {', '.join(path.name for path in removed)}.", 7000)

    def refresh_catalog(self):
        url = self.registry_edit.text().strip() or DEFAULT_REGISTRY_URL

        def complete(result, error):
            if error:
                self.catalog = []
                self.shop_table.setRowCount(0)
                self.shop_status.setText(str(error))
                self.shop_status.setStyleSheet(f"color: {theme.ORANGE};")
                self.install_button.setEnabled(False)
                return
            self.catalog = result
            self.shop_table.setRowCount(len(result))
            for row, mod in enumerate(result):
                self.shop_table.setItem(row, 0, QTableWidgetItem(mod.name))
                self.shop_table.setItem(row, 1, QTableWidgetItem(mod.version or "—"))
            self.shop_table.resizeColumnsToContents()
            self.shop_status.setText(f"{len(result)} mod(s) available.")
            self.shop_status.setStyleSheet(f"color: {theme.GREEN};")
            if result:
                self.shop_table.selectRow(0)

        self._start_worker(lambda: fetch_catalog(url), complete, "Contacting FH2Mods registry…")

    def _select_catalog_mod(self):
        row = self.shop_table.currentRow()
        mod = self.catalog[row] if 0 <= row < len(self.catalog) else None
        self.shop_title.setText(mod.name if mod else "Select a catalog mod")
        self.shop_description.setText(mod.description if mod else "")
        self.shop_repository.setText(
            f'<a href="https://github.com/{mod.repository}">github.com/{mod.repository}</a>'
            if mod and mod.repository
            else ""
        )
        self.install_button.setEnabled(bool(mod and (mod.download_url or mod.repository) and self.root))

    def install_catalog_selection(self):
        row = self.shop_table.currentRow()
        if not 0 <= row < len(self.catalog) or not self.root:
            return
        mod = self.catalog[row]
        if mod.download_url and not self._safe_catalog_url(mod.download_url) and not mod.repository:
            QMessageBox.warning(self, "Unavailable package", "This catalog entry does not have a safe HTTPS ZIP download URL.")
            return
        answer = QMessageBox.question(
            self,
            "Install catalog mod",
            f"Download and install {mod.name} into {self.root / 'fh2-mods'}?\n"
            "The archive is limited to mod DLL/INI files; platform loader files are never installed.",
            QMessageBox.Yes | QMessageBox.No,
            QMessageBox.No,
        )
        if answer != QMessageBox.Yes:
            return

        def install():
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
                return install_mod_archive(
                    archive,
                    self.root / "fh2-mods",
                    mod.dll_name or None,
                    overwrite_dll=False,
                )
            finally:
                archive.unlink(missing_ok=True)

        def complete(result, error):
            if error:
                self._show_error("Could not install catalog mod", error)
                return
            self.refresh_all()
            self.statusBar().showMessage(f"Installed {mod.name}: {', '.join(result.installed)}.", 9000)

        self._start_worker(install, complete, f"Downloading {mod.name}…")

    @staticmethod
    def _safe_catalog_url(url: str) -> bool:
        try:
            parsed = urlparse(url)
            return parsed.scheme == "https" and parsed.hostname in {
                "github.com",
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
                "fh2mods.com",
                "www.fh2mods.com",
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
                    "github.com",
                    "objects.githubusercontent.com",
                    "release-assets.githubusercontent.com",
                    "fh2mods.com",
                    "www.fh2mods.com",
                }:
                    raise RegistryError("The catalog download redirected outside the allowed HTTPS hosts.")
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
        log_path = latest_platform_log(self.root / "fh2-mods")
        if not log_path:
            self.log_source.setText("No platform.log or session log found")
            self.log_text.setPlainText("Start the game through Azimuth with FH2 Mod Platform installed to create a log.")
            return
        self.log_source.setText(f"Showing {log_path}")
        self.log_text.setPlainText(read_log_excerpt(log_path))
        self.log_text.verticalScrollBar().setValue(self.log_text.verticalScrollBar().maximum())

    def save_preferences(self):
        self.settings.setValue("registry_url", self.registry_edit.text().strip() or DEFAULT_REGISTRY_URL)
        if self.root:
            self.settings.setValue("azimuth_dir", str(self.root))
        self.settings.sync()
        self.statusBar().showMessage("Settings saved.", 5000)

    def _selected_mod(self) -> InstalledMod | None:
        row = self.mod_table.currentRow()
        return self.mods[row] if 0 <= row < len(self.mods) else None

    def _show_error(self, title: str, error: Exception):
        QMessageBox.warning(self, title, str(error))
        self.statusBar().showMessage(str(error), 10000)
