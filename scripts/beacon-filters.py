#!/usr/bin/env python3
"""Turns filter lists such as EasyList into the rules that WebKit blocks by.

    beacon-filters.py RULES.json LIST.txt...

Without a list it writes rules against the best known advertisers and trackers, for the time
until the lists have been fetched.

WebKit's own format knows less than the lists do. What it cannot say exactly is left out: a
page that shows an advertisement is better than one that does not work.
"""
import json
import os
from pathlib import Path
import re
import sys

# WebKit refuses more than this in one set.
MOST_RULES = 150_000
# Selectors that share a rule. One that WebKit cannot read would take the others with it, so
# only plain ones are put together.
TOGETHER = 400

EVERYTHING = {"image", "style-sheet", "script", "font", "raw", "svg-document", "media", "ping",
              "fetch", "websocket", "other"}
TYPES = {
    "image": {"image", "svg-document"},
    "script": {"script"},
    "stylesheet": {"style-sheet"},
    "font": {"font"},
    "media": {"media"},
    "xmlhttprequest": {"raw", "fetch"},
    "websocket": {"websocket"},
    "ping": {"ping"},
    "beacon": {"ping"},
    "object": {"other"},
    "other": {"other"},
}
BASICS = """
2mdn.net 33across.com adcolony.com adform.net adjust.com adnxs.com adroll.com adsafeprotected.com
adsrvr.org adtechus.com amazon-adsystem.com amplitude.com app-measurement.com applovin.com appsflyer.com
bidswitch.net bluekai.com branch.io casalemedia.com chartbeat.com chartbeat.net clarity.ms
contextweb.com crazyegg.com criteo.com criteo.net crwdcntrl.net demdex.net doubleclick.net
doubleverify.com everesttech.net exelator.com fullstory.com google-analytics.com
googleadservices.com googlesyndication.com googletagmanager.com googletagservices.com heapanalytics.com
hotjar.com id5-sync.com indexww.com krxd.net liadm.com lijit.com mathtag.com media.net mixpanel.com
moatads.com mookie1.com mouseflow.com nr-data.net openx.net outbrain.com permutive.com pubmatic.com
quantcount.com quantserve.com rlcdn.com rubiconproject.com scorecardresearch.com segment.io
serving-sys.com sharethrough.com smartadserver.com spotxchange.com taboola.com tapad.com teads.tv
tremorhub.com yieldmo.com zedo.com zemanta.com
""".split()
PLAIN_SELECTOR = re.compile(r'[\w\s.#>+~*=^$|"\'\[\]/-]+')
# What only the blockers of other browsers know.
FOREIGN_SELECTOR = re.compile(r"^(\+js\(|\^)|:-abp-|:(contains|has-text|matches-|upward|xpath|remove|style|min-text|others|watch-attr)")
HOST = re.compile(r"[a-z0-9-]+(\.[a-z0-9-]+)+")
SPECIAL = set("\\.+?()[]{}$|")
START_OF_HOST = "^[^:]+://([^/]+\\.)?"
SEPARATOR = "[^a-z0-9_.%-]"


def domain(name):
    """A domain as WebKit writes it, together with those below it."""
    name = name.strip().lower()
    if name.endswith(".*"):
        return None
    try:
        name = name.encode("ascii").decode()
    except UnicodeEncodeError:
        try:
            name = name.encode("idna").decode()
        except UnicodeError:
            return None
    return "*" + name if name and re.fullmatch(r"[a-z0-9.-]+", name) else None


def domains(names):
    """Those that a rule is for, and those that it is not for. None if one cannot be said."""
    chosen, spared = [], []
    for name in names:
        name = name.strip()
        found = domain(name.removeprefix("~"))
        if found:
            (spared if name.startswith("~") else chosen).append(found)
        elif not name.endswith(".*"):
            return None
    return chosen, spared


