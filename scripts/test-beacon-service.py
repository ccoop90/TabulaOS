#!/usr/bin/env python3
"""Tests Beacon's helper: addresses, filter lists, and WebKit itself where it is installed."""
import contextlib
import gzip
import http.server
import importlib.util
import io
import json
import os
from pathlib import Path
import queue
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest

SCRIPTS = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


beacon, filters = load("beacon-service"), load("beacon-filters")
STORY = "".join(f"<p>{'The light at the end of the bay guides the ships home. ' * 6}</p>" for _ in range(6))
PAGES = {
    "/": """<title>Harbour</title><script>document.cookie = "visit=1; max-age=9999"</script>
        <img src="/ads/track.png"><img src="/lamp.png"><div class="advert">AD</div><p>Hello</p>""",
    "/story": f"<title>Light</title><nav>Menu</nav><article><h1>Light</h1>{STORY}</article>",
}
LIST = "[Adblock Plus 2.0]\n! A list\n/ads/track.\n##.advert\n"


@contextlib.contextmanager
def web(answers):
    """Serves the answers, and gives the address and what was asked for."""
    asked = []

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            path = self.path.partition("?")[0]
            asked.append((self.path, self.headers.get("Cookie")))
            answer = answers.get(path)
            headers = {"Content-Type": "text/html"}
            if isinstance(answer, tuple):
                answer, headers = answer
            body = (answer or "").encode() if not isinstance(answer, bytes) else answer
            self.send_response(200 if answer is not None else 404)
            for name, value in dict(headers, **{"Content-Length": str(len(body))}).items():
                self.send_header(name, value)
            self.end_headers()
            self.wfile.write(body)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"http://127.0.0.1:{server.server_port}", asked
    finally:
        server.shutdown()
        server.server_close()


class Addresses(unittest.TestCase):
    def test_an_address_is_told_from_words(self):
        search = "https://duckduckgo.com/?q="
        for words, address in {
            "example.org": "http://example.org",
            " example.org/a b": search + "example.org%2Fa+b",
            "https://example.org/a?b": "https://example.org/a?b",
            "HTTP://example.org": "HTTP://example.org",
            "localhost:8080/x": "http://localhost:8080/x",
            "192.168.1.1": "http://192.168.1.1",
            "bücher.example": "http://bücher.example",
            "lighthouse": search + "lighthouse",
            "3.14": search + "3.14",
            "what is 2+2?": search + "what+is+2%2B2%3F",
            # None of these may run or read anything.
            "javascript:alert(1)": search + "javascript%3Aalert%281%29",
            "file:///etc/passwd": search + "file%3A%2F%2F%2Fetc%2Fpasswd",
            "data:text/html,x": search + "data%3Atext%2Fhtml%2Cx",
            "me@example.org": search + "me%40example.org",
            "a.b:99999999": search + "a.b%3A99999999",
        }.items():
            self.assertEqual(beacon.address_for(words, "DuckDuckGo"), address, words)
        self.assertTrue(beacon.address_for("a b", "Mojeek").startswith("https://www.mojeek.com/"))
        self.assertTrue(beacon.address_for("a b", "no such engine").startswith(search))

    def test_links_lose_what_only_follows_the_user(self):
        for before, after in {
            "https://a.test/x?utm_source=n&id=7&fbclid=Q#part": "https://a.test/x?id=7#part",
            "https://a.test/x?gclid=1": "https://a.test/x",
            "https://a.test/x?q=a+b%20c&empty=&utm=1": "https://a.test/x?q=a+b%20c&empty=&utm=1",
            "https://a.test/utm_source=1": "https://a.test/utm_source=1",
        }.items():
            self.assertEqual(beacon.without_tracking(before), after)

    def test_a_download_stays_in_its_folder(self):
        for suggested, name in {
            "../../.bashrc": "_.._.bashrc", "report.pdf": "report.pdf", "": "download", None: "download",
            "...": "download", "a\n/b.txt": "a__b.txt", "photo\u202egpj.exe": "photo_gpj.exe",
        }.items():
            self.assertEqual(beacon.file_name(suggested), name)
        self.assertEqual(len(beacon.file_name("x" * 500 + ".pdf")), 104)
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "a.pdf").touch()
            self.assertEqual(beacon.free_path(Path(folder), "a.pdf").name, "a (2).pdf")

    def test_hosts_at_home_are_known(self):
        for host in ("localhost", "router", "printer.local", "10.0.0.1", "192.168.178.1"):
            self.assertTrue(beacon.is_local(host), host)
        for host in ("example.org", "8.8.8.8", "local.example"):
            self.assertFalse(beacon.is_local(host), host)


