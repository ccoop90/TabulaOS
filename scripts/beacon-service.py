#!/usr/bin/env python3
"""Shows web pages inside the shell, for Tabula Beacon.

    beacon-service.py FOLDER

The shell draws Beacon's controls. This helper holds the pages, which WebKit draws into a
window that lies on the shell's own. Both sides write one JSON object per line.

What sites store is on the disk only while Beacon runs. It is deleted when this helper ends,
and once more when it starts, for the case that it could not end in peace. Only the sites
that the user has named keep their cookies and data.
"""
import ctypes as C
import gzip
import ipaddress
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import threading
import time
from urllib.parse import quote_plus, unquote, urlsplit
import urllib.request

LISTS = {
    "easylist": "https://easylist.to/easylist/easylist.txt",
    "easyprivacy": "https://easylist.to/easylist/easyprivacy.txt",
}
LIST_AGE = 4 * 24 * 60 * 60
RETRY = 60 * 60
MOST_LIST_BYTES = 30_000_000
SEARCH = {
    "DuckDuckGo": "https://duckduckgo.com/?q=",
    "Startpage": "https://www.startpage.com/do/search?q=",
    "Mojeek": "https://www.mojeek.com/search?q=",
}
# Each page has a process of its own. The pages used longest ago are put away, and read again
# when they are wanted.
LIVE_PAGES = 4
MOST_PAGES = 30
# A swipe inwards from either edge of the screen goes back, as everywhere in the shell.
EDGE = 32
SWIPE = 80
# These say who sent a link to whom, and the page does not need them.
TRACKING = re.compile(r"utm_\w+|fbclid|gclid|gclsrc|dclid|gbraid|wbraid|msclkid|yclid|twclid|ttclid|igshid|"
                      r"mc_eid|mkt_tok|_hsenc|_hsmi|vero_id|oly_enc_id|oly_anon_id|s_cid", re.IGNORECASE)
# Other apps open these.
ELSEWHERE = ("mailto", "tel", "sms")
# An address like this brings a sign-in back to Settings. The code in it is a secret: it goes to the shell
# and nowhere else.
SIGNED_IN = re.compile(r"com\.googleusercontent\.apps\.[\w-]+", re.IGNORECASE)
# Where https is rare, and nobody between here and there.
LOCAL_PATTERNS = [
    "^http://[^./]+[/:]", "^http://[^/]+\\.local[/:]", "^http://[^/]+\\.home\\.arpa[/:]",
    "^http://127\\.[0-9.]+[/:]", "^http://10\\.[0-9.]+[/:]", "^http://192\\.168\\.[0-9.]+[/:]",
    "^http://172\\.[123][0-9]\\.[0-9.]+[/:]"]
AGENT = ("Mozilla/5.0 (Linux; Mobile) AppleWebKit/605.1.15 (KHTML, like Gecko) "
         "Version/18.0 Mobile Safari/605.1.15")
WORLD = "tabula-beacon"
# Tells whether a field has the cursor, for the keyboard. It runs apart from the page's scripts.
FIELDS = """(() => {
    const plain = /^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/;
    const writes = at => !!at && !at.readOnly && !at.disabled && (at.isContentEditable
        || at.localName === "textarea" || (at.localName === "input" && !plain.test(at.type)));
    const tell = at => window.webkit.messageHandlers.field.postMessage(
        writes(at) ? kind(at) + (empty(at) ? " empty" : "") : "");
    const kinds = {search: "search", url: "url", email: "email", password: "password", number: "number", tel: "phone",
        numeric: "number", decimal: "number", date: "number", time: "number", "datetime-local": "number", month: "number",
        week: "number"};
    const plain_text = at => at.autocapitalize === "none" || at.autocapitalize === "off"
        || at.getAttribute("autocorrect") === "off" || at.getAttribute("spellcheck") === "false"
        || /username|one-time-code|cc-|postal/.test(at.autocomplete || "");
    const kind = at => kinds[at.type === "password" ? "password" : at.inputMode] || kinds[at.type]
        || (plain_text(at) ? "plain" : "text");
    const empty = at => !(at.isContentEditable ? at.textContent : at.value);
    addEventListener("focusin", event => tell(event.composedPath()[0]), true);
    addEventListener("focusout", () => tell(null), true);
    // A field that has the cursor already, because the page put it there or the keyboard was put away,
    // gets no focus from a tap. It wants the keyboard all the same.
    let had = null;
    addEventListener("pointerdown", event => {
        const at = event.composedPath()[0], active = at.getRootNode().activeElement;
        had = writes(at) && active && (active === at || at.isContentEditable && active.contains(at)) ? at : null;
    }, true);
    addEventListener("click", event => {
        if (had && event.isTrusted && event.composedPath()[0] === had) tell(had);
        had = null;
    }, true);
    // The keyboard has come, and may lie where the field was.
    addEventListener("resize", () => {
        const at = document.activeElement;
        if (at && (at.isContentEditable || /^(input|textarea)$/.test(at.localName))) {
            at.scrollIntoView({block: "nearest"});
        }
    });
})()"""
READ = """(() => {
    const article = new Readability(document.cloneNode(true)).parse();
    return JSON.stringify(article && {title: article.title, byline: article.byline,
        site: article.siteName, html: article.content});
})()"""


