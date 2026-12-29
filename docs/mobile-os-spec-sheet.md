# Mobile OS specification sheet

**Status:** Development prototype; not ready to install on a OnePlus 12.  
**Snapshot:** 2026-12-03 UTC. Build progress and test results can change.

Mobile OS is a portrait-oriented Linux phone shell built in Rust with Makepad.
It launches native Linux applications, not Android apps. Its current test
environment is an ARM64 virtual phone; the OnePlus 12 port is being prepared
but has not been validated on the handset.

**Next handset gates:** a reliable observable diagnostic channel and verified
RAM-only selection of the generic/vendor ramdisks. Working-LineageOS recovery
checks do not establish that the native candidate can be booted safely.

## Platform

| Item | Specification and status |
|---|---|
| Shell | `mobile-os-shell` 0.1.0; Rust 2021 and Makepad widgets |
| Target architecture | AArch64 / ARM64 Linux |
| Target handset | OnePlus 12 CPH2583 (`waffle`), Qualcomm SM8650 / Snapdragon 8 Gen 3 |
| Userspace | Native Linux; no Android framework, Android apps, or Android system services |
| Phone rootfs | Debian ARM64 trixie with systemd and APT; archive, shell-library and isolated shell/Email/Contacts window-startup checks passed. Full graphical boot and handset runtime are unvalidated |
| Kernel | Android-derived, device-specific Linux kernel; diagnostic build `6.1.177-g311084c0cf6d` completed. It is not a validated handset kernel |
| Display session | X11 with Openbox for the contained native apps and Onboard keyboard; Cage-only Wayland does not support this integration |
| Audio and connectivity services | PulseAudio, NetworkManager, BlueZ and ModemManager are selected for the phone rootfs; handset functionality is unverified |
| Test environment | ARM64 QEMU virtual phone, exercised at 448 x 1000; emulated hardware is not evidence of physical-phone compatibility |

## Interface and built-in features

Tabula Remus and other first-party interfaces should follow the same flat,
dark gray Tabula design across platforms, while retaining accessible contrast
and platform-native system permission dialogs.

- Home retains Tabula's flat gray style, with a current-week calendar, one
  upcoming local event and an independently scrolling, scrollbar-free app
  grid. App tiles are ordered by confirmed Home launches, recorded locally;
  ties retain the original estimated order. A bottom bar
  provides Back, Home and keyboard controls. The shell and hosted clients
  use the dark theme only. Home shows its large clock once; native apps show
  time in the bottom navigation bar instead of the app name. The battery bar
  remains visible above apps and the keyboard. Battery percentage is off by
  default and can be enabled in Tabula Settings; that preference is saved.
- The OnePlus session shows a one-time safety notice and a Settings link; it
  does not provision credentials, locale or time zone.
- Home's existing calendar and weather widgets use Tabula's local `.ics` files
  and US ZIP/National Weather Service data, respectively. Their buttons now
  open GNOME Calendar and GNOME Weather; their data is separate and is not
  automatically imported or synchronized. The old controls remain available
  under Old Calendar and Old Weather.
- The time button opens GNOME Clocks. Existing Tabula alarms and timers remain
  active in their separate persistent service and can be managed with Old
  Clock. They are not imported into GNOME Clocks; GNOME Clocks notifications
  and suspend wake have not been qualified on this system. Tabula's alerts
  do not wake a suspended device and handset operation remains unverified.
- Onboard supplies the on-screen keyboard in the X11 session; physical
  keyboard input is available for shell fields. When the native app viewport
  shrinks, the host attempts to reveal a clipped focused field through its
  accessibility bridge. This depends on the app exposing usable scrolling.
- Dunst presents application notifications as compact cards. Critical
  notifications do not expire automatically, though an application can
  withdraw its own notification. Clock's persistent alerts use a separate
  presenter; application notification delivery and wake remain unverified
  on the handset.
- Settings opens Tabula's settings, including the battery-percentage toggle
  and a GNOME Settings button. GNOME's panels and hardware integration remain
  unverified. Tabula Hardware / Power retains the previous controls for Wi-Fi,
  Bluetooth, mobile data/APN, brightness, speaker volume and mute (also with the volume keys), plus power
  actions. These controls are not proof that OnePlus hardware works.
- Device Status reports detected interfaces and devices, not functional
  certification.

## Applications

Home opens Tabula Courier and Tabula Zephyr, its own apps, and launches the following native
Linux clients when installed. Application
availability, interaction quality and hardware support vary; an unavailable
client reports an error instead of falling back to an Android app.

| Function | Client |
|---|---|
| Phone, messages, email, contacts | Tabula Courier, built into the shell |
| Web browser | GNOME Web (Epiphany) |
| Camera / photos | Cheese / gThumb |
| Music | Tabula Zephyr, built into the shell. Plays MP3, FLAC and Ogg Vorbis files from the `Music` folder; other formats are counted but not played. The OnePlus 12 speaker starts with the phone |
| Maps | GNOME Maps |
| Files | Thunar |
| Notes | Gnote |
| Calculator | GNOME Calculator |
| Calendar / Clock / Weather | GNOME Calendar / GNOME Clocks / GNOME Weather |
| Settings | Tabula preferences and hardware controls, with a GNOME Settings button |
| Device status | Built into the shell |

