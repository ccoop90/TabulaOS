# Mobile OS specification sheet

**Status:** Development prototype; not ready to install on a OnePlus 12.  
**Snapshot:** 2026-11-15. Build progress and test results can change.

Mobile OS is a portrait-oriented Linux phone shell built in Rust with Makepad.
It launches native Linux applications, not Android apps. Its current test
environment is an ARM64 virtual phone; the OnePlus 12 port is being prepared
but has not been validated on the handset.

## Platform

| Item | Specification and status |
|---|---|
| Shell | `mobile-os-shell` 0.1.0; Rust 2021 and Makepad widgets |
| Target architecture | AArch64 / ARM64 Linux |
| Target handset | OnePlus 12 CPH2583 (`waffle`), Qualcomm SM8650 / Snapdragon 8 Gen 3 |
| Userspace | Native Linux; no Android framework, Android apps, or Android system services |
| Phone rootfs | Debian ARM64, trixie by default, with systemd and APT; construction and target runtime validation are pending |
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
| Diagnostic kernel | Image, 376 in-tree modules and 161 device-tree outputs built; 542 recorded checksums verified. Reference module ABI remains unvalidated |
| External modules | Build in progress at this snapshot; successful source preparation is not proof of working modules |
| Device tree | Prior reference comparisons and overlay checks passed; the new kernel outputs still need the corresponding merge and comparison |
| Root filesystem | Builder and ARM64 shell exist; full phone rootfs construction and loader/library checks remain pending |
| Boot chain | Reference boot-v4 components were reconstructed offline without signatures or partition padding; these are not installable images |
| Physical hardware | Display, touch, GPU, camera, audio, modem, Wi-Fi, Bluetooth, NFC, charging, thermals and suspend have not been validated on this OS on the handset |
| Installation and recovery | Firmware integration, verified-boot policy, storage plan and a trusted restore procedure remain gates. No handset boot, flash or partition write is authorized by this specification |

See [OnePlus 12 Linux bring-up](oneplus-12-linux-bringup.md) for detailed
evidence, source revisions, hardware constraints and recovery precautions.
