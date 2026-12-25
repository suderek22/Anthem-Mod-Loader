from __future__ import annotations

import sys
from pathlib import Path

from PySide6.QtGui import QIcon
from PySide6.QtCore import QTimer, QSettings
from PySide6.QtWidgets import QApplication, QMessageBox

from anthem_mod_loader import APP_NAME
from anthem_mod_loader import theme
from anthem_mod_loader.ui.main_window import MainWindow
from anthem_mod_loader.protocol import LinkReceiver, parse_mod_link
from anthem_mod_loader.i18n import preferred_language, set_language, tr


def main() -> int:
    smoke_test = "--smoke-test" in sys.argv
    install_dir = next(
        (argument.split("=", 1)[1] for argument in sys.argv if argument.startswith("--azimuth=")),
        None,
    )
    app = QApplication(sys.argv[:1])
    app.setApplicationName(APP_NAME)
    app.setWindowIcon(QIcon(str(Path(__file__).resolve().parent / "anthem_mod_loader" / "assets" / "anthem.ico")))
    settings = QSettings("suderek22", "AnthemModLoader")
    try:
        set_language(preferred_language(settings))
    except (OSError, ValueError) as error:
        QMessageBox.critical(None, "Could not load application translations", str(error))
        return 1
    theme.apply(app, settings.value("theme", "fh2mods", type=str))
    links = [argument for argument in sys.argv[1:] if argument.casefold().startswith("fh2mods:")]
    receiver = None
    queued_links: list[str] = []
    try:
        if len(links) > 1:
            raise ValueError(tr('Open one FH2Mods link at a time.'))
        if links:
            parse_mod_link(links[0])
        if not smoke_test:
            receiver = LinkReceiver()
            if not receiver.start():
                receiver.forward(links[0] if links else "")
                return 0
            receiver.requested.connect(queued_links.append)
    except (OSError, ValueError) as error:
        QMessageBox.critical(None, tr('Could not open Anthem Mod Loader'), str(error))
        return 1
    window = MainWindow(install_dir=install_dir, prompt_for_install=not smoke_test, automatic_checks=not smoke_test)
    app.aboutToQuit.connect(lambda: window.pool.waitForDone())
    if receiver:
        receiver.requested.disconnect(queued_links.append)
        receiver.requested.connect(window.handle_mod_link)
        app.aboutToQuit.connect(receiver.close)
    window.show()
    if links:
        QTimer.singleShot(0, lambda: window.handle_mod_link(links[0]))
    for link in queued_links:
        QTimer.singleShot(0, lambda link=link: window.handle_mod_link(link))
    if smoke_test:
        app.processEvents()
        window.close()
        return 0
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