Home has one Courier slate for all of these, and the app list has one COURIER tile. The slate
shows a call in progress, missed calls, and new texts and email, and opens the Inbox, where calls,
texts and email are listed together. Missed calls stay marked there until Courier is left.

Home's Settings slate opens Settings. It shows the state of Wi-Fi, the mobile signal, mobile data,
roaming, Bluetooth, NFC and airplane mode; what is on is bright. `hardware-settings.py watch` follows
NetworkManager, ModemManager and BlueZ for it, and reports only changes. A radio that Linux does not
offer is "Unavailable". There is no airplane mode switch yet: it counts as on when every radio is off.

Courier uses the Evolution Data Server address book, which GNOME apps can use too. Native link
and attachment handoff covers supported HTTP(S), email, SMS, geographic,
folder and file requests; telephone, SMS and email links fill in a draft in Courier. App windows
are managed within the shell with a Back control. Home backgrounds the
current app; selecting its tile resumes it. Multiple app sessions can remain
open; selecting another app backgrounds the previous session without closing
it. Back closes only the selected app, preserving its normal save prompts.
First launch can be
slow under ARM software emulation. This visual containment is
not a claim of security isolation between applications: clients share the
local session bus and other desktop services.

**Calls and texts:** Courier places and answers calls and sends and receives SMS
through ModemManager. On the OnePlus 12 calls with sound, and texts, worked in both
directions over LTE on one carrier. SPEAKER, MUTE and the volume keys work during a call.
Every call starts at the earpiece, and music waits until it has ended. Nothing may be heard
before the other person answers. Emergency calls passed with a simulated modem only. The
OnePlus session starts the modem about 40 seconds after the phone. Without a working modem Courier says that emergency calls cannot be made. With a
modem but no working SIM card it still tries emergency numbers. A call does not lose a text
that was being written. RCS is
not implemented, and texts are always sent as SMS. MMS (picture and group
messages) is not supported: a note says that a picture message came. Messages that a
network sends to the phone's software are not shown. A text that fails stays in its
conversation and is sent again with a tap. Conversations and the call list can be deleted.

An incoming call lights a blanked OnePlus screen, and a missed one blanks it
again. `native-init.c` does this, so it needs a newly installed boot image; it is
unverified on the phone.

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
encrypted connections, shows HTML mail as text without loading anything from it,
and opens an attachment only when it is tapped, after saving it in Downloads.
Attachments can be sent, up to 20 MB in total. While the keyring is locked Courier does
not fetch mail or ask for the password until UNLOCK EMAIL is tapped. This passed with a local IMAP and SMTP
server; no provider's OAuth sign-in has been verified. Courier keeps calls, texts,
drafts and opened mail in `courier/courier.db` in the shell's data folder, readable by
the phone's user only and not encrypted.

## Data, networking and security

- Shell state defaults to `$XDG_DATA_HOME/mobile-os-shell` or
  `~/.local/share/mobile-os-shell`; `MOBILE_OS_DATA_DIR` can override it.
  Native clients manage their own data. Old application data is not
  automatically migrated or deleted.
- Wi-Fi controls support open and WPA2-personal networks, and existing
  NetworkManager profiles. WPA3-only and enterprise networks require an
  already-provisioned profile. New shell-created profiles do not save the PSK.
- Browser web processes use the WebKit bubblewrap sandbox in the tested VM.
  X11 client containment itself is not a general application sandbox.
- Hardware actions use narrowly scoped polkit permissions for the active
  local session; missing services, authorization or drivers produce errors.
- A manual userspace update script checks an expected SHA-256 and AArch64 ELF
  and supports shell-binary rollback. This is not a complete signed OTA,
  kernel update or device recovery system.
- Full-disk encryption, verified boot and an end-to-end device security model
  have not been established for this port.

## OnePlus 12 readiness

