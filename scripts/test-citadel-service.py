#!/usr/bin/python3
import binascii
import ctypes
import ctypes.util
import gzip
import importlib.util
import io
import json
import os
import pathlib
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from unittest import mock

PATH = pathlib.Path(__file__).with_name("citadel-service.py")
spec = importlib.util.spec_from_file_location("citadel_service", PATH)
citadel = importlib.util.module_from_spec(spec)
spec.loader.exec_module(citadel)
office = citadel.citadel_office


def other_archive(path, form, entries, password=None):
    """An archive made by libarchive. An entry is a name with a text, or with the place that a link leads to."""
    library = ctypes.CDLL("libarchive.so.13")
    pointer, text = ctypes.c_void_p, ctypes.c_char_p
    for name, answer, arguments in (
            ("write_new", pointer, ()), ("entry_new", pointer, ()), ("write_set_passphrase", ctypes.c_int, (pointer, text)),
            ("write_open_filename", ctypes.c_int, (pointer, text)), ("write_set_options", ctypes.c_int, (pointer, text)),
            ("write_header", ctypes.c_int, (pointer, pointer)), ("write_data", ctypes.c_ssize_t, (pointer, text, ctypes.c_size_t)),
            ("write_free", ctypes.c_int, (pointer,)), ("entry_free", None, (pointer,)),
            ("entry_set_pathname", None, (pointer, text)), ("entry_set_symlink", None, (pointer, text)),
            ("entry_set_size", None, (pointer, ctypes.c_int64)), ("entry_set_filetype", None, (pointer, ctypes.c_uint)),
            ("entry_set_perm", None, (pointer, ctypes.c_uint))):
        function = getattr(library, "archive_" + name)
        function.restype, function.argtypes = answer, arguments
    archive = library.archive_write_new()
    for step in form:
        function = getattr(library, f"archive_write_{step}")
        function.argtypes = (pointer,)
        assert function(archive) == 0, step
    if password:
        assert library.archive_write_set_options(archive, b"zip:encryption=aes256") == 0
        assert library.archive_write_set_passphrase(archive, password) == 0
    assert library.archive_write_open_filename(archive, str(path).encode()) == 0
    for name, content, link in entries:
        entry = library.archive_entry_new()
        library.archive_entry_set_pathname(entry, name.encode())
        library.archive_entry_set_perm(entry, 0o644)
        if link:
            library.archive_entry_set_filetype(entry, stat.S_IFLNK)
            library.archive_entry_set_symlink(entry, content)
        else:
            library.archive_entry_set_filetype(entry, stat.S_IFREG)
            library.archive_entry_set_size(entry, len(content))
        assert library.archive_write_header(archive, entry) == 0
        if not link and content:
            assert library.archive_write_data(archive, content, len(content)) == len(content)
        library.archive_entry_free(entry)
    assert library.archive_write_free(archive) == 0
    return path


SEVEN = ("set_format_7zip",)


def rar(entries, flags=0):
    """A RAR archive of the fourth version, with files that are not compressed."""
    def block(kind, flags, rest):
        head = struct.pack("<BHH", kind, flags, 7 + len(rest)) + rest
        return struct.pack("<H", binascii.crc32(head) & 0xFFFF) + head

    made = b"Rar!\x1a\x07\x00" + block(0x73, 0, bytes(6))
    for name, content in entries:
        about = struct.pack("<IIBIIBBHI", len(content), len(content), 3, binascii.crc32(content), 0x5A210000, 20, 0x30,
                            len(name), 0o100644)
        made += block(0x74, 0x8000 | flags, about + name.encode()) + content
    return made + block(0x7B, 0x4000, b"")


class Common(unittest.TestCase):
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


