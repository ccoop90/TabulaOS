# TabulaOS specification sheet

**Status:** Development prototype. It runs natively on its developer's OnePlus 12, but is
not ready for a phone that somebody needs.

**Snapshot:** 2026-12-31.

TabulaOS is a portrait-oriented Linux phone OS. Its shell is built in Rust with Makepad.
It has its own apps for calls, texts, email, contacts, photos, videos, the camera and
music, and launches native Linux applications for the rest, not Android apps. An ARM64
virtual phone serves for tests without the phone. The [README](../README.md) lists what
works on the OnePlus 12.

## Platform

| Item | Specification and status |
|---|---|
| Shell | `mobile-os-shell` 0.1.0; Rust 2021 and Makepad widgets |
| Target architecture | AArch64 / ARM64 Linux |
| Target handset | OnePlus 12 CPH2583 (`waffle`), Qualcomm SM8650 / Snapdragon 8 Gen 3 |
| Userspace | Native Linux; no Android framework, Android apps, or Android system services |
| Phone rootfs | Ubuntu 24.04 packages, started by TabulaOS's own `/init` (`os/oneplus12/native-init.c`) instead of systemd. `build-rootfs.sh` makes a Debian trixie archive with systemd, which has not run on the phone |
| Kernel | Android-derived 6.1 kernel with the phone's own driver modules |
| Display session | X11 with Openbox for Beacon's pages and the keyboard, 1440 x 3168 at 90 Hz on the phone, drawn by the graphics chip (Mesa's Turnip and Zink), and only where something has changed. Without the chip's driver, as after a start that it crashed, the processor draws (llvmpipe). Cage-only Wayland does not support this integration |
| Audio and connectivity services | PulseAudio, NetworkManager and ModemManager work on the phone. BlueZ runs there; no device has been paired yet |
| Test environment | ARM64 QEMU virtual phone, exercised at 448 x 1000; emulated hardware is not evidence of physical-phone compatibility |

## Interface and built-in features

Tabula Remus and other first-party interfaces should follow the same flat,
dark gray Tabula design across platforms, while retaining accessible contrast
and platform-native system permission dialogs.

- Home retains Tabula's flat gray style, with a current-week calendar, one
  upcoming local event and an independently scrolling, scrollbar-free app
  grid. App tiles are ordered by confirmed Home launches, recorded locally;
  ties retain the original estimated order. A bottom bar
  provides Back, Home and keyboard controls. The shell uses the
  dark theme only. Home shows its large clock once; native apps show
  time in the bottom navigation bar instead of the app name. The battery bar
  remains visible above apps and the keyboard. Battery percentage is off by
  default and can be enabled in Tabula Settings; that preference is saved.
- The OnePlus session shows a one-time safety notice and a Settings link; it
  does not provision credentials, locale or time zone.
- Home's calendar zone stays in its place and belongs to Tabula Chronos. It shows
  this week with a dot for each event, the next event, and the next alarm or the
  timer that runs. All of it can be tapped.
- Home's weather comes from Tabula Cumulo, and a tap opens it.
- The time button opens the world clocks of Chronos.
- Alarms, timers and reminders ring until somebody answers or ten minutes have
  passed, also when the shell is busy or an app is open; a reminder is heard once.
  The alert covers a part of the screen and can be answered or put off there. With
  a boot image from 2026-12-29 or later it also lights a dark screen. Nothing rings
  while the phone is off. What was due then is shown after the start, without
  sound. A timer's alert was tried on the OnePlus 12; an alert with a dark screen was not.
- The on-screen keyboard is the shell's own. It corrects slips, offers words while
  typing and after a word, reads words drawn with a finger, and has emoji, a number
  page, accents and signs under long presses, keys for editing text, and its own
  settings. Backspace right after a correction takes it back, and the keyboard then
  leaves that word alone. It knows English only, and nothing is ever sent anywhere.
  It learns words from text fields, except for passwords, addresses and numbers, web pages
  and Remus messages; FORGET MY WORDS deletes them. In a test with simulated fingers
  that miss the middle of the keys by a quarter of a key, 503 of 520 words came out as
  meant, and 63 of 64 common misspellings were repaired. Physical
  keyboard input is available for shell fields.