# Addresses

def is_local(host):
    """Whether a host is on this phone or in the network at home, where https is rare."""
    if host == "localhost" or host.endswith((".local", ".home.arpa")) or "." not in host and ":" not in host:
        return True
    try:
        return ipaddress.ip_address(host).is_private
    except ValueError:
        return False


def site_of(uri):
    try:
        return (urlsplit(uri).hostname or "").removeprefix("www.")
    except ValueError:
        return ""


def address_for(words, engine):
    """The address that was typed, or one that searches for the words."""
    words = words.strip()
    search = SEARCH.get(engine, SEARCH["DuckDuckGo"]) + quote_plus(words)
    if re.match(r"https?://[^\s/]", words, re.IGNORECASE):
        return words
    if re.search(r"\s", words):
        return search
    try:
        parts = urlsplit("//" + words)
        host, _ = parts.hostname or "", parts.port
    except ValueError:
        return search
    if "@" in parts.netloc:
        return search
    try:
        ipaddress.ip_address(host)
        # A number with a point is not an address.
        named = True
    except ValueError:
        named = host == "localhost" or re.fullmatch(r"([\w-]+\.)+[^\W\d_][\w-]+\.?", host) is not None
    if not named:
        return search
    # The filter "secure" makes https of it. Only so can the page that offers no https be offered.
    return "http://" + words


def without_tracking(uri):
    """The same address without the parts that only follow the user."""
    parts = urlsplit(uri)
    if not parts.query:
        return uri
    kept = [part for part in parts.query.split("&") if not TRACKING.fullmatch(unquote(part.partition("=")[0]))]
    query = "&".join(kept)
    return uri if query == parts.query else parts._replace(query=query).geturl()


def file_name(suggested):
    """A name for a download that stays in its folder and is not hidden."""
    name = re.sub(r"[\x00-\x1f\x7f/\\:*?\"<>|\u200e\u200f\u202a-\u202e\u2066-\u2069]", "_", suggested or "")
    name = name.strip(" .") or "download"
    stem, dot, ending = name.rpartition(".")
    if dot and len(ending) <= 10:
        return stem[:100].rstrip() + "." + ending
    return name[:100]


def free_path(folder, name):
    path, number = folder / name, 2
    while path.exists() or path.is_symlink():
        path = folder / f"{Path(name).stem} ({number}){Path(name).suffix}"
        number += 1
    return path


# Talking to the shell

def tell(event, **details):
    print(json.dumps({"event": event, **details}), flush=True)


def log(message):
    print(f"Beacon: {message}", file=sys.stderr, flush=True)


# Filter lists

