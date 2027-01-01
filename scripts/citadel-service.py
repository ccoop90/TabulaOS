#!/usr/bin/python3
"""Archives and office documents for Tabula Citadel: looks into them, unpacks or changes them and makes them.

An archive can come from anyone. Nothing in it is written outside of the new folder that it gets, no matter
what its names say, and nothing in it runs. What is unpacked or packed has a hidden name until it is complete.
Python reads ZIP and TAR archives. Others, such as 7Z and RAR, are read by libarchive in the closed room of
citadel_box.py, from which only names and contents come out. Office documents are the work of citadel_office.py.
Requests and events are one JSON object per line.
"""
import bz2
import contextlib
import ctypes
import gzip
import hashlib
import json
import lzma
import os
import pathlib
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import time
import zipfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import citadel_box
import citadel_office
from citadel_office import Conflict, Problem

MOST_SHOWN = 2000
MOST_FILES = 200_000
# Left free for everything else that runs.
SPARE = 64 * 1024 * 1024
PIECE = 1024 * 1024
OFTEN = 0.2
SINGLE = {".gz": gzip.open, ".bz2": bz2.open, ".xz": lzma.open}
TARS = (".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz")
# What libarchive opens besides them, by name or by the first bytes.
OTHERS = (".7z", ".rar", ".tar.zst", ".tzst", ".tar.lz", ".tar.lzma", ".tar.z", ".cab", ".iso", ".lha", ".lzh", ".cpio", ".deb", ".rpm", ".xar")
# One file that is only compressed, in a way that Python does not know.
OTHER_SINGLE = (".zst", ".lz", ".lzma")
OTHER_STARTS = (b"7z\xbc\xaf\x27\x1c", b"Rar!\x1a\x07")
HALF = ".citadel-"
# Lets go of a USB drive: os/oneplus12/drives/usb-drive.sh.
EJECT = ("pkexec", "/usr/local/lib/mobile-os-shell/usb-drive", "eject")
NEWER = {".doc": "docx", ".rtf": "docx", ".xls": "xlsx", ".ppt": "pptx"}


def log(message):
    print(f"mobile-os-shell: Citadel: {message}", file=sys.stderr, flush=True)


def explain(error):
    if isinstance(error, Problem):
        return str(error)
    if isinstance(error, FileNotFoundError):
        return "It is not there any more."
    if isinstance(error, PermissionError):
        return "This is not allowed."
    if isinstance(error, OSError) and error.errno:
        return f"{os.strerror(error.errno)}."
    return "This archive is damaged, or of a kind that Citadel does not know."


def kind(path):
    name = path.name.lower()
    if zipfile.is_zipfile(path):
        return "zip"
    if name.endswith(TARS) or tarfile.is_tarfile(path):
        return "tar"
    if path.suffix.lower() in SINGLE:
        return "single"
    with open(path, "rb") as file:
        start = file.read(8)
    if name.endswith(OTHERS + OTHER_SINGLE) or start.startswith(OTHER_STARTS):
        return "other"
    raise Problem("Citadel opens ZIP, 7Z, RAR and TAR archives, and files that end in .gz, .bz2 or .xz.")


def title(path):
    """The name without what says that it is an archive."""
    for ending in sorted((*TARS, *SINGLE, *OTHERS, *OTHER_SINGLE, ".zip"), key=len, reverse=True):
        if path.name.lower().endswith(ending) and len(path.name) > len(ending):
            return path.name[:-len(ending)]
    return path.name


def parts_of(name):
    """The safe parts of a name in an archive: nothing leads out of the folder, or is absolute."""
    parts = [part for part in name.replace("\\", "/").split("/") if part not in ("", ".")]
    if name.startswith("/") or ".." in parts or any("\0" in part for part in parts) or (
            len(name) > 1 and name[1] == ":"):
        raise Problem("A file in this archive wants to lie outside of it. That is not a good sign, so nothing was unpacked.")
    return parts


