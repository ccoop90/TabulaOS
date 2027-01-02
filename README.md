# TabulaOS

A native ARM64 Linux mobile OS project with a portrait-oriented shell written
in Rust and Makepad, native Linux applications, and an experimental OnePlus 12
CPH2583 (`waffle`) port. Tabula Remus is the planned communications product for
TabulaOS and Android. First-party interfaces, including Remus on Android, should
follow Tabula's flat, dark gray visual design while respecting platform
accessibility and system permission dialogs.

**Development prototype.** TabulaOS starts natively on its developer's OnePlus 12, next to
LineageOS, which stays installed as the way back. Do not put it on a phone that you
need: the installation is manual, and important parts are missing. The virtual
phone is a test environment, not proof of working phone hardware. The userspace
does not include an Android framework, Android apps, or Android system services.
The handset kernel is Android-derived for device-specific support.

**Do not rely on TabulaOS for emergency calls.** Nobody has tried one yet.

**Do not install updates of the LineageOS beside it.** Android writes an update to the other
slot, and that is where TabulaOS is. It can destroy TabulaOS and your files in it.

## Documentation

- [OS specification sheet](docs/mobile-os-spec-sheet.md)
- [OnePlus 12 bring-up and safety gates](docs/oneplus-12-linux-bringup.md)

## What works on the OnePlus 12 (2027-01-01)