class Rules(unittest.TestCase):
    def convert(self, *lines):
        return [(rule["action"]["type"], rule["action"].get("selector"), rule["trigger"])
                for rule in filters.convert(lines)]

    def test_a_company_is_blocked_on_other_sites_only(self):
        (kind, _, trigger), = self.convert("||ads.example^")
        self.assertEqual(kind, "block")
        self.assertEqual(trigger, {"url-filter": "^[^:]+://([^/]+\\.)?ads\\.example[/:]", "load-type": ["third-party"]})

    def test_a_page_that_was_asked_for_is_never_blocked(self):
        for line in ("||cdn.ads.example^", "/banner/ads/", "||ads.example^$~image", "&ad_box_"):
            for _, _, trigger in self.convert(line):
                if "document" in trigger["resource-type"]:
                    self.assertEqual(trigger["load-context"], ["child-frame"], line)

    def test_options_are_kept(self):
        (_, _, trigger), = self.convert("/track.js$script,third-party,domain=a.test|b.test")
        self.assertEqual(trigger, {"url-filter": "/track\\.js", "resource-type": ["script"],
                                   "load-type": ["third-party"], "if-domain": ["*a.test", "*b.test"]})
        (_, _, trigger), = self.convert("|https://x.test/a*b^$image,domain=~a.test")
        self.assertEqual(trigger["url-filter"], "^https://x\\.test/a.*b[^a-z0-9_.%-]")
        self.assertEqual(trigger["unless-domain"], ["*a.test"])

    def test_what_webkit_cannot_say_is_left_out(self):
        for line in ("/ads[0-9]+/", "||a.test^$csp=script-src", "||a.test^$removeparam=x", "ab", "*",
                     "a.test#?#.x:-abp-has(y)", "a.test##+js(set, x, 1)", "a.test#$#log", "a.*##.ad",
                     "||a.test^$domain=a.test|~b.a.test", "! note", "||ä.test/x", ""):
            self.assertEqual(self.convert(line), [], line)

    def test_exceptions_come_after_what_they_spare(self):
        kinds = [kind for kind, _, _ in self.convert("@@||a.test/ok.js", "||a.test/", "@@||b.test^$document")]
        self.assertEqual(kinds, ["block", "block", "ignore-previous-rules", "ignore-previous-rules",
                                 "ignore-previous-rules"])

    def test_elements_are_hidden_together_and_spared_alone(self):
        rules = self.convert("##.ad", "###banner", "##.spared", "##.odd:has(> a)", "a.test,b.test##.x",
                             "a.test,b.test##.y", "a.test#@#.spared", "#@#.ad")
        self.assertIn(("css-display-none", "#banner", {"url-filter": ".*"}), rules)
        self.assertIn(("css-display-none", ".odd:has(> a)", {"url-filter": ".*"}), rules)
        self.assertIn(("css-display-none", ".spared", {"url-filter": ".*", "unless-domain": ["*a.test"]}), rules)
        self.assertIn(("css-display-none", ".x, .y", {"url-filter": ".*", "if-domain": ["*a.test", "*b.test"]}), rules)
        self.assertEqual(len(rules), 4)

    def test_the_program_writes_rules_whole(self):
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / "basics.json"
            run = lambda *names: subprocess.run([sys.executable, SCRIPTS / "beacon-filters.py", target, *names],
                                                capture_output=True, text=True)
            self.assertEqual(run().returncode, 0)
            self.assertEqual(len(json.loads(target.read_text())), len(filters.BASICS))
            empty = Path(folder) / "empty.txt"
            empty.write_text("! nothing\n")
            before = target.read_bytes()
            self.assertNotEqual(run(empty).returncode, 0)
            self.assertEqual(target.read_bytes(), before)


