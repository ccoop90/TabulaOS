#!/usr/bin/python3
"""What Tabula Cumulo needs from servers: forecasts, the quality of the air, warnings, and places by name.

Forecasts, air and places come from Open-Meteo, warnings from the National Weather Service, which has
them for the United States only. A server learns a place to about a kilometre, and nothing about
who asks. Requests and events are one JSON object per line. Numbers are metric; times are seconds as
the clocks in that place show them.
"""
import concurrent.futures
import datetime
import gzip
import http.client
import io
import json
import os
import subprocess
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request
import zoneinfo

FORECAST = os.environ.get("TABULA_CUMULO_FORECAST", "https://api.open-meteo.com/v1/forecast")
AIR = os.environ.get("TABULA_CUMULO_AIR", "https://air-quality-api.open-meteo.com/v1/air-quality")
PLACES = os.environ.get("TABULA_CUMULO_PLACES", "https://geocoding-api.open-meteo.com/v1/search")
WARNINGS = os.environ.get("TABULA_CUMULO_WARNINGS", "https://api.weather.gov/alerts/active")
# Knows roughly where an internet address is. It is only asked when the user wants that.
HERE = os.environ.get("TABULA_CUMULO_HERE", "https://ipwho.is/")
AGENT = "TabulaCumulo/1.0"
TIMEOUT = 20
MOST_BYTES = 4 * 1024 * 1024
DAYS = 10
MOST_WARNINGS = 20
# Where the National Weather Service warns.
WARNED = {"US", "PR", "GU", "VI", "AS", "MP"}
SEVERITIES = ("Extreme", "Severe", "Moderate", "Minor", "Unknown")

NOW = {
    "temperature": "temperature_2m", "feels": "apparent_temperature", "humidity": "relative_humidity_2m",
    "rain": "precipitation", "code": "weather_code", "day": "is_day", "cloud": "cloud_cover",
    "pressure": "pressure_msl", "wind": "wind_speed_10m", "gusts": "wind_gusts_10m",
    "direction": "wind_direction_10m"}
HOURS = {
    "temperature": "temperature_2m", "feels": "apparent_temperature", "chance": "precipitation_probability",
    "rain": "precipitation", "code": "weather_code", "day": "is_day", "wind": "wind_speed_10m",
    "humidity": "relative_humidity_2m", "dew": "dew_point_2m", "uv": "uv_index", "visibility": "visibility"}
DAILY = {
    "code": "weather_code", "high": "temperature_2m_max", "low": "temperature_2m_min", "rise": "sunrise",
    "set": "sunset", "uv": "uv_index_max", "rain": "precipitation_sum", "snow": "snowfall_sum",
    "chance": "precipitation_probability_max", "wind": "wind_speed_10m_max", "gusts": "wind_gusts_10m_max"}


class Problem(Exception):
    """Something to tell the user."""


def log(message):
    print(f"Tabula Cumulo: {message}", file=sys.stderr, flush=True)


def asked(address, question=None, kind="application/json"):
    if question:
        address += "?" + urllib.parse.urlencode(question, safe=",")
    request = urllib.request.Request(address, headers={
        "User-Agent": AGENT, "Accept": kind, "Accept-Encoding": "gzip"})
    with urllib.request.urlopen(request, timeout=TIMEOUT) as answer:
        data = answer.read(MOST_BYTES + 1)
        if answer.headers.get("Content-Encoding") == "gzip":
            with gzip.GzipFile(fileobj=io.BytesIO(data)) as packed:
                data = packed.read(MOST_BYTES + 1)
    if len(data) > MOST_BYTES:
        raise ValueError("too long")
    return json.loads(data)


def explain(error):
    if isinstance(error, Problem):
        return str(error)
    if isinstance(error, urllib.error.HTTPError):
        return "The weather server is busy. Try again later." if error.code in (429, 500, 502, 503, 504) \
            else f"The weather server answered {error.code}."
    if isinstance(error, (OSError, http.client.HTTPException)):
        return "There is no connection."
    return "The answer of the weather server cannot be read."


FAILURES = (OSError, http.client.HTTPException, ValueError, KeyError, TypeError, IndexError, AttributeError, Problem)


def rough(place):
    """About a kilometre, which is finer than any forecast."""
    return {"latitude": round(float(place["lat"]), 2), "longitude": round(float(place["lon"]), 2)}


def local(seconds, zone):
    """What the clocks in that place show then, as if it were seconds of UTC."""
    if seconds is None:
        return None
    moment = datetime.datetime.fromtimestamp(seconds, zone)
    return int(seconds + moment.utcoffset().total_seconds())


def zone_of(answer):
    try:
        return zoneinfo.ZoneInfo(answer["timezone"])
    except (KeyError, ValueError, OSError, zoneinfo.ZoneInfoNotFoundError):
        return datetime.timezone(datetime.timedelta(seconds=answer["utc_offset_seconds"]))


def rows(table, names, zone):
    """One object for each time in a table, whose columns Open-Meteo sends one after the other."""
    found = []
    for place, time in enumerate(table["time"]):
        row = {"time": local(time, zone)}
        for name, theirs in names.items():
            column = table.get(theirs) or []
            value = column[place] if place < len(column) else None
            row[name] = local(value, zone) if name in ("rise", "set") and value else value
        found.append(row)
    return found