class Chunks:
    """What the closed room says is in a file, in parts of any size. An empty one is the last."""

    def __init__(self, output):
        self.output, self.ended = output, False

    def read(self, _most=None):
        if self.ended:
            return b""
        size = struct.unpack("<I", whole(self.output, 4))[0]
        if size == 0xFFFFFFFF:
            raise Problem("This archive is damaged, or a part of it is missing.")
        self.ended = size == 0
        return whole(self.output, size)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        pass


def whole(output, size):
    data = output.read(size)
    if len(data) != size:
        raise Problem("This archive is damaged, or of a kind that Citadel does not know.")
    return data


def others(path, full):
    """The same as members() for the archives that libarchive reads."""
    single = path.name.lower().endswith(OTHER_SINGLE) and not path.name.lower().endswith(OTHERS)
    arguments = ("--inside", "all" if full else "names", "single" if single else "several")
    line = citadel_box.box(citadel_box.script("citadel-service.py", *arguments), see=[(path, "/archive")])
    process = subprocess.Popen(line, preexec_fn=citadel_box.prepare(), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    try:
        while line := process.stdout.readline(1 << 20):
            entry = json.loads(line)
            if "problem" in entry:
                raise Problem(entry["problem"])
            if "end" in entry:
                return
            chunks = Chunks(process.stdout)
            yield title(path) if single else entry["name"], entry["size"], entry["folder"], lambda chunks=chunks: chunks
            while full and not entry["folder"] and chunks.read():
                pass
        raise Problem("This archive is damaged, or of a kind that Citadel does not know.")
    finally:
        process.kill()
        process.stdout.close()
        process.wait()


def inside(path, full, single, output):
    """In the closed room: says what is in an archive, and with `full` also what is in its files."""
    pointer, text, number, big = ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int, ctypes.c_int64
    library = ctypes.CDLL("libarchive.so.13")
    for name, answer, arguments in (
            ("read_new", pointer, ()), ("read_support_filter_all", number, (pointer,)),
            ("read_support_format_all", number, (pointer,)), ("read_support_format_raw", number, (pointer,)), ("read_open_filename", number, (pointer, text, ctypes.c_size_t)),
            ("read_next_header", number, (pointer, ctypes.POINTER(pointer))), ("error_string", text, (pointer,)),
            ("entry_pathname_utf8", text, (pointer,)), ("entry_pathname_w", ctypes.c_wchar_p, (pointer,)),
            ("entry_pathname", text, (pointer,)), ("entry_size", big, (pointer,)),
            ("entry_filetype", ctypes.c_uint, (pointer,)), ("entry_hardlink", text, (pointer,)),
            ("entry_is_encrypted", number, (pointer,)),
            ("read_data", ctypes.c_ssize_t, (pointer, pointer, ctypes.c_size_t))):
        function = getattr(library, "archive_" + name)
        function.restype, function.argtypes = answer, arguments

    def say(**what):
        output.write(json.dumps(what).encode() + b"\n")

    def problem():
        told = (library.archive_error_string(archive) or b"").decode(errors="replace")
        print(f"mobile-os-shell: Citadel: libarchive: {told}", file=sys.stderr)
        secret = any(word in told.lower() for word in ("encrypt", "password", "passphrase", "crypto"))
        say(problem="This archive has a password. Citadel cannot open such ones." if secret
            else "This archive is damaged, or of a kind that Citadel does not know.")

    archive, entry, buffer = library.archive_read_new(), ctypes.c_void_p(), ctypes.create_string_buffer(PIECE)
    library.archive_read_support_filter_all(archive)
    # As "raw", anything would be an archive.
    (library.archive_read_support_format_raw if single else library.archive_read_support_format_all)(archive)
    # Negative answers are troubles. -20 is only a warning.
    if library.archive_read_open_filename(archive, os.fsencode(path), 1 << 16) < -20:
        return problem()
    while (answer := library.archive_read_next_header(archive, ctypes.byref(entry))) != 1:
        if answer < -20:
            return problem()
        kind = stat.S_IFMT(library.archive_entry_filetype(entry))
        if kind not in (0, stat.S_IFREG, stat.S_IFDIR) or library.archive_entry_hardlink(entry):
            continue  # A link could lead out of the folder.
        name = library.archive_entry_pathname_utf8(entry)
        name = name.decode(errors="replace") if name else (
            library.archive_entry_pathname_w(entry) or (library.archive_entry_pathname(entry) or b"file").decode(errors="replace"))
        folder = kind == stat.S_IFDIR
        if library.archive_entry_is_encrypted(entry) > 0 and not folder:
            return say(problem="This archive has a password. Citadel cannot open such ones.")
        say(name=name, size=max(0, library.archive_entry_size(entry)), folder=folder)
        while full and not folder:
            count = library.archive_read_data(archive, buffer, PIECE)
            output.write(struct.pack("<I", count if count >= 0 else 0xFFFFFFFF))
            if count <= 0:
                if count < 0:
                    return None
                break
            output.write(memoryview(buffer)[:count])
    return say(end=True)


def members(path, what, full=True):
    """Yields name, size, whether it is a folder, and a function that opens it. Only files and folders count."""
    if what == "zip":
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                mode = info.external_attr >> 16
                if mode and stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR):
                    continue  # A link could lead out of the folder.
                if info.flag_bits & 1 and not info.is_dir():
                    raise Problem("This archive has a password. Citadel cannot open such ones.")
                yield info.filename, info.file_size, info.is_dir(), lambda info=info: archive.open(info)
    elif what == "tar":
        with tarfile.open(path, "r:*") as archive:
            for info in archive:
                if info.isfile() or info.isdir():
                    yield info.name, info.size, info.isdir(), lambda info=info: archive.extractfile(info)
    elif what == "other":
        yield from others(path, full)
    else:
        opener = SINGLE[path.suffix.lower()]
        yield title(path), 0, False, lambda: opener(path, "rb")


