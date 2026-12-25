from __future__ import annotations

import sys
from pathlib import Path

from PySide6.QtGui import QIcon
from PySide6.QtWidgets import QApplication

from anthem_mod_loader import APP_NAME
from anthem_mod_loader import theme
from anthem_mod_loader.ui.main_window import MainWindow


def main() -> int:
    smoke_test = "--smoke-test" in sys.argv
    install_dir = next(
        (argument.split("=", 1)[1] for argument in sys.argv if argument.startswith("--azimuth=")),
        None,
    )
    app = QApplication(sys.argv[:1])
    app.setApplicationName(APP_NAME)
    app.aboutToQuit.connect(lambda: window.pool.waitForDone())
    app.setWindowIcon(QIcon(str(Path(__file__).resolve().parent / "anthem_mod_loader" / "assets" / "anthem.ico")))
    theme.apply(app)
    window = MainWindow(install_dir=install_dir, prompt_for_install=not smoke_test, automatic_checks=not smoke_test)
    window.show()
    if smoke_test:
        app.processEvents()
        window.close()
        return 0
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
