# OnePlus 12 Linux bring-up

## Target and platform boundary

- Device: OnePlus 12, model CPH2583, codename `waffle`
- SoC: Qualcomm SM8650 (Snapdragon 8 Gen 3), ARM64
- Kernel: OnePlus SM8650 device kernel and its matching modules/device tree
- Userspace: Linux userspace; no Android framework, Android apps, or Android system services
- UI: Build this repository's Makepad shell for Linux, not as an Android APK

The vendor kernel is Android-derived. It is explicitly allowed for this bring-up
because it supplies device-specific support that is not present in a generic
Linux kernel. This does not make the userspace Android-based.

## Verified device references

### Current native-port preparation (2026-11-01)

The read-only preparation tool is `os/oneplus12/prepare-port.py`. It checks the
selected CPH2583 / pineapple / project 22877 handset, records only selected
properties and battery fields, pins the matched source revisions below, and
optionally hashes reference DTB/DTBO files and validates an ARM64 shell ELF.
It refuses a different target and existing report files. It never enables
ADB root, reboots, boots an image or writes partitions. A successful inventory
is **not** handset boot readiness; unresolved gates are included in its JSON.

Windows example (substitute the actual reference-blob locations):

```powershell
python .\os\oneplus12\prepare-port.py `
  --adb "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe" `
  --dtb "C:\path\vendor_boot-dtb-2.dtb" `
  --dtbo "C:\path\dtbo-23.dtbo" `
  --output "C:\path\new-port-preflight.json"
```

The current handset reports LineageOS 23.2-20261029-NIGHTLY-waffle,
kernel `6.1.177-g311084c0cf6d`, ARM64, completed boot, slot B, project 22877,
100% battery and USB power. Bootloader-state properties are unavailable to
non-root ADB in this session; empty values do not mean locked or unlocked.
The retained official DTB 2 and DTBO 23 pass size/magic/hash inventory checks,
not custom-overlay compatibility checks.

The sole ARM64 VM was snapshotted as `before-arm-port-build`, expanded from
16 to 120 GiB, and its ext4 filesystem resized successfully. QEMU image checks
and normal boot passed; approximately 99 GiB remains after source restoration.
The former build outputs were in the deleted VM; historical kernel-build
success notes below are not current artifact availability.
`build-arm64.sh` now uses the native ARM Linux C compiler and rejects non-ARM
build environments rather than requiring an x86 cross-compilation setup.

Preparation order:

1. Increase ARM build capacity while retaining a verified VM rollback.
2. Reconstruct the pinned kernel, device-tree and module sources/toolchain.
3. Reproduce authoritative Kbuild selection and the pinned LineageOS Qualcomm
   merge; compare the selected 22877 trees with the installed reference.
4. Validate module ABI, firmware and early storage/USB/display support.
5. Assemble and inspect diagnostic boot-chain artifacts accounting for
   boot-v4, init_boot, vendor_boot, bootconfig and the selected DT indices.
6. Establish a reversible storage/boot experiment, then obtain separate
   authorization for handset boot/partition operations.

The working LineageOS baseline and calibration backups must remain preserved.
No experimental handset boot or partition change is part of this preparation.

#### ARM source and device-tree reconstruction

`os/oneplus12/fetch-sources.py BUILD_ROOT` restores the five exact revisions
from the preflight tool, verifies HEAD / clean worktrees / Git connectivity,
and creates the required kernel sibling aliases. It refuses different remotes,
different existing revisions and local edits. This completed natively under
`~/oneplus12-build`; two ARM regression tests cover repeat runs and preservation
of existing edits/non-Git directories.

`os/oneplus12/build-device-tree.py BUILD_ROOT NEW_OUTPUT` checks the pinned
kernel/module/DT sources, preprocesses their module binding includes, compiles
the selected Pineapple v2 / waffle-22877 trees, selects explicit board-zero
techpack overlays by SoC ID 557 / revision 0x20000, then applies dependencies
and the board overlay. Checksum manifests and logs are retained. This is a
candidate merge for preparation, not the full Qualcomm build/selection
pipeline: alternative generic NFC nodes and test techpacks still require
comparison against the official tree before handset use.

The ARM reconstruction under `out/dt-native-merged-v2` passed compilation,
generic merging, checksum validation and both custom/official board overlay
application. The saved official DTBO 23 needed 11 symbols absent from this
new raw base and zero after merging; the freshly compiled board overlay
needed zero missing symbols even before merging. Thus the earlier 74-symbol
observation is **not reproduced by this native build**, and should not be
used as a current validation threshold. Neither successful overlay application
nor symbol completeness proves the result equivalent to official DTB 2.
Full semantic comparison and hardware validation remain required.

Native Clang/LLD 18.1.3 and kernel host utilities are installed from signed
Ubuntu repositories; a compiler smoke test produced an AArch64 executable.
These utilities suffice for source/DT preparation, not the matched vendor
kernel ABI. The working LineageOS kernel used Android r563880c / Clang 21.
Its manifest-pinned prebuilt location is `host/linux-x86`; that compiler must
not be executed in the ARM-only workflow. An ARM-native reconstruction of
the patched Android compiler or another explicitly validated toolchain is
still needed before claiming a matching kernel/modules build. No substitute
kernel was silently built with Ubuntu Clang 18.

#### Matched compiler and authoritative merge progress

The saved r563880c compiler manifest directly identifies **patched Android
LLVM source** revision `5e96669f06077099aa41290cdb4c5e6fa0f59349`.
`build-native-clang.py` restores this exact revision and builds Clang/LLD 21
natively on ARM64. The native build is in progress; installation and compiler
identity/object-output checks have not yet completed. Its bootstrap compiler
is Ubuntu Clang 18. The resulting compiler is not the official x86 PGO/LTO/MLGO
prebuilt, and source identity alone does not prove compatible kernel/module ABI.
The ARM VM has an active 8 GiB swap file and sufficient free disk space.

Structural comparison exposed an incorrect exploratory DT selection:
the candidate omitted the EVA subtree and selected camera-v2 instead of the
Oplus-enabled camera target. Its 3,650 nodes differ from the reference's
3,320 nodes, with 2,384 raw property differences. Phandles are not normalized
in these counts. Do not use `build-device-tree.py` outputs for installation.

`build-kernel-dt.sh` uses the actual GKI/vendor/Oplus config fragments and
`CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y`. All 161 Kbuild DT targets
compiled in ARM64. `build-native-dt-tools.sh` builds the manifest-pinned DTC
and libufdt tools natively, including `fdtoverlaymerge` and `ufdt_apply_overlay`.
These tools passed AArch64 ELF-header and checksum checks.

`merge-kernel-dt.py BUILD_ROOT DT_KBUILD_OUTPUT NATIVE_TOOLS_BIN NEW_OUTPUT`
copies (rather than moves) top-level vendor DT files into the base directory,
preserves nested techpack paths, and executes the clean, pinned LineageOS
`merge_dtbs.py`. The authoritative merge produced 30 trees. Its upstream final
worker loop does not retrieve overlay-check exceptions: the wrapper explicitly
reruns every compatible pair with checked subprocesses before recording success:
all 12 compatible pairs pass. All 30 output checksums pass.

The selected `pineapple-v2.dtb` contains the reference's exact 3,320 node paths.
Its 140 raw property differences are all supported phandle renumbering to the
same paths and arguments. The selected project-22877 overlay matches every
reference root property, including hardware IDs `<0x28 0x19 0x20 0x21>`.
Applying each reference/candidate pair with pinned libufdt produces exactly
5,031 node paths; all 525 raw property differences are supported phandle
renumbering. `compare-device-trees.py --review-phandles` records typed reference
checks rather than blindly replacing integers; clocks/mailboxes preserve their
provider arguments. Seventeen focused ARM tests pass.

The phandle review is deliberately scoped to raw differences in supported
properties. It is not a complete binding-schema validation of unchanged fields,
overlay byte reproducibility, driver ABI validation or hardware safety test.
Successful merge/application does not establish working hardware or phone
boot readiness.

`build-external-modules.py` no longer uses x86 build-tool paths. It requires
the completed native compiler's source/version provenance, verifies its LLVM
tools are AArch64, and requires the diagnostic kernel config to identify the
same compiler. Five ARM regression tests pass. A kernel/module rebuild remains
incomplete; no ABI or KMI compatibility is claimed.
`build-native-kernel.py BUILD_ROOT NEW_OUTPUT [--diagnostic]` prepares the
matched baseline (or separate devtmpfs diagnostic config), requires the native
compiler and verified installed config, records enabled/value config differences,
and builds `Image modules dtbs` without disabling BTF or module versioning.
The first full build failed during compatibility VDSO preparation; it does not claim module ABI
compatibility merely because ELF headers or a kernel release match.
The diagnostic kernel build was attempted after native compiler installation and
verification completed. The bounded dependency wait required completed compiler
provenance before starting; compiler failure prevents the kernel stage. The kernel stage checks
module architecture/vermagic, DT headers, and checksums including the DT outputs.
No completed kernel build or external-module ABI validation is claimed yet.

Native build resumption (2026-11-14): the phone shell's ARM64 release build
completed with SHA-256
`6cb6352ea6b7d581810aa71b23c7cebd3c16abfa4b0009e86893e8305391ed89`.
Its ELF header and AArch64 loader path were checked; target-rootfs loader
verification remains pending. Seventeen focused port-tool tests passed.
The interrupted compiler retained 1,465 completed targets and resumed with
2,228 remaining. With authorization to use up to half the host's resources,
the build VM was restarted with 32 GiB RAM and 12 virtual CPUs:

```powershell
& C:\Users\<user>\mobile-os-qemu\Start-Mobile-OS.ps1 -Headless -Memory 32768 -Cpus 12
```

The compiler completed with `--jobs 8`; the diagnostic kernel started with
`--diagnostic --jobs 8` after checking completed compiler provenance.
The compiler accepts 1-18 workers and the kernel builder accepts 1-12, retaining
their conservative defaults (two compiler workers, one kernel worker); compiler linking remains limited to
one job. The updated kernel prerequisite tests and existing module tests pass
on ARM64. Measured compilation rate, not allocated RAM or target counts alone,
determines the reported ETA. More virtual CPUs do not remove TCG emulation
overhead, and these settings are a build-session allocation, not a handset
hardware configuration or a change to the normal launcher defaults.

Native compiler completion (2026-11-14, verified at 22:53 UTC): all 3,693
aggregate build targets, installation, and the AArch64 C-object compile probe
passed. Installed Clang reports `21.0.0git`, target
`aarch64-unknown-linux-gnu`, and pinned revision
`5e96669f06077099aa41290cdb4c5e6fa0f59349`. Its provenance records compiler
manifest SHA-256
`09ad3ff3b7024636abdfc4c7ae88020ee56ffc3480a5c4a73c58b9f49a693ada`.
`official_prebuilt_equivalent` and `kernel_abi_validated` remain false:
successful native compilation is not proof of reference compiler equivalence
or kernel/module ABI compatibility. The guarded kernel process was observed
preparing `gki_defconfig`; no completed kernel artifact is claimed.

The first kernel attempt then failed because the retained reference enables
`CONFIG_COMPAT_VDSO=y`, which builds a small ARM/Thumb compatibility VDSO:
the AArch64-only compiler backend could not compile
`thumbv8a-unknown-linux-gnueabi`. Do not disable reference compatibility support
to bypass this failure. The native compiler builder now enables both AArch64
and ARM code generation and requires a separate ARMv8-A Thumb-object probe
before publishing completed provenance. Rebuild invalidates old installed
provenance; successful AArch64 compilation alone no longer satisfies that gate.
The compiler and all build tools still run natively on ARM64 Linux; this does
not add Android userspace or change the handset shell's ARM64 target.
The failed kernel output is retained for diagnosis, not installation.

Compiler concurrency trial (2026-11-14, 23:36 UTC): at the user's request,
the compatibility-backend rebuild was gracefully interrupted after 355 of
3,826 targets and resumed with 12 workers. Twelve active native compiler
processes were verified in the existing 32 GiB/12-vCPU VM. The kernel dependency
queue was replaced to follow the new compiler process and still requires the
completed compatibility probe. The user authorized a further increase to 18
only if measured performance improves.
Changing enabled LLVM backends invalidated many shared build targets, so this
pass is not merely a small additional backend build. Target-count rate varies
with file cost and does not by itself establish a concurrency speedup.

The identical-work trial completed successfully: the same 24 CodeGen objects
took 348.2 seconds with eight workers and 302.1 seconds with twelve, a 1.152x
throughput ratio (13.2% less elapsed time). All corresponding object SHA-256
hashes matched. This is one ordered sample (eight first, twelve second), not
a guarantee of whole-build scaling; cache and competing host load may vary.
An initial drain timeout counted completed zombie children as active; the
state-based drain correction passed an isolated reproduction, and the probe
resumed normal compiler dispatch automatically on both failure and success.
Temporary benchmark outputs were isolated from the real build and removed.

Following the measured improvement, the VM was cleanly powered down and
restarted on 2026-11-15 at 00:40 UTC with 18 virtual CPUs and unchanged 32 GiB
RAM. The guest reports 18 CPUs. The compiler's maximum worker count was raised
to 18 (default remains two); both focused compiler/provenance tests pass with
`--jobs 18`. Its interrupted build retained 538 of 3,826 compatibility-backend
targets (355 before the twelve-worker pass, plus 183 in that pass). The kernel
queue must follow the restarted compiler and still requires the successful
ARM compatibility probe. The 18-worker allocation is a session-only scaling
trial, not proof of additional performance improvement or handset readiness.

Compatibility compiler completion (2026-11-15, verified at 12:30 UTC):
the rebuild, installation, AArch64 object probe, and ARMv8-A Thumb object probe
all passed. The final resumed Ninja graph contained 3,278 targets (revised
from 3,288); with the 538 retained targets, the reported aggregate is 3,816.
Installed provenance now records `compat_vdso_probe_passed=true`; Clang still
identifies pinned revision `5e96669f06077099aa41290cdb4c5e6fa0f59349`.
All eight compiler/binutils ELF checks report AArch64.
Verified installed SHA-256 hashes:

- `bin/clang-21`: `d8d52515bdba5372e9956dea77bd075572e124615221879ccc907ed837d9220d`
- `bin/lld`: `2bad521c45c5a3c15e7e5669fcd8306378ddd7929c4e169eda59fb0f6ebe7a97`
- `build-provenance.json`: `3bfda89c46270210d99df526004d32e5c381a4f18d48f52512e792a2b602e8f1`