class Lists:
    """Fetches the lists and turns them into rules, on a thread of its own."""

    def __init__(self, folder):
        self.folder = folder
        self.running = threading.Lock()
        self.tried = None

    def rules(self, name):
        return self.folder / f"{name}.json"

    def age(self, name):
        try:
            return time.time() - self.rules(name).stat().st_mtime
        except OSError:
            return None

    def due(self):
        if self.tried is not None and time.monotonic() - self.tried < RETRY:
            return []
        ages = {name: self.age(name) for name in LISTS}
        # A file from the future comes from a time when the clock was wrong.
        return [name for name, age in ages.items() if age is None or not 0 <= age < LIST_AGE]

    def convert(self, name, *lists):
        converter = Path(__file__).with_name("beacon-filters.py")
        done = subprocess.run([sys.executable, converter, self.rules(name), *lists],
                              capture_output=True, text=True, timeout=600)
        if done.returncode:
            raise RuntimeError(done.stderr.strip().rpartition("\n")[2] or "the rules cannot be made")

    def fetch(self, name):
        address = os.environ.get("TABULA_BEACON_LISTS")
        address = f"{address.rstrip('/')}/{name}.txt" if address else LISTS[name]
        request = urllib.request.Request(address, headers={"Accept-Encoding": "gzip", "User-Agent": "Beacon"})
        with urllib.request.urlopen(request, timeout=30) as answer:
            data = answer.read(MOST_LIST_BYTES + 1)
            if len(data) > MOST_LIST_BYTES:
                raise ValueError("the list is too long")
            if answer.headers.get("Content-Encoding") == "gzip":
                data = gzip.decompress(data)
        # A page of a hotel's network instead of the list would turn blocking off.
        if not data.startswith(b"[Adblock"):
            raise ValueError("the answer is not a filter list")
        text = self.folder / f"{name}.txt"
        text.write_bytes(data)
        try:
            self.convert(name, text)
        finally:
            text.unlink()

    def update(self, ready):
        """Calls `ready` with the name of each list that has new rules."""
        due = self.due()
        if not due or not self.running.acquire(blocking=False):
            return
        self.tried = time.monotonic()

        def work():
            try:
                for name in due:
                    try:
                        self.fetch(name)
                    except (OSError, EOFError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
                        log(f"{name}: {error}")
                    else:
                        ready(name)
            finally:
                self.running.release()
        threading.Thread(target=work, daemon=True).start()


class Shell:
    """The shell's window, which the pages lie on."""

    def __init__(self):
        self.lib = C.CDLL("libX11.so.6")
        self.lib.XOpenDisplay.restype = C.c_void_p
        self.display = C.c_void_p(self.lib.XOpenDisplay(None))
        if not self.display:
            raise RuntimeError("Beacon needs an X11 session")
        # A window can be gone by the time that it is asked for something.
        self.ignore = C.CFUNCTYPE(C.c_int, C.c_void_p, C.c_void_p)(lambda *_: 0)
        self.window = self.find()

    @staticmethod
    def find():
        for _ in range(50):
            found = subprocess.run(["xdotool", "search", "--onlyvisible", "--class", "^mobile-os-shell$"],
                                   capture_output=True, text=True).stdout.split()
            if len(found) == 1:
                return int(found[0])
            time.sleep(0.1)
        raise RuntimeError("the shell's window is not there")

    def call(self, name, *numbers):
        getattr(self.lib, name)(self.display, *(C.c_ulong(number) if number > 0xffff else number
                                                for number in numbers))
        self.lib.XSync(self.display, 0)

    def adopt(self, window):
        self.call("XReparentWindow", window, self.window, 0, 0)

    def place(self, window, x, y, width, height):
        self.call("XMoveResizeWindow", window, x, y, width, height)

    def give_keys(self, window):
        # RevertToParent, CurrentTime.
        self.call("XSetInputFocus", window, 2, 0)


class Page:
    """One page, or what is needed to open it again."""

    def __init__(self, beacon, number, address=None, opener=None):
        self.beacon = beacon
        self.number = number
        self.view = None
        self.kept = None
        self.address = address or ""
        self.title = ""
        self.used = time.monotonic()
        self.touched = False
        self.readable = False
        self.error = None
        self.crashed = False
        # The address that was last asked for. If it had no https, the filter "secure" added it.
        self.asked = ""
        # Where a finger came in from the edge.
        self.swipe = None
        if opener is not None:
            self.make(opener)

    def make(self, opener=None):
        beacon = self.beacon
        manager = WebKit2.UserContentManager()
        manager.add_script(WebKit2.UserScript.new_for_world(
            FIELDS, WebKit2.UserContentInjectedFrames.ALL_FRAMES,
            WebKit2.UserScriptInjectionTime.START, WORLD, None, None))
        manager.connect("script-message-received::field", self.field)
        manager.register_script_message_handler_in_world("field", WORLD)
        settings = WebKit2.Settings()
        for name, value in {
            "enable-developer-extras": False,
            "enable-dns-prefetching": False,
            "enable-media-stream": False,
            "enable-webrtc": False,
            "enable-encrypted-media": False,
            "javascript-can-open-windows-automatically": False,
            "media-playback-requires-user-gesture": True,
            "enable-smooth-scrolling": True,
            "user-agent": AGENT,
        }.items():
            if settings.find_property(name):
                settings.set_property(name, value)
        related = {"related_view": opener} if opener else {"web_context": beacon.context}
        self.manager = manager
        self.view = view = WebKit2.WebView(user_content_manager=manager, settings=settings, **related)
        view.set_zoom_level(beacon.zoom)
        self.protect(site_of(self.address))
        for signal, handler in {
            "load-changed": self.load_changed,
            "load-failed": self.load_failed,
            "load-failed-with-tls-errors": self.not_trusted,
            "web-process-terminated": self.stopped,
            "decide-policy": self.decide,
            "permission-request": self.refuse,
            "context-menu": self.menu,
            "create": self.create,
            "close": lambda view: beacon.close(self.number),
            "run-file-chooser": beacon.choose_file,
            "button-press-event": self.touch,
            "button-release-event": self.touch,
            "touch-event": self.touch,
            "enter-fullscreen": lambda view: True,
        }.items():
            view.connect(signal, handler)
        for name in ("title", "uri", "estimated-load-progress", "is-loading", "is-playing-audio"):
            view.connect("notify::" + name, self.changed)
        view.show()
        beacon.stack.add(view)

    def protect(self, site):
        """Applies what the user has set for this site."""
        chosen = self.beacon.sites.get(site, {})
        self.manager.remove_all_filters()
        for name, rules in self.beacon.filters.items():
            if name == "secure" or chosen.get("blocking", True):
                self.manager.add_filter(rules)
        # Without them, Beacon's own scripts still run.
        self.view.get_settings().set_enable_javascript_markup(chosen.get("scripts", True))

    def wake(self):
        if self.view is None:
            self.make()
            if self.kept is not None:
                self.view.restore_session_state(self.kept)
                self.kept = None
                here = self.view.get_back_forward_list().get_current_item()
                if here:
                    self.view.go_to_back_forward_list_item(here)
                    return
            if self.address:
                self.load(self.address)

    def sleep(self):
        """Ends the page's process, and keeps where it was."""
        if self.view is not None:
            self.kept = self.view.get_session_state()
            self.drop()

    def drop(self):
        if self.view is not None:
            view, self.view = self.view, None
            view.destroy()

    def load(self, address):
        self.error = None
        self.address = address
        self.view.load_uri(address)

    def changed(self, view, _property):
        # A page that failed keeps its address, to be tried again.
        if self.error is None:
            self.title = view.get_title() or (self.title if view.is_loading() else "")
            # While a new page is on its way, the old one is still there.
            self.address = view.get_uri() or self.address
        self.beacon.report()

    def load_changed(self, view, event):
        if event == WebKit2.LoadEvent.STARTED:
            self.readable = False
            self.error = None
            self.crashed = False
            self.protect(site_of(view.get_uri()))
        elif event == WebKit2.LoadEvent.REDIRECTED:
            self.protect(site_of(view.get_uri()))
        elif event == WebKit2.LoadEvent.COMMITTED:
            self.touched = False
            if self.beacon.current == self.number:
                tell("field", on=False)
        elif event == WebKit2.LoadEvent.FINISHED and self.error is None:
            view.evaluate_javascript(self.beacon.readerable + "\n;isProbablyReaderable(document)",
                                     -1, WORLD, None, None, self.judged)
        self.beacon.report()

    def judged(self, view, result):
        try:
            self.readable = view.evaluate_javascript_finish(result).to_boolean()
        except GLib.Error:
            return
        self.beacon.report()

    def fail(self, text, insecure=None):
        self.error = {"text": text, "insecure": insecure}
        self.address, self.title = self.asked or self.address, ""
        self.beacon.report()

    def is_behind(self):
        """Whether the page from before is still there, behind an error."""
        return (self.error is not None and not self.crashed
                and self.view.get_back_forward_list().get_current_item() is not None)

    def back(self):
        behind, self.error = self.is_behind(), None
        if behind:
            self.changed(self.view, None)
        else:
            self.view.go_back()

    def load_failed(self, view, event, uri, error):
        # Another page was chosen in the meantime, a download took over, or the reason is known.
        if (error.matches(WebKit2.NetworkError.quark(), WebKit2.NetworkError.CANCELLED)
                or error.matches(WebKit2.PolicyError.quark(),
                                 WebKit2.PolicyError.FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE)):
            return True
        if self.insecure(uri) and not error.matches(Gio.ResolverError.quark(), Gio.ResolverError.NOT_FOUND):
            self.fail("This site offers no secure connection. Others in the same network could read "
                      "what you send and change what you see.", insecure=self.asked)
        elif error.matches(WebKit2.PolicyError.quark(), WebKit2.PolicyError.CANNOT_USE_RESTRICTED_PORT):
            self.fail("Browsers do not open this port.")
        else:
            self.fail(f"The page cannot be opened: {error.message}")
        return True

    def not_trusted(self, view, uri, certificate, errors):
        self.fail(f"The connection to {site_of(uri)} is not safe: its certificate is not valid. "
                  "Someone may be pretending to be this site, or the phone's clock is wrong.",
                  insecure=self.insecure(uri))
        return True

    def insecure(self, uri):
        """The address without https that the user could still open, if there is one."""
        plain = self.asked.lower().startswith("http://") and uri.startswith("https://")
        return self.asked if plain and site_of(self.asked) == site_of(uri) else None

    def stopped(self, view, reason):
        self.asked = view.get_uri() or self.asked
        self.fail("This page took too much memory and was stopped."
                  if reason == WebKit2.WebProcessTerminationReason.EXCEEDED_MEMORY_LIMIT
                  else "This page has crashed.")
        self.crashed = True

    def refuse(self, view, request):
        # Location, camera, microphone, notifications and the like.
        request.deny()
        return True

    def decide(self, view, decision, kind):
        if kind == WebKit2.PolicyDecisionType.RESPONSE:
            if decision.is_mime_type_supported() or not decision.is_main_frame_main_resource():
                return False
            status = decision.get_response().get_status_code()
            if status >= 400:
                decision.ignore()
                self.fail(f"The site answered with an error ({status}).")
            else:
                decision.download()
            return True
        action = decision.get_navigation_action()
        uri = action.get_request().get_uri()
        scheme = uri.partition(":")[0].lower()
        if SIGNED_IN.fullmatch(scheme):
            decision.ignore()
            tell("signed_in", page=self.number, uri=uri)
            return True
        if scheme in ELSEWHERE:
            decision.ignore()
            if action.is_user_gesture():
                try:
                    Gio.AppInfo.launch_default_for_uri(uri, None)
                except GLib.Error as error:
                    tell("note", text=f"No app opens this link: {error.message}")
            return True
        if kind == WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION:
            return False
        if scheme not in ("http", "https", "about", "blob", "data"):
            decision.ignore()
            return True
        self.asked = uri
        if action.get_navigation_type() == WebKit2.NavigationType.LINK_CLICKED:
            better = without_tracking(uri)
            if better != uri:
                decision.ignore()
                GLib.idle_add(self.load, better)
                return True
        return False

    def menu(self, view, menu, event, hit):
        """Leaves only what makes sense on a phone."""
        kept = {
            WebKit2.ContextMenuAction.OPEN_LINK_IN_NEW_WINDOW, WebKit2.ContextMenuAction.COPY_LINK_TO_CLIPBOARD,
            WebKit2.ContextMenuAction.DOWNLOAD_LINK_TO_DISK, WebKit2.ContextMenuAction.DOWNLOAD_IMAGE_TO_DISK,
            WebKit2.ContextMenuAction.COPY, WebKit2.ContextMenuAction.CUT, WebKit2.ContextMenuAction.PASTE,
            WebKit2.ContextMenuAction.SELECT_ALL,
        }
        for item in list(menu.get_items()):
            if item.get_stock_action() not in kept:
                menu.remove(item)
        return menu.get_n_items() == 0

    def create(self, view, action):
        if not action.is_user_gesture() and action.get_navigation_type() != WebKit2.NavigationType.OTHER:
            return None
        return self.beacon.new(opener=view)

    def touch(self, view, event):
        kind, (*_, x, y) = event.get_event_type(), event.get_coords()
        if kind in (Gdk.EventType.BUTTON_PRESS, Gdk.EventType.TOUCH_BEGIN):
            self.touched = True
            self.beacon.take_keys()
            self.swipe = (x, y) if x <= EDGE or x >= view.get_allocated_width() - EDGE else None
        elif kind in (Gdk.EventType.BUTTON_RELEASE, Gdk.EventType.TOUCH_END) and self.swipe:
            (began, height), self.swipe = self.swipe, None
            inwards = x - began if began <= EDGE else began - x
            if inwards >= SWIPE and inwards > abs(y - height) * 1.2:
                tell("back")
        return False

    def field(self, manager, result):
        # Some pages put the cursor into a field at once. The keyboard would only hide them.
        kind, _, empty = result.get_js_value().to_string().partition(" ")
        if self.beacon.current == self.number:
            tell("field", on=bool(kind) and self.touched, kind=kind, empty=bool(empty))


class Beacon:
    def __init__(self, folder):
        self.folder = folder
        self.pages = {}
        self.current = None
        self.count = 0
        self.sites = {}
        # Sites that the user opens without a secure connection, until Beacon ends.
        self.insecure = set()
        self.zoom = 1.0
        self.engine = "DuckDuckGo"
        self.filters = {}
        self.waiting = []
        self.downloads = {}
        self.reported = None
        self.report_due = False
        self.ending = False
        own = Path(__file__).with_name("beacon")
        self.reader = (own / "Readability.js").read_text()
        self.readerable = (own / "Readability-readerable.js").read_text()

        store = folder / "sites"
        self.data = WebKit2.WebsiteDataManager(base_data_directory=str(store), base_cache_directory=str(store / "cache"))
        # Its notes on the sites that were visited would outlast them. Cookies of others are
        # refused below in any case.
        self.data.set_itp_enabled(False)
        self.data.set_persistent_credential_storage_enabled(False)
        self.data.set_tls_errors_policy(WebKit2.TLSErrorsPolicy.FAIL)
        self.context = WebKit2.WebContext.new_with_website_data_manager(self.data)
        self.context.set_sandbox_enabled(True)
        self.context.set_spell_checking_enabled(False)
        self.context.connect("download-started", self.download_started)
        cookies = self.context.get_cookie_manager()
        cookies.set_persistent_storage(str(store / "cookies.sqlite"), WebKit2.CookiePersistentStorage.SQLITE)
        cookies.set_accept_policy(WebKit2.CookieAcceptPolicy.NO_THIRD_PARTY)

        self.shell = Shell()
        self.window = Gtk.Window(type=Gtk.WindowType.TOPLEVEL)
        self.window.set_title("Tabula Beacon")
        self.window.set_decorated(False)
        self.window.set_focus_on_map(False)
        self.stack = Gtk.Stack()
        self.window.add(self.stack)
        self.stack.show()
        self.window.realize()
        place = self.window.get_window()
        place.set_override_redirect(True)
        self.xid = GdkX11.X11Window.get_xid(place)
        Gdk.Display.get_default().sync()
        self.shell.adopt(self.xid)
        self.bounds = None

        (folder / "filters").mkdir(exist_ok=True)
        self.store = WebKit2.UserContentFilterStore.new(str(folder / "filters" / "compiled"))
        # A small filter must not wait until the large ones are compiled.
        self.quick_store = WebKit2.UserContentFilterStore.new(str(folder / "filters" / "quick"))
        self.lists = Lists(folder / "filters")
        self.starting = {"forget", "filters"}
        GLib.timeout_add_seconds(20, self.started, "forget")
        self.forget(lambda: self.started("forget"))
        self.store.fetch_identifiers(None, self.known)
        GLib.timeout_add_seconds(600, self.check_lists)

    # Starting

    def started(self, part):
        """Pages are opened once the old data is gone and the filters are there."""
        self.starting.discard(part)
        if not self.starting:
            waiting, self.waiting = self.waiting, []
            for request in waiting:
                self.handle(request)
        return False

    def known(self, store, result):
        names = set(store.fetch_identifiers_finish(result) or [])
        wanted = [name for name in LISTS if name in names]
        if not wanted:
            wanted = ["basics"] if "basics" in names else []
        left = set(wanted)

        def loaded(store, result, name):
            try:
                self.filters[name] = store.load_finish(result)
            except GLib.Error as error:
                # Made by another version of WebKit, for example.
                log(f"{name}: {error.message}")
                self.lists.rules(name).unlink(missing_ok=True)
            left.discard(name)
            if not left:
                self.filters_loaded()
        for name in wanted:
            store.load(name, None, loaded, name)
        if not wanted:
            self.filters_loaded()

    def filters_loaded(self):
        if self.filters:
            self.secure(lambda: self.started("filters"))
            self.check_lists()
            return
        try:
            self.lists.convert("basics")
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            log(f"nothing is blocked: {error}")
            self.secure(lambda: self.started("filters"))
            return
        self.compile("basics")

    def secure(self, then):
        """Makes the filter that turns http into https, except where the user wants to do without."""
        plain = LOCAL_PATTERNS + [f"^http://([^/]+\\.)?{re.escape(site)}[/:]" for site in self.insecure]
        rules = [{"trigger": {"url-filter": "^http://"}, "action": {"type": "make-https"}}] + [
            {"trigger": {"url-filter": pattern}, "action": {"type": "ignore-previous-rules"}} for pattern in plain]

        def saved(store, result):
            try:
                self.filters["secure"] = store.save_finish(result)
                self.protect_all()
            except GLib.Error as error:
                log(f"https is not preferred: {error.message}")
            then()
        self.quick_store.save("secure", GLib.Bytes.new(json.dumps(rules).encode()), None, saved)

    def protect_all(self):
        for page in self.pages.values():
            if page.view is not None:
                page.protect(site_of(page.address))

    def check_lists(self):
        self.lists.update(lambda name: GLib.idle_add(self.compile, name))
        return True

    def compile(self, name):
        def saved(store, result):
            try:
                self.filters[name] = store.save_finish(result)
                # Only its date is needed from now on.
                self.lists.rules(name).write_text("")
                if name != "basics" and all(known in self.filters for known in LISTS):
                    self.filters.pop("basics", None)
                self.protect_all()
            except GLib.Error as error:
                log(f"{name}: {error.message}")
                self.lists.rules(name).unlink(missing_ok=True)
            self.report()
            if "filters" in self.starting:
                self.secure(lambda: self.started("filters"))
                self.check_lists()
        self.store.save_from_file(name, Gio.File.new_for_path(str(self.lists.rules(name))), None, saved)
        return False

    # What sites have stored

    def forget(self, then):
        """Deletes what sites have stored, but not the data of sites that stay signed in."""
        kept = [site for site, chosen in self.sites.items() if chosen.get("keep")]
        # The first time is before the shell has told which ones they are.
        kept += self.kept_before()
        signs = (WebKit2.WebsiteDataTypes.COOKIES | WebKit2.WebsiteDataTypes.LOCAL_STORAGE
                 | WebKit2.WebsiteDataTypes.INDEXEDDB_DATABASES)

        def stays(name):
            return any(site == name or site.endswith("." + name) or name.endswith("." + site) for site in kept)

        def removed(data, result, *_):
            try:
                data.remove_finish(result)
            except GLib.Error as error:
                log(f"data of sites was not deleted: {error.message}")
            then()

        def fetched(data, result):
            try:
                everything = data.fetch_finish(result)
            except GLib.Error as error:
                log(f"data of sites was not found: {error.message}")
                then()
                return
            others = [each for each in everything if not stays(each.get_name())]
            rest = WebKit2.WebsiteDataTypes(int(WebKit2.WebsiteDataTypes.ALL) & ~int(signs))

            def then_others(data, result):
                try:
                    data.clear_finish(result)
                except GLib.Error as error:
                    log(f"data of sites was not deleted: {error.message}")
                if others:
                    data.remove(WebKit2.WebsiteDataTypes.ALL, others, None, removed)
                else:
                    then()
            data.clear(rest, 0, None, then_others)
        self.data.fetch(WebKit2.WebsiteDataTypes.ALL, None, fetched)

    def kept_before(self):
        try:
            return json.loads((self.folder / "kept.json").read_text())
        except (OSError, ValueError):
            return []

    # Pages

    def new(self, address=None, opener=None):
        if len(self.pages) >= MOST_PAGES:
            tell("note", text=f"There are {MOST_PAGES} pages already. Close one first.")
            return None
        self.count += 1
        page = Page(self, self.count, address, opener)
        self.pages[page.number] = page
        self.select(page.number)
        return page.view

    def select(self, number):
        page = self.pages.get(number)
        if page is None:
            return
        self.current = number
        page.used = time.monotonic()
        page.wake()
        self.stack.set_visible_child(page.view)
        awake = sorted((page for page in self.pages.values() if page.view is not None),
                       key=lambda page: page.used)
        for old in awake[:-LIVE_PAGES]:
            if not old.view.is_playing_audio():
                old.sleep()
        tell("field", on=False)
        self.report()

    def close(self, number):
        page = self.pages.pop(number, None)
        if page is None:
            return
        page.drop()
        if self.current == number:
            self.current = None
            last = max(self.pages.values(), key=lambda page: page.used, default=None)
            if last:
                self.select(last.number)
        self.report()

    def page(self):
        page = self.pages.get(self.current)
        return page if page and page.view is not None else None

    def report(self):
        """Tells the shell how things are, but not more often than it can show."""
        if not self.report_due:
            self.report_due = True
            GLib.timeout_add(80, self.send_report)

    def send_report(self):
        self.report_due = False
        page = self.page()
        state = {
            "pages": [{"id": page.number, "title": page.title, "address": page.address}
                      for page in self.pages.values()],
            "current": self.current,
            "playing": any(page.view is not None and page.view.is_playing_audio() for page in self.pages.values()),
            "lists": sorted(set(self.filters) - {"secure"}),
        }
        if page:
            uri = page.address
            state["page"] = {
                "site": site_of(uri),
                "secure": uri.startswith("https://"),
                "loading": page.view.is_loading(),
                "progress": round(page.view.get_estimated_load_progress(), 2),
                "back": page.is_behind() or page.view.can_go_back(),
                "forward": page.view.can_go_forward(),
                "readable": page.readable,
                "error": page.error,
            }
        if state != self.reported:
            self.reported = state
            tell("state", **state)
        return False

    # The window

    def place(self, bounds):
        if bounds == self.bounds:
            return
        self.bounds = bounds
        if bounds is None:
            self.window.hide()
            self.leave_keys()
            return
        scale = self.window.get_scale_factor()
        # GTK would show the window in a size of its own first, and WebKit leave a hole in it.
        self.window.resize(-(-bounds[2] // scale), -(-bounds[3] // scale))
        if not self.window.get_visible():
            self.window.show()
        Gdk.Display.get_default().sync()
        self.shell.place(self.xid, *bounds)
        self.window.queue_draw()

    def take_keys(self):
        self.shell.give_keys(self.xid)

    def leave_keys(self):
        self.shell.give_keys(self.shell.window)

    def choose_file(self, view, request):
        """Shows the files over the page, since a window of its own would lie behind the shell."""
        chooser = Gtk.FileChooserWidget(action=Gtk.FileChooserAction.OPEN)
        chooser.set_select_multiple(request.get_select_multiple())
        chooser.set_current_folder(str(Path.home()))

        def narrow(widget):
            # The list of places leaves no room for the files.
            if GObject.type_name(widget) == "GtkPlacesSidebar":
                widget.set_no_show_all(True)
                widget.hide()
            elif isinstance(widget, Gtk.Container):
                widget.forall(narrow)
        narrow(chooser)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        buttons = Gtk.ButtonBox(layout_style=Gtk.ButtonBoxStyle.EXPAND)
        box.pack_start(chooser, True, True, 0)
        box.pack_end(buttons, False, False, 0)

        def done(chosen):
            names = [name for name in chooser.get_filenames() if Path(name).is_file()] if chosen else []
            if chosen and not names:
                return
            if names:
                request.select_files(names)
            else:
                request.cancel()
            if view.get_parent() is self.stack:
                self.stack.set_visible_child(view)
            box.destroy()
        for text, chosen in (("Cancel", False), ("Choose", True)):
            button = Gtk.Button(label=text)
            button.set_size_request(-1, 48)
            button.connect("clicked", lambda _button, chosen: done(chosen), chosen)
            buttons.add(button)
        chooser.connect("file-activated", lambda _chooser: done(True))
        view.connect("destroy", lambda _view: box.destroy())
        box.show_all()
        self.stack.add(box)
        self.stack.set_visible_child(box)
        return True

    # Downloads

    def download_started(self, context, download):
        self.count += 1
        number = self.count
        self.downloads[number] = download
        download.connect("decide-destination", self.offer, number)
        download.connect("received-data", self.received, number)
        download.connect("failed", self.download_failed, number)
        download.connect("finished", self.download_finished, number)
        download.told = 0

    def offer(self, download, suggested, number):
        """Nothing is written until the user agrees."""
        response = download.get_response()
        download.name = file_name(suggested)
        tell("offer", id=number, name=download.name, size=response.get_content_length() if response else 0,
             site=site_of(download.get_request().get_uri()))
        return True

    def accept(self, number):
        download = self.downloads.get(number)
        if download is None:
            return
        folder = Path(GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_DOWNLOAD) or Path.home() / "Downloads")
        folder.mkdir(parents=True, exist_ok=True)
        download.path = free_path(folder, download.name)
        download.set_destination(download.path.as_uri())

    def received(self, download, _length, number):
        now = time.monotonic()
        if now - download.told > 0.3:
            download.told = now
            tell("download", id=number, share=round(download.get_estimated_progress(), 2))

    def download_failed(self, download, error, number):
        if self.downloads.pop(number, None) is None:
            return
        cancelled = error.matches(WebKit2.DownloadError.quark(), WebKit2.DownloadError.CANCELLED_BY_USER)
        tell("saved", id=number, problem="" if cancelled else f"The download failed: {error.message}")

    def download_finished(self, download, number):
        # Comes after a failure too.
        if self.downloads.pop(number, None) is not None:
            tell("saved", id=number, path=str(download.path))

    # Requests

    def read(self):
        page = self.page()
        if page is None:
            return
        number = page.number

        def done(view, result):
            try:
                article = json.loads(view.evaluate_javascript_finish(result).to_string())
            except (GLib.Error, ValueError) as error:
                log(f"an article cannot be read: {error}")
                article = None
            if article and article.get("html"):
                tell("article", page=number, address=page.address, **article)
            else:
                tell("note", text="There is no article on this page.")
        page.view.evaluate_javascript(self.reader + "\n;" + READ, -1, WORLD, None, None, done)

    def settings(self, request):
        self.engine = request.get("engine", self.engine)
        self.zoom = min(max(float(request.get("zoom", self.zoom)), 0.5), 3.0)
        before, self.sites = self.sites, request.get("sites", self.sites)
        kept = sorted(site for site, chosen in self.sites.items() if chosen.get("keep"))
        note = self.folder / "kept.part"
        note.write_text(json.dumps(kept))
        note.replace(self.folder / "kept.json")
        for page in self.pages.values():
            if page.view is None:
                continue
            page.view.set_zoom_level(self.zoom)
            site = site_of(page.address)
            old, new = before.get(site, {}), self.sites.get(site, {})
            if [old.get(name, True) for name in ("blocking", "scripts")] != [
                    new.get(name, True) for name in ("blocking", "scripts")]:
                page.protect(site)
                page.view.reload()

    def handle(self, request):
        what = request.get("do")
        # These do not need the web.
        if what == "settings":
            self.settings(request)
            return
        if what == "zone":
            # Pages that are opened from now on have it.
            os.environ["TZ"] = request["zone"]
            return
        if what == "place":
            self.place(request.get("bounds"))
            return
        if self.starting:
            self.waiting.append(request)
            return
        page = self.page()
        if what == "open":
            address = without_tracking(address_for(request["words"], self.engine))
            if "secure" not in self.filters and not is_local(urlsplit(address).hostname or ""):
                address = re.sub("^http:", "https:", address)
            if page and not request.get("new"):
                page.load(address)
            else:
                self.new(address)
        elif what == "restore":
            for old in request["pages"][:MOST_PAGES]:
                self.count += 1
                kept = self.pages[self.count] = Page(self, self.count, old["address"])
                kept.title = old.get("title", "")
                if old.get("current"):
                    self.current = self.count
            if self.current:
                self.select(self.current)
        elif what == "select":
            self.select(request["id"])
        elif what == "close":
            self.close(request["id"])
        elif what == "read":
            self.read()
        elif what == "keys":
            self.leave_keys()
        elif what == "accept":
            self.accept(request["id"])
        elif what == "refuse":
            download = self.downloads.get(request["id"])
            if download:
                download.cancel()
        elif what == "forget":
            for number in list(self.pages):
                self.pages.pop(number).drop()
            self.current = None
            self.insecure.clear()
            self.forget(lambda: tell("forgotten"))
            self.report()
        elif page is None:
            pass
        elif what == "back":
            page.back()
        elif what == "forward":
            page.view.go_forward()
        elif what == "reload":
            page.load(page.address) if page.error else page.view.reload()
        elif what == "stop":
            page.view.stop_loading()
        elif what == "insecure" and page.error and page.error["insecure"]:
            address = page.error["insecure"]
            self.insecure.add(site_of(address))
            error = page.error
            self.secure(lambda: page.view and page.error is error and page.load(address))

    def end(self):
        """The shell has closed the connection."""
        if self.ending:
            return
        self.ending = True
        self.window.hide()
        for number in list(self.pages):
            self.pages.pop(number).drop()
        GLib.timeout_add_seconds(10, Gtk.main_quit)
        self.forget(Gtk.main_quit)


def main():
    # What WebKit's processes print must not get between the events.
    sys.stdout = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)
    # Bubblewrap, which holds the pages, refuses to start with the session's capabilities.
    C.CDLL(None).prctl(47, 4, 0, 0, 0)
    os.environ.setdefault("GTK_THEME", "Adwaita:dark")
    os.environ["GDK_BACKEND"] = "x11"
    folder = Path(sys.argv[1])
    folder.mkdir(mode=0o700, parents=True, exist_ok=True)
    folder.chmod(0o700)

    global Gdk, GdkX11, Gio, GLib, GObject, Gtk, WebKit2
    import gi
    gi.require_version("Gdk", "3.0")
    gi.require_version("Gtk", "3.0")
    gi.require_version("GdkX11", "3.0")
    gi.require_version("WebKit2", "4.1")
    from gi.repository import Gdk, GdkX11, Gio, GLib, GObject, Gtk, WebKit2
    # What is fetched stays there while Beacon runs. WebKit can still write to it after clearing it.
    cache = folder / "sites" / "cache"
    shutil.rmtree(cache, ignore_errors=True)
    beacon = Beacon(folder)

    def listen():
        for line in sys.stdin:
            try:
                request = json.loads(line)
            except ValueError as error:
                log(f"a request is not valid: {error}")
                continue
            GLib.idle_add(run, request)
        GLib.idle_add(beacon.end)

    def run(request):
        try:
            beacon.handle(request)
        except (GLib.Error, KeyError, OSError, TypeError, ValueError) as error:
            log(f"{request.get('do')}: {error!r}")
        return False
    threading.Thread(target=listen, daemon=True).start()
    Gtk.main()
    shutil.rmtree(cache, ignore_errors=True)


if __name__ == "__main__":
    main()