class CitadelTest(Common):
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
        other.write_bytes(b"Rar!\x1a\x07\x00" + b"x" * 40)
        for path, words in ((bad, "ZIP, 7Z, RAR and TAR"), (cut, "damaged"), (other, "damaged"), (self.root / "none.zip", "not there")):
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

    def test_a_drive_is_let_go_or_the_reason_is_told(self):
        for script, event, words in (("exit 0", "ejected", ""), ("echo tabula-drives: a program still uses this drive >&2; exit 1", "problem", "still uses"),
                                     ("exit 127", "problem", "could not be ejected")):
            with mock.patch.object(citadel, "EJECT", ("sh", "-c", f'[ "$1" = "/media/A b" ] || exit 9; {script}', "x")):
                told = self.last(do="eject", file="/media/A b")
            self.assertEqual(told["event"], event)
            self.assertIn(words, told.get("message", ""))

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

    def test_what_libarchive_reads_is_treated_like_the_rest(self):
        long = b"0123456789" * 300_000
        seven = other_archive(self.root / "a.7z", SEVEN, [("docs/a.txt", b"a", False), ("docs/ü.txt", long, False), ("docs/out", b"/etc/passwd", True)])
        seen = self.last(do="look", file=str(seven))
        self.assertEqual((seen["event"], seen["count"], seen["size"]), ("inside", 2, 1 + len(long)))
        made = self.last(do="unpack", file=str(seven), to=str(self.to))
        self.assertEqual(made, {"event": "made", "file": str(self.to / "docs")})
        self.assertEqual(self.files(), {"docs/a.txt": "a", "docs/ü.txt": long.decode()})
        old = self.root / "b.rar"
        old.write_bytes(rar([("one.txt", b"one"), ("two.txt", b"two")]))
        made = self.last(do="unpack", file=str(old), to=str(self.to))
        self.assertEqual(self.files(pathlib.Path(made["file"])), {"one.txt": "one", "two.txt": "two"})
        # The ending does not matter where the first bytes tell.
        hidden = old.rename(self.root / "download")
        self.assertEqual(self.last(do="look", file=str(hidden))["count"], 2)

    def test_a_single_file_has_the_name_of_its_archive(self):
        path = other_archive(self.root / "notes.txt.zst", ("add_filter_zstd", "set_format_raw"), [("x", b"notes" * 9, False)])
        self.assertEqual(self.last(do="unpack", file=str(path), to=str(self.to)), {"event": "made", "file": str(self.to / "notes.txt")})
        self.assertEqual(self.files(), {"notes.txt": "notes" * 9})

    def test_nothing_leads_out_of_the_folder_from_other_archives(self):
        for name, content in (("7z", None), ("rar", rar([("good", b"1"), ("../evil", b"2")]))):
            path = self.root / f"bad.{name}"
            if content:
                path.write_bytes(content)
            else:
                other_archive(path, SEVEN, [("good", b"1", False), ("../evil", b"2", False)])
            self.assertIn("outside", self.last(do="unpack", file=str(path), to=str(self.to))["message"])
            self.assertEqual(list(self.to.iterdir()), [])
            self.assertFalse((self.root / "evil").exists())
        # A file that is written through a link of the same archive.
        path = other_archive(self.root / "link.7z", SEVEN, [("way", str(self.root).encode(), True), ("way/evil", b"2", False)])
        self.last(do="unpack", file=str(path), to=str(self.to))
        self.assertFalse((self.root / "evil").exists())

    def test_passwords_and_damage_of_other_archives_are_told_apart(self):
        secret = self.root / "secret.rar"
        secret.write_bytes(rar([("a", b"1")], flags=4))
        self.assertIn("password", self.last(do="unpack", file=str(secret), to=str(self.to))["message"])
        cut = other_archive(self.root / "cut.7z", SEVEN, [("a", os.urandom(50_000), False)])
        cut.write_bytes(cut.read_bytes()[:20_000])
        short = self.root / "short.rar"
        short.write_bytes(rar([("a", b"12345678" * 9)])[:100])
        for path in (cut, short):
            self.assertIn("damaged", self.last(do="unpack", file=str(path), to=str(self.to))["message"])
        self.assertEqual(list(self.to.iterdir()), [])

    def test_the_closed_room_is_closed(self):
        (self.root / "given").write_text("given")
        code = ("import os, socket, sys; print(open('/given').read(), sorted(os.listdir('/')), os.listdir('/tmp'), "
                "len(os.environ.get('SECRET', '')), socket.if_nameindex(), sep='|')")
        with mock.patch.dict(os.environ, {"SECRET": "x"}):
            line = citadel.citadel_box.box(["/usr/bin/python3", "-c", code], see=[(self.root / "given", "/given")])
            told = subprocess.run(line, preexec_fn=citadel.citadel_box.prepare(), capture_output=True, text=True, check=True).stdout
        given, root, temporary, secret, network = told.strip().split("|")
        self.assertEqual((given, temporary, secret), ("given", "[]", "0"))
        for name in ("home", "root", "run", "media"):
            self.assertNotIn(f"'{name}'", root)
        self.assertIn("'lo'", network)
        self.assertEqual(network.count("("), 1)


