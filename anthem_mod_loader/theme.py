from html import escape
import re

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
THEMES = ("default", "fh2mods")
_DEFAULT_COLORS = (BG, EDITOR_BG, PANEL, BORDER, FG, FG_DIM, ACCENT, SELECT, GREEN, RED, ORANGE)
_FH2MODS_COLORS = ("#0b0f16", "#10161e", "#101721", "#30394a", "#f5f7fa", "#94a0b2", "#f40072", "#2b1e2b", "#a2ebbb", "#ff8585", "#e9a0c4")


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


def apply(app: QApplication, name: str = "fh2mods") -> None:
    global BG, EDITOR_BG, PANEL, BORDER, FG, FG_DIM, ACCENT, SELECT, GREEN, RED, ORANGE
    name = name if name in THEMES else "fh2mods"
    if app.property("anthemTheme") == name:
        return
    colors = _FH2MODS_COLORS if name == "fh2mods" else _DEFAULT_COLORS
    BG, EDITOR_BG, PANEL, BORDER, FG, FG_DIM, ACCENT, SELECT, GREEN, RED, ORANGE = colors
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
    replacements = dict(zip(_DEFAULT_COLORS, colors))
    style = re.sub(r"#[0-9A-Fa-f]{6}", lambda match: replacements.get(match.group(), match.group()), STYLE)
    if name == "fh2mods":
        style += """
QPushButton { background: #151e29; border: 1px solid #344051; border-radius: 10px; padding: 9px 16px; }
QPushButton:hover { background: #1d2938; border-color: #687b94; }
QPushButton#primary { background: #f40072; border-color: #f40072; color: white; }
QPushButton#primary:hover { background: #d60064; border-color: #ff81b9; }
QLineEdit, QComboBox { background: #121a26; border: 1px solid #3a4557; border-radius: 10px; padding: 8px 10px; }
QLineEdit:focus, QComboBox:focus { border-color: #f40072; }
QScrollArea { background: #10161e; border: 1px solid #303946; border-radius: 16px; }
QListWidget { background: #101721; border: 1px solid #30394a; border-radius: 16px; padding: 8px; }
QListWidget::item { border: 1px solid transparent; border-radius: 9px; padding: 10px; }
QListWidget::item:selected { background: #2b1e2b; border-color: #633449; color: #ffb9d7; }
QListWidget::item:hover { background: #1c2737; border-color: #344155; }
QTabBar::tab { padding: 10px 18px; }
QTabBar::tab:selected { color: #ff81b9; border-bottom: 3px solid #ff81b9; }
QHeaderView::section { color: #aeb6c3; padding: 9px; }
QTableWidget { background: #10161e; border: 1px solid #303946; border-radius: 12px; }
QTableWidget::item { padding: 4px; }
QToolTip { background: #101721; border: 1px solid #30394a; border-radius: 8px; padding: 6px; }
QSplitter::handle { background: #243040; }
"""
    app.setStyleSheet(style)
    app.setFont(QFont("Segoe UI", 9))
    app.setProperty("anthemTheme", name)