def expression(pattern):
    """A pattern of the lists as an expression for WebKit, which knows no alternatives."""
    if not pattern.isascii() or (len(pattern) > 1 and pattern[0] == pattern[-1] == "/"):
        return None
    start = end = ""
    if pattern.startswith("||"):
        start, pattern = START_OF_HOST, pattern[2:]
    elif pattern.startswith("|"):
        start, pattern = "^", pattern[1:]
    if pattern.endswith("|"):
        end, pattern = "$", pattern[:-1]
    if not start:
        pattern = pattern.lstrip("*")
    if not end:
        pattern = pattern.rstrip("*")
    if start == START_OF_HOST and HOST.fullmatch(pattern.removesuffix("^").lower()) and pattern.endswith("^"):
        # After a host there is always a slash or a port.
        return start + pattern[:-1].lower().replace(".", "\\.") + "[/:]"
    result = []
    for letter in pattern:
        if letter == "*":
            result.append(".*")
        elif letter == "^":
            result.append(SEPARATOR)
        elif letter in SPECIAL:
            result.append("\\" + letter)
        else:
            result.append(letter)
    body = "".join(result)
    # Three letters are found in nearly every address.
    if not start and len(pattern) < 4:
        return None
    return start + body + end if body else None


def network_rule(line):
    """The rules for one line about requests, and whether it is an exception."""
    spared = line.startswith("@@")
    pattern, _, options = line.removeprefix("@@").rpartition("$") if re.search(
        r"\$~?[a-z0-9_-]+(=[^$]*)?(,~?[a-z0-9_-]+(=[^,$]*)?)*$", line) else (line.removeprefix("@@"), "", "")
    trigger, chosen, refused = {}, set(), set()
    frame = popup = page = hides = None
    for option in filter(None, options.split(",")):
        name, _, value = option.partition("=")
        no = name.startswith("~")
        name = name.removeprefix("~")
        if name in ("third-party", "3p", "first-party", "1p"):
            third = (name in ("third-party", "3p")) != no
            trigger["load-type"] = ["third-party" if third else "first-party"]
        elif name == "domain" and value:
            found = domains(value.split("|"))
            if found is None or all(found) or not any(found):
                return [], spared
            trigger["if-domain" if found[0] else "unless-domain"] = found[0] or found[1]
        elif name in TYPES:
            (refused if no else chosen).update(TYPES[name])
        elif name == "subdocument":
            frame = not no
        elif name == "popup" and not no:
            popup = True
        elif name == "document" and spared and not no:
            page = True
        elif name in ("generichide", "ghide", "elemhide", "ehide") and spared and not no:
            hides = "generic" if name in ("generichide", "ghide") else "all"
        elif name == "match-case":
            trigger["url-filter-is-case-sensitive"] = True
        elif name != "important":
            return [], spared
    found = expression(pattern)
    if found is None:
        # `$domain=…` alone is for everything on these sites.
        if pattern.strip("*") or "if-domain" not in trigger:
            return [], spared
        found = ".*"
    trigger["url-filter"] = found
    if hides:
        return [dict(trigger, **{"resource-type": ["document"], "hides": hides})], spared
    if page:
        # Nothing at all is blocked on these pages.
        host = re.fullmatch(r"\|\|([a-z0-9.-]+)\^?", pattern)
        name = host and domain(host.group(1))
        return ([{"url-filter": ".*", "if-domain": [name]}] if name else []), spared
    if not options and re.fullmatch(r"\|\|[a-z0-9-]+\.[a-z0-9-]+\^", pattern):
        # A whole company. Its own pages can still be opened, and one rule does instead of two.
        return [dict(trigger, **{"load-type": ["third-party"]})], spared
    rules = []
    kinds = chosen or (EVERYTHING - refused if refused or not (frame or popup) else set())
    if kinds:
        rules.append(dict(trigger, **{"resource-type": sorted(kinds)}))
    if frame or (frame is None and not chosen and not popup):
        # A page that was asked for is never blocked, only one inside another.
        rules.append(dict(trigger, **{"resource-type": ["document"], "load-context": ["child-frame"]}))
    if popup:
        rules.append(dict(trigger, **{"resource-type": ["popup"]}))
    return rules, spared