def document(path, files):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, text in files.items():
            archive.writestr(name, text)
    return path


W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
WORD = f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document {W}><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Some </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r><w:r><w:t> words &amp; more</w:t></w:r></w:p>
<w:p><w:r><w:drawing><odd keep="'this' &gt; that"/></w:drawing></w:r></w:p><w:p><w:r><w:t>Last</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"""
SHEET = """<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="0"><v>2</v></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>two</t></is></c><c r="B2"><f>B1*2</f><v>4</v></c></row></sheetData></worksheet>"""


def workbook(path):
    main = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
    types = "application/vnd.openxmlformats-officedocument.spreadsheetml."
    links = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    rels = 'xmlns="http://schemas.openxmlformats.org/package/2006/relationships"'
    return document(path, {
        "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            f'<Override PartName="/xl/workbook.xml" ContentType="{types}sheet.main+xml"/>'
            f'<Override PartName="/xl/worksheets/sheet1.xml" ContentType="{types}worksheet+xml"/>'
            f'<Override PartName="/xl/sharedStrings.xml" ContentType="{types}sharedStrings+xml"/></Types>',
        "_rels/.rels": f'<Relationships {rels}><Relationship Id="r1" Type="{links}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook {main} xmlns:r="{links}"><sheets><sheet name="First" sheetId="1" r:id="r1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships {rels}><Relationship Id="r1" Type="{links}/worksheet" Target="worksheets/sheet1.xml"/>'
            f'<Relationship Id="r2" Type="{links}/sharedStrings" Target="sharedStrings.xml"/></Relationships>',
        "xl/sharedStrings.xml": f"<sst {main}><si><t>one</t></si></sst>",
        "xl/worksheets/sheet1.xml": SHEET,
        "xl/odd.bin": "stays",
    })


class DocumentTest(Common):
    """What is changed in office documents, and what is not."""

    def parts(self, path):
        with zipfile.ZipFile(path) as archive:
            return {name: archive.read(name).decode() for name in archive.namelist()}

    def word(self, **more):
        return document(self.root / "a.docx", {"word/document.xml": WORD, "word/odd.bin": "stays", **more})

    def write(self, path, before, texts, **more):
        return self.last(do="write_texts", file=str(path), stamp=before["stamp"], texts=texts, **more)

    def test_only_what_was_changed_in_a_text_is_different(self):
        path = self.word()
        path.chmod(0o600)
        before = self.last(do="texts", file=str(path))
        self.assertEqual(before["texts"], ["Title", "Some bold words & more", "", "Last"])
        self.assertEqual(before["headings"], [0])
        same = [[number, text] for number, text in enumerate(before["texts"])]
        self.assertEqual(self.write(path, before, same), {"event": "written", "file": str(path)})
        self.assertEqual(self.parts(path)["word/document.xml"], WORD)
        before = self.last(do="texts", file=str(path))
        same[1][1] = "Some bold words < less"
        del same[3]
        self.write(path, before, [*same, [None, "New"]])
        after = self.parts(path)
        self.assertEqual(self.last(do="texts", file=str(path))["texts"], ["Title", "Some bold words < less", "", "New"])
        self.assertEqual(after["word/odd.bin"], "stays")
        # The bold word is still bold, and the picture is there.
        for kept in ("<w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>", """<odd keep="'this' &gt; that"/>""", "<w:sectPr/>"):
            self.assertIn(kept, after["word/document.xml"])
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertEqual([entry.name for entry in self.root.iterdir() if entry.name.startswith(".")], [])

    def test_a_changed_or_signed_document_is_not_written_without_a_word(self):
        path = self.word()
        before = self.last(do="texts", file=str(path))
        texts = [[0, "Other"], *([number, text] for number, text in enumerate(before["texts"]) if number)]
        os.utime(path, ns=(1, 1))
        self.assertIn("changed this file", self.write(path, before, texts)["message"])
        copy = self.write(path, {"stamp": office.stamp(path)}, texts, copy=str(self.to))
        self.assertEqual(copy, {"event": "written", "file": str(self.to / "a.docx")})
        self.assertEqual(self.last(do="texts", file=str(path))["texts"][0], "Title")
        self.assertEqual(self.write(path, before, texts, sure=True)["event"], "written")
        self.assertEqual(self.last(do="texts", file=str(path))["texts"][0], "Other")
        signed = self.word(**{"_xmlsignatures/sig1.xml": "<x/>"})
        before = self.last(do="texts", file=str(signed))
        self.assertEqual(self.write(signed, before, texts)["event"], "conflict")

    def test_what_is_no_document_is_told(self):
        broken = self.root / "b.docx"
        broken.write_bytes(b"no archive")
        empty = document(self.root / "c.docx", {"x": "y"})
        cut = document(self.root / "d.docx", {"word/document.xml": WORD[:400]})
        locked = document(self.root / "e.odt", {"META-INF/manifest.xml": "<encryption-data/>", "content.xml": "x"})
        for path, words in ((broken, "damaged"), (empty, "no text"), (cut, "damaged"), (locked, "password")):
            event = self.last(do="texts", file=str(path))
            self.assertEqual(event["event"], "problem", path)
            self.assertIn(words, event["message"])

    def test_cells_are_read_and_changed(self):
        path = workbook(self.root / "a.xlsx")
        before = self.last(do="cells", file=str(path))
        [sheet] = before["sheets"]
        self.assertEqual((sheet["name"], sheet["rows"]), ("First", [["one", "2"], ["two", "4"]]))
        self.assertEqual(sheet["raw"], {"1,1": "=B1*2"})
        edits = [[0, 0, 1, "21"], [0, 1, 0, "three & four"], [0, 4, 2, "far"]]
        self.assertEqual(self.last(do="write_cells", file=str(path), stamp=before["stamp"], cells=edits)["event"], "written")
        rows = self.last(do="cells", file=str(path))["sheets"][0]["rows"]
        self.assertEqual((rows[0][1], rows[1][0], rows[4][2]), ("21", "three & four", "far"))
        after = self.parts(path)
        self.assertEqual(after["xl/odd.bin"], "stays")
        self.assertIn("<f>B1*2</f>", after["xl/worksheets/sheet1.xml"])
        if HAS_OFFICE:
            self.assertEqual(rows[1][1], "42")

    @unittest.skipUnless(os.access(office.WRITER, os.X_OK), "needs LibreOffice")
    def test_an_old_document_gets_a_newer_copy(self):
        path = self.root / "a.rtf"
        path.write_text(r"{\rtf1 First line\par Second line\par}")
        made = self.last(do="renew", file=str(path))
        self.assertEqual(made, {"event": "renewed", "file": str(self.root / "a.docx")})
        self.assertEqual(self.last(do="texts", file=made["file"])["texts"][:2], ["First line", "Second line"])
        self.assertTrue(path.exists())

    def test_a_sound_becomes_one_that_zephyr_plays_and_is_made_once(self):
        path = self.root / "a.wav"
        path.write_bytes(b"RIFF" + struct.pack("<I", 36 + 16000) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, 8000, 16000, 2, 16)
                         + b"data" + struct.pack("<I", 16000) + bytes(16000))
        cache = self.root / "cache"
        event = self.last(do="sound", file=str(path), to=str(cache))
        if event["event"] == "problem" and not has_sound():
            self.skipTest("needs GStreamer")
        ready = pathlib.Path(event["ready"])
        self.assertEqual((event["file"], ready.read_bytes()[:4]), (str(path), b"fLaC"))
        with mock.patch.object(citadel.subprocess, "run", side_effect=AssertionError):
            self.assertEqual(self.last(do="sound", file=str(path), to=str(cache)), event)
        path.write_bytes(b"no sound")
        self.assertIn("cannot be played", self.last(do="sound", file=str(path), to=str(cache))["message"])
        self.assertEqual(list(cache.glob("*.part")), [])


HAS_OFFICE = os.access(office.WRITER, os.X_OK)


def has_sound():
    return subprocess.run([sys.executable, "-c", "import gi; gi.require_version('Gst', '1.0'); from gi.repository import Gst; "
                           "Gst.init(None); raise SystemExit(not Gst.ElementFactory.find('flacenc'))"]).returncode == 0


def simple_pdf(pages):
    """A document with a line of text on each page."""
    objects = [b"<< /Type /Catalog /Pages 2 0 R >>",
               b"<< /Type /Pages /Count %d /Kids [%s] >>" % (len(pages), b" ".join(b"%d 0 R" % (4 + 2 * number) for number in range(len(pages)))),
               b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
    for number, (width, height, text) in enumerate(pages):
        drawn = b"BT /F1 24 Tf 20 %d Td (%s) Tj ET" % (height // 2, text.encode())
        objects += [b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 %d %d] /Contents %d 0 R /Resources << /Font << /F1 3 0 R >> >> >>"
                    % (width, height, 5 + 2 * number), b"<< /Length %d >>\nstream\n%s\nendstream" % (len(drawn), drawn)]
    made, places = b"%PDF-1.4\n", []
    for number, content in enumerate(objects, 1):
        places.append(len(made))
        made += b"%d 0 obj\n%s\nendobj\n" % (number, content)
    start = len(made)
    made += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1) + b"".join(b"%010d 00000 n \n" % place for place in places)
    return made + b"trailer << /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, start)


@unittest.skipUnless(shutil.which("bwrap") and ctypes.util.find_library("poppler-glib"), "needs bubblewrap and Poppler")
class PagesTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)

    def start(self, path):
        process = subprocess.Popen([sys.executable, str(PATH.with_name("citadel-pages.py")), str(path)], stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.addCleanup(process.stdout.close)
        self.addCleanup(process.wait)
        self.addCleanup(process.stdin.close)
        return process

    def event(self, process):
        event = json.loads(process.stdout.readline())
        return event, process.stdout.read(event.get("bytes", 0))

    def ask(self, process, **request):
        process.stdin.write(json.dumps(request).encode() + b"\n")
        process.stdin.flush()
        return self.event(process)

    def test_pages_are_measured_painted_and_searched(self):
        path = self.root / "a.pdf"
        path.write_bytes(simple_pdf([(200, 100, "first page"), (100, 200, "second")]))
        process = self.start(path)
        self.assertEqual(self.event(process)[0], {"event": "pages", "sizes": [[200, 100], [100, 200]]})
        page, pixels = self.ask(process, do="page", page=0, width=400)
        self.assertEqual((page["page"], page["width"], page["height"], len(pixels)), (0, 400, 200, 400 * 200 * 4))
        self.assertIn(b"\0\0\0\xff", pixels)
        part, piece = self.ask(process, do="page", page=0, width=800, part=[0, 0, 100, 50])
        self.assertEqual((part["width"], part["height"], len(piece), set(piece)), (100, 50, 20000, {255}))
        found, _ = self.ask(process, do="find", words="SECOND")
        [[number, left, top, width, height]] = found["places"]
        self.assertEqual(number, 1)
        self.assertTrue(0.15 < left < 0.25 and 0.3 < top < 0.5 and width > 0.3 and 0 < height < 0.2)
        self.assertEqual(self.ask(process, do="find", words="third")[0]["places"], [])
        # There is no such page, and the others go on.
        self.assertEqual(self.ask(process, do="page", page=7, width=400)[0]["event"], "blank")
        self.assertEqual(self.ask(process, do="page", page=1, width=40)[0]["event"], "page")

    def test_what_cannot_be_shown_is_told(self):
        path = self.root / "a.pdf"
        for content in (b"nothing", simple_pdf([(9, 9, "x")])[:60]):
            path.write_bytes(content)
            self.assertIn("damaged", self.event(self.start(path))[0]["message"])

    @unittest.skipUnless(HAS_OFFICE, "needs LibreOffice")
    def test_office_documents_become_pages(self):
        process = self.start(workbook(self.root / "a.xlsx"))
        self.assertEqual(self.event(process)[0]["event"], "going")
        self.assertEqual(len(self.event(process)[0]["sizes"]), 1)
        self.assertEqual(len(self.ask(process, do="find", words="two")[0]["places"]), 1)


if __name__ == "__main__":
    unittest.main()
