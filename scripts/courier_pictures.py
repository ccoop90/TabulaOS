"""The pictures of an email, for courier-service.py: fetches them, and turns them into plain points.

Nothing is fetched until the user has asked for it, as it tells the sender that the email was opened. A picture is
fetched over https only, without cookies, and never from this phone or the network at home. Whatever comes is read
in the closed room of citadel_box.py, since it may be made to harm the program that reads it.
"""
import concurrent.futures
import http.client
import ipaddress
import json
import os
import socket
import ssl
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

MOST = 60  # pictures in one email
MAX_BYTES = 8 * 1024 * 1024  # of one picture
SECONDS = 10  # for one answer
ALTOGETHER = 40  # seconds for all of them
AGENT = "Mozilla/5.0 (Linux; Mobile) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile Safari/605.1.15"
WIDEST, TALLEST = 1080, 6000
# Four bytes each, in the shell's memory.
MOST_POINTS = 16_000_000
# Smaller ones only count who has opened the email.
SMALLEST = 3


def is_public(address):
    try:
        return ipaddress.ip_address(address.partition("%")[0]).is_global
    except ValueError:
        return False


def connect(address, timeout=SECONDS, source_address=None):
    """Connects to a server out there, and not to one at home that an email has no business with."""
    problem = OSError("There is no such server.")
    for family, kind, protocol, _, place in socket.getaddrinfo(*address, type=socket.SOCK_STREAM):
        if not is_public(place[0]):
            continue
        link = socket.socket(family, kind, protocol)
        try:
            link.settimeout(timeout)
            link.connect(place)
            return link
        except OSError as error:
            link.close()
            problem = error
    raise problem


class Line(http.client.HTTPSConnection):
    def __init__(self, *arguments, **options):
        super().__init__(*arguments, **options)
        self._create_connection = connect


class Secure(urllib.request.HTTPSHandler):
    def https_open(self, request):
        return self.do_open(Line, request, context=ssl.create_default_context())


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, answer, code, message, headers, address):
        return super().redirect_request(request, answer, code, message, headers, secure(address))


def secure(address):
    """The address with https, or an error if there can be none."""
    parts = urllib.parse.urlsplit(address.strip())
    if parts.scheme not in ("http", "https") or not parts.hostname or parts.username or parts.port not in (None, 80, 443):
        raise urllib.error.URLError("not fetched")
    path = urllib.parse.quote(parts.path, safe="/%:@!$&'()*+,;=~-._")
    query = urllib.parse.quote(parts.query, safe="/%:@!$&'()*+,;=~-._?")
    return urllib.parse.urlunsplit(("https", parts.hostname.encode("idna").decode(), path or "/", query, ""))


def fetch_one(address):
    opener = urllib.request.OpenerDirector()
    for handler in (Secure(), Redirect(), urllib.request.HTTPErrorProcessor(), urllib.request.HTTPDefaultErrorHandler()):
        opener.add_handler(handler)
    request = urllib.request.Request(secure(address), headers={"User-Agent": AGENT, "Accept": "image/*"})
    begun = time.monotonic()
    with opener.open(request, timeout=SECONDS) as answer:
        data = bytearray()
        while part := answer.read(65536):
            data += part
            if len(data) > MAX_BYTES or time.monotonic() - begun > ALTOGETHER:
                raise OSError("too large")
    return bytes(data)


def fetch(addresses):
    """What is at each address, or None."""
    found = {}
    pool = concurrent.futures.ThreadPoolExecutor(8)
    jobs = {pool.submit(fetch_one, address): address for address in dict.fromkeys(addresses)}
    try:
        for job in concurrent.futures.as_completed(jobs, timeout=ALTOGETHER):
            try:
                found[jobs[job]] = job.result()
            except (OSError, ValueError, http.client.HTTPException):
                pass  # The email says so much without it.
    except concurrent.futures.TimeoutError:
        pass
    pool.shutdown(wait=False, cancel_futures=True)
    return found


def points(pictures):
    """Reads pictures in the closed room.

    Returns width and height of each, False for one that shows nothing, and None for one that cannot be read. After
    that come the points of all in a row."""
    import citadel_box
    sizes = json.dumps([len(data or b"") for data in pictures]).encode() + b"\n"
    line = citadel_box.box(citadel_box.script(Path(__file__).name, "--inside"), name="courier")
    done = subprocess.run(line, preexec_fn=citadel_box.prepare(seconds=60), input=sizes + b"".join(data or b"" for data in pictures),
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=60)
    head, _, data = done.stdout.partition(b"\n")
    found = json.loads(head or b"[]")
    if len(found) != len(pictures) or sum(one["width"] * one["height"] * 4 for one in found if one) != len(data):
        raise ValueError("The pictures cannot be read.")
    return found, data


def read(data, room):
    """One picture, no wider than the screen, as blue, green, red and nothing."""
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    natural = []

    def sized(loader, width, height):
        natural[:] = width, height
        scale = min(1, WIDEST / max(width, 1), TALLEST / max(height, 1), (room / max(width * height, 1)) ** 0.5)
        loader.set_size(max(1, int(width * scale)), max(1, int(height * scale)))

    loader = GdkPixbuf.PixbufLoader()
    loader.connect("size-prepared", sized)
    try:
        loader.write(data)
    finally:
        loader.close()
    picture = loader.get_pixbuf()
    if min(natural) < SMALLEST:
        return False, b""
    picture = picture.apply_embedded_orientation()
    width, height = picture.get_width(), picture.get_height()
    # Dark writing on nothing is made for white paper.
    flat = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, width, height)
    flat.fill(0xFFFFFFFF)
    picture.composite(flat, 0, 0, width, height, 0, 0, 1, 1, GdkPixbuf.InterpType.NEAREST, 255)
    stride, rows = flat.get_rowstride(), flat.get_pixels()
    whole = b"".join(rows[line * stride:line * stride + width * 3] for line in range(height))
    out = bytearray(b"\xff") * (width * height * 4)
    out[0::4], out[1::4], out[2::4] = whole[2::3], whole[1::3], whole[0::3]
    return {"width": width, "height": height, "natural": natural[0]}, out


def inside():
    """In the closed room: pictures come in, points go out."""
    taken = sys.stdin.buffer
    found, parts, room = [], [], MOST_POINTS
    for size in json.loads(taken.readline()):
        data = taken.read(size)
        one = None
        if data and room > 10_000:
            try:
                one = read(data, room)
            except Exception:  # Anything can be wrong with it.
                pass
        if one and one[0]:
            room -= one[0]["width"] * one[0]["height"]
            parts.append(one[1])
        found.append(one and one[0])
    sys.stdout.buffer.write(json.dumps(found).encode() + b"\n")
    for part in parts:
        sys.stdout.buffer.write(part)
    sys.stdout.buffer.flush()


if __name__ == "__main__" and sys.argv[1:] == ["--inside"]:
    inside()
