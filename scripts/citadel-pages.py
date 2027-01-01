#!/usr/bin/python3
"""Shows Tabula Citadel the pages of a PDF or an office document: citadel-pages.py FILE

Both can come from anyone. So LibreOffice, which turns an office document into pages, and Poppler, which paints
them, run in the closed room of citadel_box.py, where there is nothing but the one file. Requests and events are
one JSON object per line. An event with "bytes" is followed by as many bytes: the pixels, four bytes each.
"""
import ctypes as C
import json
import os
import pathlib
import shutil
import signal
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import citadel_box
import citadel_office
from citadel_office import Problem

OFFICE = (".doc", ".docx", ".odt", ".rtf", ".xls", ".xlsx", ".ods", ".ppt", ".pptx", ".odp")
# So long a page may take to be painted.
PATIENCE = 40
MOST_PAGES = 20_000
MOST_PIXELS = 24_000_000
MOST_FOUND = 500
TEMPORARY = "citadel-pages-"


def tell(event, pixels=b""):
    if pixels:
        event["bytes"] = len(pixels)
    sys.stdout.buffer.write(json.dumps(event).encode() + b"\n")
    sys.stdout.buffer.write(pixels)
    sys.stdout.buffer.flush()


def room():
    """A new folder in memory, if there is one. Those of helpers that were cut off go away."""
    above = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp")
    for old in above.glob(TEMPORARY + "*"):
        if not pathlib.Path("/proc", old.name[len(TEMPORARY):]).exists():
            shutil.rmtree(old, ignore_errors=True)
    folder = above / f"{TEMPORARY}{os.getpid()}"
    folder.mkdir(mode=0o700)
    return folder


def outside(path):
    """Makes the file that is shown, and then becomes the program that shows it."""
    data = ()
    try:
        if not path.is_file():
            raise Problem("The file is not there any more.")
        if path.suffix.lower() in OFFICE:
            tell({"event": "going", "message": "Turning it into pages…"})
            folder = room()
            try:
                pages = os.open(citadel_office.convert(path, folder, "pdf"), os.O_RDONLY)
            finally:
                shutil.rmtree(folder, ignore_errors=True)
            os.set_inheritable(pages, True)
            data = ("--ro-bind-data", str(pages), "/document.pdf")
    except Problem as problem:
        tell({"event": "problem", "message": str(problem)})
        return
    line = citadel_box.box(citadel_box.script("citadel-pages.py", "--inside"),
                           see=() if data else [(path, "/document.pdf")])
    line[1:1] = data
    citadel_box.prepare()()
    os.execv(line[0], line)


class Error(C.Structure):
    _fields_ = [("domain", C.c_uint32), ("code", C.c_int), ("message", C.c_char_p)]


class Rectangle(C.Structure):
    _fields_ = [("x1", C.c_double), ("y1", C.c_double), ("x2", C.c_double), ("y2", C.c_double)]


class Links(C.Structure):
    pass


Links._fields_ = [("data", C.POINTER(Rectangle)), ("next", C.POINTER(Links)), ("before", C.c_void_p)]


def library(name, functions):
    """Loads a library. Each of its functions has the type of what it returns first."""
    loaded = C.CDLL(name)
    for function, (answer, *arguments) in functions.items():
        getattr(loaded, function).restype = answer
        getattr(loaded, function).argtypes = arguments
    return loaded