def look(path, emit):
    shown, count, total = [], 0, 0
    for name, size, folder, _ in members(path, kind(path), full=False):
        count += not folder
        total += size
        if len(shown) < MOST_SHOWN and not folder:
            shown.append({"name": name, "size": size})
        if count > MOST_FILES:
            raise Problem("There is too much in this archive.")
    emit({"event": "inside", "file": str(path), "files": shown, "count": count, "size": total})


def free_name(path):
    """The path itself, or one like it that nothing has yet."""
    number, free = 2, path
    while os.path.lexists(free):
        suffix = "" if path.is_dir() else path.suffix
        free = path.with_name(f"{path.name[:len(path.name) - len(suffix)]}.{number}{suffix}")
        number += 1
    return free


class Going:
    """Says how far it is, now and then, and sees that the storage does not fill up."""

    def __init__(self, emit, total, folder):
        self.emit, self.total, self.folder, self.done, self.told = emit, total, folder, 0, 0

    def add(self, count):
        self.done += count
        if time.monotonic() - self.told >= OFTEN:
            self.told = time.monotonic()
            # An archive can say that it is small and be endless.
            if shutil.disk_usage(self.folder).free < SPARE:
                raise Problem("There is not enough room for it.")
            self.emit({"event": "going", "done": self.done, "total": max(self.total, self.done)})

    def copy(self, source, target):
        while piece := source.read(PIECE):
            target.write(piece)
            self.add(len(piece))