The guarded eight-worker diagnostic kernel retry started and was observed
merging the pinned configuration fragments. No completed kernel artifact is
claimed at this stage; official prebuilt equivalence, kernel/module ABI,
external modules, target rootfs compatibility, and handset validation remain
separate unfinished gates.

Kernel retry preparation (2026-11-15): actual compatibility VDSO `note.o` and
`vgettimeofday.o` now exist and report ELF32/ARM, confirming the original
missing-backend failure is resolved in the kernel build, not just a standalone
compiler probe. The retry continues compiling kernel objects.
Its six configuration differences were classified: the compiler identity is
the documented native reconstruction, `CONFIG_DEVTMPFS=y` is the intentional
diagnostic change, and the link-capability/Rust-availability symbols are
toolchain detection results. Neither reference nor candidate enables
`CONFIG_RUST=y`. `CONFIG_UAPI_HEADER_TEST=y` adds standalone exported-header
compile tests; it depends on `HEADERS_INSTALL` and detected `CC_CAN_LINK`.
These observations do not establish kernel ABI equivalence.

The external module source export was prepared separately using
`git archive HEAD` from clean pinned module revision
`ddaac3ea905c2bb9bea7452779d9f4653b78d4b6` into `sources/modules-build`.
All 48 target directories parsed from the pinned common BoardConfig exist;
`sources/modules-build-provenance.json` records the export and target list.
This does not modify the pinned module checkout or mean those modules have
been built; the new kernel's completed symbol table is still required.

`build-diagnostic-initramfs.sh` now requires ARM64 Linux and native `cc`.
The static AArch64 init passed its non-PID1 self-test, archive-content inspection,
and checksums. This archive contains only init and virtual-filesystem mount
directories, not a phone image, Linux rootfs, display or USB diagnostics.
`build-rootfs.sh` also rejects non-ARM hosts instead of using an x86
cross-architecture fallback. Its full phone rootfs build remains pending.
Before enabling the shell or producing the archive, the builder now checks the
shell with the target rootfs's AArch64 loader (`--verify` and `--list`).
The current deployed shell actually requires `GLIBC_2.39`; Debian bookworm's
glibc 2.36 cannot run it. The phone rootfs builder now defaults to Debian
trixie, whose ARM64 package index provides glibc 2.41, and explicitly installs
the time64 runtime libraries plus the shell's Xcursor/Wayland/OpenSSL dependencies.
The package index was checked for the selected app clients and runtime packages.
An explicit `DEBIAN_SUITE=bookworm` override still uses bookworm library names,
but requires rebuilding the shell against those target libraries; loader checks
must pass before an archive is produced. Architecture alone is insufficient.
Rootfs bootstrap explicitly includes CA certificates for its HTTPS package
sources. Package installation is inhibited from starting services during the
chroot build, and that temporary policy is removed before archiving. The
rootfs also installs udev and kmod for device discovery and module loading;
this does not supply or validate the handset's firmware or vendor modules.

The pinned downstream display module advertises atomic DRM/KMS and implements
dumb-buffer creation/mapping. The graphics module exposes Qualcomm KGSL ioctls;
this is not proof that standard Mesa Freedreno works with it. A software-rendered
X11/KMS bring-up may be viable, but needs actual connector/mode/framebuffer,
touch and GPU/userspace testing. Reference DT agreement does not remove these
hardware integration gates.

Manifest-pinned boot-image tools (`mkbootimg` revision
`954bc3ead5e679005fddf3484d247f2557b3c2c9`) and AVB tools (revision
`91f1bfc948d35265c3b1e5e97bf1c410e65d18fa`) were restored and smoke-tested
in ARM64. The retained official `boot`, `init_boot`, and `vendor_boot` images
were unpacked and reconstructed offline. All three unsigned payloads exactly
match their respective reference image prefixes. The reconstructed files omit
AVB footers/signatures and partition padding, so they are **not installable
images**. No reference images or handset partitions were changed.

The boot-v4 split is confirmed: kernel only in `boot`, generic ramdisk only
in `init_boot`, and vendor ramdisk plus 3,201,893-byte DTB bundle and 232-byte
bootconfig in `vendor_boot`. The installed kernel config was extracted offline
and matches SHA256
`33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad`.
Its module versioning and BTF are enabled; module signatures are enabled
but not forcibly required. Bootloader authorization, verified-boot policy,
early hardware/USB observability and rollback remain separate readiness gates.

### Hardware Settings and battery indicator

Settings contains Wi-Fi on/off, scan, SSID/password connection and disconnect;
Bluetooth on/off, discovery, paired-device connection and a contained Blueman
pairing dialog with interactive PIN confirmation; cellular radio and APN-based
mobile data; display brightness; speaker volume and speaker/microphone mute.
Battery/charging, camera device nodes, IIO sensors and NFC device presence are
reported in hardware status. Actions run off the UI thread with bounded command
timeouts; missing drivers, services or authorization are shown as errors.

The network backend is NetworkManager, not competing iwd/networkd configuration.
Wi-Fi supports open networks, WPA2 personal networks and already-provisioned
profiles. WPA3-only and enterprise networks require a provisioned
NetworkManager profile; the shell refuses to silently downgrade their security.
New connections are owned by `mobile`, with autoconnect initially disabled.
WPA secrets are passed via a private temporary password file, never command-line
arguments or shell data storage, and cleared from the password input on Connect.
Profiles created by the shell mark the PSK not-saved; reconnecting after reboot
may require entering the password again. Locked SIMs / enterprise APNs require
separate provisioning; this UI does not send a SIM PIN or bypass a SIM lock.

The phone installer starts the shared X11 session rather than Cage-only
Wayland, since the selected app clients and Onboard require X11. It installs
NetworkManager, BlueZ, ModemManager, Blueman, PulseAudio, Openbox and packaged
Makepad fonts. Polkit authorizes only enumerated hardware actions for the
active local `mobile` session, not arbitrary root commands. Brightness uses
logind's `SetBrightness` on the local session; it cannot set the display to zero.

A persistent 3-pixel battery strip lives above both the shell and contained-app
surface. Its filled width is `screen width * battery percentage / 100`:
purple while any battery reports `status=Charging`; otherwise green above 50%,
yellow at 20-50%, red below 20%. The filled width grows as charge rises and
shrinks as it falls. `Full` / `Not charging` returns to the percentage color.
It polls Linux power-supply `type=Battery` / `capacity` / `status` every
10 seconds. Missing or invalid battery data
leaves an unfilled neutral track, never a fictional full battery.
`MOBILE_OS_BATTERY_PATH` overrides the sysfs directory only for fixture testing;
normal deployments leave it unset.

The updated standalone ARM64 QEMU runtime has been booted and its installed
binary checksum verified. Native Rust tests (32), hardware-helper tests (10),
app-host tests (15), and runtime-installer tests (3) pass. Framebuffer checks
at 448x1000 verified a 3-pixel strip with 448 green pixels at 100%, 224 yellow
pixels at 50%, and 67 red pixels at 15%; it stays above Settings, a contained
Calculator and Onboard. The production VM has no battery, so it displays the
neutral track without the fixture override.

Charging-indicator follow-up: 33 native ARM Rust tests pass. Framebuffer checks
verified purple growing from 112 pixels at 25% to 336 at 75%, then shrinking
to 224 at 50%, and switching to yellow at the same width on discharge.

NetworkManager manages QEMU Ethernet, and Settings Wi-Fi Scan explicitly
reports that no Wi-Fi adapter is exposed. Active-local-session polkit checks
pass; SSH sessions do not receive those hardware permissions. Settings changed
the actual PulseAudio volume to 37% and toggled speaker/microphone mute during
validation; audio was restored afterward. QEMU has no Bluetooth controller,
modem or backlight, so actual pairing, cellular activation, brightness and
Wi-Fi association are not emulator-validated. Returning from the pairing
surface to Settings is verified.

Read-only handset checks confirmed CPH2583 / pineapple with Android's `wlan0`,
cellular `rmnet` interfaces, and battery/USB power-supply entries. These are
Android-side observations, not proof that the Linux image has working Wi-Fi.
No phone partitions were changed for this work. Before booting a Linux phone
image, the matching vendor kernel/firmware/modules and the pineapple-v2 generic
overlay merge still need reconstruction and device validation; the QEMU kernel
is not a OnePlus boot kernel.

### Connected handset verification (2026-10-27)

Read-only ADB property checks on the connected handset reported:

| Property | Observed value |
| --- | --- |
| Model (system and vendor) | CPH2583 |
| Product device | OP595DL1 |
| Platform | pineapple / Qualcomm |
| Android | 16 |
| Build | CPH2583_16.0.10.501(EX01) |
| OTA identifier | CPH2583_11.F.57_2570_202608111406 |
| Security patch | 2026-08-01 |
| Bootloader | Locked (`flash.locked=1`, `vbmeta.device_state=locked`) |
| Verified boot | Green |
| Current slot | `_a`; A/B updates enabled |

These are software-reported identifiers, not proof of the handset's original
sales region or absence of a previous region conversion. No serial numbers or
IMEIs were collected. Partition names for both boot/recovery slots and slot A
init_boot, vendor_boot, dtbo, and vbmeta were visible; their contents were not
read or backed up.

**Bootloader and stock recovery access are confirmed; full stock restoration
is not validated.** Before unlocking or boot-image experiments:

- Personal-data preservation waived by the user on 2026-10-27: apps, media,
  and other personal data do not need to be backed up or retained. The
  shared-storage copy was stopped after an observed 1,158 files / 13.46 GiB;
  it is incomplete and unverified, not a full backup. Existing copied files
  were left on the host. A later instruction on 2026-10-27 authorized all
  Android-device access/manipulation procedures, while leaving Windows
  authorization requirements unchanged. This does not establish that an
  experimental image or destructive operation is technically safe.
- Obtain and validate a trusted stock restore package for the actual variant
  and compatible firmware. An incremental OTA alone is not a full restore kit.
- Windows fastboot detection is now verified. The initial test exposed
  hardware ID `USB\VID_18D1&PID_D00D` with Code 28 (driver not installed).
  After the user authorized driver installation, a matching signed package
  from Microsoft Update Catalog was installed through Windows UAC. A second
  bootloader test confirmed fastboot detection and successful return to
  Android. The user subsequently confirmed the stock recovery menu and its
  Reboot/Restart return to Android.
- Establish the restoration procedure for that package. Do not treat LineageOS
  installation images as stock recovery images or assume DIY EDL access.
- Confirm manufacturer service options if bootloader/recovery becomes
  inaccessible. Do not relock the bootloader with experimental images.

The current LineageOS installation guide lists CPH2583 and requires Android 16
stock firmware for its current release. That does not validate this project's
Linux kernel or provide a stock restoration procedure. No unlock, flash,
or partition write was performed. Two bootloader reboots and one recovery
reboot were requested.

After the user reported rebooting the phone, ADB confirmed that stock Android
finished booting (`sys.boot_completed=1`), with model/build unchanged and
`flash.locked=1`, `vbmeta.device_state=locked`. Thus return from the bootloader
attempt to stock Android was verified.

A subsequent `adb reboot recovery` request succeeded, but no ADB transport
or matching Android/OnePlus USB device was observed after 25 seconds.
This confirms only that the request was accepted, not that the recovery menu
loaded. The user was unavailable for screen confirmation. Subsequent ADB
checks confirmed Android boot completion and the locked state. At 17:37 on
2026-10-27, the user confirmed seeing stock recovery and using its reboot
option to return to Android. Recovery-menu access is therefore user-confirmed;
no repeat recovery test is needed.

### Windows fastboot driver and round-trip verification (2026-10-27)

- The official Google USB driver r13 download had valid Google catalog
  signatures but did not list `USB\VID_18D1&PID_D00D`. It was not installed
  or modified.
