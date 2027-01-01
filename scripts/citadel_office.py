"""Reads and writes the texts and the cells of office documents, for citadel-service.py.

Nothing else in a document changes: its XML is not written anew, only the bytes of what was changed are replaced.
So pictures, styles and everything that this file knows nothing about stay as they were.
"""
import contextlib
import datetime
import difflib
import html
import os
import pathlib
import posixpath
import re
import shutil
import subprocess
import tempfile
import xml.parsers.expat
import zipfile

import citadel_box

WRITER = "/usr/bin/soffice"
PATIENCE = 180
MOST_XML = 96 << 20
MOST_TEXTS = 40_000
MOST_CELLS = 400_000
MOST_ROWS, MOST_COLUMNS = 100_000, 2_000
HALF = ".citadel-"

OFFICE = "urn:oasis:names:tc:opendocument:xmlns:office:1.0"
TEXT = "urn:oasis:names:tc:opendocument:xmlns:text:1.0"
TABLE = "urn:oasis:names:tc:opendocument:xmlns:table:1.0"
# Each of Microsoft's names also exists in a strict form.
WORDS = ("http://schemas.openxmlformats.org/wordprocessingml/2006/main", "http://purl.oclc.org/ooxml/wordprocessingml/main")
SLIDES = ("http://schemas.openxmlformats.org/drawingml/2006/main", "http://purl.oclc.org/ooxml/drawingml/main")
SHEETS = ("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "http://purl.oclc.org/ooxml/spreadsheetml/main")
RELATION = ("http://schemas.openxmlformats.org/officeDocument/2006/relationships}id",
            "http://purl.oclc.org/ooxml/officeDocument/relationships}id")


class Problem(Exception):
    """Something to tell the user."""


class Conflict(Exception):
    """Something that the user decides before the file is written."""


def convert(path, folder, form):
    """Has LibreOffice write a document in another form into a folder, from a closed room."""
    if not os.access(WRITER, os.X_OK):
        raise Problem("LibreOffice is not installed, which turns such documents into pages.")
    inside = f"/in/document{path.suffix.lower()}"
    command = [WRITER, "-env:UserInstallation=file:///tmp/profile", "--headless", "--norestore", "--nolockcheck",
               "--convert-to", form, "--outdir", "/out", inside]
    # LibreOffice reserves more memory than it uses.
    process = subprocess.Popen(citadel_box.box(command, see=[(path, inside)], change=[(folder, "/out")]),
                               preexec_fn=citadel_box.prepare(memory=None, seconds=PATIENCE),
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        process.wait(timeout=PATIENCE)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
        raise Problem("This document takes too long for LibreOffice.") from None
    made = pathlib.Path(folder, f"document.{form}")
    if not made.is_file():
        raise Problem("This document is damaged, has a password, or is of a kind that cannot be shown.")
    return made


def stamp(path):
    about = os.stat(path)
    return f"{about.st_mtime_ns}-{about.st_size}"


def part(archive, name, most=MOST_XML):
    """One file of a document, if it is not absurdly large."""
    info = archive.getinfo(name)
    if info.file_size > most:
        raise Problem("This document is too large to be changed here. It can still be shown as pages.")
    data = archive.read(info)
    declared = re.match(rb"\s*<\?xml[^>]*encoding=[\"']([\w-]+)", data.removeprefix(b"\xef\xbb\xbf"))
    if declared and declared[1].lower() not in (b"utf-8", b"utf8", b"us-ascii"):
        raise Problem("This document is written in a way that Citadel cannot change.")
    return data


@contextlib.contextmanager
def opened(path):
    try:
        with zipfile.ZipFile(path) as archive:
            names = set(archive.namelist())
            if "META-INF/manifest.xml" in names and b"encryption-data" in part(archive, "META-INF/manifest.xml"):
                raise Problem("This document has a password. Citadel cannot open such ones.")
            yield archive
    except zipfile.BadZipFile:
        # Microsoft's documents with a password are no ZIP archives either.
        raise Problem("This document is damaged, or has a password.") from None
    except (xml.parsers.expat.ExpatError, KeyError, IndexError):
        raise Problem("This document is damaged.") from None


TAG = re.compile(rb"""<[^<>"']*(?:"[^"]*"[^<>"']*|'[^']*'[^<>"']*)*>""")


class Element:
    __slots__ = ("name", "start", "opened", "closing", "end", "above", "attributes")

    def __init__(self, name, start, opened, above, attributes):
        self.name, self.start, self.opened, self.above, self.attributes = name, start, opened, above, attributes
        # Where the end tag begins, and where it ends.
        self.closing = self.end = opened


def scan(data, begin, end, letters=None):
    """Goes through XML. Elements know where in the bytes they are."""
    parser = xml.parsers.expat.ParserCreate(namespace_separator="}")
    parser.buffer_text = False
    path = []

    def start(name, attributes):
        at = parser.CurrentByteIndex
        element = Element(name, at, TAG.match(data, at).end(), path[-1] if path else None, attributes)
        path.append(element)
        begin(element)

    def stop(_name):
        element = path.pop()
        if data[element.opened - 2:element.opened - 1] != b"/":
            element.closing = parser.CurrentByteIndex
            element.end = data.index(b">", element.closing) + 1
        end(element)

    parser.StartElementHandler, parser.EndElementHandler = start, stop
    if letters:
        parser.CharacterDataHandler = lambda text: letters(path[-1], parser.CurrentByteIndex, text)
    # Entities of its own could make a small document endless.
    def refuse(*_):
        raise Problem("This document is not a usual one, so Citadel leaves it alone.")
    parser.EntityDeclHandler = refuse
    parser.Parse(data, True)


def split_name(name):
    space, _, local = name.rpartition("}")
    return space, local


def prefix_of(data, element):
    """The letters before the name, with their colon."""
    name = re.match(rb"<([^\s/>]+)", data[element.start:element.opened])[1]
    return name[:name.index(b":") + 1] if b":" in name else b""


# XML cannot hold the other signs below a space.
UNWRITABLE = re.compile("[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]")


def written(text):
    return html.escape(UNWRITABLE.sub("", text), quote=True).encode("utf-8", "replace")


def patched(data, patches):
    """The bytes with some of them replaced: pairs of a place, its end and what comes there."""
    out, at = [], 0
    for start, end, new in sorted(patches, key=lambda patch: (patch[0], patch[1])):
        if start < at:
            raise Problem("These changes do not go together, so nothing was written.")
        out += [data[at:start], new]
        at = end
    return b"".join([*out, data[at:]])


# Texts ------------------------------------------------------------------------------------------------------------

class Piece:
    """Letters that stand together, or one sign such as a tab, and where in the bytes they are."""
    __slots__ = ("text", "start", "end", "holder", "run", "mark")

    def __init__(self, text, start, end, holder=None, run=None, mark=False):
        self.text, self.start, self.end, self.holder, self.run, self.mark = text, start, end, holder, run, mark


class Paragraph:
    def __init__(self, element):
        self.element, self.pieces, self.look, self.tail = element, [], None, None
        # Something that is no text, and goes with the paragraph if that is removed.
        self.precious = False
        self.heading = False

    def text(self):
        return "".join(piece.text for piece in self.pieces)


class Writing:
    """The paragraphs in one file of a document. What differs between the three kinds of documents is here too."""

    # In OpenDocument, letters are a paragraph's own if only these lie between them.
    THROUGH = {f"{TEXT}}}{name}" for name in ("p", "h", "span", "a", "meta", "meta-field")}
    PRECIOUS = {"sectPr", "drawing", "pict", "object", "AlternateContent", "frame", "note", "annotation", "p", "h",
                "oMath", "oMathPara", "footnoteReference", "endnoteReference", "commentReference"}

    def __init__(self, data):
        self.data, self.paragraphs, self.count, self.texts = data, [], {}, {}
        self.fallbacks, stack = 0, []
        runs = []

        def begin(element):
            space, local = split_name(element.name)
            if local in ("Fallback", "moveFrom"):
                self.fallbacks += 1
            if stack and local in self.PRECIOUS:
                stack[-1].precious = True
            if local in ("p", "h") and space in (*WORDS, *SLIDES, TEXT) and (local == "p" or space == TEXT):
                paragraph = Paragraph(element)
                paragraph.heading = local == "h"
                stack.append(paragraph)
                if not self.fallbacks:
                    self.paragraphs.append(paragraph)
            elif not stack:
                return
            elif local == "r" and space in (*WORDS, *SLIDES):
                runs.append(element)
            elif local == "pStyle":
                style = next((value for key, value in element.attributes.items() if key.endswith("}val")), "")
                stack[-1].heading = style.lower().startswith(("heading", "title", "berschrift"))

        def end(element):
            space, local = split_name(element.name)
            if local in ("Fallback", "moveFrom"):
                self.fallbacks -= 1
            if not stack:
                return
            paragraph = stack[-1]
            above = split_name(element.above.name)[1] if element.above else ""
            if element is paragraph.element:
                stack.pop()
                if paragraph.tail is None:
                    paragraph.tail = element.closing
                if not self.fallbacks:
                    self.count[id(element.above)] = self.count.get(id(element.above), 0) + 1
            elif space in (*WORDS, *SLIDES):
                if local == "r":
                    runs.pop()
                elif local == "t" and runs:
                    text = self.texts.pop(id(element), "")
                    paragraph.pieces.append(Piece(text, element.opened, element.closing, element, runs[-1]))
                elif local == "pPr" and element.above is paragraph.element:
                    paragraph.look = element
                elif local == "endParaRPr":
                    paragraph.tail = element.start
                elif above == "r" and local in ("tab", "br", "cr"):
                    paragraph.pieces.append(Piece("\t" if local == "tab" else "\n", element.start, element.end, None, runs[-1], True))
                elif local == "br" and space in SLIDES:
                    paragraph.pieces.append(Piece("\n", element.start, element.end, None, None, True))
            elif space == TEXT and local in ("s", "tab", "line-break") and self.reaches(element.above, paragraph):
                number = int(element.attributes.get(f"{TEXT}}}c", 1)) if local == "s" else 1
                text = {"s": " " * min(number, 1000), "tab": "\t", "line-break": "\n"}[local]
                paragraph.pieces.append(Piece(text, element.start, element.end, None, None, True))

        def letters(element, at, text):
            if not stack:
                return
            space, local = split_name(element.name)
            if local == "t" and space in (*WORDS, *SLIDES):
                self.texts[id(element)] = self.texts.get(id(element), "") + text
            elif space == TEXT and self.reaches(element, stack[-1]):
                pieces = stack[-1].pieces
                # The parser hands them over in small parts.
                last = pieces[-1] if pieces and not pieces[-1].mark and pieces[-1].holder is element else None
                if last is None or b"<" in data[last.start:at]:
                    last = Piece("", at, at, element)
                    pieces.append(last)
                last.text += text

        self.open = TEXT.encode() in data[:20000]
        scan(data, begin, end, letters)
        if self.open:
            self.measure()
        if len(self.paragraphs) > MOST_TEXTS:
            raise Problem("This document is too long to be changed here. It can still be shown as pages.")

    def reaches(self, element, paragraph):
        while element is not None and element is not paragraph.element:
            if element.name not in self.THROUGH:
                return False
            element = element.above
        return element is not None

    def measure(self):
        """In OpenDocument, letters end at the next tag, and any white space between them is one space."""
        for paragraph in self.paragraphs:
            before = " "
            for piece in paragraph.pieces:
                if piece.mark:
                    before = piece.text[-1:]
                    continue
                piece.end = self.data.index(b"<", piece.start)
                text = re.sub(r"[ \t\r\n]+", " ", piece.text)
                if before == " " and text.startswith(" "):
                    text = text[1:]
                piece.text = text
                before = text[-1:] or before

    def texts_of(self):
        return [paragraph.text() for paragraph in self.paragraphs]

    # How letters are written in each kind.

    def inline(self, text, first=False):
        """OpenDocument: letters with signs for tabs, new lines and more than one space."""
        out = []
        for part in re.split(r"(\t|\n|  +|^ | $)", text):
            if part == "\t":
                out.append(b"<text:tab/>")
            elif part == "\n":
                out.append(b"<text:line-break/>")
            elif part and not part.strip(" "):
                out.append(f'<text:s text:c="{len(part)}"/>'.encode())
            else:
                out.append(written(part))
        return b"".join(out)

    def in_run(self, piece_or_run, text):
        """Microsoft's kinds: the same from within the element for letters."""
        run, holder = piece_or_run
        mark = prefix_of(self.data, run)
        opening = b"<" + mark + b"t" + (b' xml:space="preserve">' if self.is_words(run) else b">")
        closing = b"</" + mark + b"t>"
        if self.is_words(run):
            joints = {"\t": b"<" + mark + b"tab/>", "\n": b"<" + mark + b"br/>"}
        else:
            beginning = self.data[run.start:holder.start] if holder else b"<" + mark + b"r>"
            joints = {"\n": b"</" + mark + b"r><" + mark + b"br/>" + beginning}
        out = []
        for part in re.split("([\n\t])" if "\t" in joints else "(\n)", text):
            out.append(closing + joints[part] + opening if part in joints else written(part))
        return opening, b"".join(out), closing

    @staticmethod
    def is_words(element):
        return split_name(element.name)[0] in WORDS

    def fresh(self, text, run, name):
        """Letters where there were none, next to a sign or in an empty paragraph."""
        if self.open:
            return self.inline(text)
        if run is not None:
            return b"".join(self.in_run((run, None), text))
        mark, words = name
        fake = b"<" + mark + b"r>"
        opening = b"<" + mark + b"t" + (b' xml:space="preserve">' if words else b">")
        closing = b"</" + mark + b"t>"
        joint = closing + b"<" + mark + b"br/>" + opening if words else closing + b"</" + mark + b"r><" + mark + b"br/>" + fake + opening
        inner = joint.join(written(line) if not words else (closing + b"<" + mark + b"tab/>" + opening).join(
            written(part) for part in line.split("\t")) for line in text.split("\n"))
        return fake + opening + inner + closing + b"</" + mark + b"r>"

    def change(self, paragraph, new):
        """What has to be replaced so that a paragraph says something else. What stays keeps its look."""
        old, element = paragraph.text(), paragraph.element
        new = new.replace("\r\n", "\n").replace("\r", "\n")
        if new == old:
            return []
        name = (prefix_of(self.data, element), self.is_words(element))
        if not paragraph.pieces:
            return [self.fill(paragraph, self.fresh(new, None, name))]
        ends, at = [], 0
        for piece in paragraph.pieces:
            at += len(piece.text)
            ends.append(at)
        kept = [""] * len(paragraph.pieces)
        beside = {}

        def piece_at(place):
            return next((index for index, end in enumerate(ends) if place < end), None)

        for kind, from_, to, new_from, new_to in differences(old, new):
            if kind == "equal":
                while from_ < to:
                    index = piece_at(from_)
                    end = min(to, ends[index])
                    kept[index] += old[from_:end]
                    from_ = end
                continue
            words = new[new_from:new_to]
            if not words:
                continue
            # The letters join those that they replace, or else those before them, or those after.
            choices = [piece_at(from_)] if kind == "replace" else []
            choices += [piece_at(from_ - 1) if from_ else None, piece_at(from_)]
            index = next((index for index in choices if index is not None and not paragraph.pieces[index].mark), None)
            if index is not None:
                kept[index] += words
            else:
                near, after = (piece_at(from_ - 1), True) if from_ else (piece_at(from_), False)
                if near is None:
                    near, after = len(ends) - 1, True
                beside.setdefault((near, after), []).append(words)
        patches = []
        for index, piece in enumerate(paragraph.pieces):
            before, behind = (self.fresh("".join(beside.get((index, after), ())), piece.run, name)
                              if (index, after) in beside else b"" for after in (False, True))
            if piece.mark:
                own = self.data[piece.start:piece.end] if kept[index] == piece.text else (
                    self.fresh(kept[index], piece.run, name) if kept[index] else b"")
                if before or behind or kept[index] != piece.text:
                    patches.append((piece.start, piece.end, before + own + behind))
            elif kept[index] != piece.text:
                if self.open:
                    patches.append((piece.start, piece.end, self.inline(kept[index])))
                else:
                    _, inner, _ = self.in_run((piece.run, piece.holder), kept[index])
                    opening = self.data[piece.holder.start:piece.holder.opened]
                    if self.is_words(piece.run) and b"xml:space" not in opening:
                        opening = opening.replace(b"/>", b">")[:-1] + b' xml:space="preserve">'
                    if piece.holder.end == piece.holder.opened:
                        opening = opening.replace(b"/>", b">")
                        inner += b"</" + prefix_of(self.data, piece.holder) + b"t>"
                    patches.append((piece.holder.start, piece.holder.closing, opening + inner))
        return patches

    def fill(self, paragraph, inside):
        element = paragraph.element
        if element.end == element.opened:
            opening = self.data[element.start:element.opened]
            name = re.match(rb"<([^\s/>]+)", opening)[1]
            return element.start, element.end, re.sub(rb"\s*/>$", b">", opening) + inside + b"</" + name + b">"
        return paragraph.tail, paragraph.tail, inside

    def another(self, paragraph, text):
        """A new paragraph that looks like this one."""
        element = paragraph.element
        opening = self.data[element.start:element.opened]
        name = re.match(rb"<([^\s/>]+)", opening)[1]
        if self.open:
            look = b"".join(re.findall(rb"\s(?:text:style-name|text:outline-level)=(?:\"[^\"]*\"|'[^']*')", opening))
            made = b"<" + name + look + b">" + self.inline(text) + b"</" + name + b">"
            holder = element.above
            if holder is not None and holder.name == f"{TEXT}}}list-item" and self.count.get(id(holder)) == 1:
                return holder.end, b"<text:list-item>" + made + b"</text:list-item>"
            return element.end, made
        look = b""
        if paragraph.look is not None:
            look = self.data[paragraph.look.start:paragraph.look.end]
            look = b"" if b"sectPr" in look else look
        mark = prefix_of(self.data, element)
        last = next((piece for piece in reversed(paragraph.pieces) if piece.holder is not None), None)
        if last is not None:
            inside = self.data[last.run.start:last.holder.start] + b"".join(
                self.in_run((last.run, last.holder), text)) + b"</" + prefix_of(self.data, last.run) + b"r>"
            # Only the look of the letters, and not a picture or a tab before them.
            between = self.data[last.run.opened:last.holder.start]
            if between and not re.fullmatch(rb"\s*<(?:\w+:)?rPr\b.*</(?:\w+:)?rPr>\s*|\s*<(?:\w+:)?rPr\b[^>]*/>\s*", between, re.S):
                inside = self.fresh(text, None, (mark, self.is_words(element)))
        else:
            inside = self.fresh(text, None, (mark, self.is_words(element)))
        return element.end, b"<" + name + b">" + look + inside + b"</" + name + b">"

    def rewritten(self, lines):
        """`lines` says for every paragraph which one it was, or None for a new one, and what it says now."""
        patches, added, gone = [], {}, set(range(len(self.paragraphs)))
        last = None
        for was, text in lines:
            if was is None:
                added.setdefault(last, []).append(text)
                continue
            gone.discard(was)
            last = was
            patches += self.change(self.paragraphs[was], text)
        for number in gone:
            paragraph = self.paragraphs[number]
            holder = paragraph.element.above
            alone = self.count.get(id(holder), 0) < 2
            if not paragraph.precious and alone and holder is not None and holder.name == f"{TEXT}}}list-item":
                patches.append((holder.start, holder.end, b""))
            elif paragraph.precious or alone:
                # A cell of a table must not be without any paragraph.
                patches += self.change(paragraph, "")
            else:
                self.count[id(holder)] -= 1
                patches.append((paragraph.element.start, paragraph.element.end, b""))
        for number, texts in added.items():
            pattern = self.paragraphs[number or 0]
            made = [self.another(pattern, text) for text in texts]
            place = made[0][0] if number is not None else pattern.element.start
            patches.append((place, place, b"".join(new for _, new in made)))
        return patched(self.data, patches)


def differences(old, new):
    """What is different, word by word."""
    words = [re.findall(r"\w+|\W", text) for text in (old, new)]
    if len(words[0]) * len(words[1]) > 4_000_000:
        start = len(os.path.commonprefix([old, new]))
        end = len(os.path.commonprefix([old[start:][::-1], new[start:][::-1]]))
        yield "equal", 0, start, 0, start
        yield "replace", start, len(old) - end, start, len(new) - end
        yield "equal", len(old) - end, len(old), len(new) - end, len(new)
        return
    places = []
    for side in words:
        at = [0]
        for word in side:
            at.append(at[-1] + len(word))
        places.append(at)
    for kind, a, b, c, d in difflib.SequenceMatcher(None, *words, autojunk=False).get_opcodes():
        yield kind, places[0][a], places[0][b], places[1][c], places[1][d]


def written_parts(archive):
    """The files of a document that have texts, each with what it is called."""
    names = archive.namelist()
    if "content.xml" in names:
        return [("content.xml", "")]
    slides = sorted((int(found[1]), name) for name in names if (found := re.fullmatch(r"ppt/slides/slide(\d+)\.xml", name)))
    if slides:
        return [(name, f"Slide {number}") for number, (_, name) in enumerate(slides, 1)]
    main = next((name for name in names if re.fullmatch(r"word/document\d*\.xml", name)), None)
    if main is None:
        raise Problem("There is no text in this document.")
    return [(main, "")]


def read_texts(path):
    with opened(path) as archive:
        texts, heads, headings = [], {}, []
        for name, title in written_parts(archive):
            writing = Writing(part(archive, name))
            if title:
                heads[len(texts)] = title
            headings += [len(texts) + number for number, paragraph in enumerate(writing.paragraphs) if paragraph.heading]
            texts += writing.texts_of()
    return {"texts": texts, "heads": heads, "headings": headings, "stamp": stamp(path)}


def change_texts(path, lines):
    """Returns the files of the document that are different now."""
    changed = {}
    with opened(path) as archive:
        begin = 0
        lines = [tuple(line) for line in lines]
        for name, _ in written_parts(archive):
            data = part(archive, name)
            writing = Writing(data)
            end = begin + len(writing.paragraphs)
            own, rest = [], []
            # New paragraphs belong to the file of the one before them.
            before = None
            for was, text in lines:
                before = was if was is not None else before
                mine = begin <= before < end if before is not None else begin == 0
                (own if mine else rest).append((None if was is None else was - begin if mine else was, text))
            lines = rest
            new = writing.rewritten(own) if writing.paragraphs else data
            if new != data:
                changed[name] = new
            begin = end
    return changed


# Cells ------------------------------------------------------------------------------------------------------------

def column_name(column):
    name = ""
    column += 1
    while column:
        column, rest = divmod(column - 1, 26)
        name = chr(65 + rest) + name
    return name


def place_of(reference):
    found = re.fullmatch(r"\$?([A-Z]{1,3})\$?(\d{1,7})", reference)
    if not found:
        raise KeyError(reference)
    column = 0
    for letter in found[1]:
        column = column * 26 + ord(letter) - 64
    return int(found[2]) - 1, column - 1


# A number with zeros before it, such as a postal code, is a text.
NUMBER = re.compile(r"[+-]?(?:0|[1-9]\d{0,2}(?:,\d{3})+|[1-9]\d*)?(?:\.\d+)?(?:[eE][+-]?\d+)?")


def number_in(text):
    text = text.strip()
    if any(letter.isdigit() for letter in text) and NUMBER.fullmatch(text):
        return float(text.replace(",", ""))
    return None


def plain_number(value):
    value = float(value)
    return str(int(value)) if value.is_integer() and abs(value) < 1e15 else f"{value:.15g}"


def moment_in(text):
    """A day, a time or both, or None."""
    text = text.strip().replace("T", " ")
    for form in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%d", "%m/%d/%Y", "%H:%M:%S", "%H:%M"):
        with contextlib.suppress(ValueError):
            moment = datetime.datetime.strptime(text, form)
            return moment, "%Y" in form, "%H" in form
    return None


class Sheet:
    """What one sheet says. `shown` and `raw` have a text for each place; `raw` only where it is another one."""

    def __init__(self, name):
        self.name, self.shown, self.raw = name, {}, {}

    def put(self, row, column, shown, raw=None):
        if row >= MOST_ROWS or column >= MOST_COLUMNS or len(self.shown) >= MOST_CELLS:
            raise Problem("This table is too large to be changed here. It can still be shown as pages.")
        if shown or raw:
            self.shown[row, column] = shown
        if raw is not None and raw != shown:
            self.raw[row, column] = raw

    def told(self):
        rows = []
        for (row, column), text in sorted(self.shown.items()):
            while len(rows) <= row:
                rows.append([])
            rows[row] += [""] * (column - len(rows[row])) + [text]
        return {"name": self.name, "rows": rows, "raw": {f"{row},{column}": text for (row, column), text in self.raw.items()}}


class Cell:
    __slots__ = ("element", "column", "repeat", "formula", "value", "letters", "kind")

    def __init__(self, element, column, repeat=1):
        self.element, self.column, self.repeat = element, column, repeat
        self.formula = self.value = None
        self.letters, self.kind = [], ""


class Line:
    __slots__ = ("element", "row", "repeat", "cells")

    def __init__(self, element, row, repeat=1):
        self.element, self.row, self.repeat, self.cells = element, row, repeat, []


class Workbook:
    """Microsoft's tables: each sheet has a file of its own."""

    BUILT_IN = {**dict.fromkeys((14, 15, 16, 17, *range(27, 32), *range(34, 37), *range(50, 59)), "day"),
                **dict.fromkeys((18, 19, 20, 21, 32, 33, 45, 46, 47), "time"), 22: "both", 9: "percent", 10: "percent",
                49: "text"}

    def __init__(self, archive):
        self.archive = archive
        self.names = set(archive.namelist())
        main = "xl/workbook.xml"
        if main not in self.names:
            raise Problem("There is no table in this document.")
        self.main, self.links = main, self.relations(main)
        self.sheets, self.late = [], False

        def begin(element):
            space, local = split_name(element.name)
            if space in SHEETS and local == "sheet":
                target = next((self.links.get(element.attributes.get(name)) for name in RELATION if name in element.attributes), None)
                if target in self.names and "/worksheets/" in target:
                    self.sheets.append((element.attributes.get("name", "Sheet"), target))
            elif local == "workbookPr":
                self.late = element.attributes.get("date1904") in ("1", "true")
        scan(part(archive, main), begin, lambda _: None)
        self.strings, self.styles = self.shared_strings(), self.looks()

    def relations(self, name):
        folder, file = posixpath.split(name)
        links = f"{folder}/_rels/{file}.rels"
        found = {}

        def begin(element):
            if split_name(element.name)[1] == "Relationship" and element.attributes.get("TargetMode") != "External":
                target = element.attributes.get("Target", "")
                target = target[1:] if target.startswith("/") else posixpath.normpath(posixpath.join(folder, target))
                found[element.attributes.get("Id")] = target
        if links in self.names:
            scan(part(self.archive, links), begin, lambda _: None)
        return found

    def shared_strings(self):
        name = next((target for target in self.links.values() if target.lower().endswith("sharedstrings.xml")), None)
        strings = []
        if name not in self.names:
            return strings

        def begin(element):
            if split_name(element.name)[1] == "si":
                strings.append([])

        def letters(element, _, text):
            # How a word is spoken stands next to it in some languages.
            if split_name(element.name)[1] == "t" and split_name(element.above.name)[1] != "rPh":
                strings[-1].append(text)
        scan(part(self.archive, name), begin, lambda _: None, letters)
        return ["".join(parts) for parts in strings]

    def looks(self):
        """What the numbers in cells mean, for each style: a day, a time, a part of a hundred."""
        name = next((target for target in self.links.values() if target.lower().endswith("styles.xml")), None)
        own, looks = {}, []
        if name not in self.names:
            return looks

        def begin(element):
            local = split_name(element.name)[1]
            if local == "numFmt":
                code = re.sub(r'"[^"]*"|\\.|\[[^\]]*\]', "", element.attributes.get("formatCode", "")).lower().split(";")[0]
                day, time = bool(re.search("[yd]", code)), "h" in code or "s" in code
                own[element.attributes.get("numFmtId")] = (
                    "percent" if "%" in code else "both" if day and time else "day" if day or "m" in code and not time
                    else "time" if time and "general" not in code else "text" if code == "@" else "")
            elif local == "xf" and split_name(element.above.name)[1] == "cellXfs":
                number = element.attributes.get("numFmtId", "0")
                looks.append(own.get(number, self.BUILT_IN.get(int(number), "")))
        scan(part(self.archive, name), begin, lambda _: None)
        return looks

    def look(self, element):
        number = int(element.attributes.get("s", 0)) if element is not None else 0
        return self.styles[number] if number < len(self.styles) else ""

    def lines(self, data):
        lines, top = [], {}

        def begin(element):
            local = split_name(element.name)[1]
            if local == "sheetData":
                top["table"] = element
            elif local == "row" and "table" in top and top["table"].closing == top["table"].opened:
                row = int(element.attributes["r"]) - 1 if "r" in element.attributes else lines[-1].row + 1 if lines else 0
                lines.append(Line(element, row))
            elif local == "c" and lines:
                cells = lines[-1].cells
                column = place_of(element.attributes["r"])[1] if "r" in element.attributes else cells[-1].column + 1 if cells else 0
                cells.append(Cell(element, column))
                cells[-1].kind = element.attributes.get("t", "n")
            elif local == "f" and lines and lines[-1].cells:
                lines[-1].cells[-1].formula = [element, ""]

        def letters(element, _, text):
            local = split_name(element.name)[1]
            if not lines or not lines[-1].cells:
                return
            cell = lines[-1].cells[-1]
            if local == "v" and element.above is cell.element:
                cell.value = (cell.value or "") + text
            elif local == "f" and element.above is cell.element:
                cell.formula[1] += text
            elif local == "t" and split_name(element.above.name)[1] in ("is", "r"):
                cell.letters.append(text)
        scan(data, begin, lambda _: None, letters)
        if "table" not in top:
            raise Problem("There is no table in this document.")
        return top["table"], lines

    def shown(self, cell):
        """What a cell shows."""
        value = cell.value
        if cell.kind == "inlineStr":
            return "".join(cell.letters)
        if value is None:
            return ""
        if cell.kind == "s":
            return self.strings[int(value)]
        if cell.kind == "b":
            return "TRUE" if value == "1" else "FALSE"
        if cell.kind != "n":
            return value
        look = self.look(cell.element)
        with contextlib.suppress(ValueError, OverflowError):
            if look == "percent":
                return plain_number(round(float(value) * 100, 10)) + "%"
            if look in ("day", "time", "both"):
                moment = datetime.datetime(1904, 1, 1) if self.late else datetime.datetime(1899, 12, 30)
                moment += datetime.timedelta(seconds=round(float(value) * 86400))
                time = "%H:%M:%S" if moment.second else "%H:%M"
                return moment.strftime({"day": "%Y-%m-%d", "time": time, "both": "%Y-%m-%d " + time}[look])
            return plain_number(value)
        return value

    def read(self):
        sheets = []
        for name, file in self.sheets:
            sheet = Sheet(name)
            for line in self.lines(part(self.archive, file))[1]:
                for cell in line.cells:
                    raw = None
                    if cell.formula is not None:
                        raw = "=" + cell.formula[1] if cell.formula[1] else "=…"
                    sheet.put(line.row, cell.column, self.shown(cell), raw)
            sheets.append(sheet)
        return sheets

    def cell(self, mark, row, column, text, old):
        """The bytes of a cell that says something else."""
        about = {"r": f"{column_name(column)}{row + 1}"}
        look = ""
        if old is not None:
            about.update({name: old.attributes[name] for name in ("s", "ph") if name in old.attributes})
            look = self.look(old)
        number, moment, inside = number_in(text), moment_in(text), b""
        if look == "percent" and text.strip().endswith("%") and number_in(text.strip()[:-1]) is not None:
            number = float(f"{number_in(text.strip()[:-1]) / 100:.15g}")
        if look in ("day", "time", "both") and moment:
            at, day, _ = moment
            start = (datetime.datetime(1904, 1, 1) if self.late else datetime.datetime(1899, 12, 30)) if day else at.replace(hour=0, minute=0, second=0)
            number = (at - start).total_seconds() / 86400
        if text.startswith("=") and len(text) > 1:
            inside = b"<" + mark + b"f>" + written(text[1:]) + b"</" + mark + b"f>"
        elif text in ("TRUE", "FALSE"):
            about["t"] = "b"
            inside = b"<" + mark + b"v>" + (b"1" if text == "TRUE" else b"0") + b"</" + mark + b"v>"
        elif number is not None and look != "text":
            inside = b"<" + mark + b"v>" + plain_number(number).encode() + b"</" + mark + b"v>"
        elif text:
            about["t"] = "inlineStr"
            inside = b"<" + mark + b"is><" + mark + b't xml:space="preserve">' + written(text.removeprefix("'")) + b"</" + mark + b"t></" + mark + b"is>"
        opening = b"<" + mark + b"c" + b"".join(f' {name}="{html.escape(value)}"'.encode() for name, value in about.items())
        return opening + (b">" + inside + b"</" + mark + b"c>" if inside else b"/>")

    def write(self, edits):
        changed = {}
        for number, (_, file) in enumerate(self.sheets):
            own = {(row, column): text for sheet, row, column, text in edits if sheet == number}
            if not own:
                continue
            data = part(self.archive, file)
            table, lines = self.lines(data)
            mark, patches = prefix_of(data, table), []
            rows = {line.row: line for line in lines}
            new = {}
            for (row, column), text in sorted(own.items()):
                line = rows.get(row)
                if line is None:
                    new.setdefault(row, []).append(self.cell(mark, row, column, text, None))
                    continue
                cell = next((cell for cell in line.cells if cell.column == column), None)
                if cell is not None:
                    formula = cell.formula and cell.formula[0].attributes
                    if formula and "ref" in formula:
                        raise Problem(f"The formula in {column_name(column)}{row + 1} also counts for other cells, so it cannot be changed here.")
                    patches.append((cell.element.start, cell.element.end, self.cell(mark, row, column, text, cell.element)))
                    continue
                if any("r" not in cell.element.attributes for cell in line.cells):
                    raise Problem("Nothing can be added to this table here.")
                made = self.cell(mark, row, column, text, None)
                after = next((cell.element.start for cell in line.cells if cell.column > column), None)
                if line.element.end == line.element.opened:
                    opening = data[line.element.start:line.element.opened].rstrip(b"/> ")
                    # Two new cells of one empty row belong into the same one.
                    last = patches[-1] if patches and patches[-1][0] == line.element.start else None
                    if last:
                        patches[-1] = (last[0], last[1], last[2].removesuffix(b"</" + mark + b"row>") + made + b"</" + mark + b"row>")
                    else:
                        patches.append((line.element.start, line.element.end, opening + b">" + made + b"</" + mark + b"row>"))
                else:
                    place = line.element.closing if after is None else after
                    patches.append((place, place, made))
            added = {}
            for row, cells in new.items():
                made = b"<" + mark + f'row r="{row + 1}">'.encode() + b"".join(cells) + b"</" + mark + b"row>"
                after = next((line.element.start for line in lines if line.row > row), table.closing)
                added.setdefault(after, []).append(made)
            if table.end == table.opened and added:
                name = mark + b"sheetData"
                patches.append((table.start, table.end, b"<" + name + b">" + b"".join(*added.values()) + b"</" + name + b">"))
            else:
                patches += [(place, place, b"".join(made)) for place, made in added.items()]
            changed[file] = patched(data, patches)
        # The order in which formulas were counted is another one now. It is only kept to be quick.
        for name in [target for target in self.links.values() if target.lower().endswith("calcchain.xml")]:
            links = "xl/_rels/workbook.xml.rels"
            base = posixpath.basename(name).encode()
            changed[name] = None
            changed[links] = re.sub(rb"<(?:\w+:)?Relationship\b[^>]*" + re.escape(base) + rb"[^>]*/>", b"", part(self.archive, links))
            types = "[Content_Types].xml"
            changed[types] = re.sub(rb"<(?:\w+:)?Override\b[^>]*" + re.escape(base) + rb"[^>]*/>", b"", part(self.archive, types))
        return changed

    def formulas(self):
        return any(cell.formula is not None for _, file in self.sheets
                   for line in self.lines(part(self.archive, file))[1] for cell in line.cells)

    def with_results(self, other=None):
        """Gives the formulas the results that they have in another copy of the document, or none."""
        changed = {}
        for (_, file), theirs in zip(self.sheets, other.sheets if other else [None] * len(self.sheets)):
            data, results = part(self.archive, file), {}
            for line in other.lines(part(other.archive, theirs[1]))[1] if other else ():
                results.update({(line.row, cell.column): cell for cell in line.cells})
            patches = []
            for line in self.lines(data)[1]:
                for cell in line.cells:
                    if cell.formula is None:
                        continue
                    result, element = results.get((line.row, cell.column)), cell.element
                    about = {name: value for name, value in element.attributes.items() if name != "t" and "}" not in name}
                    mark, value = prefix_of(data, element), b""
                    if result is not None and result.value is not None:
                        kind, text = result.kind, result.value
                        if kind in ("s", "inlineStr"):
                            kind, text = "str", other.shown(result)
                        if kind != "n":
                            about["t"] = kind
                        value = b"<" + mark + b"v>" + written(text) + b"</" + mark + b"v>"
                    formula = cell.formula[0]
                    patches.append((element.start, element.end, b"<" + mark + b"c" + b"".join(
                        f' {name}="{html.escape(text)}"'.encode() for name, text in about.items()) + b">"
                        + data[formula.start:formula.end] + value + b"</" + mark + b"c>"))
            if patches:
                changed[file] = patched(data, patches)
        return changed


REFERENCE = re.compile(r"""("[^"]*")|(?<![\w.$\[])((?:\$?[^\W\d]\w*\.)?\$?[A-Z]{1,3}\$?\d+)(?::(\$?[A-Z]{1,3}\$?\d+))?(?![\w(])|(,)""")


class OpenTable:
    """OpenDocument's tables. Rows and cells that are alike are written only once, with their number."""

    def __init__(self, archive):
        self.data = part(archive, "content.xml")
        self.sheets, lines, cells = [], [], []
        depth = []

        def begin(element):
            space, local = split_name(element.name)
            about = element.attributes
            if space != TABLE:
                if cells and cells[-1] and local in ("p", "h") and space == TEXT and split_name(element.above.name)[1] in ("table-cell", "covered-table-cell"):
                    cells[-1].letters.append("")
                elif cells and cells[-1] and cells[-1].letters and space == TEXT and local == "s":
                    cells[-1].letters[-1] += " " * int(about.get(f"{TEXT}}}c", 1))
                return
            if local == "table":
                depth.append(element)
                if len(depth) == 1:
                    lines.clear()
                    self.sheets.append([about.get(f"{TABLE}}}name", "Sheet"), element, []])
            elif len(depth) != 1:
                return
            elif local == "table-row":
                rows = self.sheets[-1][2]
                row = rows[-1].row + rows[-1].repeat if rows else 0
                rows.append(Line(element, row, int(about.get(f"{TABLE}}}number-rows-repeated", 1))))
            elif local in ("table-cell", "covered-table-cell") and self.sheets[-1][2]:
                own = self.sheets[-1][2][-1].cells
                column = own[-1].column + own[-1].repeat if own else 0
                cell = Cell(element, column, int(about.get(f"{TABLE}}}number-columns-repeated", 1)))
                cell.kind = about.get(f"{OFFICE}}}value-type", "")
                cell.formula = about.get(f"{TABLE}}}formula")
                own.append(cell)
                cells.append(cell)

        def end(element):
            if element.name == f"{TABLE}}}table":
                depth.pop()
            elif cells and element is cells[-1].element:
                cells.clear()

        def letters(element, _, text):
            if not cells or not cells[-1].letters or len(depth) != 1:
                return
            above = element
            while above is not None and above is not cells[-1].element:
                if split_name(above.name)[1] == "annotation":
                    return
                above = above.above
            cells[-1].letters[-1] += text

        scan(self.data, begin, end, letters)
        if not self.sheets:
            raise Problem("There is no table in this document.")

    @staticmethod
    def readable(formula):
        formula = re.sub(r"^\w+:", "", formula)
        parts = re.split(r'("[^"]*")', formula)
        for number in range(0, len(parts), 2):
            parts[number] = re.sub(r"\[([^\]]*)\]", lambda found: re.sub(r"(^|:)\.", r"\1", found[1]), parts[number]).replace(";", ",")
        return "".join(parts)

    @staticmethod
    def formula(text):
        def change(found):
            if found[1]:
                return found[1]
            if found[4]:
                return ";"
            first = found[2] if "." in found[2] else "." + found[2]
            return f"[{first}:.{found[3]}]" if found[3] else f"[{first}]"
        return "of:" + REFERENCE.sub(change, text)

    def raw(self, cell):
        about = cell.element.attributes
        if cell.formula:
            return self.readable(cell.formula)
        if cell.kind in ("float", "currency"):
            return plain_number(about[f"{OFFICE}}}value"])
        if cell.kind == "percentage":
            return plain_number(round(float(about[f"{OFFICE}}}value"]) * 100, 10)) + "%"
        if cell.kind == "date":
            return about[f"{OFFICE}}}date-value"].replace("T", " ")
        return None

    def read(self):
        sheets = []
        for name, _, lines in self.sheets:
            sheet = Sheet(name)
            for line in lines:
                filled = [cell for cell in line.cells if cell.letters or cell.formula or cell.kind]
                # A whole sheet of empty rows is one row with a large number.
                for row in range(line.row, line.row + (line.repeat if filled else 0)):
                    for cell in filled:
                        for column in range(cell.column, cell.column + cell.repeat):
                            sheet.put(row, column, "\n".join(cell.letters), self.raw(cell))
            sheets.append(sheet)
        return sheets

    def opening(self, element, repeat, name="table:number-columns-repeated"):
        """The start tag with another number."""
        tag = re.sub(rb"\s" + name.encode() + rb"=(?:\"[^\"]*\"|'[^']*')", b"", self.data[element.start:element.opened])
        if repeat > 1:
            tag = re.sub(rb"(\s*/?>)$", lambda end: f' {name}="{repeat}"'.encode() + end[1], tag)
        return tag

    def again(self, element, repeat, name="table:number-columns-repeated"):
        """An element as it is, but so many times."""
        return self.opening(element, repeat, name) + self.data[element.opened:element.end] if repeat > 0 else b""

    def cell(self, text, old):
        tag, about = b"", old.attributes if old is not None else {}
        if old is not None:
            tag = b"".join(re.findall(rb"\s(?:table:style-name|table:content-validation-name|table:number-(?:columns|rows)-spanned)=(?:\"[^\"]*\"|'[^']*')",
                                      self.data[old.start:old.opened]))
        kind, lines, number = about.get(f"{OFFICE}}}value-type"), text.split("\n"), number_in(text)
        moment = moment_in(text) if kind in ("date", None) else None
        if not text:
            return b"<table:table-cell" + tag + b"/>"
        if text.startswith("=") and len(text) > 1:
            return b"<table:table-cell" + tag + b' table:formula="' + written(self.formula(text)) + b'"/>'
        if kind == "percentage" and text.strip().endswith("%") and number_in(text.strip()[:-1]) is not None:
            value = f"{number_in(text.strip()[:-1]) / 100:.15g}"
            told = f' office:value-type="percentage" office:value="{value}"'
        elif number is not None:
            currency = about.get(f"{OFFICE}}}currency")
            told = f' office:value-type="{"currency" if currency else "float"}" office:value="{plain_number(number)}"'
            told += f' office:currency="{html.escape(currency)}"' if currency else ""
        elif kind == "date" and moment and moment[1]:
            told = f' office:value-type="date" office:date-value="{moment[0].isoformat() if moment[2] else moment[0].date().isoformat()}"'
        else:
            told, lines = ' office:value-type="string"', text.removeprefix("'").split("\n")
        return b"<table:table-cell" + tag + told.encode() + b">" + b"".join(
            b"<text:p>" + written(line) + b"</text:p>" for line in lines) + b"</table:table-cell>"

    def row(self, line, edits):
        """The inside of a row with some cells changed."""
        out, edits = [], dict(edits)
        last = line.element.opened
        for cell in line.cells:
            here = sorted(column for column in edits if cell.column <= column < cell.column + cell.repeat)
            out.append(self.data[last:cell.element.start])
            last = cell.element.end
            if not here:
                out.append(self.data[cell.element.start:cell.element.end])
                continue
            if cell.element.name.endswith("}covered-table-cell"):
                raise Problem("This cell lies under a wider one, so nothing can be written there.")
            at = cell.column
            for column in here:
                out += [self.again(cell.element, column - at), self.cell(edits.pop(column), cell.element)]
                at = column + 1
            out.append(self.again(cell.element, cell.column + cell.repeat - at))
        at = line.cells[-1].column + line.cells[-1].repeat if line.cells else 0
        if line.element.end != line.element.opened:
            out.append(self.data[last:line.element.closing])
        out += self.cells_from(at, edits)
        return b"".join(out)

    def cells_from(self, at, edits):
        for column in sorted(edits):
            if column > at:
                yield f'<table:table-cell table:number-columns-repeated="{column - at}"/>'.encode()
            yield self.cell(edits[column], None)
            at = column + 1

    def write(self, edits):
        patches, repeated = [], "table:number-rows-repeated"
        for number, (_, table, lines) in enumerate(self.sheets):
            own = {}
            for sheet, row, column, text in edits:
                if sheet == number:
                    own.setdefault(row, {})[column] = text
            for line in lines:
                here = sorted(row for row in own if line.row <= row < line.row + line.repeat)
                if not here:
                    continue
                out, at = [], line.row
                for row in here:
                    opening = re.sub(rb"\s*/>$", b">", self.opening(line.element, 1, repeated))
                    out += [self.again(line.element, row - at, repeated), opening + self.row(line, own.pop(row)) + b"</table:table-row>"]
                    at = row + 1
                out.append(self.again(line.element, line.row + line.repeat - at, repeated))
                patches.append((line.element.start, line.element.end, b"".join(out)))
            if own:
                at, out = lines[-1].row + lines[-1].repeat if lines else 0, []
                for row in sorted(own):
                    if row > at:
                        out.append(f'<table:table-row {repeated}="{row - at}"><table:table-cell/></table:table-row>'.encode())
                    out.append(b"<table:table-row>" + b"".join(self.cells_from(0, own[row])) + b"</table:table-row>")
                    at = row + 1
                place = lines[-1].element.end if lines else table.closing
                # It may have been replaced just now.
                same = next((index for index, patch in enumerate(patches) if patch[1] == place and patch[0] < place), None)
                if same is not None:
                    patches[same] = (*patches[same][:2], patches[same][2] + b"".join(out))
                else:
                    patches.append((place, place, b"".join(out)))
        return {"content.xml": patched(self.data, patches)}

    def formulas(self):
        return any(cell.formula for _, _, lines in self.sheets for line in lines for cell in line.cells)

    def with_results(self, other=None):
        patches = []
        for (_, _, mine), theirs in zip(self.sheets, other.sheets if other else [None] * len(self.sheets)):
            results = {(line.row, cell.column): cell for line in theirs[2] for cell in line.cells if cell.formula} if other else {}
            for line in mine:
                for cell in line.cells:
                    if not cell.formula or line.repeat > 1 or cell.repeat > 1:
                        continue
                    result = results.get((line.row, cell.column))
                    told = b"" if result is None else b"".join(re.findall(rb"\soffice:(?:value-type|value|date-value|time-value|boolean-value|string-value|currency)=\"[^\"]*\"",
                                               other.data[result.element.start:result.element.opened]))
                    tag = re.sub(rb"\s(?:office|calcext):[\w-]+=(?:\"[^\"]*\"|'[^']*')", b"", self.data[cell.element.start:cell.element.opened])
                    tag = re.sub(rb"\s*/?>$", b"", tag)
                    shown = b"".join(b"<text:p>" + written(text) + b"</text:p>" for text in (result.letters if result else ()))
                    # Notes and drawings in the cell stay.
                    inside = re.sub(rb"<text:p\b[^>]*(?:/>|>.*?</text:p>)", b"", self.data[cell.element.opened:cell.element.closing], flags=re.S) \
                        if cell.element.end != cell.element.opened and b"<office:annotation" not in self.data[cell.element.opened:cell.element.closing] else b""
                    patches.append((cell.element.start, cell.element.end, tag + told + b">" + shown + inside + b"</table:table-cell>"))
        return {"content.xml": patched(self.data, patches)} if patches else {}


def table_in(archive):
    return OpenTable(archive) if "content.xml" in archive.namelist() else Workbook(archive)


def read_cells(path):
    with opened(path) as archive:
        return {"sheets": [sheet.told() for sheet in table_in(archive).read()], "stamp": stamp(path)}


def change_cells(path, edits):
    with opened(path) as archive:
        return table_in(archive).write([tuple(edit) for edit in edits])


def count_anew(path):
    """Has LibreOffice count what the formulas give now, and writes the results into the document."""
    with opened(path) as archive:
        table = table_in(archive)
        if not table.formulas():
            return
        # Without results LibreOffice has to count, and if it cannot, no wrong ones are left.
        emptied = table.with_results()
    replace(path, emptied, path)
    with tempfile.TemporaryDirectory(prefix="citadel-count-") as folder:
        made = convert(path, pathlib.Path(folder), path.suffix.lower()[1:])
        with opened(path) as archive, opened(made) as counted:
            changed = table_in(archive).with_results(table_in(counted))
    replace(path, changed, path)


# Files ------------------------------------------------------------------------------------------------------------

def replace(path, changed, target):
    """Writes the document anew with some of its files changed, or left out where they are None."""
    half = target.with_name(f"{HALF}{os.getpid()}.{target.name}")
    try:
        with zipfile.ZipFile(path) as old, open(half, "xb") as file:
            with zipfile.ZipFile(file, "w") as new:
                new.comment = old.comment
                for info in old.infolist():
                    if info.filename in changed and changed[info.filename] is None:
                        continue
                    copy = zipfile.ZipInfo(info.filename, info.date_time)
                    copy.compress_type, copy.external_attr, copy.create_system = info.compress_type, info.external_attr, info.create_system
                    with new.open(copy, "w", force_zip64=info.file_size > 1 << 31) as place:
                        if info.filename in changed:
                            place.write(changed[info.filename])
                        else:
                            with old.open(info) as source:
                                shutil.copyfileobj(source, place, 1 << 20)
            file.flush()
            os.fsync(file.fileno())
        # A new file has the rights that new files have.
        with contextlib.suppress(FileNotFoundError):
            os.chmod(half, os.stat(target if target.exists() else path).st_mode & 0o777)
        os.replace(half, target)
    except BaseException:
        half.unlink(missing_ok=True)
        raise


def save(path, target, known, sure, changed, counts):
    """`known` is what the file was like when it was read. `target` is the file itself, or a copy that gets made."""
    path = path.resolve(strict=True)
    if not sure:
        if stamp(path) != known:
            raise Conflict("Something else has changed this file since it was opened.")
        with zipfile.ZipFile(path) as archive:
            if target == path and any(name.startswith("_xmlsignatures/") or name == "META-INF/documentsignatures.xml"
                                      for name in archive.namelist()):
                raise Conflict("This document is signed. The signature will not fit any more.")
    with tempfile.TemporaryDirectory(prefix="citadel-save-") as folder:
        # Everything is done to another copy first.
        work = pathlib.Path(folder, f"document{path.suffix.lower()}")
        replace(path, changed(), work)
        if counts:
            with contextlib.suppress(Problem, subprocess.SubprocessError, OSError):
                count_anew(work)
        replace_with(work, target, path)


def replace_with(work, target, like):
    half = target.with_name(f"{HALF}{os.getpid()}.{target.name}")
    try:
        with open(work, "rb") as source, open(half, "xb") as file:
            shutil.copyfileobj(source, file, 1 << 20)
            file.flush()
            os.fsync(file.fileno())
        os.chmod(half, os.stat(like).st_mode & 0o777)
        os.replace(half, target)
    except BaseException:
        half.unlink(missing_ok=True)
        raise