- Dunst presents application notifications as compact cards. Critical
  notifications do not expire automatically, though an application can
  withdraw its own notification. Chronos's persistent alerts use a separate
  presenter; application notification delivery and wake remain unverified
  on the handset.
- Settings has a page each for Wi-Fi, Bluetooth, the mobile network, sound, the display,
  the battery, accounts, the date and time, storage, this phone, and Restart or switch off,
  and a switch for NFC.
  A control is not proof that the OnePlus hardware works.

## Applications

All apps are Tabula's own and part of the shell. What can be used depends on the phone's hardware.

| Function | Client |
|---|---|
| Phone, messages, email, contacts | Tabula Courier, built into the shell |
| Web browser | Tabula Beacon, built into the shell; WebKitGTK draws the pages |
| Camera, photos, videos | Tabula Vision, built into the shell |
| Offline knowledge | Tabula Almanac, built into the shell |
| Music | Tabula Zephyr, built into the shell. Plays MP3, FLAC and Ogg Vorbis files from the `Music` folder; other formats are counted but not played. The OnePlus 12 speaker starts with the phone |
| Maps and directions | Tabula Compass, built into the shell |
| Files and archives | Tabula Citadel, built into the shell |
| Notes, checklists, drafts, text files | Tabula Folio, built into the shell. CSV files open in Citadel |
| Calculator | Tabula Abacus, built into the shell |
| Calendar, world clocks, alarms, timers | Tabula Chronos, built into the shell |
| Weather | Tabula Cumulo, built into the shell |
| Private messages, posts and calls | Tabula Remus, built into the shell; its cryptography is a program in Rust |
| Settings | Built into the shell. Google's sign-in opens on Google's own page in Beacon |
| PDF files, text and CSV files, office documents | Tabula Citadel; Poppler paints the pages, and LibreOffice turns office documents into pages without a window |
| Sound files | Tabula Zephyr. Citadel first turns kinds that Zephyr does not read into FLAC |

Every app has a slate on Home. There is no other list of apps; the camera is in Vision. One Courier slate stands
for calls, texts, email and contacts. It
shows a call in progress, missed calls, and new texts and email, and opens the Inbox, where calls,
texts and email are listed together. Missed calls stay marked there until Courier is left.

The slates of Tabula's own apps carry their icons in gold lines: a raven with a letter for Courier, a
wolf for Remus, a hawk for Zephyr, a lighthouse for Beacon, an open book for Almanac, a quill on a page for Folio,
a compass rose for Compass, an hourglass for Chronos, an abacus for Abacus, a sun with a cloud for Cumulo, a stag with a tower
for Citadel and an eye for Vision. The pictures in `src/icons/` are grey: a
point's brightness says how much gold it gets, so the colour stays in the shell.

Home's Settings slate opens Settings. It shows the state of Wi-Fi, the mobile signal, mobile data,
roaming, Bluetooth, NFC and airplane mode; what is on is bright. `hardware-settings.py watch` follows
NetworkManager, ModemManager and BlueZ for it, and reports only changes. A radio that Linux does not
offer is "Unavailable". There is no airplane mode switch yet: it counts as on when every radio is off.

Courier uses the Evolution Data Server address book, which GNOME apps can use too. Native link
and attachment handoff covers supported HTTP(S), email, SMS, geographic,
folder and file requests; telephone, SMS and email links fill in a draft in Courier,
photos and videos open in Vision, notes in Folio, sounds in Zephyr,
and all other files, folders and archives in Citadel. Home leaves an app as it is, and its tile goes back to it. The apps
share the shell's process and the user's session: this is no security isolation between them.

**Calls and texts:** Courier places and answers calls and sends and receives SMS
through ModemManager. On the OnePlus 12 calls with sound, and texts, worked in both
directions over LTE on one carrier. SPEAKER, MUTE and the volume keys work during a call.
Every call starts at the earpiece, and music waits until it has ended. If the network sends
no ringing tone, the phone makes one; this is unverified on the phone. The OnePlus session
starts the modem about 40 seconds after the phone. A call does not lose a text that was being
written, or the place in what was being read. RCS is not implemented, and texts are always
sent as SMS. MMS (picture and group messages) is not supported: a note says that a picture
message came. Messages that a network sends to the phone's software are not shown. A text
that fails stays in its conversation and is sent again with a tap. Conversations and the call
list can be deleted. With a full storage calls and texts still work, and Courier says that it
cannot save them.

