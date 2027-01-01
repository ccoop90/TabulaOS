#!/usr/bin/python3
import gzip
import importlib.util
import io
import json
import os
import pathlib
import stat
import tarfile
import tempfile
import unittest
import zipfile
from unittest import mock

PATH = pathlib.Path(__file__).with_name("citadel-service.py")
spec = importlib.util.spec_from_file_location("citadel_service", PATH)
citadel = importlib.util.module_from_spec(spec)
spec.loader.exec_module(citadel)


class CitadelTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.to = self.root / "to"
        self.to.mkdir()

    def ask(self, **request):
        output = io.StringIO()
        with mock.patch.object(citadel, "log"):
            citadel.serve([json.dumps(request)], output)
        return [json.loads(line) for line in output.getvalue().splitlines()]

    def last(self, **request):
        return self.ask(**request)[-1]

    def zip(self, entries, name="a.zip"):
        path = self.root / name
        with zipfile.ZipFile(path, "w") as archive:
            for inside, text in entries:
                archive.writestr(inside, text)
        return path

    def tar(self, entries, name="a.tar.gz"):
        path = self.root / name
        with tarfile.open(path, "w:gz") as archive:
            for info, text in entries:
                info = tarfile.TarInfo(info) if isinstance(info, str) else info
                info.size = len(text)
                archive.addfile(info, io.BytesIO(text.encode()))
        return path

    def files(self, folder=None):
        folder = folder or self.to
        return {str(path.relative_to(folder)): path.read_text() for path in folder.rglob("*") if path.is_file()}

    def test_what_was_packed_comes_out_again(self):
        for name, text in (("docs/a.txt", "a"), ("docs/deep/ü.txt", "ü" * 9), ("b", "")):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text(text)
        (self.root / "docs/empty").mkdir()
        (self.root / "docs/link").symlink_to("/etc/passwd")
        os.utime(self.root / "b", (0, 0))
        made = self.last(do="pack", files=[str(self.root / "docs"), str(self.root / "b")], to=str(self.to), name="Both")
        self.assertEqual(made, {"event": "made", "file": str(self.to / "Both.zip")})
        inside = self.last(do="look", file=made["file"])
        self.assertEqual((inside["count"], inside["size"]), (3, 19))
        again = self.last(do="unpack", file=made["file"], to=str(self.to))
        self.assertEqual(again["file"], str(self.to / "Both"))
        self.assertEqual(self.files(self.to / "Both"), {"docs/a.txt": "a", "docs/deep/ü.txt": "ü" * 9, "b": ""})
        self.assertTrue((self.to / "Both/docs/empty").is_dir())
        self.assertEqual(sorted(path.name for path in self.to.iterdir()), ["Both", "Both.zip"])

    def test_nothing_is_replaced(self):
        (self.to / "one").mkdir()
        (self.to / "one.txt").write_text("old")
        self.assertEqual(self.last(do="unpack", file=str(self.zip([("one/x", "1")])), to=str(self.to))["file"],
                         str(self.to / "one.2"))
        self.assertEqual(self.last(do="unpack", file=str(self.zip([("one.txt", "new")])), to=str(self.to))["file"],
                         str(self.to / "one.2.txt"))
        self.assertEqual((self.to / "one.txt").read_text(), "old")

    def test_nothing_leads_out_of_the_folder(self):
        for name in ("../evil", "a/../../evil", "/tmp/evil", "..\\evil", "C:\\evil"):
            for path in (self.zip([("good", ""), (name, "x")]), self.tar([("good", ""), (name, "x")])):
                event = self.last(do="unpack", file=str(path), to=str(self.to))
                self.assertEqual(event["event"], "problem", name)
                self.assertIn("outside", event["message"])
                self.assertEqual(list(self.to.iterdir()), [], name)

    def test_links_and_devices_are_left_out(self):
        link, device = tarfile.TarInfo("link"), tarfile.TarInfo("null")
        link.type, link.linkname, device.type = tarfile.SYMTYPE, "/etc", tarfile.CHRTYPE
        # The second one would be written through the first.
        path = self.tar([(link, ""), ("link/evil", "x"), (device, ""), ("good", "g")])
        made = pathlib.Path(self.last(do="unpack", file=str(path), to=str(self.to))["file"])
        self.assertEqual(self.files(made), {"link/evil": "x", "good": "g"})
        entry = zipfile.ZipInfo("link")
        entry.external_attr = (stat.S_IFLNK | 0o777) << 16
        made = self.last(do="unpack", file=str(self.zip([(entry, "/etc"), ("x", "1")])), to=str(self.to))
        self.assertEqual(made["file"], str(self.to / "x"))

    def test_single_files_and_odd_names(self):
        path = self.root / "notes.txt.gz"
        path.write_bytes(gzip.compress(b"notes"))
        self.assertEqual(self.last(do="look", file=str(path))["files"], [{"name": "notes.txt", "size": 0}])
        self.assertEqual(self.last(do="unpack", file=str(path), to=str(self.to))["file"], str(self.to / "notes.txt"))
        # Two of one name, and a name that is only a folder's.
        twice = self.tar([("A", "1"), ("A", "2"), ("./", "")])
        made = self.last(do="unpack", file=str(twice), to=str(self.to))
        self.assertEqual(self.files(pathlib.Path(made["file"])), {"A": "1", "A.2": "2"})

    def test_what_is_wrong_is_told_and_the_next_one_works(self):
        good = self.zip([("x", "1")])
        bad = self.root / "bad.zip"
        bad.write_bytes(good.read_bytes()[:30])
        cut = self.root / "cut.tar.gz"
        cut.write_bytes(self.tar([("x", "12345" * 999)]).read_bytes()[:60])
        other = self.root / "a.rar"
        other.write_bytes(b"Rar!")
        for path, words in ((bad, "ZIP and TAR"), (cut, "damaged"), (other, "ZIP and TAR"), (self.root / "none.zip", "not there")):
            for action in ("look", "unpack"):
                event = self.last(do=action, file=str(path), to=str(self.to))
                self.assertEqual(event["event"], "problem", path)
                self.assertIn(words, event["message"])
        self.assertEqual(list(self.to.iterdir()), [])
        output = io.StringIO()
        with mock.patch.object(citadel, "log"):
            citadel.serve(["nonsense\n", "[]\n", "{}\n", json.dumps({"do": "look", "file": str(good)}) + "\n"], output)
        self.assertEqual([json.loads(line)["event"] for line in output.getvalue().splitlines()],
                         ["problem"] * 3 + ["inside"])

    def test_a_password_is_named_as_the_reason(self):
        path = self.zip([("x", "1")])
        data = bytearray(path.read_bytes())
        for start, place in ((b"PK\x03\x04", 6), (b"PK\x01\x02", 8)):
            data[data.index(start) + place] |= 1
        path.write_bytes(data)
        self.assertIn("password", self.last(do="unpack", file=str(path), to=str(self.to))["message"])

    def test_the_storage_is_never_filled(self):
        path = self.zip([("x", "1" * 1000)])
        usage = citadel.shutil.disk_usage(self.to)
        for free in (citadel.SPARE + 999, citadel.SPARE - 1):
            with mock.patch.object(citadel.shutil, "disk_usage", return_value=usage._replace(free=free)):
                event = self.last(do="unpack", file=str(path), to=str(self.to))
                self.assertIn("not enough room", event["message"])
        # It says that it has nothing in it, as a file that is only compressed does.
        endless = self.root / "endless.gz"
        endless.write_bytes(gzip.compress(b"0" * 5_000_000))
        answers = iter([citadel.SPARE + 1, citadel.SPARE - 1])
        with mock.patch.object(citadel.shutil, "disk_usage", side_effect=lambda _: usage._replace(free=next(answers))):
            self.assertIn("not enough room", self.last(do="unpack", file=str(endless), to=str(self.to))["message"])
        self.assertEqual(list(self.to.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