- A matching driver was obtained from
  [Microsoft Update Catalog](https://www.catalog.update.microsoft.com/ScopedViewInline.aspx?updateid=76f2c233-6100-4a64-8bee-113c2da0991d).
  Its unmodified INF explicitly lists that hardware ID for AMD64.
- The catalog signature validated as Microsoft Windows Hardware Compatibility
  Publisher. CAB SHA256:
  `4E89F4519CD3C82CEDA4676CCF1FB1A2BE2D4213E756309CA2FF43B2FCC32E73`.
- UAC-assisted `pnputil /add-driver <INF> /install` returned exit code 0.
  Windows lists the package as `oem49.inf`, provider Google, Inc.,
  version `08/28/2016 11.0.0.0`. No INF modification or signature-enforcement
  bypass was used.
- Fastboot then detected the bootloader and reported `product: pineapple`,
  `current-slot: a`, and `unlocked: no`.
- `fastboot reboot` returned OKAY. ADB subsequently confirmed
  `sys.boot_completed=1`, `flash.locked=1`, and
  `vbmeta.device_state=locked`.

Exact-build community-extracted partition archives were found at
[snowwolf725/OnePlus12-fw-repos](https://github.com/snowwolf725/OnePlus12-fw-repos/releases/tag/CPH2583_16.0.10.501(EX01)).
They are not a complete stock OTA or authenticated restoration kit and were
not downloaded. No trusted complete restore package or stock restoration
procedure has been validated. Do not substitute older firmware or assume
that a stock OTA can recover an inaccessible bootloader. Manufacturer
recovery options remain to be confirmed through
[OnePlus support](https://service.oneplus.com/us).
The user authorized obtaining the restoration kit, but authorization does
not validate package authenticity or compatibility. A further public-catalog
lookup using Oxygen Updater's published API was blocked by a web challenge;
no firmware was downloaded, purchased, or flashed.
The official US Software Upgrade link was also checked in a rendered
browser. It redirected to
[a OnePlus support article](https://service.oneplus.com/us/search/search-detail?id=2096229),
but no firmware download or restoration instructions were visible.
Accessible OTA locations on the connected phone yielded no usable package.
These checks do not prove that no compatible package exists; obtaining a
validated package/procedure from OnePlus remains an external prerequisite.

### Recovery assessment and service fallback

#### Recovery asset preparation (2026-10-31)

##### Alternative OS preparation: LineageOS

The user accepts a working alternative OS rather than requiring OxygenOS
restoration. The official LineageOS 23.2 `waffle` build dated 2026-10-29 was
downloaded with boot, dtbo, init_boot, recovery, vbmeta, and vendor_boot
images from the same build. All seven files matched SHA256 and sizes from
the official download API, and hashes were checked again after saving.
The build metadata is retained with the local downloads.

The OTA's `pre-device` field lists `OP5929L1,OP595DL1`, not `waffle`.
This matches `TARGET_OTA_ASSERT_DEVICE` in the official device BoardConfig;
the connected phone reports `OP595DL1`. Its CPH2573IN post-build fingerprint
also matches the official `lineage_waffle.mk` override; it is not evidence
that a different regional package should be substituted.

Read-only prerequisite checks confirmed CPH2583, stock Android 16, unlocked
bootloader, authorized ADB, completed Android boot, and 100% battery.
AccountManager reported zero accounts for the owner user, so no Google
account was present there to remove. Fastboot access was verified during
the unlock procedure. A comprehensive stock hardware-functionality check
has not been performed; working ADB is not proof that every function works.

No LineageOS images were flashed, no data was formatted, and no OTA was
sideloaded during preparation. Installation remains a separate operation.
Installation preflight subsequently verified fastboot product `pineapple`,
`unlocked: yes`, and active slot A. Reported slot A partition capacities were
201326592 bytes for boot/vendor_boot, 25165824 for dtbo, 8388608 for init_boot,
104857600 for recovery, and 65536 for vbmeta. The corresponding downloaded
LineageOS images fit these capacities (vbmeta is 12288 bytes; the other five
match their capacities). No slot was changed.

Stock diagnostics found display geometry, a Synaptics touch input device,
six camera service devices, enabled Wi-Fi, writable data storage, and a
100% battery. These are service/inventory smoke checks, not functional
hardware tests. The user was unavailable to confirm actual stock hardware
operation, so flashing was deferred rather than silently marking that
official prerequisite complete. Fastboot reboot returned OKAY without
partition writes; Android boot completion must be checked after the reboot.

LineageOS is an Android-based alternative recovery baseline, not this
project's native Linux port or a guarantee against boot-chain/calibration
damage. Original calibration contents remain unbacked-up.

##### Lineage Recovery installation started (2026-10-31)

Calibration backup completed after the successful LineageOS installation:
`persist` (33554432 bytes), `ocdt` (131072), `modemst1` and `modemst2`
(4194304 each), `fsg` (4194304), and `fsc` (131072) were copied from the
same handset in root-enabled Lineage Recovery. None of these sources was
mounted in recovery. Each local image matched the block-device size and
SHA256; source hashes before and after copying matched. These preserve the
current device-specific state, not a pre-installation snapshot.

Images and a hash manifest are stored outside the repository under the
host's local application-data recovery directory, with directory permissions
restricted to the current Windows account and SYSTEM. Do not publish them
or replace them with another handset's data. A first copy included `dd`
status output, failed integrity checks, and was replaced using a binary-safe
copy with status output suppressed; all six final copies passed verification.
This is a calibration/configuration backup, not a full disk image. No restore
write was attempted, and bootloader-inaccessible recovery is still unproven.
Earlier statements below about outstanding calibration backups are historical.

Final running-system verification on 2026-10-31 confirmed authorized ADB,
`ro.lineage.version=23.2-20261029-NIGHTLY-waffle`, Android 16,
`sys.boot_completed=1`, and active slot B. Both device provisioning and
user setup completion settings returned 1. `/data` mounted successfully
with approximately 453 GiB available. Wi-Fi was enabled and battery health
reported good at 100%. These service checks do not substitute for testing
camera, audio, cellular, Bluetooth, and other hardware functions.

The initial installation boot attempts failed with `init_user0_failed` and
later bootloader fallback. Recovery subsequently confirmed a completed data
wipe. A repeat sideload of the same verified ZIP targeted slot B; its log
reported filesystem verification success, post-install success, matching
reported ARB values (1 to 1), and "Update successfully applied, waiting to
reboot." After the user rebooted and completed setup, the checks above
verified successful LineageOS boot. No manual slot switch was performed.

Verified Boot reports orange. The running LineageOS build returned empty
values for `ro.boot.flash.locked` and `ro.boot.vbmeta.device_state`; those
missing properties must not be interpreted as a lock-state change. The
bootloader was last directly verified unlocked, and no relock command was
issued. This establishes a booted Android-based alternative OS, not native
Linux bring-up or guaranteed hard-brick restoration. Calibration backups
remain outstanding.

The user subsequently confirmed all stock hardware was working and requested
beginning installation. The six same-build LineageOS images were flashed in
the official guide's order: boot, dtbo, init_boot, vbmeta, vendor_boot, then
recovery after a bootloader reboot. Every send/write command returned OKAY.
`fastboot reboot recovery` returned OKAY. No low-level bootloader firmware,
calibration partition, or slot-selection command was written explicitly.

Recovery USB appeared, but ADB reported `unauthorized`; no recovery shell
or sideload connection was available. The user was unavailable to confirm
the recovery screen or perform Factory Reset / Format data and Apply update
/ Apply from ADB. A subsequent transport check remained unauthorized.
No data-format action or LineageOS ZIP sideload has been performed by the
host. Installation is incomplete, and the phone was left in recovery.
Do not reboot into the old Android system with the newly installed boot
components; complete the recovery installation sequence first.

The user then reported selecting Apply from ADB. ADB confirmed transport
`sideload` for the same CPH2583. The official ZIP was hash/size checked again
and sideloaded; ADB returned exit code 0 and `Total xfer: 1.00x` after progress
reached approximately 47%. This verifies host transfer completion, not the
recovery screen's final installation status or successful system boot.
The user was unavailable to confirm the install result and select Reboot
system now. No add-ons were sent. Final installation and first boot remain
to be verified on-device.

On the subsequent system-boot attempt, the user reported the recovery error
`init_user0_failed` with Try again / Factory data reset options. This indicates
failure to initialize the primary user's data; its exact cause is not yet
established. ADB remained unauthorized, so recovery logs could not be read.
The user was instructed to perform the offered full factory data reset and,
if formatting succeeds, reboot to system. Personal-data loss is authorized.
The user was unavailable to perform/confirm this action during diagnosis;
neither reset completion nor a successful LineageOS first boot is verified.
Do not relock the bootloader or repeat image flashing merely because this
data-initialization error occurred.

The user requested bootloader unlocking. After on-device confirmation and
Android setup, read-only ADB checks confirmed `flash.locked=0`,
`vbmeta.device_state=unlocked`, `verifiedbootstate=orange`, and
`sys.boot_completed=1`. The OTA identifier and build fingerprint still match
the stock build recorded above. Earlier locked-state observations are historical.
No custom firmware has been flashed.

Ten exact-build community archives were downloaded from the
[16.0.10.501 release](https://github.com/snowwolf725/OnePlus12-fw-repos/releases/tag/CPH2583_16.0.10.501(EX01)):
boot, init_boot, vendor_boot, recovery, dtbo, vbmeta, vbmeta_system,
vbmeta_vendor, system_dlkm, and vendor_dlkm. Each archive's SHA256 and size
matched the GitHub release API metadata. Each contained the expected single
image; extracted lengths were checked and image SHA256 values recorded in
the local recovery asset manifest. Boot/recovery, vendor_boot, AVB, and DTBO
format magic values were checked.

These checks establish download integrity relative to the community release,
not manufacturer authenticity or compatibility with every device partition.
The repository's extraction workflow reconstructs selected images from an
incremental OTA and a prior image set. This is not a full OTA, raw device
backup, or EDL package. Boot-chain firmware, full system/vendor contents,
and device-specific calibration data are not supplied by these ten archives.
No restoration operation has been tested.

Stock ADB runs as the unprivileged shell user; no `su` command was found.
An attempted read of one block from `persist` into `/dev/null` failed with
permission denied. No calibration bytes were copied or modified. `persist`,
`modemst1`, `modemst2`, `fsg`, and `ocdt` names are visible, but their contents
remain unbacked-up. Partition-capacity reads through sysfs were also denied.
Bootloader unlocking alone does not grant partition-read access.

Remaining recovery prerequisites:

- Obtain a complete compatible stock package and verify its provenance,
  metadata, and restoration procedure independently of the community images.
- Establish a reviewed privileged read-only backup method for original
  device configuration/calibration, without first flashing an unverified
  recovery or rooting image. Do not substitute another handset's data.
- Confirm image sizes against the actual target partition capacities and
  assess AVB/firmware compatibility before constructing any restore commands.
- Demonstrate the relevant recovery path before experimental partition
  writes. Do not relock with mixed or experimental images.

Personal apps/media preservation remains waived; device calibration is a
separate recovery requirement. Recovery preparation has started but is not
complete. The local assets are candidates only, not clearance to flash.

The user supplied research reporting that recent OnePlus devices require
authorized EDL service rather than the freely available MSM tools used on
older models. The supplied community/third-party citations are not direct
manufacturer confirmation for this handset/build. Record authorized OnePlus
service as the proposed hard-brick fallback, not a tested or guaranteed
restoration route. Do not assume possession of partition archives grants
access to an authorized flashing tool, or use unofficial credential/token
services.

The device-identification and bootloader/recovery-access assessment is
complete, and personal-data preservation is waived. No public complete
restoration kit has been validated. Before destructive bring-up, obtain
confirmation from OnePlus that service restoration is available for this
handset, including any restrictions after bootloader unlocking/custom OS use.
Non-destructive source, kernel, and image-development work can continue
without claiming the handset is ready to flash.

- [LineageOS OnePlus 12 device metadata](https://github.com/LineageOS/lineage_wiki/blob/main/_data/devices/waffle.yml)
  identifies CPH2583 as a supported `waffle` model, lists the SM8650 kernel
  repository/version (6.1), and notes firmware prerequisites for its recovery
  installation path.
- [OnePlus SM8650 kernel source](https://github.com/OnePlusOSS/android_kernel_oneplus_sm8650)
  contains a OnePlus 12 branch named
  `oneplus/sm8650_v_15.0.0_oneplus12`.
- [OnePlus SM8650 modules and device-tree source](https://github.com/OnePlusOSS/android_kernel_modules_and_devicetree_oneplus_sm8650)
  contains matching OnePlus 12 branches. Kernel, modules, device tree, and
  firmware must be treated as a compatible set; do not mix arbitrary branches.
- [Makepad Android app instructions](https://github.com/makepad/makepad#run-an-android-app)
  describe packaging an app for Android, not building a standalone OS. The
  phone OS target here is Linux; an Android APK is not the OS image.

## Current repository status

This repository contains the Makepad shell and framework checkout, plus an
initial ARM64 Linux userspace build path. It does not yet contain a OnePlus 12
device port, kernel build configuration, initramfs, boot image, or phone
flashing workflow. No kernel/image has been built or installed.

An initial Linux userspace integration now lives in `os/oneplus12/`:

- `build-arm64.sh` cross-compiles the Makepad shell, which hosts its apps in a
  single window, for AArch64 Linux.
- `build-rootfs.sh` assembles a Debian ARM64 root-filesystem directory and tar
  archive with the shell, Cage kiosk session, and standard Linux service
  packages.
- `install-userspace.sh` installs the shell as a Cage kiosk session on an
  already-running, native ARM64 Debian/systemd system, enables standard Linux
  Wi-Fi/Bluetooth/modem services, and does not modify kernel or boot
  partitions.
- `mobile-os-shell.service` starts the shell from `graphical.target`.

Home tiles launch open-source Linux clients only, in a contained X11 window.
The legacy Email, CEF Browser, Music, Files, Camera/Photos, Phone/Messages,
shared preview implementations, and built-in key-grid keyboard have been removed.
There are no built-in app or keyboard fallbacks. Calendar, Clock, Weather,
Settings/power, and Device Status remain shell features, along with Home,
navigation gestures and power-key handling.

```sh
cargo test --bin mobile-os-shell
cargo run --bin mobile-os-shell
```

Tapping the home calendar opens Calendar; tapping the time opens Clock;
tapping the weather widget opens Weather. Calendar saves local `.ics` events
and includes them in Home's upcoming events; its saved-file list remains a
shell widget. Clock's timer runs while the shell is open, and its daily alarm
time persists, but system wake scheduling and notifications are not configured.
Weather defaults to US ZIP 97216, uses zippopotam.us and the US National Weather
Service, and refreshes every 30 minutes. "Use my location" uses IP geolocation
(ipwho.is) until a device location service is wired up.

Shell state is stored below `$XDG_DATA_HOME/mobile-os-shell` or
`~/.local/share/mobile-os-shell`; `MOBILE_OS_DATA_DIR` overrides the root.
Clients manage their own mail, files, music libraries, photos and messages.
Existing legacy data is not deleted or migrated automatically. Calls/SMS and
camera capture still depend on separately validated Linux modem/camera drivers.

Contained clients require an **X11 session**. Cage-only Wayland sessions do
not provide containment or Onboard: client tiles report "<name> unavailable:
<error>", and no on-screen keyboard appears. Hardware typing remains available
for shell fields. Provisioning the packages alone does not add X11 to Cage.

On a Debian 12 (Bookworm) Linux build host, install the cross compiler and
rootfs tools:

```sh
sudo apt-get update
sudo apt-get install gcc-aarch64-linux-gnu debootstrap qemu-user-static binfmt-support
```

On a non-ARM64 host, also enable qemu binfmt for the ARM64 rootfs second stage:

```sh
sudo update-binfmts --enable qemu-aarch64
```

Install Rust stable and its AArch64 target, then build the shell and rootfs.
The rootfs builder downloads packages from Debian's Bookworm repositories:

```sh
rustup target add aarch64-unknown-linux-gnu
sh os/oneplus12/build-arm64.sh
sudo sh os/oneplus12/build-rootfs.sh
```

The builder stops rather than overwriting an existing `out/oneplus12/rootfs`
or archive. Its output is a Linux root filesystem archive, not a complete OS
or bootable OnePlus 12 image. A kernel, matching modules/device tree,
initramfs, firmware, partition/boot configuration, and a verified boot path
are still needed. The rootfs builder and shell have not been run on the
CPH2583; graphics, services, and radio hardware remain unvalidated there. It
also does not implement SMS, RCS, NFC, or radio-control UI.

### Userspace build and install on an existing Linux system

On a Linux build host, install Rust stable, the AArch64 Rust target, and the
GNU AArch64 cross compiler, then build the shell:

```sh
rustup target add aarch64-unknown-linux-gnu
sh os/oneplus12/build-arm64.sh
```

The alternative `install-userspace.sh` path can provision a **separately
booted Debian ARM64/systemd Linux installation**. Copy the shell binary and the repository's `os/oneplus12` and
`scripts` directories (preserving their relative layout) to that system.
After reviewing the installer and
confirming that replacing the default graphical session with the kiosk is
intended, run:

```sh
sudo env MOBILE_OS_INSTALL_CONFIRM=1 \
  sh os/oneplus12/install-userspace.sh \
  /path/to/mobile-os-shell
```

The installer enables `graphical.target` as the default, starts the shell on
the local display through Cage, and enables iwd, BlueZ, and ModemManager. This
is a system configuration change, but it does not write partitions. Keep a
working recovery path; the command is not applicable to OxygenOS or Android.

Both deployment paths install the native-app host, power-key helper,
Onboard theme and power service/policy assets under
`/usr/local/lib/mobile-os-shell/runtime` and the relevant system directories.
There is no CEF library download, distribution argument, resource copy or
`MAKEPAD_CEF_DIST_DIR` environment variable. The runtime installer's `--check`
validates required source assets without writing the destination; it refuses
to overwrite an existing runtime. Retain old runtime assets and review a
coordinated replacement rather than deleting them automatically.

Package lists include Python/AT-SPI, X11 host utilities, Onboard, the clients
below, and shared desktop libraries. Reader helper routes remain available to
external callers, but the shell has no legacy Files/preview entry point.
Contained apps and Onboard remain **X11-only**; the installed Cage service
alone cannot run them.

### ARM64 emulation performance

On an Intel Windows host, the ARM64 QEMU build uses software TCG emulation;
hardware virtualization does not accelerate a different guest CPU architecture.
Keep the shell's production build in release mode and avoid running heavy
compiler jobs during interactive QA. Increasing RAM does not improve an idle
guest that is not swapping.

The shell updates calendar cells only when the local date changes, clock and
event labels when the minute changes (or saved events invalidate the cache),
and the battery strip when its displayed charge/color changes. Timer countdown,
alarm checks, keyboard focus and native-app polling retain their existing
intervals.

A diskless ARM64 integer benchmark on the i9-12900K compared `max` with
`cortex-a72` and the default TCG translation cache with 256 MiB. Three timed
trials per setting produced identical checksums. Mean runtimes were 1.006 s,
0.995 s, 1.041 s and 1.023 s respectively. These small differences do not
justify changing the launcher's `max`, multithreaded TCG or four-core defaults,
and do not predict browser/GPU performance. The production VM disk was not
attached to any benchmark process.

The optimized ARM64 shell was built offline in release mode and installed
with SHA256 `d7726db3f96596abf4beaa634af3bc497c9b7d1f1eb1f269d4398ddaf0a04051`.
All 33 Rust tests passed. With no competing compiler work, Home idle CPU
fell from 29.9% of one guest core (20-second sample) to 6.4% (40-second sample),
about a 79% reduction. Home/calendar rendering, opening Clock and the Back
gesture were visually checked at 448x1000. This is an idle-shell measurement,
not a browser, timer-input, toolbar-button or handset hardware certification.
The prior binary remains available through the existing userspace rollback
mechanism, with an additional offline `before-performance-release` VM snapshot.

### Open-source app clients

All app tiles launch a single open-source client directly from Home through
`native-app-host.py --kind <app>` with no `--file`. The three-column tile order
is shown below; the last row is padded with one empty view.

| Home tile (DSL id) | Client id | Client (ARM64 Linux package) |
|---|---|---|
| PHONE (`phone_button`) | `calls` | GNOME Calls (`gnome-calls`) |
| MESSAGES (`messages_button`) | `messages` | Chatty (`chatty`) |
| CAMERA (`camera_button`) | `camera` | Cheese (`cheese`) |
| PHOTOS (`photos_button`) | `photos` | gThumb (`gthumb`) |
| MUSIC (`music_button`) | `music` | Lollypop (`lollypop`) |
| MAPS (`maps_button`) | `maps` | GNOME Maps (`gnome-maps`) |
| FILES (`files_button`) | `files` | Thunar (`thunar`) |
| NOTES (`notes_button`) | `notes` | Gnote (`gnote`) |
| CALCULATOR (`calculator_button`) | `calculator` | GNOME Calculator (`gnome-calculator`) |
| EMAIL (`email_button`) | `email` | Geary (`geary`) |
| BROWSER (`browser_button`) | `browser` | GNOME Web (`epiphany-browser`, executable `epiphany`) |
| SETTINGS (`settings_button`) | `settings` | Shell hardware and power settings |
| CONTACTS (`contacts_button`) | `contacts` | GNOME Contacts (`gnome-contacts`) |
| DEVICE STATUS (`connectivity_button`) | `connectivity` | Shell diagnostics |

#### Shared contacts

Phone (Calls, via folks), Messages (Chatty, via libebook), Email (Geary,
via folks) and Contacts all read the same Evolution Data Server
`system-address-book`. A contact created in any of them is visible to the
others. `60_mobile-os-apps.gschema.override` marks GNOME Contacts setup as done,
so it opens directly on that local book. It also disables GNOME Web's
redundant default-browser prompt, since link routing is handled by
`mobileos-mimeapps.list`. Calls and Chatty start Contacts by D-Bus
activation. `/usr/local/share/dbus-1/services/org.gnome.Contacts.service`
overrides the packaged service file and runs
`native-app-open.py --service org.gnome.Contacts`. That command asks the
active native host to start `gnome-contacts --gapplication-service` inside
the shell surface, then waits until the bus name is owned. With no
contained app open, the activation is refused rather than starting an
uncontained window.

VM QA on 2026-11-03 used a test contact created through the EDS D-Bus API.
It appeared in Contacts, in the Phone Contacts tab with its number, and as
live EDS address-book views opened by Chatty and Geary. The VM has no modem
or SMS account, which disables Chatty's new-chat button, and Geary has no
account configured, so their contact pickers could not be exercised in the
UI there. Ubuntu's GNOME Contacts 46 no longer exports the
`new-contact-data` action that Calls uses for "Add contact", so Calls hides
that menu item. Add contacts in the Contacts app instead.

#### GNOME Web sandbox

WebKit runs its web processes under bubblewrap, and the sandbox stays
enabled. Two VM-only causes made the browser abort on open (SIGTRAP):

- **Unprivileged user namespaces blocked.** Ubuntu's
  `kernel.apparmor_restrict_unprivileged_userns=1` blocked them, and the
  image has no AppArmor profiles.
  `/etc/sysctl.d/60-mobile-os-webkit-sandbox.conf` restores the upstream
  default. The `-` key prefix ignores keys that a kernel lacks, such as the
  OnePlus kernel.
- **Inherited ambient capability.** The PAM login session gives the shell
  an ambient `CAP_WAKE_ALARM`. bubblewrap refuses to run with it ("Unexpected
  capabilities but not setuid"). `native-app-host.py` clears ambient
  capabilities with `prctl(PR_CAP_AMBIENT_CLEAR_ALL)` before launching
  clients.

The shell now logs the full host stderr to the journal
(`mobile-os-shell: <app> host failed: ...`) and shows the last stderr line on
Home. The host also replaces a stale handoff socket left by a killed host.

Geary and GNOME Web replace the desktop Mozilla clients on the Home tiles;
no Android runtime or Android app is involved. They use their standard native
XDG account/browser storage. Old Thunderbird/Firefox profiles are preserved,
not automatically imported or deleted. Resizing a desktop app is not treated
as proof of mobile usability; narrow-screen visual and interaction QA remains
required for every selected app.

Clients share the local session D-Bus, accessibility bus, keyring and
GNOME Online Accounts service. Per-app `dbus-run-session` isolation has been
removed because it breaks service discovery and inter-app activation. Clients are
forced onto X11 (`GDK_BACKEND=x11`, `MOZ_ENABLE_WAYLAND=0`, `QT_QPA_PLATFORM=xcb`).
They fill the shell surface above a 32-pixel **Back to Home** button, resize
with it. Back requests a normal close; save/discard
prompts remain available, and canceling a prompt keeps the client open.
One root client occupies the surface at a time, but it may launch auxiliary
clients for links or attachments. Back closes the top window normally,
then returns to the previous client without closing it. The title/Back label
follows the active handoff. Browser links open an auxiliary Web window rather
than replacing an existing caller page. Single-window Calls, Chatty and Maps
are brought back to the foreground when reused. Hidden startup windows are
tracked without forcing focus; navigation and Back use visible windows only.
Closing the shell first requests
the top client window to close first. Failures appear as "<name> unavailable: <error>" in Home's
status line; no shell implementation is substituted.

`native-app-open.py`, a desktop-specific MIME default, and the host's same-user
mode-0600 Unix socket route HTTP/HTTPS links, `mailto`, `sms`, `geo`, local folders,
and supported document/image/media/archive attachments. Files remain accessible
to native file choosers and application Open/Save dialogs. `tel` links require
an explicit confirmation before Calls receives a dialing request. Requests
use argument arrays, not a shell; unknown schemes/types fail visibly rather than
opening an uncontained app. GNOME Online Accounts' own OAuth callback handlers
are not replaced. This is native URI/file integration, not an Android share sheet
or a claim that every application's proprietary sharing feature is supported.

Settings exposes Online accounts for provider browser sign-in. Account sharing
requires support in the receiving client; installing GNOME Online Accounts
alone does not prove that Geary can use a particular provider's OAuth account.
Direct IMAP accounts remain available. Provider support is not identical to Thunderbird
(especially Exchange/tenant policies), and no real account login is claimed
without testing it. GTK portal services and the MobileOS GTK portal preference
are installed for native file selection and OpenURI operations.

GNOME Calls, Chatty and Cheese depend on OnePlus 12 modem
(ModemManager/QRTR) and camera (CAMSS/sensor) support not yet validated on Linux;
without it they may launch but report no modem or camera. Calendar/Clock/Weather,
Settings and Device Status remain shell functionality, not client substitutes.

The X11 host tracks each private launch session after launcher exit and adopts
orphaned descendants as a Linux child subreaper. Window/accessibility checks
retain that session boundary. Same-user service dialogs may also be captured
when their X11 transient-parent hint references an already captured window;
unrelated service windows are not captured. Captured service-dialog fields are
eligible for keyboard accessibility. Host failures
preserve unsaved clients until they close normally.

Current native integration validation: 32 focused Python host, handoff and
runtime-install tests pass on ARM64. The shared-bus mail/browser GUI fixture
uses isolated, credential-free profiles and staged distribution packages;
it is not proof of installation into the production VM, provider authentication,
file-picker usability, or complete phone-adaptive layouts. Production deployment
and those interaction checks remain gates before handset installation.

The VS Code **Run native ARM64 mobile-app QA** task transfers the
current routing files and runs the focused tests. **Build and test mobile app
routing on ARM64** additionally runs the Rust tests and release build.
**ARM64 build progress (live logs)** provides optional native compiler/kernel
logs. Task terminals do not automatically reveal themselves or take focus;
open them manually when needed. Do not reboot the sole VM into package-install maintenance while
these port builds are active.

Historical removal validation, before the Geary/Web replacement (not current
mobile-app certification): Windows `cargo clippy --all-targets` was clean. On the ARM64
VM the build succeeds, clippy reports no lints in `src/`, `cargo test --bin
mobile-os-shell` passes 28 tests and `scripts/test-native-app-host.py` passes.
On screen, the 13-tile Home grid shows; PHONE opens GNOME Calls contained (no
modem: "Can't place calls") and **Back to Home** closes it; EMAIL opens
Thunderbird contained; Onboard sits over the keyboard panel and types into shell
fields without an accessibility prompt.

The Makepad window-manager checkout has a Linux Wi-Fi panel backed by iwd
(`makepad/apps/wm/src/shell/wifi_linux.rs`). The standalone home-screen app in
this repository does not embed that window manager or control the radio, so
the presence of that code is not evidence that Wi-Fi works on the CPH2583.
The home screen now has a Linux-only **Device Status** diagnostic tile. It
checks sysfs for Wi-Fi, Bluetooth, cellular-modem, and NFC interfaces and
reports RCS as not implemented. These are hardware/interface presence hints
only; they do not connect to the system services or operate the radios.

## ARM64 virtual-phone test target

### Standalone Mobile OS QEMU image

The current VM is `~/mobile-os-qemu/mobile-os.qcow2`. It boots directly into
Mobile OS at 448x1000, using the bundled ARM64 Linux kernel and initramfs.
There is no Ubuntu desktop, LightDM login, cloud-init seed server or source
checkout required at runtime. Linux remains the kernel and system-service
foundation; Mobile OS is the default graphical system session.

Start with `.\scripts\virtual-phone.ps1 -Action run`, or the copied
`Start-Mobile-OS.ps1` inside the bundle. `-Action check` verifies boot assets;
`-Action ssh` uses the local private key with a dedicated known-hosts file.
SSH is loopback-only on port 2224, public-key only, as `mobile`; passwords and
root SSH login are disabled. Do not distribute the optional `id_ed25519`
private key or `known_hosts` file with the image.

The package contains `mobile-os.qcow2`, `kernel.gz`, `initrd.img`,
`SHA256SUMS`, and `build-info.txt`. The checksum for the writable disk describes
the initial export, not its contents after running. The launcher verifies
immutable kernel/initramfs checksums on each boot.

`os/virtual-phone/build-image.sh` exports packaged ARM64 runtime files from
a build guest into a fresh ext4 disk. It does not copy home directories,
account passwords, SSH host keys, saved emails, Wi-Fi credentials, or the
development tree. Native Geary, GNOME Web and the other app clients
are installed; Makepad font resources are installed separately from source.
Build the shell in the ARM64 build guest with:

```sh
MAKEPAD_PACKAGE_DIR=/usr/local/lib/mobile-os-shell/assets cargo build
sudo bash os/virtual-phone/build-image.sh /path/to/new-output \
  target/debug/mobile-os-shell /path/to/optional-ssh-public-key
```

The output path must not already exist. The builder requires the installed
client packages (including Geary and Epiphany), image tools in the
build guest. The packaged session starts Xorg, a minimal Openbox window
manager (no desktop/panels), PulseAudio, Mobile OS and Onboard.
Native windows are withdrawn from Openbox before reparenting, avoiding the
window-manager race that otherwise leaves contained apps blank.

Verified on ARM64 QEMU: direct boot into the 448x1000 fullscreen shell,
packaged fonts, PulseAudio connection, contained GNOME Calculator at 448x938,
Onboard show/hide, and Back closing the client. The native-host suite passes
15 tests; Windows launcher syntax and offline checkpoint/restore tests pass.

The previous `~/mobile-os-virtual-phone` Ubuntu development VM was shut down
and deleted after this validation. Only `~/mobile-os-qemu` remains.
Older instructions below
document its build/bring-up history, not the active VM launch procedure.

The virtual phone is a **QEMU `virt` ARM64 Linux machine**, not an emulation
of the OnePlus 12/SM8650 hardware. It runs alongside the existing x86 Linux
development VM on Windows. The guests have separate disks and loopback-only
ports, so ARM testing does not change the development VM or handset.

From Windows PowerShell:

```powershell
.\scripts\virtual-phone.ps1 -Action setup
.\scripts\virtual-phone.ps1 -Action run
```

Setup downloads the Ubuntu 24.04 ARM64 cloud image over HTTPS and checks its
SHA256 against Ubuntu's published checksum list before creating a 40 GiB
qcow2 disk. Default storage is
`%USERPROFILE%\mobile-os-virtual-phone`. The virtual machine uses four
emulated CPU cores, 6 GiB RAM, UEFI, virtio storage/network/graphics, a
900x2000 portrait display, USB tablet/keyboard, and virtual HDA audio.
The framebuffer must be at least 640 pixels wide during UEFI startup;
a narrower portrait framebuffer triggered a firmware console assertion.
The resolution approximates a phone's aspect ratio, not the physical
OnePlus panel or its density.

SSH is `tester@127.0.0.1` on port **2223**, password **<legacy-test-password>**. The first
boot installs graphical/native-app dependencies and Rust through cloud-init;
ARM CPU emulation makes this slow. The
cloud-init seed HTTP server binds to loopback port **8001**. This ARM64 VM is
the only test environment: the former x86_64 VM (SSH 2222, `%USERPROFILE%\limbo-vm`)
was deleted on 2026-11-01, together with the kernel/DT build tree it held
(`~/oneplus12-build`); those outputs must be rebuilt in the ARM64 VM when
needed. These development accounts
and services must not be exposed to a LAN or the internet.

```powershell
.\scripts\virtual-phone.ps1 -Action sync
.\scripts\virtual-phone.ps1 -Action ssh
```

The same shell source is used for both architectures. The cross compiler
also needs ARM64 development/runtime libraries, not the x86 host libraries.
After provisioning the ARM guest, capture a matching sysroot there:

```sh
sudo tar -cf /tmp/virtual-phone-sysroot.tar -C / \
  usr/include usr/lib/aarch64-linux-gnu usr/lib/ld-linux-aarch64.so.1 lib
```

Transfer that archive to the x86 Linux build VM and extract it as a normal
user into `~/arm64-sysroot`. The archive preserves the ARM guest's merged-usr
`lib -> usr/lib` symlink; do not extract it into the build VM's `/`.
With the GNU AArch64 compiler and Rust target installed, run:

```sh
cd ~/mobile_os_shell
sh os/virtual-phone/build-shell.sh ~/arm64-sysroot
```

This wraps the existing ARM64 builder with target library/sysroot and
transitive-library search paths. It does not embed build-host paths as a
runtime library search path. Transfer the resulting
`target/aarch64-unknown-linux-gnu/release/mobile-os-shell` binary into the
same relative location in the ARM guest. Install the client packages and
helper/theme resources at their runtime paths; no CEF distribution is needed.

Inside the ARM guest's graphical session:

```sh
cd ~/mobile_os_shell
sh os/virtual-phone/run-shell.sh
# Optional: launch the shell automatically on future graphical logins.
sh os/virtual-phone/install-session.sh
```

The launcher explicitly selects Mesa software rendering and switches the
900x2000 firmware output to a 448x1000 portrait mode after UEFI has booted.
This keeps the QEMU window phone-sized without fractional input transforms.
Initial
shader compilation may leave a blank window temporarily. Emulated input
is slower than the x86 VM; automated typing needed a 250 ms character delay
to avoid dropped input during testing.
This tests ARM64 execution, not Qualcomm GPU support. The virtual
guest currently uses Ubuntu/X11 for compatibility with the native reader
apps; it is not the proposed Debian/Cage phone rootfs or a OnePlus boot image.

### Safe checkpoints

Shut down the guest cleanly (`sudo poweroff` over SSH), wait for QEMU to
exit, then:

```powershell
.\scripts\virtual-phone.ps1 -Action checkpoint -CheckpointName known-good
.\scripts\virtual-phone.ps1 -Action restore -CheckpointName known-good
.\scripts\virtual-phone.ps1 -Action run
```

Restore discards guest-disk changes since that checkpoint, including guest
files and app data. These are disk-only offline checkpoints, not suspended
CPU/device-state snapshots. Both operations reject a locked/running disk.
Use a new checkpoint name for each baseline. Run launcher regression tests
with `.\scripts\test-virtual-phone.ps1`; they verify actual byte restoration
on a scratch qcow2 disk and reject locked disks/invalid names.

### Scope of the evidence

Virtual boot, ARM64 binaries, userspace services, UI/input, virtual
networking, and disk rollback can be tested here. A successful test does
**not** validate the OnePlus kernel/device tree, boot-image format, secure
boot/rollback behavior, real GPU/touchscreen, radios/modem, cameras,
charging, thermals, or suspend. Virtual wired networking is not working
phone Wi-Fi; virtual HDA is not the phone's audio driver. Physical-device
bring-up and the unresolved stock-restoration risk remain separate.

### Files in the virtual phone

The ARM guest has its **own disk**. Windows files and the physical phone's
storage are not mounted or copied into it automatically. An empty Files screen
on a fresh guest does not mean its filesystem is broken.

Mobile OS Files is currently a **supported-file library**, not a directory
browser for `/`, hidden files, or arbitrary file extensions. It discovers
recognized files in the guest user's XDG folders, including Documents,
Downloads, Music, Pictures and Videos, plus Mobile OS app storage. Press
**Refresh** after copying a file. **Import file** takes an existing
guest-local file path and copies it into app storage; it is not a Windows
file picker or a download command.

For example, from Windows PowerShell, copy a local document into the guest:

```powershell
scp -P 2223 .\example.txt tester@127.0.0.1:Documents/
```

The legacy test password is omitted from this source snapshot. The file then has guest path
`/home/tester/Documents/example.txt`; Refresh discovers it without importing
another copy. Use the guest's Thunar file manager for directory operations
outside the shell library. The cloud-init dependency list includes Thunar;
for an older guest created without it, repair that guest with
`sudo apt-get install -y thunar`. Updating the seed does not rerun
cloud-init's package stage on an existing guest.

### Feature review on 2026-10-27

**Historical evidence:** this review predates removal of the built-in apps and
keyboard. Its CEF, gallery, phone and mail results do not describe the current
client-only shell. This was a live ARM64 guest review, not certification of every file format,
network protocol, or physical OnePlus driver. Tests used synthetic files and
local records, with no handset changes or real mail credentials.

| Area | Observed result | Remaining limits |
|---|---|---|
| Guest filesystem | Writable; about 29 GiB free; synthetic personal-folder files and app records survived a VM restart | Separate from Windows and phone storage; Files is a bounded supported-file index |
| Files | Six synthetic file types were discovered; thumbnails, Refresh, successful import and missing-path error were exercised | No shell directory navigation, rename, delete, or Windows picker |
| Text editor | Mousepad opened inside the shell; edited text was saved and verified on disk; Back closed it | Save-conflict prompts were not exhaustively tested |
| Photo/PDF/archive readers | Ristretto displayed PNG; Evince rendered a one-page PDF; Xarchiver listed a ZIP member | Archive extraction, every document/image format and all dialogs were not tested |
| LibreOffice | Writer eventually rendered a synthetic RTF, but its cold-start window escaped containment and obscured shell navigation | **Failed integration check**; the host entered its error-preservation path; ordinary app close was needed to recover. Do not count this as a contained-reader pass |
| Photos | Automatic discovery, image display and rotation were exercised | Pinch gestures and video playback were not certified |
| Music | WAV decoded, playback time advanced, Pause appeared, and PulseAudio exposed an output stream; Stop was exercised | The fixture was silent; audible Windows output and other codecs were not verified |
| Calendar | A local event was saved as ICS and persisted across restart | External-calendar synchronization and reminder notifications are not implemented |
| Clock | Three-second timer reached its finished state; daily alarm was saved and persisted | No system notification or device wake; timer only runs while shell is open |
| Phone/Messages | Contact save/search and message draft save were exercised | No working calls, SMS, RCS or modem integration; contact/draft preview area clips at this portrait size |
| Browser | ARM CEF rendered DuckDuckGo and Example Domain over HTTPS; address entry, menu and recorded history were exercised | Tabs, bookmark persistence, downloads, find, website permissions and all codecs were not certified in this review |
| Email | Account setup rendered; empty sign-in rejected with a validation message | No authenticated IMAP/POP3/SMTP or real mail send/receive tested |
| Weather | NWS observation populated Home and Weather | Default US ZIP is not the phone's location; location access and refresh failure cases were not certified |
| Keyboard/navigation | Keyboard auto-show/hide, reader resize, Home/Back and clipboard entry worked on exercised screens | Fast scripted physical-key input can reorder under emulation; pasted input was used to verify exact field values. This does not certify high-rate physical typing |
| Device Status | Reported absent Wi-Fi, Bluetooth, modem and NFC interfaces rather than claiming working radios | Multiline result is clipped in the Home status area at 448x1000 |
| Settings/Maps/Notes/Calculator | Tiles report that they are not implemented | Placeholders, not functional applications |
| Camera/hardware | Camera screen correctly waited for an available device | No emulated camera, phone GPU/touchscreen, radio, charging, thermal or suspend validation |

Confirmed setup repair: the original seed installed XFCE session components
but omitted Thunar. This produced desktop file-manager launch/activation
timeouts independently of the working Mobile OS file library. Thunar was
installed in the existing guest and added to the seed for future guests.
After a guest restart, `xdg-open` opened Documents in a real Thunar window,
which displayed its directory and free space; it was then closed normally.
The missing XFCE panel warning is separate from shell functionality.

Stability finding: the QEMU process stopped during a later diagnostic run
without a guest shutdown record; its cause was not established. The disk
passed `qemu-img check`. A four-vCPU recovery attempt then stopped making
boot progress; a one-vCPU fallback reached SSH and shell autostart. Neither
the cause nor a permanent emulator stability fix is established. To try that
fallback on a stopped guest:

```powershell
.\scripts\virtual-phone.ps1 -Action run -Cpus 1
```

Software emulation can make first launch, shader compilation, and office
startup very slow. A process/window existing is not by itself a rendering
pass. The fallback ultimately rendered Home; after synthetic test data was
removed, the shell was restarted normally and Home rendered again. The VM
was left running with one vCPU; the launcher default remains four.
No new rollback checkpoint was created. The initial `arm64-shell-tested`
checkpoint predates this review and the
Thunar repair; restoring it also restores the older installed package set.

Review-time regression checks: **9 Python native-host tests** passed, and the
PowerShell launcher suite passed syntax, byte-level checkpoint restoration,
running-disk lock rejection and invalid-name rejection. The earlier **74
ARM64 Rust tests** below were not rerun in this review; no Rust source or
shell executable was changed.

### Initial validation on 2026-10-27

Historical validation of the previous implementation; built-in app/keyboard
and CEF evidence below does not apply to the current client-only shell.

- Ubuntu booted through ARM64 UEFI; SSH reported `uname -m = aarch64`.
- The shell cross-build produced an AArch64 ELF executable and ran under
  the ARM64 guest with no missing dynamic libraries.
- The source, binary, and linuxarm64 CEF runtime deployment archive had the
  same SHA256 on the build VM, Windows, and ARM64 guest.
- All **74 Rust tests executed on ARM64** and **9 Python native-host tests**
  passed.
- Home rendered using Mesa llvmpipe. Files navigation/import, automatic
  keyboard activation and actual on-screen key entry were exercised.
- A text fixture opened in ARM64 Mousepad contained inside Mobile OS, with
  its keyboard visible. This does not certify every native app or CEF page.
- The guest enumerated virtual HDA audio after installing the matching
  kernel's extra modules. Audible playback was not verified.
- The initial seed requested the nonexistent
  `linux-modules-extra-generic` meta-package. It was corrected to install
  `linux-modules-extra-$(uname -r)`; the running guest was repaired, package
  audit/dependency checks passed, and the corrected cloud-init package
  stage/schema were validated successfully. Original bootstrap errors
  remain in the historical cloud-init logs.
- Launcher tests verified checkpoint/restore by writing different byte
  patterns and restoring the original, plus running-disk lock rejection.
- The real guest shut down cleanly, passed `qemu-img check`, and was saved
  as checkpoint `arm64-shell-tested` (alongside the original `pristine`
  checkpoint). A subsequent boot confirmed shell autostart, the 448x1000
  mode, virtual audio enumeration, unchanged shell SHA256, and cloud-init
  status `done` with no current errors.
- Shell SHA256:
  `bb4264a346bc57d40d22ed4b0a6b2b0f1c7e3fd0a1710f4977099db0ce49f046`.
- No Android-device operations were performed for this virtual target.

## Radio and messaging support plan

Use standard Linux userspace services rather than putting hardware control in
the home-screen UI:

| Capability | Linux integration target | OnePlus 12 status |
| --- | --- | --- |
| Wi-Fi | iwd D-Bus service, reusing the Makepad WM adapter where the WM is used | Not validated; requires a working kernel driver, matching firmware, and iwd on the device |
| Bluetooth | BlueZ D-Bus service, with the matching kernel driver and firmware | Not validated; controller discovery and pairing must be tested on-device |
| SMS | ModemManager D-Bus API, with the modem exposed through a supported Linux modem protocol/driver | Unknown; device metadata alone does not establish that the cellular modem is usable from Linux |
| NFC | Linux NFC/NCI kernel support plus a compatible userspace service/client | Unknown; device driver, firmware, and supported NFC operations must be established |
| RCS | No generic Linux service can be assumed | Not implemented; requires a compatible carrier IMS/RCS stack and modem integration, which may be proprietary and region/carrier dependent |

These are OS-level services. Future apps should use narrow interfaces to those
services; they should not independently access kernel devices or duplicate
radio policy. Do not show a capability as available until the service is
present and the device operation has succeeded. In particular, a visible
toggle, a sysfs interface-presence hint, or a successful desktop build is not
proof of phone-radio support.

RCS must not be advertised as supported just because SMS works. If the
required IMS/RCS implementation cannot be legally and technically integrated
without Android services, RCS will remain unsupported; ordinary SMS can still
be implemented independently if Linux can access the modem.

## Required bring-up work

### Device power controls

Open **Settings** on the home screen for **Device power**, choose **Restart**
or **Shut down**, then **Confirm**. **Cancel** clears the selection and closes
the controls. Unsaved application work may be lost. On a physical keyboard,
**Ctrl+Alt+P** opens the same settings controls; key repeats do not retrigger it.

On the native Linux target, hold **Power + Volume Up for two seconds** to
open the same controls. The installed `mobile-os-power-keys.service` observes
Linux evdev codes KEY_POWER (116) and KEY_VOLUMEUP (115), including buttons
exposed by separate input devices. It emits one request per hold and resets
when either button is released. It does not grab or suppress volume events.
While running, it inhibits logind's default power-key handling so a short
power press does not bypass confirmation. Firmware emergency long-press
behavior is outside this service's control.

The service runs as root only to read input devices and publish an atomic
request under `/run/mobile-os-power`; the shell remains unprivileged.
Confirmed actions call systemd/logind. A narrowly scoped Polkit rule allows
only the local, active `mobile` user session to request ordinary restart or
power-off; it does not bypass inhibitors or grant general administrative
access. Denials are displayed and logged. This is not an unsaved-document
shutdown coordinator.
If a contained reader is open, the menu requests its normal close first and
waits for any unsaved-document dialog before showing power controls.

Both Linux deployment paths install and enable the key monitor and permission
rule. The mapping must be verified on the actual OnePlus Linux input driver;
no physical-phone button test or shutdown was performed. These controls do
not modify LineageOS or the Android power menu. Hardware-trigger requests
require the shell to be running; systemd power management still works outside
the shell via administrative tools.
Validation included two physical-combination threshold/release tests, four
runtime deployment tests, Linux compile/build, shell syntax, service
verification, and live keyboard-menu rendering. No real restart or power-off
was executed during validation.

### Updating the Linux userspace

Both the rootfs builder and native Debian installer install
`os/oneplus12/update-userspace.sh` as `/usr/local/sbin/mobile-os-update`.
This operates on the future native Linux target, not LineageOS/Android.
For shell-only changes that retain runtime dependencies and data compatibility:

```sh
# Transfer the ARM64 binary using the target's established SSH connection.
# Obtain the expected hash from the trusted release/build host, not the download.
sudo mobile-os-update install /path/to/mobile-os-shell EXPECTED_SHA256
sudo systemctl restart mobile-os-shell.service
sudo journalctl -u mobile-os-shell.service --no-pager -n 100
# If the UI fails, restore the previous executable and restart:
sudo mobile-os-update rollback
sudo systemctl restart mobile-os-shell.service
```

The updater checks the expected SHA256 and AArch64 ELF architecture, stages
the executable in a hash-addressed release directory, retains the prior
release, and atomically switches the executable symlink. It serializes updates
with a lock, refuses repeated installation of the current hash, and validates
the prior executable's hash on rollback. Initial regular-file installs are
migrated automatically on the first update. It does not restart the UI itself,
modify user data, install dependencies, or flash boot/firmware partitions.
Keep a working diagnostic/SSH channel while restarting the UI.

Hash verification requires a trusted hash delivery channel; it is not a
signature system. Only root should run the updater. Binary rollback does not
undo application-data migrations or ensure library compatibility. Dependency
or schema changes require a separately reviewed migration/release plan.
The updater leaves `/usr/local/lib/mobile-os-shell/runtime` unchanged.
Native-app-helper or Onboard-theme changes therefore require a coordinated runtime
deployment; binary-only rollback cannot restore those assets.
Power-loss durability and automatic boot-health rollback are not implemented.
The updater was tested in a private mount namespace in the x86 VM using
AArch64 executable fixtures: update, repeated-install rejection, rollback,
rollback reversal, bad-hash rejection, and corrupted-previous rejection passed.
No VM kiosk executable or phone installation was changed by these tests.

Kernel/initramfs/module/rootfs upgrades remain a separate release tier:
build and retain a complete matched image set with source revisions, manifests
and hashes; preserve the working recovery environment and calibration backup;
test the new images and the exact fallback procedure before device writes.
Do not infer that Android's A/B OTA protocol automatically supports a Debian
rootfs. Native partition layout, slot activation, boot-success marking, and
fallback still need implementation and validation. Never distribute a generic
flashing script or firmware downgrade as a userspace update.

### Verified native boot-stack baseline (2026-10-31)

After calibration backup and recovery reboot, authorized ADB again reported
`sys.boot_completed=1`, LineageOS 23.2-20261029, and slot B. The running kernel
reported `6.1.177-g311084c0cf6d`, AArch64. Wi-Fi was enabled but disconnected;
Bluetooth was ON but disconnected. Camera service enumerated six devices,
with two normal/public cameras. Network traffic, Bluetooth pairing, camera
capture, audio, cellular, sensors, and power behavior remain untested.

The official build manifest was downloaded and its SHA256 checked against
the same official build API used for the installation files. It pins these
source revisions for the working Android baseline:

| Repository | Revision |
| --- | --- |
| [SM8650 kernel](https://github.com/LineageOS/android_kernel_oneplus_sm8650/tree/311084c0cf6df5ff8f391532aae1f1b076ac2245) | `311084c0cf6df5ff8f391532aae1f1b076ac2245` |
| [Device trees](https://github.com/LineageOS/android_kernel_oneplus_sm8650-devicetrees/tree/ac4deaf4f4e02fd17360be0acd6d5aa834736b5c) | `ac4deaf4f4e02fd17360be0acd6d5aa834736b5c` |
| [External modules](https://github.com/LineageOS/android_kernel_oneplus_sm8650-modules/tree/ddaac3ea905c2bb9bea7452779d9f4653b78d4b6) | `ddaac3ea905c2bb9bea7452779d9f4653b78d4b6` |
| [Common device configuration](https://github.com/LineageOS/android_device_oneplus_sm8650-common/tree/e84caeb25a6fc45a458558a23c1927b1c3c03c8c) | `e84caeb25a6fc45a458558a23c1927b1c3c03c8c` |
| [Waffle configuration](https://github.com/LineageOS/android_device_oneplus_waffle/tree/bcaf432d36d97b2d42d131a34477966dd0f33b6d) | `bcaf432d36d97b2d42d131a34477966dd0f33b6d` |

These are a matched, reproducible research baseline, not evidence that Debian
can use the Android graphics/radio interfaces without adaptation.

Read-only header inspection of the verified installed-build image files found:

| Image | Header version | Kernel bytes | Ramdisk bytes | Other |
| --- | --- | --- | --- | --- |
| boot | 4 | 35580416 | 0 | Header size 1584 |
| init_boot | 4 | 0 | 2815312 | Header size 1584 |
| recovery | 4 | 0 | 18991475 | Header size 1584 |
| vendor_boot | 4 | N/A | 17182662 | Page size 4096; header size 2128; DTB bytes 3201893 |

The vendor_boot command line is
`sysctl.kernel.firmware_config.force_sysfs_fallback=1 bootconfig`.
The kernel lives in boot while the generic ramdisk is separate in init_boot;
recovery is not a standalone kernel image. Any temporary Linux boot proposal
must account for this split, vendor ramdisk fragments, bootconfig, DTB/DTBO,
and matched early storage/display modules. Do not assume that substituting
one ramdisk or running `fastboot boot` is supported or sufficient.

The inspected LineageOS common configuration uses `gki_defconfig` with
`vendor/pineapple_GKI.config`, device-specific DTB flags, LZ4 ramdisks,
and separate vendor_boot/recovery/system_dlkm/vendor_dlkm module lists.
Rebuild from the pinned sources and their matching build configuration before
changing ABI-sensitive components; do not combine arbitrary kernel/modules.

Only shell/userspace builders currently exist under `os/oneplus12`; there is
no native Linux kernel/initramfs/image build pipeline yet. At this inspection,
Windows had no installed WSL distributions and no running QEMU process.
Existing VM disks were not checked or started. A usable Linux build host,
the pinned source toolchain, an early diagnostic initramfs, and a storage plan
that preserves the working LineageOS baseline must be established next.
No experimental boot or partition write was performed for this baseline.

Build-host startup was attempted next using the existing x86 Ubuntu VM.
Its qcow2 passed `qemu-img check` with no errors. The existing launcher
booted QEMU, and one authenticated SSH session reported x86_64, approximately
9 GiB free on the root filesystem, and installed `aarch64-linux-gnu-gcc`
and `cpio`. `clang` and `lz4` were not found on that session's PATH; Cargo
was also not on PATH, which does not prove the user-local Rust toolchain
is absent. No dependencies were installed.

Subsequent SSH probes timed out or closed before authentication despite
the QEMU process remaining present. The launcher was stopped after these
failures; do not count this as a reliable build host. No diagnostic initramfs
or kernel build was produced. Resolve VM responsiveness or select another
Linux build host before downloading large source trees; its observed 9 GiB
free is not sufficient assurance for a full kernel/modules toolchain build.
The phone was not rebooted or modified during these host checks.

The next build-host attempt succeeded with one virtual CPU and 4096 MiB RAM.
Three separate authenticated SSH sessions worked before a clean guest
shutdown. The offline disk was expanded from 40 to 120 GiB and again passed
`qemu-img check`. On reboot, Ubuntu automatically expanded its root
filesystem, leaving approximately 86 GiB free after tool installation.
No existing build artifacts were deleted.

Missing guest tools `clang`, `lld`, `lz4`, and `device-tree-compiler` were
installed using Ubuntu's package manager. Verified versions were Clang/LLD
18.1.3, LZ4 1.9.4, DTC 1.7.0, and user-local Cargo 1.99.1; GNU AArch64 GCC
and cpio were already present. Clang successfully produced an AArch64 object
and readelf confirmed its machine type; the temporary probe was removed.
These distro tools are validated host utilities, not a substitute for the
pinned kernel's required Android toolchain/configuration.

At the time, the x86 VM (since deleted) ran with `-Cpus 1
-Memory 4096` on loopback SSH port 2222. This resolved the
immediate build-host blocker but does not establish the root cause of the
earlier multi-vCPU SSH instability. No kernel or diagnostic initramfs was
built yet, and no handset changes were made. Next, obtain the pinned kernel
build configuration/toolchain and construct a host-tested diagnostic ramdisk
before considering a device boot experiment.

### Diagnostic initramfs prototype (2026-10-31)

`os/oneplus12/build-diagnostic-initramfs.sh` builds a static AArch64 `/init`
from `diagnostic-init.c`, a root-owned newc archive, a gzip copy, and SHA256
checksums in a new output directory. It refuses to overwrite existing output.
Run on the Linux host:

```sh
sh os/oneplus12/build-diagnostic-initramfs.sh /path/to/new-output
qemu-aarch64 /path/to/new-output/root/init --self-test
```

At PID 1, init attempts only devtmpfs/proc/sysfs mounts, connects the kernel
console, reports kernel/architecture, and waits. It does not mount block
devices or start Android, a UI, USB ADB, networking, or radios. It is not a
complete boot image and must not be flashed directly.

The prototype was built in the x86 VM and its AArch64 self-test executed
under QEMU user emulation. Archive entries, gzip integrity, static ELF
layout, hashes, non-PID1 rejection, and existing-output rejection passed.
`qemu-user` was installed after the emulator validation command reported
the missing executable. Transferred shell-script CRLF line endings were
normalized before building. Outputs are retained in the guest under
`~/mobile-os-diagnostic-20261031`. The emulated self-test does not test
kernel PID 1 execution, the mounts, phone hardware, or a phone boot.

The pinned kernel's `build.config.constants` specifies
`BRANCH=android14-6.1` and `CLANG_VERSION=r487747c`; its common configuration
uses a hermetic Android build-tools path and KMI generation 11. The host's
Ubuntu Clang 18 is not the specified compiler. The exact Android Clang,
build tools, matched sources/modules, and image integration remain to be
obtained and tested. No kernel was rebuilt and no phone image was loaded.

The pinned kernel, external module, and device-tree repositories were then
fetched into `~/oneplus12-build/sources` on the Linux VM using shallow Git
fetches of the exact revisions listed above; each checked-out HEAD was
verified against its expected revision. Approximately 84 GiB remained free.
No kernel compilation or handset write was performed.

The actual installed-build manifest pins the Android Clang repository to
`9916fb51ccb914d62d35ad9a7b9b21d2ef046928`. Its directory listing contains
r547379, r563880, r563880c, and r574158, but not r487747c. Therefore the vendor
build.config constant alone does not identify the compiler used by the
LineageOS build pipeline. Resolve its kernel-build override and exact compiler
selection before claiming a reproducible matching kernel build; do not
silently use the Ubuntu compiler or assume the earlier r487747c value is final.

Further inspection of the verified boot image's uncompressed kernel banner
resolved the compiler identity: Android Clang build 14054515, based on
**r563880c**, Clang/LLD 21.0.0, LLVM revision
`5e96669f06077099aa41290cdb4c5e6fa0f59349`. Use the `clang-r563880c`
subdirectory at the pinned compiler repository revision, not the vendor
r487747c constant.

### Pinned compiler and kernel preparation

The compiler is now checked out in the Linux VM under
`~/oneplus12-build/toolchains/clang-pinned/clang-r563880c`. A Gitiles archive
download was truncated and failed gzip validation; it was not extracted or
used, and the incomplete archive was removed. A shallow, blob-filtered Git
checkout of the exact compiler revision succeeded instead. Sparse checkout
selected `clang-r563880c`; HEAD verification and Git connectivity checks passed.
Running both compiler and linker produced the exact versions above, and a
compiler smoke test produced an ELF64 AArch64 object.

The Android `platform/prebuilts/build-tools` repository is checked out at
`412724a805835d89234d67c363f7ada7f5f8a67f` under
`~/oneplus12-build/toolchains/build-tools-pinned`, selecting `linux-x86` and
`common`. Its Flex 2.6.4 and Bison 3.8.2 supply the missing kernel configuration
tools. Set both `BISON_PKGDATADIR` and `M4`: setting the data directory alone
caused Bison to exit with status 141. Host `libelf-dev` was installed after
kernel preparation failed on missing `libelf.h`; host libraries are still
Ubuntu libraries, not a completely hermetic Android build environment.

The exact common and waffle device configurations are retained under
`~/oneplus12-build/sources/common` and `sources/waffle`. The pinned LineageOS
build recipe (`android_vendor_lineage` revision
`ca37c450e98fefb0cd53b864c469c1a7d024c53f`) is under
`sources/lineage-build-config`. It confirms sequential merging of
`gki_defconfig`, `vendor/pineapple_GKI.config`, and
`vendor/oplus/pineapple_GKI.config`, with device make flags
`CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y`.

The kernel's tracked symlinks require sibling names `sm8650-modules` and
`sm8650-devicetrees`. Those names are host-side symlinks to the fetched
`modules` and `devicetrees` directories; no tracked source was rewritten.
Without this layout, Kconfig fails on the external `kernelFwUpdate/Kconfig`.

To repeat baseline preparation in this existing host layout, use a **new**
output directory:

```sh
set -eu
cd ~/oneplus12-build
export PATH="$PWD/toolchains/build-tools-pinned/linux-x86/bin:$PWD/toolchains/clang-pinned/clang-r563880c/bin:$PATH"
export BISON_PKGDATADIR="$PWD/toolchains/build-tools-pinned/common/bison"
export M4="$PWD/toolchains/build-tools-pinned/linux-x86/bin/m4"
OUT="$PWD/out/waffle-baseline-new"
test ! -e "$OUT" || exit 1
make_kernel() {
    make -C sources/kernel O="$OUT" ARCH=arm64 LLVM=1 LLVM_IAS=1 \
        CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y "$@"
}
make_kernel gki_defconfig
for fragment in vendor/pineapple_GKI.config vendor/oplus/pineapple_GKI.config; do
    sources/kernel/scripts/kconfig/merge_config.sh -m -O "$OUT" \
        "$OUT/.config" "$PWD/sources/kernel/arch/arm64/configs/$fragment"
    make_kernel olddefconfig
done
make_kernel -j1 prepare init/main.o
```

This passed under `out/waffle-baseline`: `init/main.o` is an AArch64 relocatable
ELF, and the generated kernel release is `6.1.177-g311084c0cf6d`. That is a
**core-object build**, not a complete kernel, module build, or bootable image.

The installed kernel's embedded configuration was extracted from the verified
LineageOS boot image, without reading or writing the handset. It is retained
as `out/lineage-reference.config`, SHA256
`33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad`.
Comparing enabled/value settings found ten differences, involving host link
probes, BTF/pahole capability, Rust availability, and UAPI header tests.
Therefore the matching release string alone does **not** establish an
identical configuration or reproducible full build.

Both installed and host-baseline kernels have `CONFIG_DEVTMPFS` disabled.
The storage-nonwriting diagnostic init needs devtmpfs for its device nodes,
so `os/oneplus12/diagnostic-kernel.config` intentionally enables it in a
**separate diagnostic configuration**. It leaves automatic devtmpfs mounting
disabled: the diagnostic PID 1 explicitly mounts `/dev`. Merge this fragment
after the baseline fragments in a separate output directory and rerun
`olddefconfig` and the core-object test. Preserve the baseline for comparison.
This separate test passed under `out/waffle-diagnostic`: devtmpfs is enabled,
automatic devtmpfs mounting is disabled, and the compiled `init/main.o` is
AArch64. Its configuration/object hashes are retained in `SMOKE-SHA256SUMS`.
The baseline configuration hash remained unchanged, all six pinned source
worktrees remained clean, and approximately 79 GiB remained free.
No device-specific display, touch, USB diagnostic channel, firmware loading,
full kernel/modules/DTB build, image packaging, or phone boot is validated by
these host checks.

### Complete diagnostic kernel build (host only)

**Historical deleted-host result, not an available current ARM build.** The
x86 tool paths and hashes in this subsection document prior work only; do not
run that old command. Current ARM-native preparation and outstanding gates are
listed at the beginning of this document.

The diagnostic output now contains a successfully linked kernel `Image`,
376 in-tree `.ko` modules, and 161 `.dtb`/`.dtbo` outputs. This is not a
complete phone boot stack: the external vendor modules listed by the device
BoardConfig have not been built, DTB merging and boot-image packaging have
not been performed, and none of these outputs has been loaded on the handset.

Two additional manifest-pinned host tool repositories were fetched and
checked:

| Repository | Revision | Host directory |
|---|---|---|
| `kernel/prebuilts/build-tools` | `811c6e2938d53b3c318d7635b03931601a68c765` | `toolchains/kernel-build-tools-pinned` |
| `LineageOS/android_prebuilts_tools-lineage` | `7cf9452c82a0265d00e8c444f25639b7aa66969d` | `toolchains/lineage-tools-pinned` |

The first supplies `pahole` v1.25 for BTF generation. The initial full build
failed because pahole was absent. Retrying with the pinned tool reached BTF
generation but the guest OOM killer terminated pahole at about 3.3 GiB RSS.
The 4 GiB guest had no swap. An 8 GiB, root-owned mode-0600 swap file,
`/var/swap-mobile-os-build`, was created and enabled **inside the build VM**.
The next build succeeded without disabling BTF or changing tracked kernel
sources. The swap file is retained but is not registered in fstab; after a
guest reboot, enable the existing file with
`sudo swapon /var/swap-mobile-os-build` before another large build.

After the diagnostic configuration is prepared, the successful command is:

```sh
set -eu
cd ~/oneplus12-build
export PATH="$PWD/toolchains/kernel-build-tools-pinned/linux-x86/bin:$PWD/toolchains/build-tools-pinned/linux-x86/bin:$PWD/toolchains/clang-pinned/clang-r563880c/bin:$PATH"
export BISON_PKGDATADIR="$PWD/toolchains/build-tools-pinned/common/bison"
export M4="$PWD/toolchains/build-tools-pinned/linux-x86/bin/m4"
make -C sources/kernel O="$PWD/out/waffle-diagnostic" ARCH=arm64 \
    LLVM=1 LLVM_IAS=1 CONFIG_OPLUS_DEVICE_DTBS=y CONFIG_WAFFLE_DTB=y \
    -j1 Image modules dtbs
```

Outputs remain under `~/oneplus12-build/out/waffle-diagnostic`. The ARM64
Image is 35,580,416 bytes, SHA256
`e7849d345799488e53405bc36a3c1f41d356b6310a7003d8955831666a528dda`.
`BUILD-SHA256SUMS` records the Image, vmlinux, symbol table, configuration,
release, all 376 modules and all 161 device-tree outputs; every checksum
was reread and verified. `build-summary.json` records the output counts and
explicitly marks external modules, packaging and phone testing as incomplete.
The earlier `SMOKE-SHA256SUMS` describes the earlier core-object test only;
use `BUILD-SHA256SUMS` for the current completed kernel build.

Validation checked the Image's ARM64 header, every module's ELF64 AArch64
architecture and vermagic release `6.1.177-g311084c0cf6d`, and every device
tree's FDT magic and total size. These format checks do not validate hardware
behavior or select the correct overlay for this handset. The baseline
configuration remained unchanged and all six pinned source worktrees
remained clean. Next, build the BoardConfig's external modules against this
kernel and reconcile the required early-module lists before constructing an
observable diagnostic boot image.

### External vendor modules completed

All 48 external targets from the pinned common BoardConfig now build against
the diagnostic kernel. Outputs contain 155 external ARM64 modules under
`~/oneplus12-build/out/modules-build`; the 376 in-tree modules remain under
`out/waffle-diagnostic`. Every external module's ELF architecture and vermagic
were verified, and `out/EXTERNAL-SHA256SUMS` was generated and reread.
`out/early-module-availability.json` confirms no missing filenames in the
110 Qualcomm and 13 Oplus vendor-boot entries, or the 298 Qualcomm and
76 Oplus recovery entries. Filename availability is not a dependency-load,
firmware, hardware, or boot test.

The reusable host command is:

```sh
python3 ~/mobile_os_shell/os/oneplus12/build-external-modules.py ~/oneplus12-build
```

It expects the already pinned kernel/device configuration/toolchains and an
isolated source export at `sources/modules-build`, created with
`git -C sources/modules archive HEAD | tar -x -C sources/modules-build`.
The helper preserves BoardConfig target order, uses wrapper default targets
or direct kbuild as specified, supplies `TARGET_BOARD_PLATFORM=pineapple`,
and stops explicitly on failure. The output alias `out/sm8650-modules`
points to `out/modules-build` because vendor recipes resolve dependency
symbol tables through that sibling name. This does not modify the pinned
module source checkout. Three parser tests cover ordering/method selection,
missing lists, and invalid targets.

During compilation, the Ubuntu build VM's PID 1 crashed and the guest
panicked. Serial logs establish the crash but not its underlying cause.
The stopped qcow2 passed a read-only `qemu-img check`; restarting the existing
disk preserved 23 completed targets. The resumed build completed all targets,
and all six pinned source worktrees remained clean. No handset operation
was performed. Combined module dependency resolution and generic-QEMU diagnostic
early boot were subsequently validated below. DTB selection/merging,
hardware-visible boot, and complete Android-format image packaging remain
unvalidated.

### Diagnostic module staging and initramfs (host only)

After module compilation, guest systemd crashed during installation of QEMU
system emulation. The serial log records a libc page fault and PID 1 panic at
214.7 seconds of uptime. After stopping the panicked VM, a read-only
`qemu-img check` reported no disk errors; the existing VM restarted and the
build artifacts persisted. The cause of the recurring guest crash is unknown.

The in-tree modules were installed into an isolated staging root with
`make modules_install`, and the 155 external vendor modules were added under
`extra/`. `depmod` generated indexes for all 531 ARM64 modules at release
`6.1.177-g311084c0cf6d`. All 842 entries across the six pinned vendor-boot,
vendor_dlkm, and recovery load lists resolved using `modprobe --show-depends`;
there were no resolution failures. This checks module
availability and symbol-dependency metadata in the combined host staging tree,
not the Android partition layout, firmware dependencies, load behavior, or
hardware compatibility.

The standalone diagnostic initramfs was built at
`out/waffle-diagnostic-initramfs`. Its static AArch64 PID 1 reports the running
kernel release and machine, mounts only `/dev`, `/proc`, and `/sys`, and
explicitly reports its no-block-storage-write policy. The executable,
newc archive, and gzip archive passed checksum/format checks. The initramfs
contains no device tree, kernel modules, USB ADB, or general root filesystem;
it is not a phone boot image.

For an emulated ARM64 kernel-to-PID1 check, the diagnostic `Image` and initramfs
were booted under Windows QEMU's generic `virt` machine with TCG and no block
devices attached. The console showed `Run /init`, kernel release
`6.1.177-g311084c0cf6d`, `machine=aarch64`, the no-storage-write policy, and
the expected wait message. This verifies the kernel/initramfs/console path on
a generic virtual ARM machine; QEMU's generated FDT is not the OnePlus device
tree and this is not handset compatibility or a phone boot test.

The compiled device-tree outputs include two base Qualcomm candidates
(`pineapple-v2.dtb` and `pineapplep-v2.dtb`) and six waffle overlays. The
overlays distinguish project IDs 22825/22877 and hardware revisions EVB,
EVT1, and EVT2-through-PVT1. Read-only Android properties from the booted
LineageOS device report `ro.boot.prjname=22877`, excluding the 22825 overlay
set. They do not report `ro.boot.hw_id`, and
`ro.boot.hardware.revision` is `NA`; the live device tree also exposes no
Oplus hardware-ID property. Its compatible and `qcom,msm-id` values list both
Pineapple and PineappleP families, so they do not resolve the base-DTB choice.
A later read-only root ADB read of `/proc/bootconfig` (root revoked
afterwards) resolved the bootloader's choice: `androidboot.dtb_idx=2` and
`androidboot.dtbo_idx=23`. In the saved LineageOS images, `vendor_boot` DTB
2 is the Pineapple v2 base (`qcom,msm-id` 0x22d v2), and `dtbo` entry 23 is
project 22877 (0x595d), hardware IDs 0x19/0x20/0x21/0x28, board-id 8. Our
compiled 22877 overlay carries the same hardware IDs, so the matching
candidates are `pineapple-v2.dtb` plus the 22877 EVT2-PVT1 overlay.

The official DTBO 23 applies cleanly to the official DTB 2. Our compiled
`pineapple-v2.dtb` alone does not: it lacks 74 symbols (audio, LPASS, LPI
TLMM, NFC, SPF) because Qualcomm merges the board-id-0 techpack overlays into
the base DTB at build time, while the board-8 MTP, Oplus and camera overlays
form the DTBO. That base merge still has to be reproduced and compared
against the official image. No device DTB/DTBO has been packaged or
flashed.

### GENERAL UI reference redesign

The desktop `GENERAL UI.pdf` is a one-page home-screen mockup. Its charcoal
background, white typography and three-column,
underline-separated app grid now guide the shell's shared UI styling.
The current grid splits the reference's combined Phone/Messages and
Camera/Photos tiles into separate client launchers: Phone, Messages, Camera;
Photos, Music, Maps; Files, Notes, Calculator; Email, Browser, Settings;
Device Status (then two empty views).

Shell action buttons, workspace surfaces and Calendar/Clock/Weather forms
retain the charcoal palette and underline styling; third-party clients and
Onboard render their own UI. The live clock/weather, actual month and weekday
alignment, centered calendar day numbers, circular today marker, upcoming
events, navigation and power confirmation remain shell features.
App-grid labels scale for the available column width. Legacy mail rows,
media/file preview tiles, phone forms and keyboard keys no longer exist.
Earlier screenshots and test totals for those interiors are historical only.

1. Establish a reproducible Linux ARM64 build environment for the selected
   OnePlus kernel, its matching modules/device tree, and the Linux root
   filesystem.
2. Define a `waffle` device configuration: boot image layout, kernel command
   line, initramfs, storage, display, touch, and required firmware/module
   loading.
3. Boot a minimal Linux init/userspace and validate display and touch before
   integrating the home-screen UI.
4. Validate Wi-Fi, Bluetooth, modem/SMS, and NFC individually against the
   services in the table; record unavailable hardware paths rather than
   reporting false success.
5. Build the Makepad shell for the selected Linux graphics backend and launch
   it from the Linux session; connect future radio and messaging apps to the
   validated OS services.
6. Treat RCS as a separate feasibility investigation, not an assumed extension
   of SMS.

The device metadata's firmware requirements mean that a Linux userspace alone
is not sufficient. Firmware must be obtained and handled in accordance with
its applicable licensing and device-support instructions; firmware blobs must
not be committed to this repository.

## Device safety

The documented bootloader unlock command is `fastboot flashing unlock`.
Unlocking erases user data. Do not run unlock, partition writes, or image
flashing as part of development setup without a verified backup, a known-good
recovery path, and explicit user confirmation. Initial bring-up should use
build and boot validation steps that do not write to the device.


### Mobile OS on-screen keyboard

On X11 sessions the **only** on-screen keyboard is open-source
[Onboard](https://launchpad.net/onboard) (`onboard`, `onboard-data`), using
`os/keyboard/Gboard.theme` and `Gboard.colors`. The shell starts
`onboard --layout Phone` with isolated keyfile GSettings under
`<data root>/keyboard/onboard`; user desktop settings are not changed.
`MOBILE_OS_KEYBOARD_THEME_DIR` overrides the theme source directory.
The old `MOBILE_OS_KEYBOARD=builtin` selection is no longer supported.

Onboard is a standalone undecorated, always-on-top X11 window placed over the
shell's reserved keyboard panel. `xwininfo` supplies the shell origin; the
window is moved/resized with the panel and unmapped when hidden. The worker
uses Onboard's D-Bus `Show`/`Hide` methods before X11 placement, because simply
remapping a window after its close key does not clear Onboard's internal hidden
state. The unique D-Bus connection is matched to the keyboard process PID and
checked for the keyboard's `Visible` property. GTK can create several connections
with the same PID; choosing the first one can break recovery after process exit.
Discovery retries briefly while the keyboard interface is being registered, so
multiple instances cannot control the wrong keyboard. This requires
`python3-dbus` and `gdbus` (`libglib2.0-bin`) alongside Onboard.
`--xid` is not used because Makepad supplies no XEmbed socket. Onboard never
takes focus and types into the focused shell field or contained client via
XTest. `input-event-source='GTK'` avoids Onboard 1.4.1's first-tap XInput crash.
The private keyfile also sets `org.gnome.desktop.interface toolkit-accessibility=true`;
without it, enabled word suggestions make Onboard prompt to enable GNOME
accessibility at startup, covering the shell.
Under ARM64 emulation startup can take about 100 seconds (300-second timeout).
Until Onboard is ready, no keyboard panel is shown.

If Onboard is absent, fails, or exits, the panel stays hidden, but Linux's
Keyboard control remains available to retry starting it. Selecting a shell
text field also retries a stopped keyboard. Without X11 `DISPLAY` (including
Cage-only sessions) a retry reports the dependency error; non-Linux targets
do not offer the keyboard. There is **no built-in fallback key grid or typing worker**.
Home/Back navigation remains available, and ordinary hardware typing works.

The bottom toolbar offers Keyboard, plus Hide when Onboard is ready, alongside
Home/Back. Focused shell Calendar/Clock/Weather text inputs and editable
contained-client fields auto-show Onboard. Hide remains dismissed for the
current focus; selecting the same shell or accessible native field again or changing fields opens
it again. Onboard's own close key is detected as a hide, not a permanent
disable: the shell releases the reserved panel and clears its cached window
placement. The manual toggle supports
clients whose accessibility bridge does not report editable focus (tap the
field first). Onboard itself provides layouts, Shift, symbols and typing keys.

The native focus worker uses AT-SPI focus events and XInput2 pointer releases;
Rust IPC parsing and visibility state live in `src/onboard.rs`. Accessibility is restricted
to the launched process session; only focus serial/editability/window IDs are
published locally, not document contents or keystrokes. The session requires
Python GI, AT-SPI, libXi/XInput2 2.1 and the clients' accessibility bridges. Onboard resizes the
contained surface above its panel; shell forms keep a scrollable viewport that
reveals the focused field. Toolbar pointer routing preserves text-field focus.
Before subscribing to focus or pointer events, the host resolves and explicitly
sets the session's `AT_SPI_BUS_ADDRESS`; clients inherit that exact address.
This prevents an X11-advertised accessibility bus from a different session
silently separating the host's listener from the client.
Accessibility dispatch is bounded to 16 iterations per containment loop. GTK can
keep an idle source continuously pending under the production desktop settings;
draining until the context is empty can otherwise starve window containment and
focus publication indefinitely.
X11 timer and accessibility-signal handlers evaluate pending redraws before
sleeping, so keyboard readiness and focus changes render without another tap.
Repeated window focus notifications preserve the current editor; repeated blur
notifications do not discard the editor saved for restoration. Native pointer
selection restores focus to the contained client after using shell controls.
If a dialog focused its entry before the accessibility focus event was observed,
pointer selection discovers the editor through AT-SPI hit-testing in that
contained client's process. The host observes left-button releases through
XInput2 without grabbing input, and ignores selections outside the reader.
Version 2.1 is required so GTK's implicit pointer grabs do not suppress those
releases. Pointer dispatch is bounded to 64 events per loop. No text contents
or keystrokes are read. `xdotool getwindowfocus -f` returns the actual focused
contained window instead of resolving it to the shell ancestor.

Native app startup and handoff window deadlines are 180 seconds. The former
45-second deadline could expire before Geary created its windows under ARM64
TCG, leaving a black reader surface behind an uncontained app. The host keeps
the active contained dialog above main windows that clients raise later, and
resizes all contained windows above Onboard without closing the app.

#### Deployed keyboard verification (2026-11-03)

The sole ARM64 QEMU image contains shell SHA-256
`cdf6e441a6ecebde1980477e9f9cec2345bfe0cf3cfbc1af533ab6d73b558bf4`
and native host SHA-256
`5efb75047dce9a8175ad28bd5e3b63e221fe50a6ffcb17043f72d5715b088a7b`.
The optimized ARM build succeeded; 6 focused window tests, 35 shell Rust tests,
and 43 Python runtime/handoff/accessibility tests passed.

At 448 x 1000, production GUI checks passed shell-field automatic opening,
Onboard's close-key hide without process exit, same-field reopening, and
recovery with a new process PID after keyboard process exit. A real tap on
Onboard's symbols key and digit `3` entered `3` in Clock's timer field; this was
visually checked, not inferred from keyboard visibility or hardware typing.
Headless QEMU retained the same guest X11/GPU/display configuration for these
checks, avoiding SDL's captured host pointer corrupting scripted coordinates.

Geary's Accounts dialog remained visible above the manually opened keyboard;
its contained surface shrank from 935 to 687 pixels high instead of going black.
At this checkpoint native email automatic opening and same-field reopening
still failed; the later verification below supersedes that result.
No credentials were entered, OAuth was not certified, and no handset boot or
partition write occurred. Handset installation readiness remains incomplete.

#### Email focus repair (2026-11-11)

Production tracing found that AT-SPI accepted the `mouse:button:1p` subscription
but delivered no pointer events for real taps. The already-focused Geary entry
therefore never triggered hit-testing or published an editable input state.
The host now uses XInput2 raw left-button releases for that trigger and retains
AT-SPI for editable-field detection. Onboard and Geary are unchanged.

Installed host SHA-256:
`6fc53d480070780b27408f022ded0882dd4e2173597fc4fa2d3790f850c5b9b6`.
In the installed ARM64 VM at 448 x 1000, tapping Geary's email-address field
automatically opened Onboard and published editable state `2 1 <window>`.
The app remained visible as its surface resized from 935 to 687 pixels high.
A real Onboard `q` key tap entered `q` into that field; it was removed afterwards.
Both toolbar Hide and Onboard's close key restored the full surface, and tapping
the same field reopened the keyboard. Onboard's PID stayed unchanged.
All 49 focused Python host/handoff/installer/Onboard tests passed on ARM64,
and the modified installation scripts passed shell syntax checks.
No account was created and no credentials were entered. This verifies the
account-entry field, not every email composer, provider login, or other app.

#### Email account setup repair (2026-11-12)

Account creation had three separate failures:

- The original `mobile` login had no passwd display name. Geary 44.1 turns
  GLib's `"Unknown"` real name into null, but its account-name row requires a
  non-null default. Images now create `mobile` with display name `Mobile User`;
  userspace installation/runtime updates repair only empty/`Unknown` names,
  preserving configured names. This restores the name row and manual
  IMAP/SMTP setup for an unrecognized domain.
- Geary activates `org.gnome.Settings` for provider setup. A local D-Bus service
  override now routes that activation through the current contained-app host,
  like Contacts. Service startup passes only `--gapplication-service`; the
  original D-Bus `launch-panel` action supplies `online-accounts add google`.
- Ubuntu's `gnome-control-center` `1:46.7-0ubuntu0.24.04.6` includes
  `ubuntu/online-accounts-Hide-window-after-adding-an-online-accoun.patch`.
  It calls `g_application_quit()` immediately after the now-asynchronous
  `command_add()`. A debugger caught that call, and the same premature clean
  exit reproduced outside containment with
  `gnome-control-center online-accounts add google`. Opening the plain
  Online Accounts chooser did not exit. This is not a keyboard crash.

The Ubuntu-only repair is
[`keep-online-account-dialog-open.patch`](../os/virtual-phone/keep-online-account-dialog-open.patch).
It removes that one quit call, restoring upstream GNOME 46 application
lifetime without changing provider selection or disabling browser sandboxing.
It is a source-package repair, not a binary patch or runtime preload.
New Ubuntu VM exports must use the repaired package (or a distribution update
with the equivalent fix); copying the shell/runtime alone does not repair
the distribution's Settings executable. The handset's Debian packages are
not patched by this change.

Rebuilding the affected Ubuntu ARM64 package:

1. In a native ARM64 Ubuntu Noble build environment, download these files from
   `https://ports.ubuntu.com/pool/main/g/gnome-control-center/` and verify their
   SHA-256 hashes before extraction:

   | File | SHA-256 |
   | --- | --- |
   | `gnome-control-center_46.7.orig.tar.xz` | `98628204b84aba7a4bb639f5bc9cd42c70a965c659197f3c47dad76a7b23d6f0` |
   | `gnome-control-center_46.7-0ubuntu0.24.04.6.debian.tar.xz` | `6e0ef48e27a1598a84a0efc84e4ec38e55d2ddf544bc76bf8f07b0d0ec12e101` |

2. Extract the original tar, then the Debian tar inside
   `gnome-control-center-46.7`. Copy the repair into `debian/patches/` and append
   `keep-online-account-dialog-open.patch` to `debian/patches/series`.
   Run `dpkg-source --before-build .` there to apply the complete distribution
   patch series followed by the repair.
3. As root, refresh package indexes and install the source directory's build
   dependencies with `apt-get --no-install-recommends build-dep .`.
   In this minimal VM's maintenance environment, mount `/proc`, `/sys`, `/run`,
   configure networking/DNS, inhibit service startup with a temporary
   `policy-rc.d`, and ensure `/var/lib/xml-core` and `/var/lib/sgml-base` exist
   before package configuration. Restore the original service-start policy.
   Do not perform package installation through the read-only running session.
4. Prepend a local changelog entry with version
   `1:46.7-0ubuntu0.24.04.6+mobileos1`, retaining the original changelog.
   As the unprivileged build user, run
   `DEB_BUILD_OPTIONS=nocheck dpkg-buildpackage -b -us -uc -j2`.
   This builds packages without running the full upstream test suite;
   installed-session GUI checks are required separately.
5. In maintenance mode, install both
   `gnome-control-center-data_46.7-0ubuntu0.24.04.6+mobileos1_all.deb` and
   `gnome-control-center_46.7-0ubuntu0.24.04.6+mobileos1_arm64.deb`
   with `dpkg -i`. Check `dpkg --audit` before rebooting into the normal session.
   No package hold is installed: recheck this workflow after a distribution
   Settings update, and retire the local patch when the distribution fixes it.

The native package build and installation succeeded. Installed version:
`1:46.7-0ubuntu0.24.04.6+mobileos1`. The package audit was clean.
The reproducible source repair is retained in the repository; build sources,
logs and locally built packages remain in the VM's
`~/.cache/mobile-os-build/account-settings/`, not the source checkout.
The following hashes identify this build, not a byte-for-byte reproducibility
guarantee:

| Deployed artifact | SHA-256 |
| --- | --- |
| Settings ARM64 `.deb` | `404987a8720122c9fe65e1081028c1c2b8eec3fa852eb62c1f2105d95deaabe1` |
| Settings data `.deb` | `17d0fac197a43e032972a3261e7884b1ff74542dd30087cad649a91592e027b7` |
| `/usr/bin/gnome-control-center` | `9aec6d3c2cc8af76a92fcb579e17e855dbcf76f51f721dea5e36bbaf3c7f7738` |
| Native host | `3b0e85561c7ddb77fbcd442136a7d4f7b9b333572be40f8f4890e6b6049e6377` |
| Native open helper | `04d4a7d0c80918cf497bca1610ed3bc13ad1d639ef69ae15827067ea0a50ecbe` |

After reboot, the installed 448 x 1000 ARM64 session passed:

- Email -> Add -> complete name/email form.
- `qa@gmail.com` -> Next -> contained Google Account sign-in dialog.
- Sign In -> contained GNOME Web -> Google's actual sign-in page, with
  Settings and Geary still alive and WebKit's bubblewrap sandbox running.
  The provider page's focused entry also displayed Onboard.
- Closing browser handoffs and cancelling provider authorization returned to
  Geary's Accounts view.
- Email field selection automatically opened Onboard. A real on-screen `q`
  key entered `q`; closing Onboard and selecting the same field reopened it
  with the same keyboard PID and no black app surface.
- Replacing that test character with `qa@example.invalid` reached manual
  IMAP/SMTP settings. Create was not pressed.

All 47 focused host/handoff/installer tests passed on ARM64. The affected
installation scripts passed shell syntax checks. No account was created,
no credentials were entered, and no Settings activation failure, assertion
failure or process crash appeared in the test boot's journal.
OAuth completion, account synchronization, and other providers still require
separate credentialed testing. No handset boot, flash or partition write occurred.