def convert(lines):
    generic, unless, only, but = [], {}, {}, {}
    blocked, excepted, whole_pages, no_generic, no_hiding = [], [], [], [], []
    for line in lines:
        line = line.strip()
        if not line or line.startswith(("!", "[Adblock")):
            continue
        hiding = re.match(r"^([^/|@\"!]*?)#(@?)#(.+)$", line)
        if hiding:
            names, exception, selector = hiding.groups()
            if FOREIGN_SELECTOR.search(selector) or not selector.isascii() or "{" in selector:
                continue
            found = domains(filter(None, names.split(",")))
            if found is None:
                continue
            if exception:
                but.setdefault(selector, set()).update(found[0])
                if not names:
                    but[selector].add("everywhere")
            elif names and not any(found):
                # Only for sites that cannot be said, so not for all of them.
                continue
            elif found[0]:
                if not found[1]:
                    only.setdefault(selector, set()).update(found[0])
            elif found[1]:
                unless.setdefault(selector, set()).update(found[1])
            else:
                generic.append(selector)
            continue
        if re.search(r"#[@?$%]*#|\$\$|\$@\$", line):
            continue
        triggers, spared = network_rule(line)
        for trigger in triggers:
            hides = trigger.pop("hides", None)
            if hides:
                (no_generic if hides == "generic" else no_hiding).append(trigger)
            elif trigger["url-filter"] == ".*" and spared and "resource-type" not in trigger:
                whole_pages.append(trigger)
            else:
                (excepted if spared else blocked).append(trigger)

    rules = []

    def add(kind, trigger, **action):
        rules.append({"trigger": trigger, "action": dict(type=kind, **action)})

    def hide(selector, **trigger):
        add("css-display-none", {"url-filter": ".*", **trigger}, selector=selector)

    # A later rule can undo the earlier ones, so the order matters.
    together = []
    for selector in dict.fromkeys(generic):
        spared = but.get(selector, set())
        if "everywhere" in spared:
            continue
        if spared:
            unless.setdefault(selector, set()).update(spared)
        elif PLAIN_SELECTOR.fullmatch(selector):
            together.append(selector)
        else:
            hide(selector)
    for start in range(0, len(together), TOGETHER):
        hide(", ".join(together[start:start + TOGETHER]))
    for selector, names in unless.items():
        hide(selector, **{"unless-domain": sorted(names)})
    for trigger in no_generic:
        add("ignore-previous-rules", trigger)
    by_sites = {}
    for selector, names in only.items():
        names = tuple(sorted(names - but.get(selector, set())))
        if names:
            by_sites.setdefault(names, []).append(selector)
    for names, selectors in by_sites.items():
        plain = [selector for selector in selectors if PLAIN_SELECTOR.fullmatch(selector)]
        for selector in [", ".join(plain)] * bool(plain) + [
                selector for selector in selectors if selector not in plain]:
            hide(selector, **{"if-domain": list(names)})
    for trigger in no_hiding:
        add("ignore-previous-rules", trigger)
    for trigger in blocked:
        add("block", trigger)
    for trigger in excepted + whole_pages:
        add("ignore-previous-rules", trigger)
    return rules


def main():
    target, lists = Path(sys.argv[1]), sys.argv[2:]
    os.nice(10)
    lines = []
    for name in lists:
        lines += Path(name).read_text("utf-8", "replace").splitlines()
    rules = convert(lines if lists else [f"||{name}^" for name in BASICS])
    if not rules:
        raise SystemExit("The lists hold no rules.")
    if len(rules) > MOST_RULES:
        raise SystemExit(f"The lists hold too many rules: {len(rules)}.")
    part = target.with_suffix(".part")
    part.write_text(json.dumps(rules, separators=(",", ":")))
    part.replace(target)
    print(len(rules))


if __name__ == "__main__":
    main()