def unpack(path, folder, emit):
    what = kind(path)
    sizes = [size for _, size, _, _ in members(path, what, full=False)]
    if len(sizes) > MOST_FILES:
        raise Problem("There is too much in this archive.")
    if sum(sizes) + SPARE > shutil.disk_usage(folder).free:
        raise Problem("There is not enough room for it.")
    going = Going(emit, sum(sizes), folder)
    half = free_name(folder / f"{HALF}{os.getpid()}")
    half.mkdir()
    try:
        for name, _, is_folder, opened in members(path, what):
            parts = parts_of(name)
            if not parts:
                continue
            place = half.joinpath(*parts)
            if is_folder:
                place.mkdir(parents=True, exist_ok=True)
                continue
            place.parent.mkdir(parents=True, exist_ok=True)
            # Of two with one name, as in a folder that did not care for capitals, both stay.
            with opened() as source, open(free_name(place), "xb") as target:
                going.copy(source, target)
        inside = list(half.iterdir())
        if len(inside) == 1:
            # One thing needs no folder around it.
            made = free_name(folder / inside[0].name)
            inside[0].rename(made)
            half.rmdir()
        else:
            made = free_name(folder / title(path))
            half.rename(made)
    except BaseException:
        shutil.rmtree(half, ignore_errors=True)
        raise
    emit({"event": "made", "file": str(made)})


def walk(path):
    """Files and folders below a path. Links are left out."""
    if path.is_symlink():
        return
    yield path
    if path.is_dir():
        for entry in sorted(path.iterdir()):
            yield from walk(entry)


def pack(paths, folder, name, emit):
    things = [(thing, thing.relative_to(path.parent)) for path in paths for thing in walk(path)
              if thing.is_file() or thing.is_dir()]
    if not things:
        raise Problem("There is nothing to put into an archive.")
    total = sum(thing.stat().st_size for thing, _ in things if thing.is_file())
    if total + SPARE > shutil.disk_usage(folder).free:
        raise Problem("There is not enough room for it.")
    going = Going(emit, total, folder)
    half = free_name(folder / f"{HALF}{os.getpid()}")
    try:
        # Clocks before 1980 do not fit into a ZIP archive.
        with zipfile.ZipFile(half, "x", zipfile.ZIP_DEFLATED, strict_timestamps=False) as archive:
            for thing, inside in things:
                if thing.is_dir():
                    archive.write(thing, inside)
                    continue
                info = zipfile.ZipInfo.from_file(thing, inside, strict_timestamps=False)
                info.compress_type = zipfile.ZIP_DEFLATED
                with open(thing, "rb") as source, archive.open(info, "w") as target:
                    going.copy(source, target)
        made = free_name(folder / f"{name}.zip")
        half.rename(made)
    except BaseException:
        half.unlink(missing_ok=True)
        raise
    emit({"event": "made", "file": str(made)})


def renew(path, emit):
    """A copy of an old kind of document in the newer form, which can be changed."""
    form = NEWER[path.suffix.lower()]
    with citadel_office.tempfile.TemporaryDirectory(prefix="citadel-renew-") as folder:
        made = citadel_office.convert(path, pathlib.Path(folder), form)
        target = free_name(path.with_suffix(f".{form}"))
        citadel_office.replace_with(made, target, path)
    emit({"event": "renewed", "file": str(target)})


def sound(path, folder, emit):
    """Writes sound that Zephyr cannot read, such as AAC and Opus, in a form that it can."""
    folder.mkdir(parents=True, exist_ok=True)
    name = hashlib.sha256(f"{path} {citadel_office.stamp(path)}".encode()).hexdigest()[:24]
    target = folder / f"{name}.flac"
    if not target.is_file():
        # Only the last one is kept.
        for old in folder.iterdir():
            old.unlink()
        half = target.with_suffix(".part")
        command = [sys.executable, "-B", __file__, "--sound", str(path), str(half)]
        if subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=900,
                          preexec_fn=citadel_box.prepare(memory=None, largest=4 << 30)).returncode:
            half.unlink(missing_ok=True)
            raise Problem("This sound cannot be played.")
        half.replace(target)
    emit({"event": "sound", "file": str(path), "ready": str(target)})


