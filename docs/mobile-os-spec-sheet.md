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

- Home screen with application tiles, calendar, clock, weather and navigation.
- Calendar stores local `.ics` events and shows upcoming events on Home.
  External calendar synchronization and reminders are not implemented.
- Clock includes a timer that runs while the shell is open and a persistent
  daily alarm setting. Device wake and system alarm notifications are not
  configured.
- Weather uses US ZIP codes and National Weather Service observations, with a
  default ZIP of 97216. Approximate location uses IP geolocation, not a
  validated device location service.
- Onboard supplies the on-screen keyboard in the X11 session; physical
  keyboard input is available for shell fields.
- Settings provides controls for Wi-Fi, Bluetooth, mobile data/APN,
  brightness, speaker volume and speaker/microphone mute. These are software
  controls, not proof that the corresponding OnePlus hardware works.
- Device Status reports detected interfaces and devices, not functional
  certification.

## Applications

Home launches the following native Linux clients when installed. Application
availability, interaction quality and hardware support vary; an unavailable
client reports an error instead of falling back to an Android app.

| Function | Client |
|---|---|
| Phone | GNOME Calls |
| Messages | Chatty |
| Email | Geary |
| Web browser | GNOME Web (Epiphany) |
| Contacts | GNOME Contacts |
| Camera / photos | Cheese / gThumb |
| Music | Lollypop |
| Maps | GNOME Maps |
| Files | Thunar |
| Notes | Gnote |
| Calculator | GNOME Calculator |
| Settings / device status | Built into the shell |

The clients share the local Evolution Data Server address book. Native link
and attachment handoff covers supported HTTP(S), email, SMS, geographic,
folder and file requests; telephone links require confirmation. App windows
are managed within the shell with a Back control. This visual containment is
not a claim of security isolation between applications: clients share the
local session bus and other desktop services.

**Messaging:** Chatty is the selected client, but SMS has not been verified on
the OnePlus modem or a carrier. RCS is not implemented. MMS support is not
validated. Calls and emergency calling are also unverified.

**Email:** Geary's account setup and the contained provider sign-in flow were
exercised in the VM without credentials. A completed OAuth login or actual
mail send/receive has not been verified.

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
| Dual-boot design | Preferred design is a rollback-preserving dual boot rather than replacing LineageOS: retain the active Android slot as the primary rollback, use a separate boot-slot chain only after signing/verification is qualified, and place TabulaOS root storage outside Android-owned logical partition data. The phone exposes separate boot/init_boot/vendor_boot/recovery A/B partitions and a large shared userdata/super volume; no free dedicated Linux partition was found and no repartitioning was attempted |
| Backup and verified boot | Public shared-storage copies and private archives were preserved locally, but the purported `/data` archive listing does not include expected app-data directories; backup completeness and restore are unverified. Archive checksums alone do not prove coverage. ADB was restored to UID 2000. Verified boot reports orange; no installable dual-boot image set is qualified, and this state alone does not establish whether an OEM signing key is needed |

See [OnePlus 12 Linux bring-up](oneplus-12-linux-bringup.md) for detailed
evidence, source revisions, hardware constraints and recovery precautions.
