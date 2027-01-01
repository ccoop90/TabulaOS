import contextlib
import importlib.util
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("app_open", Path(__file__).with_name("native-app-open.py"))
app_open = importlib.util.module_from_spec(spec)
spec.loader.exec_module(app_open)


class AppHandoffTests(unittest.TestCase):
    def test_web_and_mail_uris_keep_query_and_callback_bytes(self):
        for uri, kind in (
            ("https://example.com/auth?state=a%2Bb&redirect_uri=http%3A%2F%2F127.0.0.1%3A3210", "browser"),
            ("mailto:test@example.com?subject=Hello%20there", "email"),
            ("webcal://example.com/holidays.ics?lang=en", "calendar"),
            ("tel:+15550100", "calls"),
            ("sms:+15550100?body=Hello", "messages"),
            ("sms:?body=Meet%20me", "messages"),
            ("geo:51.5,-0.12", "maps"),
        ):
            self.assertEqual(app_open.request_for(uri), {"kind": kind, "uri": uri})

    def test_rejects_unknown_schemes_and_malformed_links(self):
        for uri in ("javascript:alert(1)", "https:", "sms:", "sms:?subject=x", "file://remote/etc/passwd",
                    "https://example.com\nx", ""):
            with self.subTest(uri=uri):
                self.assertRaises(ValueError, app_open.request_for, uri)

    def test_attachment_is_real_local_file_and_routes_without_shell(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "my notes; $(touch bad).pdf"
            path.touch()
            self.assertEqual(app_open.request_for(path.as_uri()),
                             {"kind": "pdf", "file": str(path)})
            self.assertEqual(app_open.request_for(str(path)),
                             {"kind": "pdf", "file": str(path)})
            self.assertEqual(app_open.request_for(Path(directory).as_uri()),
                             {"kind": "files", "file": str(Path(directory))})
            path.unlink()
            self.assertRaises(FileNotFoundError, app_open.request_for, path.as_uri())

    def test_notes_go_to_folio_and_documents_to_citadel(self):
        with tempfile.TemporaryDirectory() as directory:
            for name, kind in (("a.md", "folio"), ("b.TXT", "folio"), ("c.markdown", "folio"), ("d.csv", "text"),
                               ("e.py", "text"), ("f.odt", "office"), ("g.pdf", "pdf"), ("h.m4a", "media")):
                path = Path(directory) / name
                path.touch()
                self.assertEqual(app_open.request_for(str(path)), {"kind": kind, "file": str(path)})
        self.assertEqual(app_open.SHELL_APPS["folio"], "folio")
        # Nothing is left that has no app.
        self.assertLessEqual(set(app_open.FILE_KINDS.values()), set(app_open.SHELL_APPS))

    def test_a_file_without_a_known_ending_is_opened_if_it_is_a_text(self):
        with tempfile.TemporaryDirectory() as directory:
            for name, content, text in (("settings.conf", b"a = 1\n", True), ("README", "Grüße\n".encode(), True),
                                        ("long", b"a" * (app_open.SAMPLE - 1) + "ü".encode(), True),
                                        ("program", b"\x7fELF\x02\x01\x00", False), ("old", b"caf\xe9 and more words", False),
                                        ("empty", b"", False)):
                path = Path(directory) / name
                path.write_bytes(content)
                with self.subTest(name):
                    if text:
                        self.assertEqual(app_open.request_for(str(path))["kind"], "text")
                    else:
                        self.assertRaises(ValueError, app_open.request_for, str(path))

    def test_folders_and_archives_go_to_citadel(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ("a.zip", "b.tar.gz", "c.TXZ", "d.bz2", "e.7z", "f.RAR"):
                path = Path(directory) / name
                path.touch()
                self.assertEqual(app_open.request_for(str(path)), {"kind": "archive", "file": str(path)})
        self.assertEqual((app_open.SHELL_APPS["files"], app_open.SHELL_APPS["archive"]), ("citadel", "citadel"))

    def test_photos_and_videos_are_left_to_vision(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"XDG_RUNTIME_DIR": directory}):
            photo = Path(directory) / "a photo.JPG"
            photo.write_bytes(b"x")
            request = app_open.request_for(photo.as_uri())
            self.assertEqual(request, {"kind": "vision", "file": str(photo)})
            for suffix, kind in ((".mp4", "vision"), (".webm", "vision"), (".mp3", "media"),
                                 (".ics", "calendar")):
                path = photo.with_suffix(suffix)
                path.write_bytes(b"x")
                self.assertEqual(app_open.request_for(str(path))["kind"], kind)
            with socket.socket(socket.AF_UNIX) as vision:
                vision.bind(str(Path(directory) / "tabula-vision.sock"))
                vision.listen()
                vision.settimeout(5)
                received = []

                def accept():
                    client, _ = vision.accept()
                    with client:
                        received.append(json.loads(client.recv(4096)))
                        client.sendall(b'{"status":"accepted"}\n')
                thread = threading.Thread(target=accept)
                thread.start()
                app_open.send_request(request)
                thread.join(5)
                self.assertEqual(received, [request])

    def test_every_list_of_file_types_names_the_same_ones(self):
        folder = ROOT / "os/oneplus12"
        types = re.search(r"^MimeType=(.*);$", (folder / "mobile-os-open.desktop").read_text(), re.M)[1].split(";")
        defaults = re.findall(r"^(.+)=mobile-os-open\.desktop$",
                              (folder / "mobileos-mimeapps.list").read_text(), re.M)
        self.assertEqual(sorted(types), sorted(defaults))
        kinds = app_open.FILE_KINDS
        # Without the types that somebody has added for themselves.
        guess = "import sys; from gi.repository import Gio; " \
                "print(*(Gio.content_type_guess('file' + name, None)[0] for name in sys.argv[1:]), sep='\\n')"
        found = subprocess.run([sys.executable, "-c", guess, *kinds], capture_output=True, text=True, check=True,
                               env={**os.environ, "XDG_DATA_HOME": "/nonexistent"}).stdout.split()
        for extension, kind in zip(kinds, found, strict=True):
            with self.subTest(extension):
                self.assertIn(kind, types)
        library = re.search(r"fn kind_of.*?_ => None", (ROOT / "src/vision/library.rs").read_text(), re.S)[0]
        self.assertEqual({"." + name for name in re.findall(r'"(\w+)"', library)},
                         {extension for extension, kind in kinds.items() if kind == "vision"})

    def ask(self, path, request):
        client = socket.socket(socket.AF_UNIX)
        client.settimeout(5)
        client.connect(str(path))
        client.sendall(request)
        return client

    def test_socket_left_by_a_killed_program_is_replaced(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "app.sock"
            abandoned = socket.socket(socket.AF_UNIX)
            abandoned.bind(str(path))
            abandoned.close()
            with app_open.listen(path):
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)
                self.ask(path, b"").close()
                # One that somebody still listens to stays.
                self.assertRaises(OSError, app_open.listen, path)
            path.unlink()
            path.write_text("not a socket")
            self.assertRaises(OSError, app_open.listen, path)
            self.assertEqual(path.read_text(), "not a socket")

    def test_nobody_waiting_for_the_answer_is_not_an_error(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "app.sock"
            with app_open.listen(path) as server:
                self.ask(path, b'{"kind":"pdf"}\n').close()
                accepted = []
                app_open.answer(server, accepted.append)
                self.assertEqual(accepted, [{"kind": "pdf"}])
                # Nobody asks now.
                app_open.answer(server, self.fail)

    def test_a_refused_request_is_answered_when_the_log_is_full(self):
        def refuse(_request):
            raise ValueError("This is not opened here.")

        with tempfile.TemporaryDirectory() as directory, \
                open("/dev/full", "w") as full, patch.object(app_open.sys, "stderr", full):
            path = Path(directory) / "app.sock"
            with app_open.listen(path) as server:
                for request, error in ((b'{"kind":"pdf"}\n', "not opened here"), (b"[]\n", "object"), (b"{\n", "")):
                    for hangs_up in False, True:
                        with self.ask(path, request) as client:
                            if hangs_up:
                                client.close()
                            app_open.answer(server, refuse)
                            if not hangs_up:
                                self.assertIn(error, json.loads(client.recv(4096))["error"])
            # What could not be written is tried again when the file is closed.
            with contextlib.suppress(OSError):
                full.close()


if __name__ == "__main__":
    unittest.main()