| Part | State |
| --- | --- |
| Start, display, touch, on-screen keyboard, buttons, battery level | Work. The graphics chip draws the shell, through Mesa's Turnip |
| Wi-Fi | Works, also with WPA3 |
| Speaker, music, volume keys | Work |
| Calls with sound, and texts | Work over LTE. Tried with one carrier |
| Mobile data, the ringing tone, alarms, lighting a dark screen for a call or an alarm, switching off | Written, not tried on the phone yet |
| Cameras | The front camera and the main back camera work in Vision, with Android's driver and camera service in a sealed corner of Tabula. Videos have sound, in step with the picture. See [the cameras](docs/oneplus-12-linux-bringup.md#the-cameras) |
| Satellite positioning | The receiver runs, gets predicted orbits as Android does, and hears satellites; a position outdoors is still to be confirmed. Indoors, Wi-Fi can find the phone |
| Bluetooth, sensors, NFC, USB drives | Their drivers run: see [the other parts](docs/oneplus-12-linux-bringup.md#the-graphics-chip-bluetooth-sensors-nfc-and-usb-drives-2027-01-01). No headphones, tag or drive has been tried yet |
| Fingerprint reader, flash | Not used. The reader works only with the phone maker's closed programs |
| Standby, screen lock, encryption of the storage | Missing |

The [bring-up log](docs/oneplus-12-linux-bringup.md#native-boot-status-2026-12-27) has the details.

Private firmware, device captures, boot images and rootfs archives are not
included in this source repository.

## Source layout

- `src/`: Rust shell, navigation, settings and native-client integration.
- `src/zephyr/`: Tabula Zephyr, the built-in music player.
- `src/courier/`: Tabula Courier, for calls, texts, email and contacts. Its
  service, `scripts/courier-service.py`, talks to ModemManager, mail servers and
  the address book.
- `src/vision/`: Tabula Vision, for photos, videos and the camera. Its service,
  `scripts/vision-service.py`, runs the camera and looks into videos with GStreamer.
- `src/almanac/`: Tabula Almanac, for Wikipedia, Wikivoyage and field references without
  a connection. It reads ZIM files. Its service, `scripts/almanac-service.py`, searches
  them with Xapian and fetches them from the Kiwix library.
- `src/beacon/`: Tabula Beacon, the web browser. Its service, `scripts/beacon-service.py`,
  shows the pages with WebKitGTK, and `scripts/beacon-filters.py` turns filter lists into
  WebKit's rules. `scripts/beacon/` holds Mozilla's Readability 0.6.0 (Apache License 2.0),
  unchanged.
- `src/folio/`: Tabula Folio, for notes, checklists and drafts. Each is a Markdown or
  plain-text file in `Documents/Folio`. `markup.rs` turns Markdown into the page that
  Almanac's reader draws, with Makepad's copy of pulldown-cmark.
- `src/compass/`: Tabula Compass, for maps and directions. It opens on a live map of the
  world; search, opening hours, ways and public transport come live too. Regions can be
  put on the phone to do the same without a connection. It paints both kinds of map itself. Its
  service, `scripts/compass-service.py`, asks the servers (OpenFreeMap, Photon, Overpass,
  Valhalla at FOSSGIS, Transitous), fetches regions from Geofabrik, asks the modem for the
  position and speaks the directions with eSpeak NG. Live traffic by TomTom needs a key.
  Indoors, beaconDB finds the phone by the Wi-Fi networks around it, if the user agrees.
- `src/chronos/`: Tabula Chronos, for the calendar, world clocks, alarms and timers, and the
  calendar zone on Home. Its service, `scripts/chronos-service.py`, reads and changes the
  calendars of Evolution Data Server. `scripts/clock-service.py` rings its alarms, timers and
  reminders, whatever the shell does.
- `src/abacus/`: Tabula Abacus, a pocket calculator that can be switched to a graphing calculator
  with algebra. It works out curves, tables and statistics itself. Its service,
  `scripts/abacus-service.py`, does the algebra with SymPy.
- `src/cumulo/`: Tabula Cumulo, for the weather. Its service, `scripts/cumulo-service.py`, asks
  Open-Meteo for forecasts, the air and places, and the US National Weather Service for warnings.
- `src/citadel/`: Tabula Citadel, for the files of the phone and of USB drives. It shows and edits
  texts, tables and office documents, and shows PDF files. Its service, `scripts/citadel-service.py`,
  unpacks and makes archives and changes office documents (`citadel_office.py`);
  `scripts/citadel-pages.py` paints pages with Poppler, after LibreOffice has turned office documents
  into PDF. Both read strangers' files in a closed room (`citadel_box.py`).
- `src/remus/`: Tabula Remus on TabulaOS, for messages, posts and calls with saved contacts. Its
  service, `scripts/remus-service.py`, keeps the identity and the contacts in the keyring, and
  `scripts/remus_call.py` carries the sound of calls with GStreamer.
- `src/settings/`: the settings. `scripts/settings-service.py` talks to NetworkManager, BlueZ,
  ModemManager, PulseAudio, logind and GNOME Online Accounts for them. It signs in to Google on
  Google's own page in Beacon and hands the account to GNOME Online Accounts.
- `src/trash.rs`: the trash that Vision, Folio and Citadel share.
- `src/keyboard/`: the on-screen keyboard, with corrections, next words, glide typing and
  emoji. `english.zst` is made by `os/keyboard/make-words.py` from the English word list of
  Android's LatinIME (Apache License 2.0), counts of neighbouring words in the sentences of
  [Tatoeba](https://tatoeba.org) (CC BY 2.0 FR) and Unicode's list of emoji (Unicode License).
- `crates/remus-core/`: experimental, transport-independent Remus session
  building block.
- `crates/remus-native/`: Linux transport and backend for authenticated sessions,
  directly over TCP or through the relay.
- `crates/remus-android/`: native Android bridge to the Remus core.
- `apps/remus-android/`: experimental Android local-Wi-Fi messaging and calling app.
- `scripts/`: native-app host, handoff, hardware helpers and the virtual-phone launcher.
- `os/virtual-phone/`: ARM64 virtual-phone image and session tooling.
- `os/oneplus12/`: the phone's start, session and installers, and the preparation
  of its pinned sources, kernel, boot image and rootfs. `audio/` is the speaker and
  the sound of calls, `modem/` calls, texts and mobile data, and `camera/` the cameras.
- `makepad/`: Makepad source snapshot, including the local integration changes.
  Upstream base: `https://github.com/makepad/makepad`,
  revision `71c9ddcbb9c01dd208f99621fdd71024a5d35c65`.

Android and native Remus share the release name in `REMUS_VERSION` while
remaining separate platform projects. When releasing, update that file and the
native crate's package version together; both builds enforce the match. The
Android `versionCode` is managed independently and must increase on releases.
Matching version names do not yet imply feature parity.

The published source snapshot excludes build outputs, downloaded binaries,
nested duplicate checkouts and machine-specific editor configuration. It
retains third-party license and attribution files. No license is newly assigned
to the project-owned code; dependency licenses remain applicable.

## Development

### Try it inside LineageOS

Before the native start, the shell ran inside LineageOS, in an ARM64 Ubuntu userspace in
Termux. This still works where it is set up. Open Termux and run:

```sh
~/bin/tabulaos
```

Termux:X11 opens the shell. Use Android's Home gesture to leave it running;
to stop it, return to Termux and press **CTRL**, then **C**. The launcher
requires the installed `tabulaos` PRoot container, Termux:X11 and the runtime
packages described in the [bring-up notes](docs/oneplus-12-linux-bringup.md).
It is not a standalone OS installation and does not replace Android.

### What Home shows

The Slate home screen shows the local clock, next local event and weather,
with a slate for every app. There is no other list of apps.
The Remus tile opens Tabula Remus. Its cryptography is in a program of its own, which must be
installed separately as described below.
The Zephyr tile shows the current track. The Courier tile opens Tabula Courier for calls,
texts, email and contacts, and shows a call in progress, missed calls, and new texts and
email. The Settings tile opens Settings, and shows the state of Wi-Fi, the mobile signal,
mobile data, roaming, Bluetooth, NFC and airplane mode. The Vision tile opens photos,
videos and the camera.
The Almanac tile opens the offline library; its slate shows the page read last.
The Folio slate opens the notes, and its NEW NOTE button a new one with the keyboard. Once a
note is pinned, the slate shows its title and how much of its checklist is done.
The Beacon tile opens the web browser, and so do links in other apps.
The Compass tile opens the map, and so do links to places in other apps; its slate shows
the next turn while a way is being followed.
The calendar zone on Home is a part of Tabula Chronos: a tap on a day opens that day, one on
the next event opens the event, and one on the alarm or timer at its top right opens these.
The large clock opens the world clocks. Calendar files and `webcal:` links in other apps open
Chronos too.
The weather on Home comes from Tabula Cumulo and opens it. The Citadel tile opens the files, and so do
folders and archives in other apps.
The Abacus tile opens the calculator as it was left, as the pocket or the graphing one. Chronos and
Abacus have slates on Home as well.

### Build and test

For the shell on a supported desktop with Rust and the platform dependencies:

```sh
cargo check
cargo test
cargo run --bin mobile-os-shell
```

The independent Remus core experiment can be tested on the host with:

```sh
cargo test --manifest-path crates/remus-core/Cargo.toml
cargo test --manifest-path crates/remus-native/Cargo.toml
```

For the optional relay protocol test, start an isolated Java relay on loopback,
set `REMUS_TEST_RELAY_PORT` to its port and `REMUS_TEST_RELAY_CA` to its test
CA certificate, which must name only `localhost`, then run (the Python suites
also use an isolated emulator when `REMUS_TEST_ANDROID_SERIAL` is set; the calls
need its Wi-Fi):

```sh
cargo test --manifest-path crates/remus-native/Cargo.toml --test relay_interop -- --ignored
/usr/bin/python3 scripts/test-remus-call.py -v
/usr/bin/python3 scripts/test-remus-service.py -v
```

### Tabula Remus on TabulaOS (experimental)

Remus in the shell supports text messages, voice calls and a contact-only
seven-day feed. Both people must manually verify each other's identity codes,
save each other as contacts, and connect over IPv4 or use the same automatic
relay. Up to 500 recent messages and 500 feed posts (each within a 256 KiB cap)
are saved with the identity in the system keyring. Everything together may take
512 KiB. When there is not enough room, the oldest items of whoever fills the most
go first, so no contact can push out what the others wrote.
Feed posts are encrypted separately for every saved contact and retained in a
bounded local outbox even when disconnected. Delivery is retried until
acknowledged while each contact is connected; Android peers can also deliver
their queued feed posts to the native client. Text messages are queued for up to
24 hours, also while connected; their history shows waiting, sent,
delivered, read, or not delivered, and a message that got lost with the connection is sent again.
Only contacts whose version knows no queued messages get live ones, which are
not confirmed.
Without a connection a message waits, and its bubble says so. A message that was not delivered in
time can be sent again with a tap. A later authenticated receipt can still update its status.
With a relay that has a mailbox (`REMUS_MAILBOX_DIR`), a message to someone who is away is left
there, sealed, for up to 24 hours and arrives when they are back; its bubble says Sent until the
receipt comes. Both people must have saved each other and opened Remus once with that relay. The
relay then learns the contact list as well as who writes to whom. A relay without a mailbox, as the
default one is so far, is never told the contacts, and messages wait on the phone until both are
connected. Feed posts always need a connection. The service runs in the background once there is an
identity, unless REACHABLE IN THE BACKGROUND under ME is off; it looks into the mailbox every 15
seconds during a conversation and every minute otherwise, and restores a relay connection that was
lost. After a start it does not ask for the keyring's password: it waits until the keyring is open.
An incoming call opens Remus.
A call can be started without a connection. Remus then rings as soon as one is there: it asks the relay
for the contact for up to 90 seconds, and leaves the wish to talk in the relay's mailbox if it has one, so that the
other phone connects by itself. If two call each other at once, they are joined. A call that did
not get through shows as missed at the other end the next time the two have contact. Without a
mailbox on the relay, a contact whose Remus is not connected to it cannot be rung.
Remus on TabulaOS does not send read receipts.
Queued items lack recipient forward secrecy: later compromise of a recipient's
identity key may expose previously recorded queued items.
Relay mode verifies the relay's TLS certificate and hostname and exposes the
contact identities and connection metadata to the relay. The local relay path
has been tested with native and Android emulator peers, not physical devices.
Native voice calls use GStreamer WebRTC with Opus, DTLS fingerprinting, ICE
candidate restriction to the selected direct IPv4 address, mute, hangup, and
decline support. The microphone opens, and the contact is heard, only after the
certificate of the media connection has matched the fingerprint that came over
the authenticated session. A call that is not answered within 45 seconds, or
not connected within another 45 seconds, ends. Relay calls use TURN credentials
returned by the authenticated relay and relay-only ICE candidates. Automated
tests check that both sides hear each other over a direct connection, also with
the Android app in an emulator. Real sound, calls through TURN and calls with a
physical Android phone have not been checked with this version. Moto-to-OnePlus Android tests passed encrypted messaging and
public relay/TURN WebRTC calls in both directions, plus direct Wi-Fi media. It
uses the experimental shared Remus core and has not been independently security
reviewed; do not use it for sensitive messages.
On Android, the invitation screen shows the device's public identity code and
the contacts screen can add a verified code manually. For a direct session,
select the contact on Android, open Settings and Advanced settings, reset the
automatic connection, and choose Listen or Connect with the matching address
and port. Android direct mode requires both devices on the same Wi-Fi subnet.

Its service needs Python 3, the Python GI bindings, the Secret 1 and
GStreamer 1.0 GI typelibs, the GStreamer base/good/bad and libnice plugins,
PulseAudio, the `python3-qrcode` package, system TLS CA certificates, a private
`XDG_RUNTIME_DIR`, and a Secret Service keyring. On native OnePlus builds,
use the keyboard inside the keyring prompt to create or unlock it. If the prompt was
cancelled, Remus offers to try again. **ME** shows the code of the phone as text and as a
picture that Remus on Android can scan. New contacts are added with such a code:
raw key codes and Android Remus v1/v2/contact/invitation payloads are accepted.
Only saved contacts can be connected, and there can be 500 at most. The identity, contacts, and bounded message
history are stored in the keyring; losing it can permanently lose them. Existing
key-only identities are preserved when contacts are saved.
Build and install the transport on the target Linux architecture, choosing a prefix on the
shell's `PATH`:

```sh
cargo build --manifest-path crates/remus-native/Cargo.toml --release --locked
sh crates/remus-native/install.sh "$HOME/.local" \
  crates/remus-native/target/release/tabula-remus-transport
```

Add `$HOME/.local/bin` to `PATH` when using this prefix. Existing OS images do
not yet package the transport automatically. The installer checks that its
backend version matches `REMUS_VERSION`; it does not install dependencies.
For the phone, `os/virtual-phone/build-shell-arm64.sh` cross-compiles the backend
together with the shell. Both change together: raise the version when they do.

### Experimental Tabula Remus Android app

The prototype supports foreground text messaging and experimental voice calls
either directly on the same IPv4 Wi-Fi subnet or through a self-hosted internet
relay and TURN server. In relay mode, either peer can use mobile data or Wi-Fi.
It uses the experimental Noise core and contact codes verified in person; calls use
WebRTC media negotiated over the authenticated connection. **Its protocol and
implementation have not been independently reviewed; do not use it for
sensitive communications.** It does not interoperate with Briar or other
messaging applications.

On Linux x86_64, install JDK 17 or newer, the Android SDK platform 35, build
tools 35.0.0, NDK 27.2.12479018, Rust and the
`aarch64-linux-android` and `x86_64-linux-android` Rust targets. Set
`ANDROID_HOME` to the SDK directory and make `cargo` available on `PATH`.
From the repository root:

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo test --manifest-path crates/remus-core/Cargo.toml
cd apps/remus-android
./gradlew :app:assembleDebug :app:testDebugUnitTest :app:lintDebug
```

Experimental background messages are enabled by default and can be disabled in
Settings; an existing explicit choice to disable them is preserved. Android 13+
asks for notification permission. They use the configured server setup's relay, or the default relay if
no setup is saved; the mailbox has not been deployed on the default relay.
With the same updated app on both phones, messages are saved locally and retried
at most every 30 minutes for 24 hours over an established live connection.
Delivery requires a recipient receipt;
read means the recipient opened the conversation. Lost receipts are retried and
duplicate messages are suppressed. Both apps must connect; this does not wake
an offline phone. Older versions can display a compatibility notice and still
use unconfirmed live messages. An optional mailbox-enabled relay can also
deliver queued messages while the recipient is offline, but the default relay
does not provide this. Messages can show awaiting, delivered, read, expired, or
unavailable status. The envelope does not provide recipient
forward secrecy, and the protocol has not been independently security reviewed.
Do not use it for sensitive communications or production use.

Install the same updated `app/build/outputs/apk/debug/app-debug.apk` on each
Android 8.0+ ARM64 phone using `adb install -r` with the intended device
selected. Both devices must use the updated version for calls. This is a debug
build, not a production release.

The app opens to **contacts**. Use the horizontal **messages**, **calls**,
**contacts**, and **social** track or swipe across the content to switch views;
**Settings** remains at the top. The bottom action bar searches contacts or
conversations by contact name and starts a new contact, message or call.
Contacts have separate **Call** and **Message** actions; messages shows the
latest saved message for each conversation. Touch and hold a contact name to
pin up to three contacts, or to edit or delete a contact. Pins are stored with
the encrypted settings. New incoming messages show unread counts until their
entries are displayed in an open conversation; existing messages are treated
as read when upgrading. The social tab allows text posts to the contacts saved
at posting time. Posts are stored encrypted locally, shown for seven days, and
deleted from app-managed storage when Remus runs. Delivery requires both
updated apps to connect to each other; it does not use offline mailboxes and
is not guaranteed. Older clients do not receive posts. Recipients can copy or
forward posts, and deletion does not guarantee physical erasure.
Optional local call history is off by default. When enabled in Settings, active
calls and incoming alerts displayed by Remus are stored encrypted locally
and hidden after seven days. An unanswered alert is shown as missed when it
stops ringing; explicitly declined calls are shown as not connected. Calls that
do not reach the device cannot be recorded. Remus
removes expired entries when it opens or records another call. Disabling the
setting clears app-managed history; deletion is best-effort and does not
guarantee physical erasure.
It generates an identity on the device and automatically authenticates
to the Tabula Connect relay when connecting. No phone number, server setup code,
or server credentials are needed. Both phones must have this updated version.

Select **Invite someone** and have the other person select **Add contact**,
scan the code directly from your screen and save a name. They will
then see a return code for you to scan and name. The codes contain public
contact identities, not private encryption keys or server credentials; the app
does not display the identity values. A code can still be decoded, and a
remotely shared code does not prove who owns the identity. Tap
the other person's contact on both phones within two minutes to connect through
the relay; the initiator and listener roles are selected automatically. If that
connection fails, the open app retries the selected contact after 30 minutes;
tapping the contact reconnects sooner. Touch
and hold a contact to edit or delete it. Each app supports one active
conversation at a time.

Older invitation codes may contain reusable server credentials; keep those
codes private and do not share screenshots of them.

Send a message in each direction, then select **Call** beside the contact on one
phone and **Accept call** on the other. If the contact is not connected yet,
the call waits up to 45 seconds for them and can be cancelled. Its connection
setup and invitation retries run in the call foreground service, so the caller
can leave Remus or recreate the screen while waiting. The Call button
in the Calls tab can also retry a disconnected contact. Grant microphone
permission and notification permission when requested, and check audio in both
directions, mute, speaker routing, decline and hang-up. Once a call is established, its
foreground-service notification remains visible while the app is backgrounded;
tap it to return or use its hang-up action. Calls require enabled notifications
and end if those notifications are blocked. Incoming calls on an existing live
connection can notify a background recipient; tap the notification to open and
accept the matching call. Receiving a call without a live connection requires
the experimental transient listener and a relay supporting it (see below).
Active VPNs are not supported. Automatic contact sessions attempt to reconnect
when the default network changes or returns. Compatible peers also check for
unresponsive sessions; recovery can take over a minute. Physical testing with
both apps open verified Wi-Fi-to-cellular and cellular-to-Wi-Fi recovery and
subsequent messaging, but recovery is not guaranteed. Network-change reconnects
are deferred during active or pending calls, but an unresponsive connection can
still end a call; calls do not seamlessly switch networks. Connection retries
are separate from the 30-minute message retry
schedule. The previous direct local-Wi-Fi controls remain under
**Settings → Advanced settings**.

Each installation now saves its identity encrypted with an Android Keystore
key that Android does not export. The private key is decrypted into app memory
for use; hardware-backed protection is device-dependent. Backups and device
transfer are disabled. There is no identity backup or recovery: uninstalling,
clearing app data, or wiping the device permanently loses it. If the stored identity
cannot be opened, the app reports an error instead of silently replacing it.
Upgrading from the earlier ephemeral prototype generates a new identity once,
which peers must verify. Messages exchanged in the current version are saved
encrypted on the device, with older messages accessible in pages. The
conversation key is protected by Android Keystore and is not backed up; losing
app data or uninstalling the app loses the saved history. The local database
still reveals pseudonymous contact hashes and message ordering. Messages are
saved after transmission, so an interruption or storage error can prevent a
message from being saved. Message history from older versions cannot be
recovered. Outside a pending or active service-owned call, closing or recreating
the screen, including on rotation, still closes the live connection; background messages use a
separate experimental queue.
Contact names and
public keys and relay settings are saved in an Android Keystore-encrypted file;
there is no backup or recovery if the app is uninstalled or its data is cleared.
Two-way messaging over Wi-Fi has been verified by the user on two phones.
WebRTC call negotiation, pending-call backgrounding, notification answer and
hang-up, and TLS signaling with TURN-only media have been tested in an
emulator. Two physical Android phones have also passed instrumented encrypted
test-message exchange and TURN call connectivity on Wi-Fi and between cellular
and Wi-Fi. Normal saved-contact UI testing on physical Android 14 and 16 phones
also passed messaging, delivered/read receipts, offline queue persistence and
delivery after reconnect, calls in both directions, actual incoming-notification
taps and answers, decline, cancellation, and hang-up. The user confirmed clear
two-way voice audio. Mute and speaker controls, screen-off call survival,
content-free message notifications, and physical contact-code scanning were
also exercised. Exact 30-minute retry and storage expiry/paging checks passed
isolated instrumentation with controlled test data; no real-time 24-hour wait
was performed. Incoming notifications on an existing live connection work, but
calls to a recipient whose activity has exited still cannot alert them through
the current public relay. Secure-keyguard behavior and Wi-Fi without internet
remain unverified. Calls can
still end if connectivity is lost, the app is force-stopped, its process is
killed, or Android refuses to start the call service before the screen leaves
the foreground. Calls do not restart after process death. There is no emergency
calling. Circle, Tor, Bluetooth, Wi-Fi Direct and a complete native TabulaOS
client are not implemented. The Linux client supports direct live and queued
text, queued social-feed delivery, authenticated relay connections, and voice
calls with Android.
This prototype does not replace the phone, messaging or contacts apps.

Future Android and integrated TabulaOS clients must share the same messaging
and relay protocols. Notifications are platform-specific wake-up mechanisms:
Firebase may be used on supported Android devices, while TabulaOS must not
depend on Google services. The listener uses a persistent notification
and polls without Google services; its private message notifications open the
saved conversation without showing message content, unless a different
contact's call is active. Experimental transient call alerts can notify an
online listener without storing messages at the relay. When background messages
are disabled, a separate setting can keep call listening enabled; existing
background-message opt-outs remain off unless that setting is enabled. The
caller can leave Remus after granting microphone and notification permission
and starting the call; the persistent call notification provides cancellation.
Permission prompts must be completed while the app is visible. The default
relay supports transient alerts for online listeners; Firebase wake-up delivery
is not implemented. The relay sees calling
identities and connection metadata, but receives per-registration contact
authorization tokens rather than the contact list. The call-alert protocol
and its operational limits have not received independent professional review;
the public deployment remains experimental. On an isolated relay, both physical phones have
exchanged saved-contact call invitations and cancellations while the recipient
activity was closed; notification delivery, authenticated listener replacement,
duplicate suppression and late-invitation handling also passed. Both phones
opened real notifications and answered calls in both directions using the
isolated alert relay and the existing public signaling and TURN services.
Two isolated emulators have exchanged a
test-queued message and receipt through the background services and a local
TLS relay, but this has not been tested on physical devices or the public
relay. Android can stop the listener, especially after force-stop or reboot;
open Remus to restart it. On Android 15 and later, its data-sync foreground
service is limited to six hours per 24 hours unless the app is brought to the
foreground.

The APK includes the WebRTC Android SDK and bundled dependency notices in
`assets/licenses/`. The version-pinned upstream notices are also in
[`apps/remus-android/app/src/main/assets/licenses/`](apps/remus-android/app/src/main/assets/licenses/).

### Self-hosted internet relay

The relay is an experimental proof of concept, not a
production service. It has not been independently security reviewed. Its
operator can observe connection metadata and timing, though the relay forwards
Noise-encrypted messages and signaling; TURN forwards DTLS-SRTP call media.
The source includes an optional, experimental one-use invitation protocol,
disabled unless `REMUS_INVITATION_DIR` is configured. An optional HTTPS download
page exists for isolated testing, but it is not deployed and the app has no
sharing or file-import interface yet. The relay can
observe the public identities and connection metadata of publishers and
redeemers. Do not treat it as an anonymous or complete invitation feature.
The current relay source reports connection error types without exception
messages, reducing accidental log disclosure at the cost of diagnostic detail.
This does not limit host, TURN, or provider logs, and the change is not yet
deployed to the default relay.
Automatic connections authenticate possession of each device identity and use
short-lived TURN credentials. Relay challenge proofs are implemented in the
shared Remus core, independently of Android or Google services, and used by
the native Linux client too. Enrollment is open to anyone, so limit
traffic, apply TURN quotas, and monitor the server and hosting costs. The automatic relay
limits concurrent connections per source and total active connections, plus
per-session and in-memory daily traffic. Its daily counter resets on restart;
the limits are 8 MiB per direction per session and 2 GiB per day, with at most
8 connections per source and 64 active connections overall. At most 16
connections globally and 4 per source may be awaiting authentication, and
authentication must complete within 10 seconds. When capacity is full, the
oldest pending connection may be closed to admit a new one; authenticated
connections are not evicted. These limits are
not a billing guarantee or comprehensive abuse prevention. TURN credentials
expire after 24 hours. Android renews them before each call; the Linux client
gets them when it connects.
The deployed relay has no individual credential revocation, offline delivery or
automatic discovery. The optional mailbox is experimental and not deployed.
Android and TabulaOS both use it where it exists.
Transient call alerts are experimental and enabled on the default relay.
Self-hosted relays enable them by setting `REMUS_TRANSIENT_CALL_ALERTS=1`.
At most 32 call listeners can register at once; a newer authenticated
registration for the same identity replaces its previous listener.
The experimental source also supports an optional
`REMUS_APPROVED_IDENTITIES_FILE`: an operator-controlled text file containing
one 64-hex-character public identity per line (blank lines and `#` comments
are allowed). Never place private keys in this file. When configured, four of
the 32 listener slots are reserved for approved identities, and unapproved
connections are limited to 60 globally and six per source. Open enrollment
continues on a best-effort basis. Invalid or empty files prevent startup;
changes require a relay restart. The default relay reserves slots for the two
approved test phones.
The four protected slots are shared by all approved identities. At saturation,
unapproved callers may also be unable to connect to approved recipients.
Isolated capacity tests filled those 32 listener slots using four simulated
source addresses: another listener was rejected, while TURN credential
requests from a different address still worked. Eight listeners from one
address blocked further connections from that address. Previously, 64 idle
connections filled the shared connection pool before authentication. An
isolated test now verifies that a new authenticated request and an established
route remain usable after 64 idle connection attempts, as well as a hard
authentication deadline.
On an isolated relay with all 28 shared listener slots occupied, synthetic
approved identities on both physical phones exchanged call alerts in both
directions. The protected pool's replacement and expiry recovery also passed
local tests. The phones exchanged marked messages over the existing public
relay, and an ordinary public-relay call connected on both phones. After the
alert deployment, an incoming public-relay notification appeared on OnePlus,
but a notification-tap-to-connected call was not verified. Audible audio was
not verified in these tests.
These limits do not protect availability against coordinated abuse or users
sharing an address, and the tests do not establish public-service resilience.
For testing, bind a separate relay to `127.0.0.1`, use test identities and a
test certificate, and limit load to that isolated instance. Phone tests can use
ADB reverse port forwarding; do not load-test the shared public service.
Legacy room-code connections remain available for older clients and require
separately protected shared credentials.

You need a publicly reachable host, a DNS name and a valid TLS certificate
trusted by Android, Java 17+, and an authenticated coturn server. Forward the
relay's TCP port, coturn's UDP listening port and its configured UDP relay
port range through any host and network firewalls. The TURN server must
advertise the same public IPv4 address entered in the app on **both** phones;
IPv6-only TURN servers and TCP/TLS TURN are not supported. If the server is
behind NAT, configure coturn's external IP mapping. The prototype uses TURN
only for internet calls and does not fall back to direct media paths.

Compile the relay on the server:

```sh
cd apps/remus-relay
mkdir -p build
javac -d build AutoAuth.java MailboxStore.java InvitationStore.java InvitationWeb.java RemusRelay.java
```

Convert the host's certificate chain and private key to a PKCS#12 keystore
outside the repository, protecting it with a strong password and restrictive
filesystem permissions:

```sh
openssl pkcs12 -export -name remus -in /path/to/fullchain.pem \
  -inkey /path/to/privkey.pem -out /secure/path/remus-relay.p12
```

The server still requires a 64-hex-character legacy room code for backward
compatibility. Automatic enrollment also needs a separate 64-hex-character
TURN REST secret. Generate both independently and store them and the keystore
password in a protected server environment file. Set
`REMUS_RELAY_ROOM`, `REMUS_RELAY_KEYSTORE_PASSWORD`, and
`REMUS_AUTO_TURN_SECRET` when starting the relay. The following shell prompts
avoid placing those secrets in command arguments:

```sh
read -rs -p 'Relay room code: ' REMUS_RELAY_ROOM; echo
read -rs -p 'Keystore password: ' REMUS_RELAY_KEYSTORE_PASSWORD; echo
read -rs -p 'TURN REST secret: ' REMUS_AUTO_TURN_SECRET; echo
export REMUS_RELAY_ROOM REMUS_RELAY_KEYSTORE_PASSWORD REMUS_AUTO_TURN_SECRET
java -cp build RemusRelay 0.0.0.0 41415 /secure/path/remus-relay.p12
```

Configure coturn separately using TURN REST authentication and the **same
ASCII hex secret** as `REMUS_AUTO_TURN_SECRET`. Use a separate coturn instance
and UDP relay range if retaining the legacy fixed-credential TURN service.
For the app's current default server and automatic TURN port, the relevant
settings are:

```ini
listening-port=3479
realm=relay.tabulaconnect.com
external-ip=PUBLIC_IPV4
use-auth-secret
static-auth-secret=REPLACE_WITH_SAME_TURN_REST_SECRET
min-port=49201
max-port=49250
user-quota=2
total-quota=8
max-bps=131072
bps-capacity=262144
no-cli
no-tcp
no-multicast-peers
no-tcp-relay
```

Protect that configuration file (for example, mode `0600`), apply access
controls and quotas, and start coturn using your distribution's service
instructions. Ensure its relay address is reachable at `PUBLIC_IPV4` and that
the configured UDP relay ports are open. Relay and TURN are separate services;
neither is deployed by the Android build. Rotate the shared TURN REST secret on
both services together. Carrier or network UDP restrictions may prevent calls.

Native-client containment and the on-screen keyboard require a Linux X11
session and the installed runtime packages. A desktop shell build alone does
not install them or produce a bootable phone OS.

For fast everyday UI and app testing on Linux, use:

```sh
bash scripts/native-shell.sh check
bash scripts/native-shell.sh
```

This builds for the host CPU and starts a portrait desktop window with a
private session bus and separate persistent test data in
`~/.local/share/tabulaos-native-test` (or under `XDG_DATA_HOME`).
`MOBILE_OS_NATIVE_PROFILE` overrides that test directory. The programs that the
apps' services use must be installed on the host.
On Ubuntu/Mint, install the Home clients with:

```sh
sudo apt-get install python3-sympy espeak-ng python3-qrcode \
  gir1.2-webkit2-4.1 evolution-data-server gnome-online-accounts \
  gir1.2-ebook-1.2 gir1.2-ebookcontacts-1.2 gir1.2-edataserver-1.2 \
  gir1.2-ecal-2.0 gir1.2-gweather-4.0 \
  gir1.2-gst-plugins-base-1.0 gstreamer1.0-x gstreamer1.0-plugins-good gstreamer1.0-plugins-bad \
  gstreamer1.0-plugins-ugly gstreamer1.0-libav python3-xapian \
  libpoppler-glib8t64 libarchive13t64 bubblewrap libreoffice-writer libreoffice-calc libreoffice-impress
```

`TABULA_CAMERA_SOURCE` pretends a camera, or several separated by `|`, on a machine
without one. Each is a GStreamer pipeline description, for example
`videotestsrc is-live=true ! video/x-raw,width=1280,height=720`.

`TABULA_ALMANAC_CATALOG` replaces the address of the Kiwix catalog that Almanac asks for
packs, and `TABULA_BEACON_LISTS` the one from which Beacon fetches `easylist.txt` and
`easyprivacy.txt`. `ALMANAC_PACK=file.zim cargo test --release --bin mobile-os-shell -- --ignored real_pack`
reads the pages of a real pack.

`TABULA_CUMULO_FORECAST`, `TABULA_CUMULO_AIR`, `TABULA_CUMULO_PLACES`, `TABULA_CUMULO_WARNINGS` and
`TABULA_CUMULO_HERE` replace the addresses of Cumulo's servers.

`TABULA_COMPASS_LIBRARY` replaces the address of Geofabrik's list of regions, and
`TABULA_COMPASS_TRAFFIC` and `TABULA_COMPASS_TRANSIT` those of TomTom's and Transitous' servers.
`TABULA_COMPASS_ORBITS` is the file with the satellites' orbits and `TABULA_COMPASS_NEARBY` the server that
knows where Wi-Fi networks are.
`TABULA_COMPASS_TILES`, `TABULA_COMPASS_PLACES`, `TABULA_COMPASS_TAGS` and `TABULA_COMPASS_WAYS`
do so for the live map, Photon, Overpass and Valhalla; `TABULA_COMPASS_TILE_ROOM` is how many bytes
of the live map stay on the phone. With `COMPASS_TILES` naming a folder of its tiles and
`COMPASS_VIEWS`, the ignored test `the_real_live_map_is_painted` paints it.
`TABULA_COMPASS_NMEA` names a file or pipe with the sentences of a satellite receiver, for a
machine without a modem. `mobile-os-shell --build-map DATA.osm.pbf OUT.map NAME` makes a map
without the app. `COMPASS_MAP=file.map cargo test --release --bin mobile-os-shell -- --ignored --nocapture a_real_map_has_ways`
finds ways in it, and others too with `COMPASS_OTHERS=1`; with `COMPASS_VIEWS="lat,lon,zoom,turn"`, `a_real_map_is_painted` paints it.

Home backgrounds apps; different apps can stay open and resume from their tiles.
The shell uses dark mode only. Home shows its large clock once; native apps
show time in the bottom navigation bar. The battery bar remains visible.
Settings opens Tabula's settings; battery
percentage defaults to off and its toggle is saved across restarts.
The keyboard starts hidden and is positioned before being shown; manually
showing it keeps it open until explicitly hidden. The sign at the left of its top row
opens keys for selecting, copying and moving the cursor, and the wheel at the right its
settings. A finger that slides along the space bar moves the cursor. What the keyboard
learns stays on the phone.
This is not a sandbox: hardware and power controls affect the host, and
system services such as the deployed clock scheduler are not provisioned.

Keep ARM64 as the deployment target and check it separately:

```sh
bash os/virtual-phone/build-shell-arm64.sh --release
bash scripts/virtual-phone.sh run
```

The cross-build requires the provisioned ARM64 sysroot. Rebuild the VM bundle
with `os/virtual-phone/build-bundle-linux.sh` to test new ARM64 changes;
launching an existing bundle does not update its shell. Native desktop testing
does not validate ARM64 execution or OnePlus hardware.

On a Linux host, `scripts/virtual-phone.sh` launches an existing virtual-phone
boot bundle (default `~/mobile-os-qemu`). The bundle itself can be rebuilt on a
Linux x86_64 host with
the `os/virtual-phone` scripts `provision-build-root.sh`,
`build-shell-arm64.sh` and `build-bundle-linux.sh`; see the bring-up
documentation for the procedure and its limits. The image builder checks
the RTC driver directly in uncompressed CPIO initramfs files, falling back
to `lsinitramfs` for other formats.

The phone's kernel is built on a Linux x86_64 host with
`os/oneplus12/build-kernel.sh`, from the pinned sources that
`os/oneplus12/fetch-sources.py` fetches. The driver modules for the phone's
hardware are the ones that LineageOS ships. The boot ramdisk is cross-built on
the same host with `os/oneplus12/build-native-initramfs.sh`.
Read the bring-up documentation before running them. Rootfs archives and
unsigned offline reference reconstructions are not installable handset images.
The existing-system userspace installer selects available legacy or `t64`
library packages after refreshing APT metadata; it does not install a kernel.
Physical-device boot or partition writes require a separately reviewed,
explicitly authorized procedure and a verified recovery path.
