from html import escape

from PySide6.QtGui import QColor, QPalette, QFont
from PySide6.QtWidgets import QApplication

BG = "#2B2D30"
EDITOR_BG = "#1E1F22"
PANEL = "#313338"
BORDER = "#393B40"
FG = "#DFE1E5"
FG_DIM = "#868A91"
ACCENT = "#ff007d"
SELECT = "#2E436E"
GREEN = "#5FAD65"
RED = "#F75464"
ORANGE = "#E0A030"


def link(url: str, label: str) -> str:
    return f'<a href="{escape(url, quote=True)}" style="color: {ACCENT}; text-decoration: underline;">{escape(label)}</a>'


STYLE = f"""
* {{ font-family: "Segoe UI"; font-size: 9pt; color: {FG}; }}
QMainWindow, QDialog, QWidget {{ background: {BG}; }}
QMenuBar {{ background: {BG}; border-bottom: 1px solid {BORDER}; }}
QMenuBar::item {{ padding: 4px 9px; background: transparent; }}
QMenuBar::item:selected {{ background: {SELECT}; border-radius: 4px; }}
QMenu {{ background: {PANEL}; border: 1px solid {BORDER}; padding: 4px; }}
QMenu::item {{ padding: 5px 24px; border-radius: 4px; }}
QMenu::item:selected {{ background: {SELECT}; }}
QStatusBar {{ background: {BG}; border-top: 1px solid {BORDER}; color: {FG_DIM}; }}
QTabWidget::pane {{ border: none; border-top: 1px solid {BORDER}; background: {EDITOR_BG}; }}
QTabBar {{ background: {BG}; }}
QTabBar::tab {{ background: {BG}; padding: 7px 16px; border-bottom: 3px solid transparent; color: {FG_DIM}; }}
QTabBar::tab:selected {{ color: {FG}; border-bottom: 3px solid {ACCENT}; }}
QTabBar::tab:hover {{ background: {PANEL}; }}
QTreeWidget, QTableWidget, QListWidget {{ background: {BG}; border: none; alternate-background-color: {BG}; outline: 0; }}
QTreeWidget::item, QListWidget::item {{ padding: 5px 2px; border-radius: 3px; }}
QTreeWidget::item:selected, QListWidget::item:selected, QTableWidget::item:selected {{ background: {SELECT}; }}
QHeaderView::section {{ background: {BG}; border: none; border-bottom: 1px solid {BORDER}; padding: 6px; color: {FG_DIM}; }}
QLineEdit, QComboBox {{ background: {EDITOR_BG}; border: 1px solid {BORDER}; border-radius: 4px; padding: 5px 7px; selection-background-color: {SELECT}; }}
QLineEdit:focus, QComboBox:focus {{ border-color: {ACCENT}; }}
QPlainTextEdit, QTextEdit {{ background: {EDITOR_BG}; border: none; selection-background-color: {SELECT}; font-family: "JetBrains Mono", Consolas; font-size: 10pt; }}
QPushButton {{ background: {PANEL}; border: 1px solid {BORDER}; border-radius: 5px; padding: 6px 14px; }}
QPushButton:hover {{ background: #3C3F45; }}
QPushButton#primary {{ background: {ACCENT}; border-color: {ACCENT}; color: white; }}
QPushButton:disabled {{ color: {FG_DIM}; }}
QToolTip {{ background: {PANEL}; color: {FG}; border: 1px solid {BORDER}; }}
QScrollBar:vertical {{ background: transparent; width: 10px; margin: 0; }}
QScrollBar::handle:vertical {{ background: #4A4D54; min-height: 24px; border-radius: 5px; }}
QScrollBar::add-line, QScrollBar::sub-line {{ width: 0; height: 0; }}
QSplitter::handle {{ background: {BORDER}; }}
"""


def apply(app: QApplication) -> None:
    app.setStyle("Fusion")
    palette = QPalette()
    palette.setColor(QPalette.Window, QColor(BG))
    palette.setColor(QPalette.WindowText, QColor(FG))
    palette.setColor(QPalette.Base, QColor(EDITOR_BG))
    palette.setColor(QPalette.AlternateBase, QColor(BG))
    palette.setColor(QPalette.Text, QColor(FG))
    palette.setColor(QPalette.Button, QColor(PANEL))
    palette.setColor(QPalette.ButtonText, QColor(FG))
    palette.setColor(QPalette.Highlight, QColor(SELECT))
    palette.setColor(QPalette.HighlightedText, QColor(FG))
    palette.setColor(QPalette.ToolTipBase, QColor(PANEL))
    palette.setColor(QPalette.ToolTipText, QColor(FG))
    app.setPalette(palette)
    app.setStyleSheet(STYLE)
    app.setFont(QFont("Segoe UI", 9))