**Emergency calls:** do not rely on them. They passed with a simulated modem only. Without a
modem Courier says that they cannot be made. Without a working SIM card or network, or with the
radio off, it still tries emergency numbers and says that they may fail.

**Mobile data:** Settings has a switch for the internet over the SIM card. It is off at first, and
is used only without Wi-Fi and never while roaming. It passed with a simulated modem only, and is
unverified on the phone.

An incoming call and an alarm light a blanked OnePlus screen, which is blanked again
if nobody answers. `native-init.c` does this, so it needs a newly installed boot image;
it is unverified on the phone.

**Contacts:** Contacts can be searched, added, changed and deleted, and called, texted
or emailed. The page edits a name, two phone numbers, two email addresses and a note;
everything else that is stored about a person, such as more numbers or a birthday, is kept.
IMPORT adds the people of a vCard (`.vcf`) file and skips those already there. There is
no export, and photos are not shown. Contacts of an online account that cannot be changed
are shown without EDIT. This passed with the address book service on a PC.

**Search and drafts:** Search covers names, calls, texts, contacts, and the senders and subjects
of the email in the list, not its contents or older mail on the server. Unsent texts and one unsent email survive
a restart.

**Email:** Courier shows the newest 50 inbox messages of every GNOME Online
Accounts mail account and can reply, write and move mail to Trash. It uses only
encrypted connections and shows HTML mail as text. Nothing is loaded from it until LOAD IMAGES is tapped, because that
tells the sender that the email was opened. Then the images appear between the words, and ALWAYS LOAD does the same for every
later email of that sender. They are fetched over HTTPS only, without cookies and never from the network at home, and are
decoded in a closed room without the network or the user's files. Images that only count readers are left out. Courier opens an attachment only when it is tapped, after saving it in Downloads. An email that
cannot be opened says why, and a tap tries again.
Attachments can be sent, up to 20 MB in total. While the keyring is locked Courier does
not fetch mail or ask for the password until UNLOCK EMAIL is tapped. This passed with a local IMAP and SMTP
server; no provider's OAuth sign-in has been verified. Courier keeps calls, texts,
drafts and opened mail in `courier/courier.db` in the shell's data folder, readable by
the phone's user only and not encrypted.

**Photos and videos:** Vision shows the JPEG, PNG, WebP, GIF and BMP pictures and the
videos in Pictures, Videos, Downloads and DCIM, by month or by folder. HEIC, AVIF,
TIFF and raw pictures are counted but not shown. A swipe goes to the next picture, two
taps zoom, and two taps with the second one held and dragged zoom freely; pinching is
not possible because the X11 session reports one finger only. TURN turns what is on
screen, not the file. DELETE moves the file to the trash after a second tap. The trash is
an album: a file can go back from there or be deleted for good, and EMPTY TRASH deletes
all of it. EMAIL attaches a file to an email in Courier. Which videos play depends on the
installed GStreamer plugins. Every picture is decoded by a process of its own, which may use
30 seconds and 2 GB of memory, so a damaged or crafted file cannot end the shell. Small
stills are kept in `vision/` in the shell's data folder, readable by the phone's user only,
and removed with their picture.