def forecast(place):
    answer = asked(FORECAST, {
        **rough(place), "current": ",".join(NOW.values()), "hourly": ",".join(HOURS.values()),
        "daily": ",".join(DAILY.values()), "timezone": "auto", "timeformat": "unixtime",
        "forecast_days": DAYS})
    zone = zone_of(answer)
    now = {name: answer["current"].get(theirs) for name, theirs in NOW.items()}
    hours = [row for row in rows(answer["hourly"], HOURS, zone) if row["temperature"] is not None]
    days = [row for row in rows(answer["daily"], DAILY, zone) if None not in (row["high"], row["low"])]
    if now["temperature"] is None or not hours or not days:
        raise Problem("There is no forecast for this place.")
    moment = answer["current"]["time"]
    return {"measured": moment, "offset": local(moment, zone) - moment, "now": now, "hours": hours, "days": days}


def air(place):
    now = asked(AIR, {**rough(place), "current": "us_aqi,european_aqi,pm2_5,pm10,ozone"})["current"]
    found = {"us": now["us_aqi"], "europe": now["european_aqi"], "fine": now["pm2_5"],
             "coarse": now["pm10"], "ozone": now["ozone"]}
    return found if found["us"] is not None or found["europe"] is not None else None


def moment_of(text):
    """"2027-01-01T20:00:00-08:00" as the clocks there show it."""
    if not text:
        return None
    moment = datetime.datetime.fromisoformat(text)
    return int(moment.replace(tzinfo=datetime.timezone.utc).timestamp())


def warnings(place):
    if place.get("country") not in WARNED:
        return None
    where = rough(place)
    answer = asked(WARNINGS, {"point": f"{where['latitude']},{where['longitude']}"}, "application/geo+json")
    found = []
    for feature in answer["features"]:
        about = feature["properties"]
        if about.get("status", "Actual") != "Actual" or about.get("messageType") == "Cancel":
            continue
        severity = about.get("severity") if about.get("severity") in SEVERITIES else "Unknown"
        found.append({
            "id": str(feature.get("id") or about.get("id") or about["event"]), "title": str(about["event"]),
            "severity": severity, "from": moment_of(about.get("onset") or about.get("effective")),
            "until": moment_of(about.get("ends") or about.get("expires")), "area": str(about.get("areaDesc") or ""),
            "text": str(about.get("description") or ""), "advice": str(about.get("instruction") or "")})
    found.sort(key=lambda one: SEVERITIES.index(one["severity"]))
    return found[:MOST_WARNINGS]


def weather(place, pool):
    """The forecast, with what else there is. Whatever else fails is missing, and said to be."""
    others = {"air": pool.submit(air, place), "warnings": pool.submit(warnings, place)}
    answer = forecast(place)
    answer["missing"] = []
    for name, other in others.items():
        try:
            answer[name] = other.result()
        except FAILURES as error:
            log(f"{name}: {type(error).__name__}")
            answer[name] = None
            answer["missing"].append(name)
    return answer


def named(found):
    """A place from the library of names."""
    parts = [found.get("admin1"), found.get("country")]
    about = ", ".join(dict.fromkeys(str(part) for part in parts if part and part != found["name"]))
    return {"name": str(found["name"]), "about": about, "lat": found["latitude"], "lon": found["longitude"],
            "country": str(found.get("country_code") or "")}


def find(words, country=None):
    question = {"name": words, "count": 30, "language": "en", "format": "json"}
    if country:
        question["countryCode"] = country
    found = asked(PLACES, question).get("results") or []
    # Mountains, airports and the like have weather too, but towns are what is mostly meant.
    found.sort(key=lambda one: not str(one.get("feature_code", "")).startswith("PPL"))
    return [named(one) for one in found]


def here():
    answer = asked(HERE)
    if not answer.get("success", True) or answer.get("latitude") is None:
        raise Problem("Your connection does not tell where it is. Search for your town instead.")
    return {"name": str(answer.get("city") or "Here"), "lat": answer["latitude"], "lon": answer["longitude"],
            "about": ", ".join(str(answer[key]) for key in ("region", "country") if answer.get(key)),
            "country": str(answer.get("country_code") or "")}


def notify(title, text):
    """Shows a warning over whatever is on the screen. Dunst keeps critical ones until they are tapped."""
    subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.freedesktop.Notifications",
         "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify",
         "--", "Cumulo", "0", "weather-severe-alert", title, text, "[]", "{'urgency': <byte 2>}", "0"],
        stdout=subprocess.DEVNULL, timeout=10, check=True)


def handle(request, emit, pool):
    action = request["do"]
    if action == "find":
        words = str(request["words"])[:100]
        emit({"event": "found", "words": words, "places": find(words)})
    elif action == "zip":
        # Home knew its place by this before Cumulo.
        places = find(str(request["zip"]), "US")
        emit({"event": "here", "place": places[0] if places else None})
    elif action == "here":
        emit({"event": "here", "place": here()})
    elif action == "warn":
        notify(str(request["title"])[:200], str(request["text"])[:1000])
    elif action == "weather":
        emit({"event": "weather", "id": request["id"], "answer": weather(request["place"], pool)})
    else:
        raise ValueError("unknown request")


def serve(lines, output):
    turn = threading.Lock()

    def emit(event):
        with turn:  # Several answers can come at the same time.
            output.write(json.dumps(event) + "\n")
            output.flush()

    def answer(request):
        try:
            handle(request, emit, others)
        except (*FAILURES, subprocess.SubprocessError) as error:
            # An address would show the place.
            log(f"{request.get('do')}: {type(error).__name__}")
            emit({"event": "problem", "do": request.get("do"), "id": request.get("id"),
                  "words": request.get("words"), "message": explain(error)})

    with concurrent.futures.ThreadPoolExecutor(4) as pool, concurrent.futures.ThreadPoolExecutor(4) as others:
        for line in lines:
            try:
                request = json.loads(line)
                request["do"]
            except (ValueError, TypeError, KeyError):
                log("a request cannot be read")
                continue
            pool.submit(answer, request)


if __name__ == "__main__":
    serve(sys.stdin, sys.stdout)
