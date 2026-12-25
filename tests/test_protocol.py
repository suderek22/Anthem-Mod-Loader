from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest.mock import patch

os.environ["QT_QPA_PLATFORM"] = "offscreen"

from PySide6.QtCore import QLockFile
from PySide6.QtNetwork import QLocalSocket
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication

from anthem_mod_loader.protocol import LinkReceiver, parse_mod_link, protocol_command, register_protocol


class ProtocolTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.app = QApplication.instance() or QApplication([])

    def test_link_validation_allows_only_catalog_slugs(self):
        self.assertEqual(parse_mod_link("fh2mods://fh2mods.com/mods/tire-smoke-color"), "tire-smoke-color")
        for url in (
            "https://fh2mods.com/mods/smoke",
            "fh2mods://evil.com/mods/smoke",
            "fh2mods://fh2mods.com@evil.com/mods/smoke",
            "fh2mods://fh2mods.com:123/mods/smoke",
            "fh2mods://fh2mods.com/mods/../smoke",
            "fh2mods://fh2mods.com/mods/%2e%2e",
            "fh2mods://fh2mods.com/mods/smoke?download=https://evil.com/a.zip",
            "fh2mods://fh2mods.com/mods/smoke#other",
            "fh2mods://fh2mods.com/mods/smoke\n",
            "fh2mods://fh2mods.com/mods/" + "a" * 2048,
        ):
            with self.subTest(url=url), self.assertRaises(ValueError):
                parse_mod_link(url)

    def test_registration_targets_current_user_and_quotes_portable_executable(self):
        with patch("anthem_mod_loader.protocol.sys.frozen", True, create=True), patch(
            "anthem_mod_loader.protocol.sys.executable", r"C:\Portable App\Anthem Mod Loader.exe"
        ):
            self.assertEqual(protocol_command(), r'"C:\Portable App\Anthem Mod Loader.exe" "%1"')
            with patch("winreg.CreateKey") as create, patch("winreg.SetValueEx") as write:
                register_protocol()
        import winreg
        self.assertEqual(create.call_args_list[0].args, (winreg.HKEY_CURRENT_USER, r"Software\Classes\fh2mods"))
        self.assertEqual(write.call_args_list[-1].args[-1], r'"C:\Portable App\Anthem Mod Loader.exe" "%1"')
        self.assertTrue(any(call.args[1] == "URL Protocol" for call in write.call_args_list))

    def test_existing_instance_receives_fragmented_link_and_rejects_invalid_input(self):
        with tempfile.TemporaryDirectory() as temp:
            receiver = LinkReceiver()
            receiver.name = "AnthemModLoader-test-" + uuid.uuid4().hex
            receiver.lock = QLockFile(str(Path(temp) / "instance.lock"))
            self.assertTrue(receiver.start())
            try:
                second = LinkReceiver()
                second.lock = QLockFile(str(Path(temp) / "instance.lock"))
                self.assertFalse(second.start())
                received = []
                receiver.requested.connect(received.append)
                socket = QLocalSocket()
                socket.connectToServer(receiver.name)
                self.assertTrue(socket.waitForConnected(1000))
                socket.write(b"fh2mods://fh2mods.com/mods/tire-")
                socket.flush()
                QTest.qWait(20)
                self.assertEqual(received, [])
                socket.write(b"smoke-color\n")
                socket.flush()
                QTest.qWait(30)
                self.assertEqual(bytes(socket.readAll()), b"OK\n")
                self.assertEqual(received, ["fh2mods://fh2mods.com/mods/tire-smoke-color"])
                invalid = QLocalSocket()
                invalid.connectToServer(receiver.name)
                self.assertTrue(invalid.waitForConnected(1000))
                invalid.write(b"fh2mods://evil.com/mods/smoke\n")
                invalid.flush()
                QTest.qWait(30)
                self.assertEqual(len(received), 1)
                self.assertEqual(bytes(invalid.readAll()), b"")
            finally:
                receiver.close()

    def test_forward_delivers_link_from_second_process(self):
        with tempfile.TemporaryDirectory() as temp:
            receiver = LinkReceiver()
            receiver.name = "AnthemModLoader-test-" + uuid.uuid4().hex
            receiver.lock = QLockFile(str(Path(temp) / "instance.lock"))
            self.assertTrue(receiver.start())
            received = []
            receiver.requested.connect(received.append)
            process = subprocess.Popen(
                [sys.executable, "-c",
                 "import sys; from PySide6.QtCore import QCoreApplication; "
                 "from anthem_mod_loader.protocol import LinkReceiver; "
                 "app = QCoreApplication([]); receiver = LinkReceiver(); receiver.name = sys.argv[1]; "
                 "receiver.forward('fh2mods://fh2mods.com/mods/tire-smoke-color')",
                 receiver.name],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                cwd=str(Path(__file__).resolve().parent.parent),
            )
            try:
                for _ in range(200):
                    if process.poll() is not None:
                        break
                    QTest.qWait(20)
                stdout, stderr = process.communicate(timeout=2)
                self.assertEqual(process.returncode, 0, stderr.decode())
                self.assertEqual(received, ["fh2mods://fh2mods.com/mods/tire-smoke-color"])
            finally:
                if process.poll() is None:
                    process.kill()
                    process.communicate()
                receiver.close()


if __name__ == "__main__":
    unittest.main()