**Camera:** Vision takes photos into `Pictures/Camera` and records videos with sound into
`Videos/Camera`. It uses the cameras that a phone's own camera service offers, and
otherwise any camera that GStreamer finds through libcamera or V4L2. It stops when
another page or app takes the screen, and completes a recording first. Vision's service
shows what the camera sees in a window of its own over the page, so the shell does not have
to paint it. **On the OnePlus 12 the front camera and the main back camera work in Vision**
(see [the cameras](oneplus-12-linux-bringup.md#the-cameras)). There is no flash, focus,
zoom or exposure control.

**Web:** Beacon draws its own controls, and WebKitGTK the pages, in a window that lies on the
shell's. Every page has a sandboxed process; the four used last are kept awake. READ shows
an article as plain text, without pictures, drawn by the shell. It is bright when the page
looks like an article.

Beacon blocks what EasyList and EasyPrivacy name, inside WebKit, before anything is sent. It
fetches both lists from easylist.to when it is first opened, and again after four days, only
while it runs. Until they are there it blocks 73 well-known advertisers and trackers from a
list of its own. Rules that WebKit's format cannot say exactly are left out. Cookies of other
sites are refused, and links lose parts such as `utm_source` and `fbclid`. Pages are asked
for with https; one without it opens only after a warning, and one with a wrong certificate
not at all. Location, camera, microphone and notifications are always refused, and WebRTC is
off. Nothing is written into Downloads before the user agrees.

Beacon has no history. Ten minutes after it was left, unless a page plays sound or a
download runs, it closes its pages and deletes what sites have stored; FORGET EVERYTHING NOW
does so at once. If the phone goes off before that, the data stays on the disk until Beacon
is next opened, and is deleted then. STAY SIGNED IN spares one site. Saved pages and the
choices for sites are kept in `beacon/beacon.json` in the shell's data folder. Beacon sends
nothing but what pages, searches and the two lists need. The search service is DuckDuckGo,
Startpage or Mojeek, and gets the words only when they are entered.

A swipe inwards from either edge of the screen goes back. If a page cannot be opened, its
address stays, to be tried again, and Back returns to the page from before.

There is no WebAuthn, no saved password, no extension and no protected video, and a page
cannot be searched yet. Drawing, typing, blocking and forgetting passed on a PC, on a local
site and a few real ones. On the OnePlus 12 a page that the phone served to itself was there
0.6 seconds after another app had sent its link, and a second one after 0.3; a page of text and
pictures scrolled at 35 to 47 pictures a second. Real sites, touch and signing in to online
accounts through Beacon are not verified there.

**Maps and directions:** Compass opens on a live map, at the user's position once it is known, and until
then where the map was last or at the part of the world that the clock is set to. Nothing has to be
downloaded first. With **LIVE MAP AND SEARCH** on, as it is at first, it asks these servers, and none
needs an account or a key:

| Server | For | What it learns |
|---|---|---|
| OpenFreeMap | the map, in vector tiles | which part is looked at |
| Photon (komoot) | search, and the address of a spot | the words, and roughly where the map is |
| Overpass | kinds of places, opening hours, telephone | the place that is tapped, or where is searched |
| Valhalla (FOSSGIS) | ways by car, bicycle and on foot, speed limits | where a way begins, stops and ends |
| Transitous | public transport, only when TRANSIT is chosen | the beginning, the end and the time, and this project's address |
| Qualcomm (xtracloud.net) | where the satellites will be in the next days, once a day | nothing; the file is the same for everybody |
| beaconDB | the position while no satellites are heard, only after the user has agreed | the addresses and the strength of up to 20 Wi-Fi networks nearby |

Each of them also sees the internet address. They are free services that ask for fair use, so Compass
asks Valhalla at most once in 1.1 seconds, sends only the last of several quick searches, and keeps up to
250 MB of the map for 20 days. Before TabulaOS is given to more people, it needs servers of its own or
contracts. With the switch off, or without a connection, Compass uses the regions on the phone and the
parts of the live map that were seen before. FORGET THE PARTS I LOOKED AT deletes those.

**Regions for offline use** are made on the phone. Compass lists the regions that Geofabrik cuts out of OpenStreetMap, fetches the data of the chosen one, checks it
against its published MD5 sum, makes the map from it, and deletes the download. On a PC with two
cores, 12 MB of a dense city took 1.3 seconds and became 9 MB; an artificial 144 MB took 21 seconds.
Making a map needs about nine times the download in memory, so a region that the free memory
cannot hold is refused before it is loaded: on the OnePlus 12, expect that from about 500 MB to 1 GB on.
An update loads the whole region again. It does not run by itself.

The shell paints the map itself, dark or light, in a thread of its own. It searches places,
streets, house numbers and coordinates, and lists fuel, chargers, food, parking, shops, cash,
pharmacies and toilets around the user or beside the way. A place shows its opening hours, address,
telephone and website where OpenStreetMap has them; hours that say more than weekdays and times are
shown as they are written.

Ways by car, bicycle and on foot know one-way streets, banned turns, barriers and private roads, and
go on from one map into the next. Up to three are offered. A way can have nine stops, which can be put
into the best order as the crow flies, and avoid tolls, motorways and ferries. While a way is
followed, the map turns with the user, turns are announced in English, and lanes, exit numbers, the
speed and its limit are shown where the data has them. A new way is found four seconds after the user
has left the old one. This goes on behind other apps, and Home's slate shows the next turn. Two fingers
zoom and move the map; X11's pointer follows only one, so Compass listens to the touches itself while the
map is shown. A double tap, a double tap with a slide, and two buttons zoom too. Distances are in
miles where the clock's zone says so, until the user chooses.

**Live traffic** is off until the user enters a key of their own for TomTom. Then TomTom gets the ways
by car that are looked at, and every four minutes the rest of the one that is driven with up to two
others. Compass shows where it is slow, looks for a way around it, and offers a faster one if it saves
two minutes. The key lies in `compass/compass.json`, which only the user can read. **Public transport**
comes from Transitous, for each journey or place whose departures are asked for. Its policy wants open-source,
non-commercial projects that publish their code under an open licence; TabulaOS has assigned none
to its own code yet, so until then this is for light testing only. It also wants to be asked before
more than about 720 journeys a day.

There is no height, no satellite picture, no street photographs, no reviews, no live guidance inside
buses and trains, and no colour of traffic on roads beside the way.

**The position** comes from the modem's satellite receiver, once a second, and
only while the map is on screen or a way is being followed. Other programs are not told of it, and the modem
locks the receiver again when Compass stops. While it is open, the network still may not use it. No position, way or search is written to the disk or a log, and but for the
services above, none leaves the phone; what was searched for is forgotten when Compass is left.
`compass/compass.json` in the shell's data folder keeps the saved places, the settings, the key, and to
about a kilometre where the map was last. `compass/tiles` holds the parts of the live map. Geofabrik learns which region is fetched, and when.

Building, painting, searching, finding the way and guidance passed on a PC with real data of
Utrecht, Monaco, Baltimore, Andorra and Liechtenstein and a pretended receiver and library. Of 200 ways through Utrecht, 198 were the same after the city was cut
into two maps. Traffic and public transport passed against servers that only pretend to be TomTom and
Transitous, after their documentation.
On the OnePlus 12, Compass asks the modem's location service itself. On 2026-12-31 the receiver ran and
heard three satellites indoors, too few for a position. How long the first one takes outdoors without
help was not verified. Neither are the real servers of Geofabrik and TomTom.

Satellites are faint indoors, and a receiver that does not know where they are has to read that from
their own signals, for which these are too weak. So Compass gives it the same file with predicted orbits that Android uses. On
2027-01-01 the phone's receiver took it and called it good for seven days; before, it had none. Indoors it then heard one to four
satellites at 18 to 33 dB-Hz and still found no position in four minutes. What works indoors is Wi-Fi: after eight seconds without a position, Compass
asks once whether beaconDB may be told which networks are nearby. Left out are hidden networks, those whose name ends in `_nomap`, and
those with made-up addresses. Nobody is asked again at the same place for half an hour. Such a position is as good as what
others have recorded there, and where nobody has, there is none. It is shown with its circle and used for search and ways, but never for
turns. It also goes to the receiver, which then knows what to listen for. This passed against a pretended server and receiver; the real
beaconDB has not been asked from the phone.
On 2027-01-01 the live map, search, places, ways and speed limits answered the OnePlus 12 from their real
servers in 0.2 to 1.2 seconds, for places in Vaduz. Transitous answered a PC in about one second
for Zurich, Bern and New York. Test fingers sent through the touchscreen's device
zoomed the map at more than 30 pictures a second; real fingers are not confirmed yet.

**Calendar and time:** Chronos shows the calendars of Evolution Data Server, where GNOME Calendar kept
its events as well, so they are still there. They hold what was entered on the phone, the birthdays of
Courier's contacts, calendars that are followed by their link, and those of online accounts such as
Google or Nextcloud, which are synchronized in both directions. Events can last
minutes or days, repeat with or without a last day, have a place, notes and a reminder, and go to any
calendar. One day of a series, the days from there on, or all of them can be changed and deleted. Rules
of repetition and reminders that only other apps can make are shown and kept. An event from another time
zone stays in it. A place opens in Compass, a link in Beacon. A `.ics` file shows what is in it before
any of it is added. Events cannot be searched, and nobody can be invited or answered from here; the
guests that other apps have put on an event stay on it.

World clocks know about 4,300 cities of GNOME Weather's library and change with their zones; all of
them can be moved by hours to find a time for a call. Alarms have days of the week, a name and a time
to snooze, and can skip once. Up to 50 timers run side by side. They count the time since the phone
was started, so setting the clock does not move them; after a restart only the clock is left to go by.
The one on screen shows tenths of a second, and its alert is asked for at the moment that it ends, not
at the next full second. The stopwatch goes on while nobody looks.

The alarm and timer of Old Clock, the events of Old Calendar, and the alarms and cities of GNOME
Clocks are taken over once. GNOME Calendar and GNOME Clocks are no longer installed. An alarm is for
the time of day: a clock that is set forward past it can skip it, and one that is set back does not
repeat it.

Calendars, series, files and a followed link passed on a PC against a real Evolution Data Server.
On 2027-01-01 Chronos ran on the OnePlus 12 with its calendars: an event was added and deleted again, and a
timer showed its alert in time, played its sound with the speaker muted, and ended with STOP. The sound has not been heard by anybody
there yet, and no online account has been synchronized.

**Calculator:** Abacus opens as it was left. The pocket calculator works from left to right, as those
made of plastic do: 2 + 3 × 4 = is 20, and the line above the number says so. It has percent, a root, a
memory and a paper tape whose results can be tapped to go on with them.

GRAPHING turns it into a calculator like a TI-89. Answers are exact, with a decimal value below, or
decimal throughout. It solves equations and systems of them, factors, expands, differentiates,
integrates, finds limits and sums, solves differential equations, and knows matrices, lists, complex
numbers, units, distributions and loans: about 110 functions, all in a catalog with their help. Values
and functions can be stored. A calculation that takes long can be stopped, and ends itself after a minute.

It draws up to twelve things at once, and tells from how they are written what they are: y from x, polar
curves, curves from t, sequences, differential equations with their directions, equations and regions in
x and y, points, and surfaces that turn under a finger. A finger moves the graph, runs along a curve or
measures an area; zeros, extremes and crossings are marked and can be tapped. There are tables, and
statistics with seven kinds of curves fitted to points.

There are no programs as in TI-BASIC, no geometry and no spreadsheet. Where SymPy is missing, numbers,
graphs, tables and statistics still work. A graph is zoomed with two fingers, with
buttons or with two quick taps. GNOME Calculator is no longer installed. On the OnePlus 12 its algebra
begins in 0.2 seconds and answers simple questions in less than that, and a graph follows test fingers at about 30 pictures
a second. Real fingers are not confirmed yet.

**Offline knowledge:** Almanac shows packs from the Kiwix library. Nothing is installed at
first; GET THE ESSENTIALS fetches Wikipedia in Simple English, Wikivoyage and WikEM, about
1.7 GB. Shorter introductions, Appropedia, the World Factbook and the NHS medicines can be
fetched one by one. Only the storage limits them: 500 MB of it stay free. The OnePlus 12
has 472 GB for the files of the user. Packs have no pictures. WikEM is written by emergency physicians for each other and does not replace a doctor.

**WikEM is the edition of June 2020**, 17 MB, from the Internet Archive, with a fixed
SHA-256. The Kiwix library withdrew its newer one in October 2026; that had grown to 347 MB by
machine translations. Almanac shows the date, and takes a newer edition if the library offers
one again. Doses and guidelines may have changed since.

Search finds titles and other names of a page while typing, then words in the text. Links
between Wikipedia, Wikivoyage, WikEM and Appropedia lead into the installed pack; links to
other websites are plain text. Any ZIM file put into `almanac/` in the shell's data folder
is shown too, also old ones that are compressed with XZ.

A download can be paused and goes on where it stopped, also after a restart. It is used
only if its SHA-256 is the one that the library publishes, and an update replaces the old
pack only then. **The library has no partial updates, so an update fetches the whole pack
again**, and needs room for both for a moment. UPDATES in PACKS sets when Almanac looks for newer
editions (every day, week or month, and the day and hour) and when it fetches them: right
after looking, at an hour of their own, or only by hand. At first it looks on Sundays at 3 AM
and fetches at once. What was missed while the phone was off is made up for afterwards. A
metered connection is never used for it; fetching by hand on one asks first. On a PC the packs of Wikivoyage and the NHS medicines came
from the real Kiwix servers, and their pages were searched and read. On the OnePlus 12 only
asking the library for its packs has been tried. Saved and recent pages are kept in
`almanac/library.json`.

**Notes:** Folio keeps every note as a file in `Documents/Folio`: Markdown (`.md`, `.markdown`) or
plain text (`.txt`). There is no account, database or format of its own, and nothing is sent anywhere.
Files and folders that other programs put there appear too. Notes in `Drafts` are drafts, which show
how many words they have. A note with a line such as `- [ ] Milk` is a checklist. Only which notes are
pinned is kept apart, in the shell's state.

A note opens to be read. A tap ticks a task, follows a link, or begins to write at that line. Links lead
to other notes, or to the app for the web, email, calls, texts or places. Raw HTML is shown as text and
pictures only by their description. While writing, Enter goes on with a list, and buttons over the keyboard
make tasks, lists, headings, bold and italic. A finger scrolls the text, and selects once it has rested on
a word.

What is typed is saved after a second or two without a key, every eight seconds at the latest, and when
Folio is left. A file is replaced in one step and keeps its line ends and rights. If another
program has changed it meanwhile, its version stays and Folio's becomes a second note, "(from Folio)". A
new file is named after its first line and readable only by the user. DELETE moves a note to the trash that
Vision uses; BRING IT BACK stays for 12 seconds. Files up to 2 MB can be read and up to 200 KB changed,
because the text field lays out the whole text for every letter. Files that are not UTF-8 are only counted.

**Gnote** is no longer installed. At its first start Folio copies Gnote's notes as Markdown, with their
dates, and leaves Gnote's own files alone. Text with a tab shows a small box for it while it is written;
the tab itself is kept.

**Weather:** Cumulo shows the weather now, warnings, the next hours as a curve, ten days and details such as
the wind, the sun, the UV index and the air, for up to 20 places. A tap on a day shows its hours. Forecasts, air and
places come from Open-Meteo; its free service is for uses that earn no money. Warnings come from the National Weather
Service, and only for the United States. The servers learn a place to about a kilometre and no name.
Nothing asks where the phone is until HERE is tapped; that sends the internet address to ipwho.is, and the answer is rough.
The last forecast is kept and says how old it is. While Cumulo is on the screen it is renewed after ten minutes, otherwise
after 30. A new severe warning is a notification that stays until it is tapped.

**Files:** Citadel opens on places: the user's folders, the trash and USB drives. Files can be
searched by name, sorted, chosen, copied, moved, renamed, shared by email, compressed and thrown away. Nothing is
ever replaced: a newcomer with a name that exists gets a number. A copy and an unpacked archive have a hidden name until
they are complete. What was deleted can be brought back from the trash, which Vision and Folio use too; DELETE FOR GOOD
asks for a second tap. ZIP, TAR, GZ, BZ2, XZ, ZST, 7Z and RAR archives can be looked into and unpacked, each into
a folder of its own. Nothing in an archive is written outside of that folder. Citadel makes ZIP files.
Archives with a password cannot be opened.
A USB drive has EJECT at its row, which writes everything to it first.

Texts, tables and office documents can be changed and saved. Citadel asks before changes are lost, and when something else has
changed the file meanwhile. In office documents the words of paragraphs and the contents of cells can be changed; the rest of the
file stays as it was, and the pages show what was saved last. Old Word, Excel, PowerPoint and RTF files are copied into a new form
first. Office documents with a password cannot be opened; PDF files with one can, and PDF files cannot be changed. Files that come
from others are read in a closed room without the network or the user's other files.

**Remus:** Remus keeps its identity, its contacts and everything written in the keyring, as the GTK client before it did,
and uses the same entries. Messages reach saved contacts who are away through a relay with a mailbox, and otherwise, like posts and calls, while both are connected,
through the relay or directly over IPv4. Remus stays reachable in the background once the keyring is open. See the README for what was tested. It has not been independently security reviewed.

**Settings:** Wi-Fi joins open networks and those with a password, with WPA2 or WPA3, also hidden ones, and keeps them. Networks with a
name for each user (WPA Enterprise), and those with WEP, are refused. Bluetooth shows the number of a pairing and asks
before it agrees. Email accounts at any provider with IMAP, Nextcloud's calendar and contacts, and calendar servers with CalDAV, are added in Settings itself;
the password is tried over an encrypted connection first and kept in the keyring. To find a mail server, only the part of the
address after the @ is looked up. A new time zone counts at once, and alarms keep their hour. Google's sign-in has not been
tried with a real account. Microsoft accounts cannot be added: the service that GNOME Online Accounts 3.50 asks whose account it is
no longer answers.

On 2027-01-01 Folio, Cumulo, Citadel, Remus and the new Settings were tried in a simulated phone on a PC. That run had stand-ins
for Wi-Fi, Bluetooth and the modem, and a second Remus beside the first.
The same day they ran on the OnePlus 12. There a tick in a checklist reached its file, an archive was unpacked, a forecast came, and Settings
changed the brightness, the volume and mute and listed the Wi-Fi networks. These were simulated touches and requests. Remus
opened and asked for the keyring; its messages and calls were not tried on the phone with this version. Citadel's helpers showed
PDF, Word and Excel files there and unpacked 7Z and RAR archives.

## Data, networking and security

- Shell state defaults to `$XDG_DATA_HOME/mobile-os-shell` or
  `~/.local/share/mobile-os-shell`; `MOBILE_OS_DATA_DIR` can override it.
  Old application data is not
  automatically migrated or deleted.
- NetworkManager keeps the passwords of joined Wi-Fi networks, readable for root only. Enterprise networks
  require an already-provisioned profile.
- Browser web processes use the WebKit bubblewrap sandbox in the tested VM.
  X11 client containment itself is not a general application sandbox.
- Hardware actions use narrowly scoped polkit permissions for the phone's
  user; missing services, authorization or drivers produce errors.
- A manual userspace update script checks an expected SHA-256 and AArch64 ELF
  and supports shell-binary rollback. This is not a complete signed OTA,
  kernel update or device recovery system.
- Full-disk encryption, verified boot and an end-to-end device security model
  have not been established for this port.

## The OnePlus 12 port

| Area | State |
|---|---|
| Installation | By hand, beside LineageOS. TabulaOS uses boot slot A and a part of `super` that Android leaves free. Slot B stays LineageOS, as the way back. The bootloader is unlocked, and slot A starts without verified boot |
| Start | After three starts that did not reach Home, the phone goes to its bootloader instead of trying again. With a boot image from 2026-12-29 or later, which has not run on the phone yet, it does so also after three crashes soon after Home, and it checks its file system at every start |
| Drivers | The phone's own kernel modules, firmware and calibration files, which are not in this repository |
| Protection of the phone | The partitions with its identity are read-only while the modem runs. The loudspeakers do not play without the amplifiers' feedback. Sound or the modem is left out of the next start if it crashed the phone |
| Cameras | Android's own driver and camera service, read from slot B. The service runs in a sealed corner: its own file tree and processes, no network, no modem, only the camera devices, few privileges, and none of the files that the phone maker's drivers put into `/proc`. Both cameras work in Vision |
| Graphics chip | Adreno 750, through Android's kernel driver (KGSL) and a Mesa with a small patch, built by `os/oneplus12/graphics/build-mesa.sh`. Only the shell uses it. A start that crashes before Home has settled is followed by one without the chip |
| Sensors | The audio processor runs them, and `os/oneplus12/sensors` asks it. At the ear the screen goes dark in a call and takes no touches; the brightness can follow the light; Compass turns with the phone |
| Bluetooth and NFC | The chips' firmware comes from the phone's own partitions. Bluetooth stays as it was at the next start. NFC reads links and texts from tags, only with a lit screen, and opens a link only after a tap |
| USB drives | FAT, exFAT, NTFS, ext4 and F2FS open by themselves under `/media`, where no program can be started from them. Citadel lists them and lets go of them |
| Missing | The fingerprint reader, which works only with the phone maker's closed programs, calls over Bluetooth, open drivers for the cameras, standby, a screen lock, encryption of the storage, and an updater |

See [OnePlus 12 Linux bring-up](oneplus-12-linux-bringup.md) for detailed
evidence, source revisions, hardware constraints and recovery precautions.

The separate [interface prototype](ui-prototype.html) illustrates the intended
visual direction using sample data.
