#!/usr/bin/python3
"""Archives for Tabula Citadel: looks into them, unpacks them and makes them.

An archive can come from anyone. Nothing in it is written outside of the new folder that it gets, no matter
what its names say, and nothing in it runs. What is unpacked or packed has a hidden name until it is complete.
Requests and events are one JSON object per line.
"""
import bz2
import gzip
import json
import lzma
import os
import pathlib
import shutil
import stat
import sys
import tarfile
import time
import zipfile

MOST_SHOWN = 2000
MOST_FILES = 200_000
# Left free for everything else that runs.
SPARE = 64 * 1024 * 1024
PIECE = 1024 * 1024
OFTEN = 0.2
SINGLE = {".gz": gzip.open, ".bz2": bz2.open, ".xz": lzma.open}
TARS = (".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz")
HALF = ".citadel-"


class Problem(Exception):
    """Something to tell the user."""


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
    raise Problem("Citadel opens ZIP and TAR archives, and files that end in .gz, .bz2 or .xz.")


def title(path):
    """The name without what says that it is an archive."""
    for ending in sorted((*TARS, *SINGLE, ".zip"), key=len, reverse=True):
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


def members(path, what):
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
    else:
        opener = SINGLE[path.suffix.lower()]
        yield title(path), 0, False, lambda: opener(path, "rb")


def look(path, emit):
    shown, count, total = [], 0, 0
    for name, size, folder, _ in members(path, kind(path)):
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
    sizes = [size for _, size, _, _ in members(path, what)]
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


def handle(request, emit):
    action = request["do"]
    if action == "look":
        look(pathlib.Path(request["file"]), emit)
    elif action == "unpack":
        unpack(pathlib.Path(request["file"]), pathlib.Path(request["to"]), emit)
    elif action == "pack":
        pack([pathlib.Path(path) for path in request["files"]], pathlib.Path(request["to"]), request["name"], emit)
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
                zipfile.BadZipFile, tarfile.TarError, lzma.LZMAError, zipfile.zlib.error, Problem) as error:
            log(type(error).__name__)
            emit({"event": "problem", "message": explain(error)})


if __name__ == "__main__":
    serve(sys.stdin, sys.stdout)
