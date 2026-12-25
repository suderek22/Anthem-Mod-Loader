from __future__ import annotations

import hashlib
import re
import subprocess
import sys
from pathlib import Path

from PySide6.QtCore import QObject, QLockFile, QStandardPaths, Signal, QTimer
from PySide6.QtNetwork import QLocalServer, QLocalSocket


MAX_LINK_BYTES = 2048


def parse_mod_link(url: str) -> str:
    if len(url.encode("utf-8")) > MAX_LINK_BYTES:
        raise ValueError("The FH2Mods link is too long.")
    if any(character.isspace() or ord(character) < 32 for character in url):
        raise ValueError("FH2Mods links cannot contain whitespace or control characters.")
    match = re.fullmatch(r"(?i:fh2mods)://fh2mods\.com/mods/([a-z0-9]+(?:-[a-z0-9]+)*)", url)
    if not match:
        raise ValueError("Use a link like fh2mods://fh2mods.com/mods/tire-smoke-color.")
    return match.group(1)


def protocol_command() -> str:
    if getattr(sys, "frozen", False):
        arguments = [sys.executable, "%1"]
    else:
        arguments = [sys.executable, str(Path(__file__).resolve().parent.parent / "run.py"), "%1"]
    return subprocess.list2cmdline(arguments[:-1]) + ' "%1"'


def register_protocol() -> None:
    if sys.platform != "win32":
        raise OSError("FH2Mods link registration is supported only on Windows.")
    import winreg

    base = r"Software\Classes\fh2mods"
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, base) as key:
        winreg.SetValueEx(key, "", 0, winreg.REG_SZ, "URL:Anthem Mod Loader")
        winreg.SetValueEx(key, "URL Protocol", 0, winreg.REG_SZ, "")
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, base + r"\shell\open\command") as key:
        winreg.SetValueEx(key, "", 0, winreg.REG_SZ, protocol_command())


class LinkReceiver(QObject):
    requested = Signal(str)

    def __init__(self):
        super().__init__()
        user_key = hashlib.sha256(str(Path.home()).encode("utf-8")).hexdigest()[:24]
        self.name = f"AnthemModLoader-{user_key}"
        self.lock = QLockFile(str(Path(QStandardPaths.writableLocation(QStandardPaths.TempLocation)) / f"{self.name}.lock"))
        self.lock.setStaleLockTime(0)
        self.server = QLocalServer(self)
        self.server.setSocketOptions(QLocalServer.UserAccessOption)
        self.server.newConnection.connect(self._accept)
        self._clients: dict[QLocalSocket, bytearray] = {}

    def start(self) -> bool:
        if not self.lock.tryLock(100):
            return False
        QLocalServer.removeServer(self.name)
        if not self.server.listen(self.name):
            self.lock.unlock()
            raise OSError(f"Could not listen for FH2Mods links: {self.server.errorString()}")
        return True

    def forward(self, link: str) -> None:
        socket = QLocalSocket()
        socket.connectToServer(self.name)
        if not socket.waitForConnected(5000):
            raise OSError(f"Could not contact the running app: {socket.errorString()}")
        socket.write((link + "\n").encode("utf-8"))
        if socket.bytesToWrite() and not socket.waitForBytesWritten(5000):
            raise OSError("Could not send the FH2Mods link to the running app.")
        if not socket.bytesAvailable() and not socket.waitForReadyRead(5000):
            raise OSError("The running app did not acknowledge the FH2Mods link. Try again when it is ready.")
        if bytes(socket.readAll()) != b"OK\n":
            raise OSError("The running app rejected the FH2Mods link.")
        socket.disconnectFromServer()

    def _accept(self):
        while self.server.hasPendingConnections():
            socket = self.server.nextPendingConnection()
            self._clients[socket] = bytearray()
            socket.readyRead.connect(lambda socket=socket: self._read(socket))
            socket.disconnected.connect(lambda socket=socket: self._discard(socket))
            timeout = QTimer(socket)
            timeout.setSingleShot(True)
            timeout.timeout.connect(socket.abort)
            timeout.start(5000)
            self._read(socket)

    def _discard(self, socket):
        self._clients.pop(socket, None)
        socket.deleteLater()

    def _read(self, socket):
        data = self._clients.get(socket)
        if data is None:
            return
        data.extend(bytes(socket.readAll()))
        if len(data) > MAX_LINK_BYTES + 1:
            socket.disconnectFromServer()
            return
        if b"\n" not in data:
            return
        try:
            link = bytes(data).decode("utf-8").removesuffix("\n")
            if link:
                parse_mod_link(link)
        except (UnicodeDecodeError, ValueError):
            socket.disconnectFromServer()
            return
        self._clients.pop(socket, None)
        socket.write(b"OK\n")
        socket.flush()
        socket.disconnectFromServer()
        self.requested.emit(link)

    def close(self):
        self.server.close()
        self.lock.unlock()