| Area | Evidence and remaining work |
|---|---|
| Compiler | Native ARM64 Clang built and checked for AArch64 and ARM/Thumb output; equivalence to the official optimized compiler is not established |
| Diagnostic kernel | Image, 376 in-tree modules and 161 device-tree outputs built; 542 recorded checksums verified. Scoped reference-module import checks passed; full ABI/runtime remain unvalidated |
| External modules | All 48 targets built, producing 155 modules. Architecture, release and separate WLAN-profile symbol/dependency checks passed; 374 retained reference modules have matching versioned imports and offline dependency coverage. Hardware and full reference ABI remain unverified |
| Device tree | New kernel outputs reproduced all 30 authoritative merged trees; 12 overlay checks and scoped reference phandle comparisons passed. Hardware remains unverified |
| Root filesystem | Approximately 1.8 GiB archive with the shell and 530-module Kiwi profile; package audit, loader, installed-module hashes and archive contents/integrity checks passed. Shell, Email and Contacts open windows in isolated tests; the packaged X11/Openbox session reaches a 540 x 1200 fullscreen shell using Mesa llvmpipe. Portal/system-service integration, full graphical boot and handset GPU remain unverified |
| Boot chain | Candidate kernel and production diagnostic PID1 reach the waiting loop in diskless QEMU using the reference vendor and diagnostic generic ramdisks. An isolated embedded-probe kernel also passed virtual entry and handoff, with a no-probe control. A local fastboot mock confirms host-side boot-v4 packaging. The active ABL partition prefix matches the signed OTA target, but these results do not establish handset output, bootloader ramdisk selection, command-line delivery or recovery. Components remain unsigned/unpadded and not installable |
| Early USB diagnostics | Candidate-kernel QEMU passed virtual ACM binary loopback; this does not test the phone. The recomputed provider graph includes the camera-clock syscon reference and yields 79 candidate modules across 84 DT nodes. A private 69-path connector experiment changes charger-event handling and is not approved for handset use. Two earlier vendor-property instances remain unclassified. Repeater, PDC, SMMU and camera-clock paths include hardware writes. No handset modules were loaded or gadget configured; charging policy and physical enumeration remain unvalidated |
| UART diagnostics | The candidate DT names an enabled GENI debug UART, and existing LineageOS registers `ttyMSM0` at the matching controller. SoC pin labels do not establish physical access, safe electrical levels or observable output |
| RAM diagnostics | Candidate and running-LineageOS configurations enable builtin pstore console/pmsg/ramoops. The selected DT dynamically reserves 2.25 MiB entirely for console/pmsg, without a fixed address or panic-record allocation. The same allocated address was measured across one existing-LineageOS reboot, but both expected console files and the pmsg file were absent afterward. The candidate kernel retained synthetic console and pmsg markers across a reset with a fixed-address QEMU fixture; this does not prove handset retention. Phone returned on slot B at UID 2000. Handset delivery, reset loss/removal cause and cross-kernel/cold-boot observability remain unproven |
| Firmware | Authorized read-only rooted ADB acquired 45 private firmware files; hashes and Qualcomm ELF segment checks passed. A separate approximately 1.8 GiB successor preserves the original archive, shell and 530 modules. Pinned-source review identifies userspace-triggered secure-VM loading and disabled SPSS remoteproc auto-boot; conditional requested filenames remain missing, not proven mandatory startup blobs. OEM authenticity, final required-set selection and physical activation remain unresolved; ADB was unrooted afterward |
| Physical hardware | Display, touch, GPU, camera, audio, modem, Wi-Fi, Bluetooth, NFC, charging, thermals and suspend have not been validated on this OS on the handset |
| Installation and recovery | Primary rollback is LineageOS, not OEM stock. Official 23.2 OTA/payload, eight artifacts and expanded AVB checks pass; prior boot-chain and ABL prefixes match. On 2026-12-03, sideload transport enumerated without sending a package. A normal reboot request did not produce an observed return; after local recovery interaction, the original LineageOS build returned on slot B at UID 2000. Actual reinstall, rollback counters and filesystem hashtrees remain unverified. No experimental phone boot, flash, sideload installation or slot change performed |
| Dual-boot design | Preferred design is a rollback-preserving dual boot rather than replacing LineageOS: retain the active Android slot as the primary rollback, use a separate boot-slot chain only after signing/verification is qualified, and place TabulaOS root storage outside Android-owned logical partition data. The phone exposes separate boot/init_boot/vendor_boot/recovery A/B partitions and separate userdata and super partitions; userdata is shared between Android slots. No free dedicated Linux partition was found and no repartitioning was attempted |
| Backup and verified boot | Public shared-storage copies and private archives were preserved locally, but the purported `/data` archive fails gzip CRC and length checks and its initial listing lacks expected app-data directories; it is not a usable backup. The `/metadata` archive passes gzip integrity, not a restore test. Backup completeness and recovery remain unverified. ADB was restored to UID 2000. Verified boot reports orange; no installable dual-boot image set is qualified, and this state alone does not establish whether an OEM signing key is needed |

See [OnePlus 12 Linux bring-up](oneplus-12-linux-bringup.md) for detailed
evidence, source revisions, hardware constraints and recovery precautions.

The separate [interface prototype](ui-prototype.html) illustrates the intended
visual direction using sample data. Newly launched GTK clients receive a
scoped light or dark theme that gives their header bars Home's gray palette
and underline while retaining standard controls. Other toolkits, app-specific
styles, already-running or D-Bus-activated applications may use their own
appearance. Exact Home-style presentation and mobile layout across third-party
applications remain unverified. VLC's Qt interface remained light in an
isolated dark-theme test, including with Qt's GTK platform integration; it
does not currently match the shell theme. GNOME Settings supplies its own
grouped pages, whose hardware integration is also unverified.