class Document:
    LOCKED = 1

    def __init__(self, path):
        thing, text, number, double = C.c_void_p, C.c_char_p, C.c_int, C.c_double
        self.poppler = library("libpoppler-glib.so.8", {
            "poppler_document_new_from_file": (thing, text, text, C.POINTER(C.POINTER(Error))),
            "poppler_document_get_n_pages": (number, thing),
            "poppler_document_get_page": (thing, thing, number),
            "poppler_page_get_size": (None, thing, C.POINTER(double), C.POINTER(double)),
            "poppler_page_render": (None, thing, thing),
            "poppler_page_find_text": (C.POINTER(Links), thing, text),
        })
        self.cairo = library("libcairo.so.2", {
            "cairo_image_surface_create": (thing, number, number, number),
            "cairo_surface_status": (number, thing),
            "cairo_surface_flush": (None, thing),
            "cairo_surface_destroy": (None, thing),
            "cairo_image_surface_get_data": (thing, thing),
            "cairo_create": (thing, thing),
            "cairo_destroy": (None, thing),
            "cairo_set_source_rgb": (None, thing, double, double, double),
            "cairo_paint": (None, thing),
            "cairo_translate": (None, thing, double, double),
            "cairo_scale": (None, thing, double, double),
        })
        self.glib = library("libgobject-2.0.so.0", {"g_object_unref": (None, thing)})
        self.address, self.document = pathlib.Path(path).as_uri().encode(), None

    def open(self, password=None):
        """Returns how large each page is, or None if a password is missing or wrong."""
        error = C.POINTER(Error)()
        self.document = self.poppler.poppler_document_new_from_file(
            self.address, password.encode() if password else None, C.byref(error))
        if not self.document:
            if error and error.contents.code == self.LOCKED:
                return None
            raise Problem("This document is damaged.")
        count = self.poppler.poppler_document_get_n_pages(self.document)
        if count > MOST_PAGES:
            raise Problem("This document has too many pages.")
        sizes = []
        for number in range(count):
            page = self.page(number)
            sizes.append([round(size, 2) for size in self.size(page)] if page else [595, 842])
            self.drop(page)
        if not sizes:
            raise Problem("This document has no pages.")
        return sizes

    def page(self, number):
        return self.poppler.poppler_document_get_page(self.document, number)

    def drop(self, page):
        if page:
            self.glib.g_object_unref(page)

    def size(self, page):
        width, height = C.c_double(), C.c_double()
        self.poppler.poppler_page_get_size(page, C.byref(width), C.byref(height))
        return max(width.value, 1.0), max(height.value, 1.0)

    def paint(self, number, wide, part=None):
        """A page that is so many pixels wide, or only a part of it: left, top, width and height."""
        page = self.page(number)
        if not page:
            raise Problem("This page is damaged.")
        try:
            width, height = self.size(page)
            scale = wide / width
            left, top, across, down = part or (0, 0, wide, max(1, round(height * scale)))
            if not 0 < across * down <= MOST_PIXELS:
                if part:
                    raise Problem("This is too large.")
                # A very long page is shown less sharply.
                scale *= (MOST_PIXELS / (across * down)) ** 0.5 * 0.99
                across, down = max(1, int(width * scale)), max(1, int(height * scale))
            surface = self.cairo.cairo_image_surface_create(0, across, down)
            try:
                if self.cairo.cairo_surface_status(surface):
                    raise Problem("There is not enough memory for this page.")
                pen = self.cairo.cairo_create(surface)
                self.cairo.cairo_set_source_rgb(pen, 1, 1, 1)
                self.cairo.cairo_paint(pen)
                self.cairo.cairo_translate(pen, -left, -top)
                self.cairo.cairo_scale(pen, scale, scale)
                self.poppler.poppler_page_render(page, pen)
                self.cairo.cairo_destroy(pen)
                self.cairo.cairo_surface_flush(surface)
                return across, down, C.string_at(self.cairo.cairo_image_surface_get_data(surface), across * down * 4)
            finally:
                self.cairo.cairo_surface_destroy(surface)
        finally:
            self.drop(page)

    def find(self, words, count):
        """Where the words are: page, left, top, width and height, as parts of the page."""
        places = []
        for number in range(count):
            page = self.page(number)
            if not page:
                continue
            width, height = self.size(page)
            found = self.poppler.poppler_page_find_text(page, words.encode())
            while found:
                at = found.contents.data.contents
                places.append([number, *(round(part, 5) for part in (
                    at.x1 / width, 1 - at.y2 / height, (at.x2 - at.x1) / width, (at.y2 - at.y1) / height))])
                found = found.contents.next
            self.drop(page)
            if len(places) >= MOST_FOUND:
                break
        return places[:MOST_FOUND]


def inside(path, lines):
    # A page that takes forever ends this program, and Citadel says so.
    signal.signal(signal.SIGALRM, signal.SIG_DFL)
    sizes = None

    def opened(password=None):
        signal.alarm(PATIENCE)
        sizes = document.open(password)
        tell({"event": "pages", "sizes": sizes} if sizes else {"event": "locked", "wrong": password is not None})
        return sizes

    try:
        document = Document(path)
        sizes = opened()
        for line in lines:
            request = json.loads(line)
            signal.alarm(PATIENCE)
            if request["do"] == "open":
                sizes = opened(request["password"])
            elif request["do"] == "page":
                number, part = request["page"], request.get("part")
                about = {"page": number, "part": part, "of": request["width"]}
                try:
                    width, height, pixels = document.paint(number, request["width"], part)
                    tell({"event": "page", **about, "width": width, "height": height}, pixels)
                except Problem as problem:
                    tell({"event": "blank", **about, "message": str(problem)})
            elif request["do"] == "find":
                tell({"event": "found", "words": request["words"],
                      "places": document.find(request["words"], len(sizes or ()))})
            signal.alarm(0)
    except Problem as problem:
        tell({"event": "problem", "message": str(problem)})
    except OSError as error:
        print(f"mobile-os-shell: Citadel: {error}", file=sys.stderr)
        tell({"event": "problem", "message": "Poppler is not installed, which shows such documents."})


if __name__ == "__main__":
    if sys.argv[1] == "--inside":
        inside("/document.pdf", sys.stdin)
    else:
        outside(pathlib.Path(sys.argv[1]).resolve())