def decode_sound(path, target):
    import gi
    gi.require_version("Gst", "1.0")
    from gi.repository import Gst
    Gst.init(None)
    line = Gst.parse_launch("uridecodebin name=source ! audioconvert ! audioresample ! "
                            "audio/x-raw,format=S16LE,channels=[1,2],rate=[8000,48000] ! flacenc quality=0 ! filesink name=target")
    line.get_by_name("source").set_property("uri", pathlib.Path(path).as_uri())
    line.get_by_name("target").set_property("location", target)
    line.set_state(Gst.State.PLAYING)
    message = line.get_bus().timed_pop_filtered(Gst.CLOCK_TIME_NONE, Gst.MessageType.EOS | Gst.MessageType.ERROR)
    line.set_state(Gst.State.NULL)
    return 0 if message.type == Gst.MessageType.EOS else 1


def change(request, emit):
    """Writes a changed document: over itself, or as a copy."""
    path = pathlib.Path(request["file"]).resolve(strict=True)
    target = path
    if request.get("copy"):
        target = free_name(pathlib.Path(request["copy"], path.name))
    if request["do"] == "write_texts":
        changed = lambda: citadel_office.change_texts(path, request["texts"])
    else:
        changed = lambda: citadel_office.change_cells(path, request["cells"])
    try:
        citadel_office.save(path, target, request["stamp"], request.get("sure", False), changed, request["do"] == "write_cells")
    except Conflict as conflict:
        emit({"event": "conflict", "message": str(conflict)})
        return
    emit({"event": "written", "file": str(target)})


def eject(folder, emit):
    """Everything that is not on the drive yet is written first, which can take a while."""
    done = subprocess.run([*EJECT, folder], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=900)
    if done.returncode:
        log(f"eject ended with {done.returncode}")
        raise Problem("Something on the phone still uses this drive. Close it, then try again." if "still uses" in done.stderr
                      else "This drive could not be ejected.")
    emit({"event": "ejected", "file": folder})


def handle(request, emit):
    action = request["do"]
    if action == "look":
        look(pathlib.Path(request["file"]), emit)
    elif action == "unpack":
        unpack(pathlib.Path(request["file"]), pathlib.Path(request["to"]), emit)
    elif action == "pack":
        pack([pathlib.Path(path) for path in request["files"]], pathlib.Path(request["to"]), request["name"], emit)
    elif action == "texts":
        emit({"event": "texts", "file": request["file"], **citadel_office.read_texts(pathlib.Path(request["file"]))})
    elif action == "cells":
        emit({"event": "cells", "file": request["file"], **citadel_office.read_cells(pathlib.Path(request["file"]))})
    elif action in ("write_texts", "write_cells"):
        change(request, emit)
    elif action == "renew":
        renew(pathlib.Path(request["file"]), emit)
    elif action == "eject":
        eject(request["file"], emit)
    elif action == "sound":
        sound(pathlib.Path(request["file"]), pathlib.Path(request["to"]), emit)
    else:
        raise ValueError("unknown request")


def serve(lines, output):
    def emit(event):
        output.write(json.dumps(event) + "\n")
        output.flush()

    for line in lines:
        request = None
        try:
            request = json.loads(line)
            handle(request, emit)
        # Whatever is wrong with an archive, the next one may be good.
        except (OSError, ValueError, KeyError, TypeError, EOFError, RuntimeError, NotImplementedError, RecursionError,
                zipfile.BadZipFile, tarfile.TarError, lzma.LZMAError, zipfile.zlib.error, subprocess.SubprocessError, AssertionError, Problem) as error:
            log(type(error).__name__)
            emit({"event": "problem", "message": explain(error)})


if __name__ == "__main__":
    if sys.argv[1:2] == ["--inside"]:
        with contextlib.suppress(BrokenPipeError):
            inside("/archive", sys.argv[2] == "all", sys.argv[3] == "single", sys.stdout.buffer)
            sys.stdout.buffer.flush()
    elif sys.argv[1:2] == ["--sound"]:
        sys.exit(decode_sound(*sys.argv[2:4]))
    else:
        serve(sys.stdin, sys.stdout)