class Fetching(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.lists = beacon.Lists(Path(folder.name))
        self.addCleanup(os.environ.pop, "TABULA_BEACON_LISTS", None)

    def update(self, answers):
        ready = []
        with web(answers) as (address, _), contextlib.redirect_stderr(io.StringIO()):
            os.environ["TABULA_BEACON_LISTS"] = address
            self.lists.tried = None
            self.lists.update(ready.append)
            for _ in range(200):
                time.sleep(0.05)
                if not self.lists.running.locked():
                    break
        return sorted(ready)

    def test_lists_are_fetched_once_in_a_few_days(self):
        packed = (gzip.compress(LIST.encode()), {"Content-Encoding": "gzip"})
        self.assertEqual(self.update({"/easylist.txt": packed, "/easyprivacy.txt": LIST}), ["easylist", "easyprivacy"])
        self.assertEqual(self.update({}), [])
        old = time.time() - beacon.LIST_AGE - 1
        os.utime(self.lists.rules("easylist"), (old, old))
        self.assertEqual(self.update({"/easylist.txt": LIST}), ["easylist"])

    def test_another_page_is_not_taken_for_a_list(self):
        self.assertEqual(self.update({"/easylist.txt": "<html>Sign in to the hotel</html>"}), [])
        self.assertEqual(sorted(path.name for path in self.lists.folder.iterdir()), [])


def has_webkit():
    if not all(map(shutil.which, ("Xvfb", "xdotool", "bwrap", "xdg-dbus-proxy", "dbus-run-session"))):
        return False
    return subprocess.run([sys.executable, "-c", "import gi; gi.require_version('WebKit2', '4.1')"],
                          capture_output=True).returncode == 0


@unittest.skipUnless(has_webkit(), "needs WebKitGTK 4.1, Xvfb, xdotool and bubblewrap")
class Browsing(unittest.TestCase):
    """Runs the helper with a window that has the shell's name."""

    WINDOW = ("import gi; gi.require_version('Gtk', '3.0'); from gi.repository import GLib, Gtk; "
              "GLib.set_prgname('mobile-os-shell'); w = Gtk.Window(); w.set_wmclass('mobile-os-shell', "
              "'mobile-os-shell'); w.set_default_size(400, 700); w.show(); Gtk.main()")

    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.environment = {name: value for name, value in os.environ.items() if not name.lower().endswith("_proxy")}
        read, write = os.pipe()
        self.start(["Xvfb", "-displayfd", str(write), "-screen", "0", "400x700x24"], pass_fds=[write])
        os.close(write)
        with open(read) as number:
            self.environment.update(DISPLAY=":" + number.readline().strip(), HOME=folder.name,
                                    XDG_DATA_HOME=folder.name, XDG_RUNTIME_DIR=folder.name)
        self.environment.pop("WAYLAND_DISPLAY", None)
        # No desktop is here to answer. A portal that the bus could start would let the first page
        # wait for 25 seconds.
        self.bus = self.folder / "bus.conf"
        self.bus.write_text('<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>'
                            '<policy context="default"><allow send_destination="*" eavesdrop="true"/>'
                            '<allow eavesdrop="true"/><allow own="*"/></policy>'
                            '</busconfig>')
        self.start([sys.executable, "-c", self.WINDOW], env=self.environment)
        self.helper = None

    def start(self, command, **options):
        process = subprocess.Popen(command, stderr=subprocess.DEVNULL, **options)
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)
        return process

    def open(self, address, sites=None):
        self.helper = subprocess.Popen(
            ["dbus-run-session", "--config-file", self.bus, "--",
             sys.executable, SCRIPTS / "beacon-service.py", self.folder / "beacon"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
            env=dict(self.environment, TABULA_BEACON_LISTS=address))
        self.events = events = queue.Queue()
        output = self.helper.stdout
        threading.Thread(target=lambda: [events.put(json.loads(line)) for line in output], daemon=True).start()
        self.ask("settings", sites=sites or {})
        self.ask("place", bounds=[0, 100, 400, 500])

    def ask(self, what, **details):
        self.helper.stdin.write(json.dumps(dict(details, do=what)) + "\n")
        self.helper.stdin.flush()

    def until(self, event, test=lambda event: True):
        deadline = time.monotonic() + 30
        while True:
            found = self.events.get(timeout=max(0.1, deadline - time.monotonic()))
            if found["event"] == event and test(found):
                return found

    def loaded(self, title):
        return self.until("state", lambda state: state.get("page") and not state["page"]["loading"]
                          and [page["title"] for page in state["pages"] if page["id"] == state["current"]] == [title])

    def close(self):
        self.helper.stdin.close()
        self.assertEqual(self.helper.wait(30), 0)
        self.helper.stdout.close()

    def test_a_visit(self):
        file = (b"%PDF" * 100, {"Content-Type": "application/pdf",
                                "Content-Disposition": 'attachment; filename="../tides.pdf"'})
        answers = dict(PAGES, **{"/easylist.txt": LIST, "/easyprivacy.txt": LIST, "/tides": file})
        with web(answers) as (address, asked):
            self.open(address)
            self.until("state", lambda state: state["lists"] == ["easylist", "easyprivacy"])
            self.ask("open", words=address + "/")
            self.loaded("Harbour")
            paths = [path for path, _ in asked]
            self.assertIn("/lamp.png", paths)
            self.assertNotIn("/ads/track.png", paths)

            # After a failure, its address can be tried again, and the page from before is still there.
            with socket.socket() as unused:
                unused.bind(("127.0.0.1", 0))
                nobody = f"http://127.0.0.1:{unused.getsockname()[1]}/"
            self.ask("open", words=nobody)
            failed = self.until("state", lambda state: state["page"]["error"])
            self.assertIn("cannot be opened", failed["page"]["error"]["text"])
            self.assertIsNone(failed["page"]["error"]["insecure"])
            self.assertTrue(failed["page"]["back"])
            self.assertEqual((failed["pages"][0]["title"], failed["pages"][0]["address"]), ("", nobody))
            self.ask("back")
            shown = self.loaded("Harbour")
            self.assertEqual((shown["page"]["error"], shown["page"]["back"]), (None, False))
            for start, end, goes in ((3, 200, True), (397, 200, True), (100, 300, False), (3, 50, False)):
                subprocess.run(["xdotool", "mousemove", str(start), "300", "mousedown", "1", "mousemove", str(end), "310",
                                "mouseup", "1"], env=self.environment, check=True)
                self.ask("select", id=1)
                if goes:
                    self.until("back")
                self.until("field", lambda event: not event["on"])

            self.ask("open", words=address + "/story?utm_source=x&n=1")
            shown = self.until("state", lambda state: state["page"]["readable"])
            self.assertEqual((shown["pages"][0]["title"], shown["page"]["back"]), ("Light", True))
            self.assertIn(("/story?n=1", "visit=1"), asked)
            self.ask("read")
            article = self.until("article")
            self.assertIn("guides the ships home", article["html"])
            self.assertNotIn("Menu", article["html"])

            self.ask("open", words=address + "/tides")
            offer = self.until("offer")
            self.assertEqual((offer["name"], offer["size"]), ("tides.pdf", 400))
            self.assertFalse(list((self.folder / "Downloads").glob("*")))
            self.ask("accept", id=offer["id"])
            self.assertEqual(Path(self.until("saved")["path"]).read_bytes(), file[0])
            self.close()

            # Everything that names the site is gone.
            left = [path for path in (self.folder / "beacon" / "sites").rglob("*")
                    if path.is_file() and b"visit" in path.read_bytes()]
            self.assertEqual(left, [])
            asked.clear()
            self.open(address, {"127.0.0.1": {"keep": True}})
            self.ask("open", words=address + "/")
            self.loaded("Harbour")
            self.assertIn(("/", None), asked)
            self.close()
            # This time the site was to be remembered.
            asked.clear()
            self.open(address, {"127.0.0.1": {"keep": True, "scripts": False, "blocking": False}})
            self.ask("open", words=address + "/")
            self.loaded("Harbour")
            self.assertIn(("/", "visit=1"), asked)
            self.assertIn("/ads/track.png", [path for path, _ in asked])
            self.close()

    def test_a_sign_in_comes_back_to_the_shell(self):
        back = "com.googleusercontent.apps.123-abc:/oauth2redirect?state=s&code=4%2Fx"
        login = '<title>Sign in</title><body style="margin: 0"><a style="display: block; height: 400px" href="/allow">Allow</a>'
        # A server cannot bring other addresses than its own to other apps without a touch.
        with web({"/": login, "/allow": f'<title>Wait</title><script>location.replace("{back}")</script>'}) as (address, _):
            self.open(address)
            self.ask("open", words=address + "/")
            self.loaded("Sign in")
            subprocess.run(["xdotool", "mousemove", "100", "300", "click", "1"], env=self.environment, check=True)
            told = self.until("signed_in")
            self.assertEqual((told["page"], told["uri"]), (1, back))
            # Nor is it kept with what was visited.
            self.close()
        self.assertEqual([path for path in (self.folder / "beacon").rglob("*")
                          if path.is_file() and b"oauth2redirect" in path.read_bytes()], [])

    def test_the_keyboard_learns_what_a_field_is_for(self):
        fields = [('<input value="a">', "text", False), ("<textarea></textarea>", "text", True), ('<input type="password">', "password", True),
                  ('<input type="email">', "email", True), ('<input type="search">', "search", True), ('<input inputmode="numeric">', "number", True),
                  ('<input type="tel">', "phone", True), ('<input autocomplete="username">', "plain", True),
                  ('<div contenteditable>Dear</div>', "text", False)]
        style = "position: absolute; left: 0; width: 300px; height: 38px; box-sizing: border-box; top: "
        form = "<title>Form</title>" + "".join(
            re.sub("^<([a-z]+)", rf'<\1 style="{style}{40 * place}px"', field) for place, (field, _, _) in enumerate(fields))
        with web({"/": form}) as (address, _):
            self.open(address)
            self.ask("open", words=address + "/")
            self.loaded("Form")
            for place, (field, kind, empty) in enumerate(fields):
                subprocess.run(["xdotool", "mousemove", "100", str(40 * place + 120), "click", "1"],
                               env=self.environment, check=True)
                told = self.until("field", lambda event: event["on"])
                self.assertEqual((told["kind"], told["empty"]), (kind, empty), field)
            self.close()

    def test_a_tap_brings_the_keyboard_to_a_field_that_has_the_cursor_already(self):
        style = "position: absolute; left: 0; width: 300px; height: 38px; top: 0"
        with web({"/": f'<title>Form</title><input style="{style}"><script>document.querySelector("input").focus()</script>'}) \
                as (address, _):
            self.open(address)
            self.ask("open", words=address + "/")
            self.loaded("Form")
            time.sleep(1)
            while not self.events.empty():
                self.events.get()
            for _ in range(2):
                subprocess.run(["xdotool", "mousemove", "100", "120", "click", "1"], env=self.environment, check=True)
                self.until("field", lambda event: event["on"])
            self.close()


if __name__ == "__main__":
    unittest.main()
