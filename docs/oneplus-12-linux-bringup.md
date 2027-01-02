# OnePlus 12 Linux bring-up

This is a log: older entries stay as they were written. Some of them name tools that were
removed from the repository on 2026-12-29:

- the diagnostic init (`diagnostic-init.c`) and `build-diagnostic-initramfs.sh`;
- the scripts that built the compiler, the kernel, the vendor modules and the device trees
  on an ARM64 host: `build-native-clang.py`, `build-native-kernel.py`,
  `build-external-modules.py`, `build-device-tree.py`, `build-kernel-dt.sh`,
  `build-native-dt-tools.sh`, `merge-kernel-dt.py` and `compare-device-trees.py`;
- `build-arm64.sh`, and `build-shell.sh`, `run-shell.sh`, `install-session.sh` and
  `update-runtime.sh` of the virtual phone;
- the power-key monitor with its service, and the PowerShell launchers;
- the tests of all of these.

They are in the git history up to commit `1453b3a`. The phone's kernel is now built with
`os/oneplus12/build-kernel.sh`, and the shell for ARM64 with
`os/virtual-phone/build-shell-arm64.sh`.

## Target and platform boundary

**Recovery objective:** make the test phone usable again, not necessarily
restore the exact previous installation. The user accepts a newer LineageOS
reinstall rather than requiring a perfect rollback. The matching historical
signed bundle is not currently located; a newer signed installer and companion
images were verified offline, but reinstall and firmware compatibility remain
unverified. See the LineageOS rollback assessment below. OEM stock/bootloader
restoration is a separate last-resort contingency,
not the normal rollback target. The user has now granted all phone permissions;
that does not establish technical readiness for experimental boots or writes.
The authorized ordinary recovery reboot reached its screen. Recovery ADB
is unauthorized, so that automatic return failed; Android return was then
verified, followed by a successful bootloader-to-Android roundtrip.
The phone was subsequently verified in completed LineageOS boot on slot B
with ADB UID 2000. On 2026-12-03, a later sideload-mode check succeeded, but
return to Android after a normal reboot request was not observed. The user
subsequently reported that the sideload screen remained displayed; Android
later returned and was independently verified on the original build and slot.

### LineageOS-hosted Termux test (2026-12-12)

The test phone runs an ARM64 Ubuntu 24.04 userspace named `tabulaos` through
Termux `proot-distro`, displayed with Termux:X11. The installed launcher,
`~/bin/tabulaos`, is sourced from `os/termux/start-tabula.sh`. Open Termux
and run `~/bin/tabulaos`; Android's Home gesture leaves the session in the
background. To stop it, return to Termux and press its CTRL key and then C.
The launcher rejects an already occupied X11 display `:1`, uses the Android
timezone and cleans up its X11 server when the session exits.

The configured phone has Termux packages `proot-distro`,
`termux-x11-nightly`, and `xorg-xdpyinfo`, plus the separately installed
Termux:X11 Android app. The guest has the shell runtime, Openbox, D-Bus,
Onboard, Thunar, GNOME Calculator, `libglib2.0-bin` and CA certificates.
This is a record of the configured device, not a complete automated
installer for a fresh phone. Termux:X11 uses simulated touchscreen input and
display scale 335, producing a roughly 424-by-872 X11 viewport on this phone.

The guest's llvmpipe renderer crashed, including in an independent graphics
test. The launcher uses Mesa softpipe instead; rendering and rapid taps are
slow. Calculator touch input produced 7+8=15, Files opened while Calculator
remained running, and Calculator resumed with its result. Onboard entered
digits, but complete keyboard behavior remains unverified. The Home clients
are now installed, and Remus plus GNOME Calendar were launched and contained
from their OS tiles. Home tiles and the all-apps grid scroll when dragging
directly on a tile; the drag is not treated as an app click. The Android status
bar remains visible; guest
battery access, audio and Android integration are not established.

PRoot's guest root identity is not Android root or a security sandbox: its
isolated mode still exposes selected system paths such as `/dev`, `/proc` and
`/sys`. Android retains its kernel and services. This test does not validate
a standalone boot, physical Linux drivers, telephony or recovery.

### Native ARM port preparation (2026-12-23)

The OnePlus Termux environment was updated to the current ARM64 shell and
native Remus build. The shell restarts successfully with the latest source and
the Remus window uses the compact CHAT, CALL, PEOPLE, SOCIAL and SET tabs with
the current fox/T R logo. Identity storage, QR sharing, relay connection,
Moto-to-TabulaOS encrypted text, and social-post receipt/acknowledgement were
exercised on the physical OnePlus inside the PRoot guest.

The Kbuild device-tree output was copied into that ARM64 guest and merged
there with `fdtoverlay`. The candidate applies the generic Pineapple v2
techpack overlays followed by the OnePlus project 22877 board overlay. The
selected official LineageOS DTB 2 and DTBO 23 were also extracted and used for
read-only comparison. The official DTB, official DTBO, rebuilt candidate, merge
provenance and checksums are retained under the private build directory
`out/waffle-arm-native-dt`; they are not repository assets and are not
installation authorization.

The rebuilt tree is structurally valid but is not semantically equal to the
official final device tree. The official merge includes additional
device-specific state, so the rebuilt candidate is explicitly **not bootable
ready**. No boot partition, vendor partition, init_boot partition, DTBO
partition, slot metadata or dynamic volume was changed.

An unsigned Android boot-v4 diagnostic image is now packaged from the
matched custom kernel and minimal diagnostic initramfs. FastbootD is available
and reports an unlocked active slot B, but it rejects the RAM-boot command.
Switching to the bootloader through FastbootD did not expose a Fastboot USB
interface, so the candidate could not be sent. Android returned safely on slot
B with no partition write. The native boot candidate is constructed, but
physical kernel boot remains blocked by the absent bootloader USB transport.

### Current x86 diagnostic rebuild (2026-12-12)

The five pinned source trees were checked and the handset kernel was rebuilt
on the current Linux x86 host with the official Android `clang-r563880c`
archive from compiler repository revision
`9916fb51ccb914d62d35ad9a7b9b21d2ef046928`. The archive passed gzip integrity;
its locally calculated SHA-256 is
`a9d1bc41c8961de96f28b58b97eb15b2bf400cc694c93600a2382c30950b51c8`.
Clang's version matches the reference kernel configuration exactly and its
ARM64 and ARM test objects have the expected architectures. Flex 2.6.4,
Bison 3.8.2, M4 1.4.19, pahole 1.25, and libelf development files were staged
privately; this is not a hermetic host environment.

The reference configuration's SHA-256 is
`33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad`.
After merging the diagnostic fragment and running `olddefconfig`, seven
configuration entries differed. The intended runtime change is
`CONFIG_DEVTMPFS=y`; automatic mounting remains disabled. The other
differences concern link and Rust-availability probes, devtmpfs options, and
the UAPI header test. The complete comparison and source revisions are recorded
in `~/tabulaos-oneplus12-build/out/waffle-cross-diagnostic/build-provenance.json`.
BTF, module versioning, and GKI module protection remain enabled.

The build produced release `6.1.177-g311084c0cf6d`, 376 in-tree modules, and
161 device trees. The Image and every module passed ARM64 format checks, every
module reports the expected release, every tree has a valid FDT header and
size, and all 542 recorded artifact checksums were rechecked. Image SHA-256:
`68b6f07d745555c0ae1517d328898f895f3dde593614ceebd3311e84fbb89704`.
The rebuilt Image and current diagnostic ramdisk reached the waiting loop in
diskless, networkless ARM64 QEMU without the earlier devtmpfs mount error.
This tests QEMU's virtual hardware, not the handset.

An offline comparison checked all 374 modules in the signed OTA's vendor
ramdisk. Of 18,400 versioned imports, 17,974 matched an export in the rebuilt
in-tree symbol table, and the remaining 426 had a matching CRC among exports
of other modules in that vendor ramdisk. There were no protected-export
conflicts against the rebuilt kernel's generated GKI list. These are candidate
matches, not a load-order or complete ABI proof: 310 stock module filenames
also occur among the rebuilt modules, so the sets must not be blindly mixed.
Signature policy, dependencies, mutually exclusive modules, firmware,
device-tree selection and physical driver behavior remain unverified. The
two detailed offline reports are retained alongside the build output.

For an additional offline check, 376 rebuilt modules and the 64 official
vendor modules without matching rebuilt filenames were staged separately.
`depmod` reported no unknown symbols or version disagreements in that
particular set. It did report three duplicate aliases: two repeated aliases
within `qcom_q6v5_pas` and a normalized pair within `qcom-i2c-pmic`. This
mixed set is not a selected boot profile: the vendor module order, GKI load
policy, firmware, and actual module loading were not validated. The audit
logs are retained with the kernel output.

The rebuilt Image and tested legacy-LZ4 ramdisk were also packed into a
boot-v4 experiment, unpacked and byte-compared. Its unsigned image is named
`UNSIGNED-UNVALIDATED-DO-NOT-BOOT.img` under
`out/waffle-cross-diagnostic/offline-experiment-NOT-FOR-DEVICE`; SHA-256:
`e3a086f249836fdb81ccfba23efc3912cb40a2ca65cf390f2540ba18e836764f`.
The preserved OS/patch header fields are layout metadata, not a security-update
claim. This image has no verified physical diagnostic path, bootloader
ramdisk selection, AVB handling, or recovery procedure and is **not for
handset boot or installation**. No phone reboot, flash, or slot change was
performed; a subsequent read-only check found Android booted on slot B.

### Current build validation (2026-11-15)

All 48 pinned external-module targets compiled successfully, producing 155
external ARM64 modules alongside 376 in-tree modules. Every module has the
expected `6.1.177-g311084c0cf6d` vermagic. The initial combined symbol audit
checked 31,025 versioned imports without missing symbols or CRC mismatches,
but found 384 conflicting export CRCs between the two WLAN driver variants.
These alternatives must not be co-loaded: their exported symbol names overlap.

Separate Kiwi V2 and QCA6750 module profiles each contain 530 modules and
exclude the other WLAN driver. Both pass imported-symbol CRC checks (30,541
and 30,476 imports respectively) and `depmod -e -E` with full builtin/order
metadata and no warnings. The selected reference device tree uses Kiwi;
final early-module/firmware selection still requires reference boot validation.
These profile checks establish internal build consistency; by themselves,
they do not establish stock-module compatibility, the official compiler ABI,
or working handset hardware.

The newly completed diagnostic kernel's 161 DT outputs were merged again with
the pinned native tools: 30 outputs, all 12 compatible overlay checks passing,
and all 30 output hashes identical to the earlier authoritative merge.
Fresh selected-reference comparisons reproduce exactly 3,320 base and 5,031
overlay-applied node paths. All 140/525 raw differences are supported phandle
renumbering, with zero unresolved differences in that review's defined scope.
This remains structural evidence, not hardware or boot authorization.

The first full Debian trixie rootfs run installed the selected applications,
but OpenJDK's package configuration failed because the chroot lacked `/proc`.
The rootfs builder now mounts proc/sysfs and binds device/PTY directories for
package configuration, then unmounts them before archiving and on failure.
The temporary service-start inhibition remains active during package setup.
Recovery reuses the already-installed filesystem; no archive is considered
valid before package, dynamic-loader and cleanup checks complete.
Archive creation requires host `pigz` and uses eight compression workers,
retaining the `.tar.gz` format rather than serial gzip compression.
Recovery completed successfully: the package audit is empty, Java executes,
and both shell dynamic-loader checks pass without missing libraries. The
Kiwi profile's 530 modules and 543 total profile files were installed and
hash-checked. The resulting approximately 1.8 GiB Debian trixie archive passes
gzip integrity, SHA256 and streaming contents checks; it contains the shell
and 530 modules, with no proc/sys pseudo-files or remaining chroot mounts.
Archive SHA256:
`042570cf822ddfa57de3dc5999598928223747d2aee498b3487d84012b1b5877`.
The base archive is retained separately. This verifies construction and
library resolution, not a graphical boot or handset runtime.

The actual Debian rootfs also passed isolated graphical startup smoke checks
for the shell, Geary and Contacts on a private 540 x 1200 software Xvfb display.
The rootfs was mounted read-only with private PID/network namespaces and
temporary home/runtime directories; the existing VM desktop was not restarted.
The Email check required a visible Geary title/class on a fresh display to
exclude stale shell windows. All temporary test processes were stopped, and
the original shell/Xorg remained running. These checks confirm window startup,
not rendering correctness, contained-app handoff, account authorization,
functional client integration or a full boot of the target rootfs.
Geary/Contacts logs include portal/FUSE and unavailable system-service warnings;
Contacts also reports absent CPU topology files because the test did not expose
sysfs. Those facilities were not validated by this minimal sandbox.

The packaged `mobile-os-session.sh` was subsequently tested against the same
read-only Debian rootfs on a fresh isolated display. Its session D-Bus,
PulseAudio startup and Openbox/shell launch sequence reached a visible shell
window with the fullscreen state and exactly 540 x 1200 client pixels.
The window manager identified itself as Openbox, and Makepad created an
OpenGL ES 3.2 context using Debian Mesa 25.0.7's llvmpipe renderer.
The first fixture attempt failed before session execution because its synthetic
sysfs parent was read-only; the corrected fixture uses a private tmpfs parent
and exposes only read-only CPU topology metadata. This was not a rootfs defect.
The successful session check still does not validate systemd/logind/TTY startup,
physical Xorg/display/GPU support or contained native-app interaction.
Xvfb's missing DPMS extension is a test-display limitation.

Offline diagnostic components with a block-device-nonwriting init were assembled
using pinned native `mkbootimg` tools. Kernel-only `boot`, native diagnostic `init_boot`,
and `vendor_boot` all pass payload unpack/roundtrip and header metadata checks.
The six-tree DTB bundle changes only selected index 2; the 232-byte reference
bootconfig is retained. The vendor ramdisk contains empty native directories,
not the reference Android service configuration. No AVB signatures or
partition padding are included, and these files are **not installable**.
The preserved reference header's OS/patch fields are layout metadata, not a
TabulaOS security-update claim.

| Original preserved diagnostic component | Bytes | SHA256 |
|---|---:|---|
| `boot-unsigned.img` | 35,651,584 | `c54ad4ec97a18073356203d6a9e519f9401ae5b76a17f70b3e9fe6faf006e7e0` |
| `init_boot-unsigned.img` | 303,104 | `4d886befacca192a3d96bfe2e1645245e3dc00fbc4c100f17c6c45aa68b07127` |
| `vendor_boot-unsigned.img` | 3,219,456 | `bf29d0ec29f5228ccffb841d372be4679f404ea2fb63607ecd1f7da2f8dc0f5d` |

These component lengths fit within the retained reference image lengths;
that is not partition-capacity, AVB or bootloader validation. Boot-v4 ramdisk
selection still needs a separately reviewed test procedure: a RAM-only boot
must not be assumed to select the diagnostic `init_boot` rather than the
installed one. Early USB/display/UART observability, trusted restoration,
firmware, reference ABI and physical-device gates remain unresolved. No
experimental handset boot, flash, sideload or slot change has been performed.
Phone permissions are now granted; the remaining experiment gates are technical.

#### Offline official-kernel experiment (2026-12-12)

The verified 2026-11-12 LineageOS images were unpacked offline. Their boot-v4
kernel is an ARM64 image reporting `6.1.177-g311084c0cf6d`, matching the
running phone's release string, but the OTA incremental build differs. A
matching release string does not prove identical configuration, ABI, firmware,
or compatibility. Both reference generic and vendor ramdisks use legacy LZ4.

An unsigned boot-v4 experiment was assembled from that official kernel and the
storage-nonwriting diagnostic legacy-LZ4 ramdisk. Its unpacked kernel and
ramdisk match the inputs byte-for-byte; the 35,938,304-byte experimental image
has SHA-256 `e26c7c3ae66ae00ec5a8e319428a940a3387110a70dd26aea33a7892dc8336e1`.
It is retained only in session storage under
`offline-boot-experiment-NOT-FOR-DEVICE/UNVALIDATED-DO-NOT-BOOT.img`.
It lacks AVB signing and is **not a handset boot or installation image**.

The exact unpacked payload reached the diagnostic waiting loop in diskless,
networkless generic ARM64 QEMU using its emulated PL011 serial console.
The official kernel has `CONFIG_DEVTMPFS` disabled, so init reported
`mount /dev: No such device`; it nevertheless opened a console and reported
the kernel and `aarch64` in this virtual environment. This does not establish
which device nodes or console are available on the handset. Its embedded
configuration has the DWC3 MSM driver modular; no handset USB path was tested.
The virtual serial result does not resolve physical observability, bootloader
ramdisk selection, driver safety, recovery, or firmware compatibility.
No phone boot, flash, or slot change was attempted.

On 2026-12-12, a diskless QEMU `virt` experiment also concatenated the exact
official vendor legacy-LZ4 ramdisk before the diagnostic legacy-LZ4 ramdisk
and supplied the result directly to that official kernel. The diagnostic init
reached its waiting loop. This verifies this particular kernel's handling of
that composition on virtual hardware, not what the phone's bootloader selects
or whether its vendor drivers can safely initialize.

The diagnostic init has an explicit `--virtual-usb-test` PID 1 option. It
binds only `dummy_udc.0`, refuses an existing `/dev/ttyGS0`, and sends the
diagnostic report over a virtual ACM serial gadget; it does not load modules
or enable physical USB. The default init path is unchanged. With matching
Ubuntu ARM64 modules and a separately built `dummy_hcd`, a diskless,
networkless QEMU guest exercised the option through the virtual CDC-ACM host,
including disconnect and reconnect. Missing-controller and already-used serial
device checks fail before configuring a gadget. These are virtual-only tests:
the normal diagnostic archive does not include those test modules, and this
option cannot configure the phone's DWC3 controller or provide USB ADB.

#### Diagnostic init and boot-observability review

All three existing diagnostic image hashes were rechecked. Safe newc inspection
of the unpacked ramdisks confirms generic members `.`, `dev`, `proc`, `sys`,
`init`, and vendor members containing only the four directories. Ownership,
types and init executable mode pass; the packaged init is the same static
AArch64 binary exercised by the native self-test.

The actual init also reached its waiting loop as PID 1 in a private VM
user/PID/network namespace with a read-only root and synthetic regular-file
console. It emitted its kernel/architecture and storage-policy messages, and
rejected ordinary non-PID1 invocation. All three virtual-filesystem mounts
reported `Operation not permitted` in this unprivileged fixture; the test
therefore validates the PID1 control/output path, **not successful mounts**.
The fixture ran on the existing VM's `6.8.0-147-generic` kernel, not the handset
candidate, and all temporary processes exited. No block nodes were supplied.

#### Candidate-kernel diskless boot (2026-11-16 UTC)

A separate QEMU `virt` instance booted the actual verified candidate Image
(`6.1.177-g311084c0cf6d`), not the desktop VM kernel. It had four virtual CPUs,
2 GiB RAM, no disks or network devices, and explicit PL011 console and
`kvm-arm.mode=none` overrides. It used QEMU's generated DT, not the handset DT.

The original init panicked the kernel: the unsupported test argument `nokaslr`
was forwarded to userspace, and init rejected `argc != 1` despite being PID 1.
Pinned `init/main.c` confirms unknown bare options enter `argv_init` and are
passed by `run_init_process`. Init now checks PID first, logs and ignores
kernel-provided arguments, and cannot exit into the `--self-test` path as PID 1.
Ordinary non-PID1 calls still require exactly `--self-test`.

Native regression tests cover rejected ordinary invocations, self-test, and
PID1 waiting with both forwarded arguments and `--self-test`. Run on ARM64
Linux (or another Linux host with a C compiler):

```sh
cc -Os -Wall -Wextra -Werror scripts/test-diagnostic-init.c -o /tmp/test-diagnostic-init
/tmp/test-diagnostic-init
```

With the same candidate kernel and boot arguments, the corrected ramdisk
reaches `kernel=6.1.177-g311084c0cf6d`, `machine=aarch64`, the storage-policy
report and the diagnostic waiting loop. It explicitly logs the forwarded
`nokaslr` argument; no mount/console error or kernel panic is reported.
The test instance was stopped and the original VM, Xorg and shell remain
running. All original component and ramdisk hashes were reverified unchanged.

A separate corrected ramdisk is retained under
`out/diagnostic-init-argv-current`; compressed SHA256:
`baabd1de353aec310d74288594d522d196bbce5c9b3d65419f32fea7fd18a6ad`.
A separate corrected `out/diagnostic-boot-argv-current/init_boot-unsigned.img`
is 303,104 bytes, SHA256
`ab3736ddbdc14f4948df2419dd7e04ba79d33419a60d2dfcfc31d5cfe7e8f961`.
Its unpacked ramdisk matches exactly and reference header metadata is preserved.
The table above records the **old** components, not this corrected successor.
The successor remains unsigned/unpadded and **not installable**; QEMU loads
the raw kernel/ramdisk directly, so it does not validate Android boot headers.
Private host logs/reports are retained in `oneplus-diskless-kernel-smoke-current`
(`shared-read` failure and `argv-fixed` success). No phone was accessed.
This proves early userspace execution on virtual hardware, not handset drivers,
firmware activation, physical USB, full rootfs startup or recovery readiness.

| Gate | Current evidence and constraint |
|---|---|
| Console | `console=ttynull` is present in the actual verified kernel payload; config selects command-line extension, not force. Retained bootconfig has `androidboot.serialconsole=0`. The null TTY discards userspace writes. Effective boot arguments and a physically observable channel must be verified before a phone test |
| UART/display/USB | The selected DT names an available `qcom,geni-debug-uart`, matched by the builtin QCOM GENI driver, but no physical UART access is established. Init has no display, USB ADB or gadget setup; a synthetic console is not handset observability |
| Generic/vendor ramdisk selection | Header-v4 `boot` contains 35,645,952 kernel bytes and zero generic ramdisk bytes; the original `init_boot` contains 297,888 generic ramdisk bytes and no kernel. A corrected successor is described above. No verified RAM-only handset procedure selects both the diagnostic generic and native vendor ramdisks. Booting only the kernel component must not be assumed to avoid installed Android ramdisks |
| Whole-kernel storage behavior | Init does not mount or operate on block devices, but this is not proof that every builtin kernel/driver path is nonwriting |
| Recovery/authorization | Matching official LineageOS artifacts, current build/slot, all twelve A/B capacities and six active-slot image prefixes verify. Recovery UI and subsequent Android return are confirmed; recovery ADB remains unauthorized. Direct bootloader checks confirm unlocked, non-userspace fastboot on slot B; all twelve capacities match and Android returns successfully at UID 2000. Actual reinstall/rollback counters remain unverified. User granted phone permissions; OEM recovery is separate and experimental-boot technical gates remain |

#### Independent mainline port assessment (2026-12-12)

An independent [OnePlus 12 mainline Linux project at revision
`d2b54e225963cc1ee2ef06ff22f2937b2e2f9d6a`](https://github.com/advokat11/oneplus12-arch-mainline/tree/d2b54e225963cc1ee2ef06ff22f2937b2e2f9d6a)
reports working display, touch and USB networking on PJD110/CPH2581
hardware. These are its author's reports, not validation of this CPH2583,
TabulaOS, its firmware, or recovery. It also reports missing audio and
incomplete modem support.

Its installation design writes boot-chain partitions in slot B, disables AVB
verification in its flash command and uses storage carved from userdata.
The reported fallback selects slot A. A
read-only ADB check on this handset on 2026-12-12 found its current working
LineageOS on **slot B**, so that procedure would target the active recovery
baseline and its slot-A fallback has not been established here. Do not run
its installation or recovery scripts on this handset. Port compatibility,
licensing, a safe storage plan, a verified recovery path and diagnostic
observability must be established independently before considering any
adaptation. The report does not authorize or establish a safe temporary boot.
The locally retained 2026-12-06 workspace and clean rootfs archives passed
their recorded SHA-256 checks on 2026-12-12. Neither is a verified handset
recovery image or a current personal-data backup.

The official download server no longer offered the exact 2026-10-29 release
on 2026-12-12. Its available 2026-11-12 LineageOS 23.2 OTA and six matching
published boot/recovery images were obtained locally; all seven match the
official download API's SHA-256 values. The OTA's whole-file signature
passed the official LineageOS verifier using its published public key, and
its signed metadata includes `OP595DL1`. Its incremental build is
`74a0111c47`, not the installed `11b0ffe9d1`. This is a different release:
firmware/rollback compatibility and the actual reinstall procedure remain
unverified. Do not treat possession of the files as proof of recoverability.

On 2026-12-12, a read-only comparison confirmed that all six newer standalone
boot-related images differ from the active slot B partition prefixes of the
running `11b0ffe9d1` installation. The entire image length was compared in
each case; `vbmeta.img` covers only 12,288 bytes of its 65,536-byte partition.
The matching historical installer is not present in the retained workspace
archive or the checked mounted locations.

The newer signed OTA's payload metadata hash was also verified against its
signed properties. Its full A/B payload lists 40 target partitions. The target
hashes for 20 selected firmware images matched the corresponding active-slot
partition prefixes: `abl`, `xbl`, `hyp`, `tz`, `modem`, `aop`, `aop_config`,
`bluetooth`, `cpucp`, `cpucp_dtb`, `devcfg`, `dsp`, `featenabler`, `imagefv`,
`qupfw`, `shrm`, `uefi`, `uefisecapp`, `xbl_config`, and `xbl_ramdump`.
This compares only each target image's stated length, not any trailing partition
bytes. Other payload targets, inactive-slot contents, rollback counters and
actual update or reinstall behavior were not verified. These matches narrow
the firmware comparison; they do not prove the newer bundle is a safe restore
or authorize writing it. The device hashes were calculated on-device; no
partition contents were copied. ADB was returned to UID 2000, and Android
remained boot-complete on slot B.

On 2026-12-12, a fresh virtual-phone bundle passed image and checksum checks.
An isolated ARM64 QEMU overlay reached the 448 x 1000 Home screen, and
HTTPS returned 200. Calculator rendered after more than three minutes and
pointer input `1+2` produced `3`. Home created the app's hidden marker, but
the Calculator window remained mapped and visible during the subsequent
observation; ARM64 app background/resume is not yet verified. The test guest
was shut down separately; the existing VM bundle and phone were not modified.

On the current x86_64 Linux host, the five pinned kernel, device-tree, module
and device-configuration source repositories were restored and checked clean
under `~/tabulaos-oneplus12-build/sources`. Source fetching now supports Linux
on x86_64 as well as ARM64; this does not change the ARM-only requirements of
the native kernel and external-module build scripts. The available newer
official kernel's embedded configuration has the same SHA-256 as both the
previously recorded configuration and a read-only hash of the running phone's
`/proc/config.gz` contents
(`33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad`).
Identical configurations and kernel release strings do not prove identical
kernel binaries, module ABI, firmware, or handset behavior.

#### UART route review (2026-12-03)

The verified applied DT identifies an enabled GENI debug UART at
`/soc/qcom,qupv3_2_geni_se@8c0000/qcom,qup_uart@89c000`, aliased as
`serial0`. Its active pinctrl labels designate SoC `gpio30` as TX and
`gpio31` as RX. The DT `stdout-path` specifies 115200n8. The candidate
config builds the GENI serial and console drivers in, and pinned source
maps the console's `serial` alias to the `ttyMSM` driver.

On the existing booted LineageOS, read-only sysfs metadata independently
shows `ttyMSM0` associated with the same controller address; its device
node is root-owned. The serial device was not opened. These SoC labels do
not identify accessible motherboard pads, USB-C routing or electrical
levels, and `stdout-path` does not prove effective handset console
arguments. Physical access and output remain unverified; do not connect
an adapter based on these labels. Evidence is retained privately in
`out/uart-tree-review-20261203` and a host-side metadata report.

#### RAM-backed diagnostic assessment (2026-11-16 UTC)

The actual candidate configuration enables builtin pstore, console, pmsg and
ramoops support; the running LineageOS configuration independently confirms
the same options. Pinned `fs/pstore/ram.c` registers ramoops at postcore init,
without requiring the modular USB/charging provider chain.

The exact selected applied DT reserves 2,359,296 bytes dynamically for
`/reserved-memory/ramoops_region`: 262,144 console bytes and 2,097,152 pmsg
bytes, `mem-type = 2`. These consume the entire region; there is no declared
`record-size` or fixed `reg` address. Its SHA256 is
`c39b86468c2675d1dbce3ca00f55b244046a1915ba8eeaa8d38fcf19933e1424`.
This layout does not establish stable placement or retention across kernels
or resets, and must not be treated as an available panic-dmesg record buffer.

A bounded existing-LineageOS test wrote one random synthetic priority-3
marker to `/dev/kmsg`, unrooted ADB, and performed a normal `adb reboot`.
The harness required an observed ADB disconnection before accepting the
same-build, slot-B completed Android boot. Temporary root then checked only
exact-marker presence in `console-ramoops-0` and `console-ramoops`.
**Neither file existed, so the marker was not observed.** The harness completed
its measurement; this is not a successful diagnostic-retention test.

An earlier attempt stopped before writing a marker or rebooting because
Android toybox reported the pstore filesystem type numerically. That failed
evidence is preserved. The corrected probe compares hexadecimal `stat -f -c %t`
to the pinned kernel's `PSTOREFS_MAGIC` (`0x6165676c`), which matches.
Independent post-reboot metadata confirms backend `ramoops`, a bound
`reserved-memory:ramoops_region` device and `/dev/pmsg0`. Selected static
Android init rules mount pstore and set permissions; those rules do not
explain the absent records. No private log contents or archives were collected.

The result does not distinguish reset-time loss, placement differences or
later record removal, nor verify the hardware reset type. It proves neither
cross-kernel nor cold-boot retention. Consequently RAM logging is **not an
established observable handset channel**, and no production init logging
change or experimental candidate boot follows from this test.
All root sessions returned to UID 2000; the original LineageOS build remains
boot-complete on slot B. No flash, sideload, slot change or firmware programming
command was issued.

Host evidence is retained separately in `ram-diagnostic-channel-magic-current`;
pinned source/config/DT evidence and the phone reports are also retained in
guest `out/ram-diagnostic-channel-current`. The failed filesystem-name probe
remains in its original directory. A reliable observable channel and verified
RAM-only generic/vendor ramdisk selection remain prerequisites for a
candidate-kernel handset experiment.

#### Confirmed live-marker retention retry (2026-11-30 UTC)

The pinned kernel's `/dev/kmsg` write handler can report a successful write
while userspace injection is disabled or rate-limited. The first retention
test did not verify that its marker entered the live log, so write acceptance
alone could not establish that the marker was recorded before reboot.

On the running LineageOS device, a metadata-only check found
`printk_devkmsg=ratelimit`, console log level 4, and registered `ttynull0`
and `ramoops-1` consoles. A fresh synthetic priority-3 marker was verified
by an exact quiet match in the live kernel log. This check did not retrieve
private log contents and did not prove that the earlier marker was recorded.

A separate bounded retry then wrote another synthetic priority-3 marker and
confirmed that exact marker in the live kernel log before reboot. It also
wrote a separate synthetic marker to `/dev/pmsg0`. Following a normal
LineageOS reboot with an observed ADB disconnect, both
`console-ramoops-0` and `console-ramoops` were absent, as was
`pmsg-ramoops-0`; neither marker was observed. The pmsg write was accepted,
but its presence in the current-boot persistent buffer was not independently
verified. Only exact-marker tests and filenames were checked; no private log
contents were collected.

This eliminates failure to inject **the retry's console marker into the
live kernel log**, but does not prove delivery to the ramoops buffer or
distinguish reset-time loss, changed placement and later record removal.
It still establishes no cross-kernel or cold-boot channel. Both temporary
root sessions were unrooted; the phone returned to the same LineageOS build,
slot B, boot complete and UID 2000. No candidate boot or partition flash
was performed. Private reports are retained as
`oneplus-kmsg-injection-20261130.json` and
`oneplus-ram-retention-confirmed-20261130.json`.

The pinned ramoops driver exposes its effective allocated address and region
sizes in `/sys/module/ramoops/parameters` after successful probe. A subsequent
bounded LineageOS reboot measured the **same** effective address before and
after, with the same 2,359,296-byte region, 262,144-byte console,
2,097,152-byte pmsg and zero record-size. The live DT's `mem-type` is 2.
The driver copies the effective address and sizes back to module parameters,
but does **not** copy the DT-derived `mem_type` back there; the observed
module-parameter value 0 must not be interpreted as the active DT setting.
The retry's console marker was again verified in the live kernel log, but
the two console files and pmsg file were absent after reboot. Same-address
placement therefore does not explain that particular missing-record result.
It does not prove fixed placement across other resets or kernels, delivery
to RAM, preservation by the reset, or absence of userspace cleanup.

A separate diskless QEMU test ran the **same candidate kernel** with an
artificial fixed-address 2.25 MiB ramoops DT reservation and a synthetic
init. Across a QEMU reset, both its console and pmsg markers were recovered.
No phone, disk or network device was used. This confirms those candidate
kernel paths can work under the virtual fixture's reset and memory
conditions; it does not explain or establish retention on the handset.
The exact virtual test evidence and the address comparison remain private in
`oneplus-pstore-qemu-20261130` and
`oneplus-ram-retention-address-20261130.json`.

On 2026-12-05, a read-only check under temporarily rooted ADB found no current
`last_kmsg*` archives in `/data/misc/recovery` to search for the earlier
synthetic console markers. This does not establish whether an archive ever
existed or whether a different collector removed or stored records elsewhere.
No log contents were collected. ADB was returned to UID 2000, and the same
phone was boot-complete on slot B.

#### Ramdisk compression compatibility (2026-11-26)

The retained LineageOS `init_boot` generic ramdisk and the beginning of its
`vendor_boot` ramdisk section both have the legacy-LZ4 signature. The earlier
corrected diagnostic generic ramdisk is gzip, while the candidate kernel
enables both `CONFIG_RD_GZIP` and `CONFIG_RD_LZ4`. Android's
[vendor boot documentation](https://source.android.com/docs/core/architecture/partitions/vendor-boot-partitions)
requires the generic and vendor ramdisks to use the same compression format
when concatenated. The old gzip diagnostic ramdisk must therefore not be
assumed compatible with the installed LZ4 vendor ramdisk.

A separate legacy-LZ4 encoding of the corrected diagnostic newc archive was
created without changing the existing artifacts. Its byte-for-byte decompression
roundtrip passed. It is 354,510 bytes, SHA256
`5d0daebf119139f2a7621b789fa861668975ce8dd30def11cf7259a38484d8da`.
The actual candidate kernel reached the diagnostic PID1 waiting loop in
diskless QEMU with this archive alone and with a synthetic legacy-LZ4 vendor
fragment prepended. Both runs reported the expected release and ignored
forwarded `nokaslr` argument without a reported kernel panic.

The initramfs builder also supports `--legacy-lz4`, which requires `lz4` and
`cmp` and adds a checked legacy-LZ4 archive alongside the unchanged gzip
output. Without the option its original gzip-only behavior is retained.
ARM64 tests verified both outputs, checksums and invalid-option handling. A
new builder-produced legacy-LZ4 archive reached PID1's waiting loop with the
candidate kernel in diskless QEMU. The option does not package or authorize
a phone boot image or establish handset compatibility.

The original concatenated fixture above was synthetic. A later diskless QEMU
test combined the authenticated LineageOS vendor ramdisk with a **synthetic**
generic initramfs. The actual candidate kernel exposed the unchanged vendor
`modules.load.recovery` byte-for-byte, and the synthetic generic archive
overrode the vendor `modules.load` with an exact test marker. No vendor
modules were loaded. This verifies those specific extraction/overlay cases,
not every archive member or a handset boot.

On 2026-12-03, another diskless, networkless QEMU test combined that same
reference vendor fragment with the actual production diagnostic generic
ramdisk. The candidate kernel printed the expected release, storage-policy
message and PID1 waiting message without a reported panic. This confirms
the production init starts with those concatenated archives in this virtual
fixture; it does not establish handset ramdisk selection, physical output
or nonwriting behavior of every built-in driver.

Separately, platform-tools fastboot 37.0.1, directed exclusively to a local
loopback mock, sent a single boot-v4 download containing the exact candidate
kernel and legacy-LZ4 generic ramdisk supplied to the client. The mock
observed `download` followed by `boot`. This establishes host-client
packaging only; the mock is not the phone's bootloader and does not specify
whether that bootloader selects or overlays its installed ramdisks.
Neither handset ramdisk selection nor a reliable physical diagnostic output
channel has been established.
The LZ4 archive is **not an installable image**; no experimental phone boot
or partition write was performed. Outputs are retained in guest
`out/diagnostic-init-lz4-20261126` and private host
`oneplus-lz4-diskless-20261126`; subsequent exact overlay and loopback
evidence is retained in `oneplus-vendor-overlay-exact-20261130` and
`oneplus-fastboot-loopback-20261130`.

The signed LineageOS OTA's `abl` target was reconstructed privately and
verified against its signed payload target hash. Its ELF32 load segment has
high byte entropy and contains no case-insensitive ASCII `fastboot`,
`vendor_boot`, `init_boot`, `ramdisk` or `bootimg` strings. This does not
establish whether the segment is encrypted or compressed or how the handset
selects ramdisks.

On 2026-12-03, a temporary-root, read-only comparison showed that the active
`abl_b` partition's first 278,528 bytes match the authenticated OTA target
hash. The partition is 1,048,576 bytes; its remaining bytes and the complete
running boot chain were not compared. ADB was returned to UID 2000 and the
same LineageOS build remained booted on slot B. This strengthens the retained
ABL reference's provenance for this device but does not establish fastboot
boot behavior, ramdisk selection or rollback counters. No bootloader code was
modified or bypassed.

An independent [OnePlus 12 bring-up report](https://xpoweryt.github.io/waffle-linux-lab/notes.html)
describes a CPH2581 running different firmware where a temporary header-v4
boot did not expose its uploaded generic-ramdisk marker. Its author reports
evidence consistent with retained `init_boot` selection and warns about
header-v3 command-line size. This is relevant caution, not proof of behavior
on the present CPH2583 or its matched LineageOS bootloader.

The pinned candidate ARM64 source defines `COMMAND_LINE_SIZE` as 2,048 bytes.
A read-only measurement of the currently running LineageOS `/proc/cmdline`
reported 1,801 bytes including its output newline; `/proc/bootconfig` was
not readable at ADB UID 2000. This count is not a measurement of the
bootloader's v3 input or evidence that a different header will fit.

An alternative under offline investigation is embedding a uniquely named
diagnostic executable into a separately built kernel and requesting it with
`rdinit`, so the executable need not come from an uploaded generic ramdisk.
The pinned kernel unpacks its built-in archive before the external initramfs.
Whether the bootloader passes that argument, whether later archives replace
the embedded path, and whether a physical diagnostic can be observed safely
remain unproven. A separate experimental kernel with a built-in probe was
tested in diskless, networkless QEMU with the reference vendor and production
diagnostic generic ramdisks. With `rdinit=/tabulaos_probe`, the probe marker
appeared before the production diagnostic report and waiting loop. A control
using `rdinit=/init` reached the waiting loop without the probe marker. Both
QEMU processes stopped without a recorded panic. This tests that particular
archive combination and virtual entry path only; it does not establish
handset ramdisk selection, command-line delivery or physical observability.
The experimental image is not an approved handset payload or a replacement
for the recovery and nonwriting gates.

Another offline-only possibility is a proof marker read after normal Android
startup. The authenticated reference `init_boot` contains a generic ramdisk
with `system/etc/ramdisk/build.prop` and a first-stage `init` whose binary
contains strings naming that file and `/second_stage_resources`. Separately,
public [LineageOS system/core source](https://github.com/LineageOS/android_system_core/tree/eb2de7321317226bbc1951382b3171fa59bb4d1d/init)
copies that ramdisk property file to a tmpfs second-stage resource, then
loads it before partition property files. Later values can override earlier
ones. This source revision has not been established as the source of the
retained handset build, and matching binary strings do not prove its control
flow.

No marker was added and no Android handoff or property readback was tested.
Even successful readback would not explain a failed boot; normal Android
startup also accesses persistent storage. This idea is not a physical
observability channel or permission to bypass the existing handset gates.
Private inspection evidence is in `out/lineage-init-handoff-review-20261203`.

The retained LineageOS OTA and six standalone boot/recovery images were
rehashed against the previously authenticated bundle on 2026-11-26; all
seven matched. The connected handset's fingerprint, incremental build,
device identifier, slot B, boot completion and ADB UID 2000 also matched
the earlier preflight. This does not verify a user-data backup or prove that
an actual restore succeeds.

#### Primary LineageOS rollback bundle (2026-11-16 UTC)

The retained `lineageos-waffle-20261029` bundle contains the full
`lineage-23.2-20261029-nightly-waffle-signed.zip`, the six matching official
boot/recovery images and the build source manifest. All eight retained files
match their recorded official sizes and SHA256 hashes. ZIP SHA256:
`f922d98081e3731f9f4775f0f7b8468306cf16d068e14412ccaf11f519474c33`.

The whole ZIP's signature also verifies against the official LineageOS public
key using the [official verification procedure](https://wiki.lineageos.org/verifying-builds/)
and `LineageOS/update_verifier` revision
`9ffcf56a0fe152467da2971f0e6b2b79a42f7890`. This is independent signing-key
authentication, not merely agreement with a locally retained checksum.
The previously absent ASN.1 dependency was installed in a private verifier
directory, not the repository or global Python environment.

All ZIP entry CRCs, the entire payload hash and its metadata hash pass.
Pinned payload-schema fields identify a full A/B payload (minor version 0),
not a delta dependent on old partition contents. It includes 40 partitions.
All six standalone images (`boot`, `dtbo`, `init_boot`, `recovery`, `vbmeta`,
`vendor_boot`) exactly match the signed payload's target lengths and SHA256.
The payload device list includes the previously observed `OP595DL1`, and
incremental build `11b0ffe9d1` matches the retained installed images.
The shared OTA fingerprint contains `CPH2573IN`; this is not evidence that
the CPH2583 handset changed sales region. The later live preflight below
also matches the complete running fingerprint and incremental/device values.

The two missing child metadata images were reconstructed from that signed
payload and matched its target hashes:

| Image | Bytes | SHA256 |
|---|---:|---|
| `vbmeta_system.img` | 4,096 | `b991bc46be9d53b673e8b22004b509be34a79cbb5701f1a82da3cb37aa7fa6db` |
| `vbmeta_vendor.img` | 4,096 | `9c6f2c0ae7bf0b4287d7c518f74d84b0c18edf548e6708db6b613820d6b35788` |

The expanded eight-image set now passes six embedded-key RSA4096 signature
checks, seven direct salted hash checks and all five parent/child AVB key
relationships. All five child images referenced by top-level `vbmeta` are
available; the earlier four-image-directory gap below is no longer a missing
rollback-artifact blocker. The seven filesystem hashtrees were **not** rebuilt
or verified, and device bootloader trust/rollback counters were not measured.
The recorded `vbmeta` flags remain unchanged; no verification policy was applied.

**The full LineageOS ZIP includes low-level firmware**, including `abl`, `xbl`,
`tz`, `hyp` and `modem`. It must not be treated as an OS-only, automatically
safe sideload. Firmware/anti-rollback compatibility and explicit operation
approval remain necessary before reinstalling it.

The normal rollback path is the matching Lineage Recovery/installer, with
reviewed fastboot restoration of the matching boot/recovery components if
recovery itself is affected. Historical successful installation and retained
files do not prove that a future restore will work. The subsequent live checks
below verify build/slot/capacities, recovery UI, fastboot and Android return,
but not authorized recovery ADB or an actual reinstall. Before an experiment,
review rollback compatibility and which components it could affect, including
the locally operated recovery path. Preserve calibration and do not relock
mixed/experimental images.
The artifact-verification phase itself performed no phone operation.

Private host evidence is retained in `lineage-rollback-validation-current`
and the original bundle remains unchanged. The separate guest
`out/lineage-rollback-current/{report,avb-report}.json` records the checks;
its original four boot-chain references are reused read-only, not replaced.

#### Live device and recovery preflight (2026-11-16 UTC)

Unprivileged ADB confirmed Android 16 LineageOS
`23.2-20261029-NIGHTLY-waffle`, incremental `11b0ffe9d1`, completed Android
boot, active slot B and UID 2000. The full fingerprint and `OP595DL1` device
value exactly match the authenticated OTA. The model reports CPH2583 while
the vendor model reports CPH2573; this is recorded, not interpreted as a
sales-region change. Verified boot is orange. Empty lock-state properties
must not be treated as a current unlocked/relocked measurement. A subsequent
direct bootloader query below independently confirms `unlocked: yes`.
The kernel release is the existing Android LineageOS release, not evidence
that TabulaOS was booted on the phone.

All six initial active-slot sysfs capacity reads and the filtered
`/proc/partitions` alternative were denied at UID 2000. After the user's
explicit "all phone permissions are granted" instruction, temporary root ADB
measured the twelve allowlisted A/B partitions. Sysfs sector counts and
`blockdev --getsize64` ioctl results agree:

| Partition | Bytes in each of slots A and B |
|---|---:|
| `boot` | 201,326,592 |
| `dtbo` | 25,165,824 |
| `init_boot` | 8,388,608 |
| `recovery` | 104,857,600 |
| `vbmeta` | 65,536 |
| `vendor_boot` | 201,326,592 |

All six official LineageOS images fit both slots. Read-only hashes of the
six active-slot B image prefixes exactly match the authenticated bundle;
for `vbmeta`, this verifies its 12,288-byte image within the 65,536-byte
partition, not a fabricated whole-partition hash. No calibration or user
data was read. A `finally` cleanup restored ADB to UID 2000 and reverified
slot B and completed Android boot. Evidence is in
`out/lineage-rollback-current/root-device-preflight.json`.

The next authorized check started at 100% battery, USB power and 25.8 C.
It issued `adb reboot recovery`, and the user confirmed the recovery screen.
Recovery enumerates as one **unauthorized** ADB device; Windows reports the
existing Android USB driver healthy (`oem49.inf`, no device problem).
The recovery shell/process check therefore timed out. No bootloader reboot,
fastboot test, flash, sideload, slot change or experimental-kernel boot was
performed. Recovery's authentication also prevented automatic reboot back
to Android, so **the roundtrip failed, rather than passing on UI evidence**.

During that initial failure, the user was unavailable for local menu
interaction and was instructed to select Reboot system now, not wipe/update.
On the next continuation, read-only ADB confirmed return to the same Android
build, completed boot, normal boot mode, slot B and UID 2000. No recovery
authentication bypass was needed. Do not copy keys blindly,
restart the shared ADB server or modify a working Windows driver to hide
the recovery ADB limitation. No hardware rollback counter is claimed.
The failed run and exact authorization error are retained in
`out/lineage-rollback-current/recovery-roundtrip.json` and
`out/lineage-rollback-current/recovery-usb-diagnosis.json`.

The retained build manifest pins LineageOS recovery revision
`acd99f7c48e0229eaedd40aa3e2adcbabe2dc283`. Its
[`minadbd.cpp`](https://github.com/LineageOS/android_bootable_recovery/blob/acd99f7c48e0229eaedd40aa3e2adcbabe2dc283/minadbd/minadbd.cpp)
sets the sideload daemon's authentication requirement to false; its
[`adb_install.cpp`](https://github.com/LineageOS/android_bootable_recovery/blob/acd99f7c48e0229eaedd40aa3e2adcbabe2dc283/install/adb_install.cpp)
starts that daemon for the Apply from ADB path and provides a Cancel entry.
Therefore an unauthorized ordinary recovery ADB connection does **not**
establish whether sideload mode can be reached. This is source-level evidence,
not a test of the installed binary or an actual sideload. An enumerated
`sideload` state without sending a package would test transport only, not
reinstallation, rollback compatibility or safe firmware updates.

On 2026-12-03, the user entered Apply from ADB and one connected device was
observed in `sideload` state. No package was sent. A normal `adb reboot`
request returned exit code 0, but the original Android boot did not appear
within 240 seconds; subsequent ADB and fastboot enumerations found no device.
The screen was not observed, so the reboot outcome and the phone's present
state could not be confirmed remotely. The user then reported the phone still
showed the ADB sideload screen; ADB and fastboot still did not enumerate it.
After local recovery interaction, ADB confirmed the original LineageOS 23.2
build booted on slot B at UID 2000. The exact return mechanism was not
independently observed. No experimental phone boot, flash or sideload
installation was attempted.

The follow-up deliberately skipped another recovery reboot. It performed
only `adb reboot bootloader`, allowlisted `fastboot getvar` reads, and
`fastboot reboot`. Direct results:

- Product `pineapple`, current slot `b`, `is-userspace: no`, `unlocked: yes`.
- Maximum download size 805,306,368 bytes (768 MiB); all six raw matching
  LineageOS image files are smaller than that limit.
- All twelve A/B partition capacities exactly match the earlier independent
  sysfs and block-device ioctl measurements.
- Final Android identity is unchanged, with boot completed, slot B and
  ADB UID 2000. No extra recovery/experimental boot, flash, sideload, slot
  change, calibration read or firmware-programming command was performed.

The successful `out/lineage-rollback-current/bootloader-roundtrip.json`
supersedes the earlier "Android return required" status, not its recorded
recovery ADB failure. Recovery UI/manual operation plus verified fastboot
provides a normal rollback access path; an actual reinstall remains untested.
This does not establish RAM-only generic/vendor ramdisk selection or an
observable channel for the native candidate kernel.

#### Earlier four-image recovery/AVB assessment (2026-11-16 UTC)

This narrower review is retained as history. The primary LineageOS bundle
assessment above supersedes its missing-child-image observation; OEM stock
restoration is a separate contingency, not the normal LineageOS rollback gate.

An offline assessment rechecked all four checksums in the retained
`reference/installed-boot-chain` set using pinned AVB tools at
`91f1bfc948d35265c3b1e5e97bf1c410e65d18fa`. The fingerprints identify
**LineageOS**, not OEM stock restoration images. `boot` and `vbmeta`
RSA4096 signatures verify against their embedded keys; `init_boot` and
`vendor_boot` use algorithm `NONE` and are not independently signed.
All five salted payload hashes verify: one in each boot-related image and
the two direct init/vendor descriptors in `vbmeta`. Embedded-key signature
integrity is not manufacturer authenticity or a trusted device root key.

The parent `vbmeta` boot-chain key matches the retained `boot` key exactly.
Its other four chained images (`dtbo`, `recovery`, `vbmeta_system`,
`vbmeta_vendor`) are absent from this **scoped reference directory**;
this is not a claim that no copies exist elsewhere. Complete chain
verification therefore remains unavailable in this set. Device rollback
counters and the current slot's partition capacities were not read.
The retained `vbmeta` flags are 3: both AVB hashtree and verification-disable
bits are set. No flags were copied or changed, and this observation does not
authorize disabling verification for TabulaOS.

| Component | Corrected diagnostic bytes | Retained installed-image bytes |
|---|---:|---:|
| `boot` | 35,651,584 | 201,326,592 |
| `init_boot` | 303,104 | 8,388,608 |
| `vendor_boot` | 3,219,456 | 201,326,592 |

All three diagnostic files are smaller than the corresponding retained
image, but **do not match its AVB hash descriptor**. Init/vendor diagnostic
files are even shorter than the reference descriptor's hashed payload
length. Reusing the old footer or parent metadata would not authenticate
these replacements. Comparing file lengths is not a current partition-capacity
check, proof of bootloader acceptance, or a restoration procedure.
Private evidence is in `out/recovery-avb-readiness-current/report.json`.

The [official OnePlus software-update entry point](https://www.oneplus.com/us/support/softwareupgrade)
was checked, but its dynamic page/redirect did not provide a verifiable
complete restoration package in this review. No package was downloaded or
declared unavailable based on that limitation. The current
[LineageOS installation guide](https://wiki.lineageos.org/devices/waffle/install/)
still requires Android 16 stock firmware and explicitly does not provide
stock up/downgrade instructions; it is not an OEM restore procedure.
A trusted complete compatible stock package and independently established
restoration method would be needed for a return to OEM stock; they are not
the primary LineageOS rollback requirement. No phone, calibration contents,
partition or security setting was accessed by this assessment.

The [Android generic boot architecture](https://source.android.com/docs/core/architecture/partitions/generic-boot)
documents the Android 13+ split, but does not establish this handset bootloader's
`fastboot boot` behavior. No experimental boot command or installable image is
provided by this review. Logs and inventories are retained privately in
`out/diagnostic-readiness-current/report.json`; actual image console settings,
pinned console-source evidence and no-go gates are in
`out/diagnostic-readiness-current/console-and-gates.json`.

#### Native USB diagnostic prerequisites

USB serial is a candidate observable channel, not an established one.
The current kernel already enables DWC3, configfs, ACM and USB serial support
built in. However, the selected parent controller is `qcom,dwc-usb3-msm`,
whose matching `dwc3-msm.ko` is modular; the builtin generic/QCOM alternatives
must not be treated as matching that parent merely because their configs are on.
The selected eUSB2 PHY, QMP/DP-combo PHY, PMIC repeater, EUD extcon and WCD
connector have additional driver/provider prerequisites absent from the minimal
diagnostic ramdisk.

An offline audit inspected all 530 selected modules' metadata and mapped seven
USB-related DT components plus 42 direct, schema-parsed resource links.
Clock/reset/interconnect/IOMMU specifier cells are not mistaken for phandles;
regulator and explicit USB handles are treated according to their property
shape. Module OF aliases identify candidates, not successful driver binding.
Resources without a modular alias may be handled by builtins; they are not
automatically declared missing.

`modprobe --show-depends` with host configuration disabled resolves:

| USB seed | Unique symbol-dependency modules |
|---|---:|
| `dwc3-msm` | 53 |
| `phy-msm-snps-eusb2` | 7 |
| `phy-msm-ssusb-qmp` | 1 |
| `repeater-qti-pmic-eusb2` | 2 |

The union contains 55 unique modules. Every file's size and SHA256 is retained;
duplicate entries in raw resolver output were counted only once. This union is
not a complete hardware/probe-order manifest or an authorized autoload list.
The controller imports the WCD connector driver, which imports
`oplus_chg_v2`; charging imports the `oplus_bsp_fw_update` framework.
Framework init registers class/device/sysfs interfaces rather than directly
programming firmware. VOOC firmware-check/recover work is conditional on
no-VOOCPHY configuration and update method. The selected DT declares
`oplus,voocphy_support=1`, but actual runtime configuration, IC binding and other
charging paths have not been certified. Module presence alone is not proof of
automatic firmware flashing, nor proof that loading the closure is nonwriting.
The eUSB2 driver also has SCM register-write paths.

No modules were loaded, no charging/USB firmware was acquired or activated,
and no diagnostic gadget was configured. Verified boot/rootfs artifacts remain
unchanged. Before constructing a loadable USB diagnostic ramdisk, review the
early provider/probe order and a nonprogramming charging/firmware policy; then
validate native gadget setup and real host enumeration under an approved
physical-test procedure. Evidence and pinned source excerpts are retained in
`out/usb-diagnostic-readiness-current/report.json`.

#### Provider-expanded USB inventory and activation policy

The USB audit was extended recursively through schema-parsed resources and
ancestor/bus context: 83 DT nodes, 206 resource/context edges and 23 modular
provider candidates. The union of their offline symbol closures and the earlier
USB closure contains 79 unique candidate modules, 24 more than the earlier 55.
This is a **candidate superset for the parsed graph, not a complete closure,
minimum or autoload list**.
Shared-resource recursion also reaches display/camera clock candidates; this
does not establish that USB diagnostics must start display or camera hardware.

Pinned match tables and Makefiles resolve two OF-alias gaps:
`qcom,rpmh-vrm-regulator` maps to `rpmh-regulator.ko`, and `qcom,gdsc` maps
to `gdsc-regulator.ko`. A missing `modinfo` OF alias therefore must not be used
to declare those providers absent. Additional candidates include the selected
GCC/TCSR/RPMh clocks, pinctrl, interconnect, SMMU, GENI I2C and SPMI providers.
Candidate matching and file hashes do not validate their probes.

The report explicitly lists 97 unparsed vendor properties; arbitrary integer
values were not interpreted as phandles. Runtime-selected providers, deferred
probes, shared-resource scope and charging/IC work remain unresolved.
No topological load order or loadable diagnostic ramdisk was generated.
Activation stays blocked until those paths have a reviewed nonprogramming
policy and the boot/recovery gates are met. Merely avoiding userspace firmware
update controls does not certify kernel/driver behavior.
No module was loaded and no verified artifact or phone state was changed.
The inventory, source evidence, module hashes and fail-closed constraints are
retained in `out/usb-provider-policy-current/report.json`.

The subsequent source-guided narrowing review classified 15 of those 97
property instances: USB clock rates, QoS/event-buffer counts, voltage/load
settings, PHY/register/bandwidth tables and BCM voter labels. These are numeric
settings or string labels, not additional provider phandles; 82 instances remain
unclassified in this bounded review. Classification is not validation of the
hardware settings or their effects.

A further review identified 60 of those 82 instances as numeric settings or
strings using the pinned RPMh regulator, proxy-consumer, RPMh RSC and BCM-voter
readers. One other property, `qcom,cam_crm-crmc`, is a source-confirmed
reference from the camera clock controller to `/soc/syscon@adda000`; its
compiled phandle matches the target in the exact applied DT. The candidate
config has `CONFIG_MFD_SYSCON=y` and `CONFIG_REGMAP_MMIO=y`; at that stage
its runtime consumer and probe requirements had not been established. The
remaining 21 instances were unclassified at that stage. The earlier
79-module candidate set did not include this reference and was not proof of
a complete closure. Private evidence is retained in
`out/usb-property-evidence-20261130/report.json`.

A further pinned-source review on 2026-12-03 classified 19 of those 21
instances as numeric data or a string, leaving `qcom,msm-id` and
`qcom,board-id` unclassified with respect to their bootloader consumer.
The IOMMU readers can resolve a group phandle, so actual use of a specific
node is not established. The repeater sequences feed register writes, and
the inspected PDC and SMMU paths also perform hardware writes. Property
typing is not proof of safe probing, charging or enumeration.
Evidence is in `out/usb-property-evidence-20261203/report.json`.

The provider inventory was subsequently recomputed with that syscon
reference: it adds one node and two graph entries, for 84 nodes and 208
resource/context entries. The candidate module count remains 79, and the
new syscon node introduces no additional unparsed vendor properties in this
review. The candidate config has syscon and MMIO regmap support built in;
that does not establish a successful or safe probe.

Pinned source shows that a camera clock's rate-determination path can form
`qcom,cam_crm-crmc`, look up the syscon when the property exists, and read
CRMC frequency-table registers. The camera-clock probe also has a separate
register update. Whether these paths execute on the handset remains unknown.
This graph is not a load order or a nonwriting policy. The comparison and
source evidence are in `out/usb-provider-syscon-20261203`.

The display/camera clock paths could not safely be pruned. Both selected
memory/GEM interconnect descriptors name seven voters. In the nonstub probe,
`icc-rpmh.c` requests every non-disabled named voter and propagates lookup
failure; it does not request only the HLOS voter used by a presumed USB path.
Display/camera exclusions depend on runtime `socinfo` part state, not observed
by this offline review. The recomputed 79-module candidate set is therefore
retained as a conservative inventory, not an approved load list.

Charging is also not a passive symbol provider: the modular charging core
initializes its registered sections, and successful VOOC probe queues
`vooc_init_work` immediately. The selected DT's `voocphy_support=1` maps to
`ADSP_VOOCPHY`, so the examined `NO_VOOCPHY` startup-update branch is not taken
if that effective parsed value remains unchanged. This does not certify other
IC/charging work or justify loading the module under a nonwriting policy.
Pinned source excerpts, exact paths to shared clocks and typed-property
evidence are in `out/usb-prerequisite-narrowing-current/report.json`.
No candidate was removed by assumption, no autoload policy was enabled, and
no phone operation was performed.

An isolated compilation experiment removed `OPLUS_FEATURE_CHG_BASIC` only
from the WCD connector object, using the original compiler and other original
build flags. The partial link succeeded and no longer imports the two symbols
exported by `oplus_chg_v2`; the unchanged production objects were rehashed.
A hypothetical metadata graph preserving the previous resolver-only
`phy-generic` entry changes the 79-module superset to 69 after removing that
one charging edge. This is not a new `modprobe` result or a load order.

The feature also controls the connector's charger-event handling and
equalizer setting. The verified applied DT contains the byte value 6 for
`qcom,wcd_usbss_equalizer1`, which that experimental build no longer reads.
Other connector probe paths still enable regulators and write switch and
protection registers. The experiment is not a loadable module and does not
prove safe charging, USB operation or hardware compatibility; it must not
be loaded on the handset. Its private object and reports remain in guest
`out/usb-wcd-nochg-experiment-v2-20261130`. No phone or verified production
artifact was modified.

A narrower private experiment instead guards only the charging notifier
callback, registration and removal, while retaining the charging feature and
equalizer-property read. Its separately prepared Kbuild produced a module:
the AArch64 vermagic and 76 remaining imported-symbol CRCs match the
original, as do all 12 exported-symbol CRCs. Only the two charging-notifier
imports disappeared; no new imports appeared. BTF generation was skipped
because the isolated build had no `vmlinux`. Neither original nor experimental
module reports a signer.

An isolated `depmod` and `modprobe --show-depends` comparison used two
530-module profiles, differing only in the connector module. For the same
23 provider seeds, the baseline exactly reproduced the audited 79 paths;
the experimental profile resolved 69, with ten removed and none added.
This is a dependency observation, not a validated load order. Disabling the
notifier also disables charger-event switching, so charging, thermal behavior,
USB enumeration and protection remain unverified. No module was loaded;
the experimental module is **not approved for handset use**. Evidence is
private in guest `out/usb-wcd-module-experiment-20261130`.

A diskless, networkless QEMU test with the actual candidate kernel configured a
virtual configfs ACM gadget and verified exact binary transfers in both
directions between gadget and host serial endpoints. It used a separately
built `dummy_hcd` module and the candidate `cdc-acm` module; the test process
stopped without a reported panic. This exercises the virtual gadget software
path only: it neither configures the production diagnostic init nor verifies
phone drivers, physical USB enumeration, charging or safety. No gadget was
configured and no candidate modules were loaded on the handset.

On 2026-12-05, read-only inspection of the running LineageOS found the
`a600000.dwc3` USB device controller in the configured state. The existing
Android system had the DWC3 MSM, eUSB2 PHY, QMP PHY, PMIC repeater and Oplus
charging modules loaded. Controller metadata required a temporary ADB root
session; ADB was returned to UID 2000 and Android remained boot-complete on
slot B. No candidate module was loaded and no gadget configuration was
deliberately changed; restarting ADB can temporarily affect its connection.
This confirms the existing Android USB path, not safe initialization of those
drivers by the candidate kernel or a working native diagnostic gadget.

For the UART-free USB investigation, the 79 audited candidate module names
were normalized for kernel naming and compared with the running Android
`lsmod` inventory: all 79 names were present. The corresponding 79 installed
`vendor_dlkm` files each report the candidate kernel release in vermagic and
match the retained vendor-ramdisk module files by SHA-256. A separate
offline comparison verified those 79 extracted files against members of the
retained vendor cpio archive.

None of the 79 installed files match the locally built candidate modules by
SHA-256, including after an offline `llvm-strip --strip-debug` pass; all 79
installed files are smaller than their unstripped candidate counterparts.
The raw executable sections and `__versions` sections nevertheless match
between each candidate and its reference counterpart. Independent nonempty
`.text` extraction checks passed for the controller, eUSB2 PHY and charging
modules, with altered-byte negative controls.
An offline ELF comparison also matched all 227,422 normalized relocations
targeting runtime-allocated sections across the 79 modules. Their only
runtime-allocated section differences were GNU build IDs. Independent
`readelf` entry-count checks and raw-relocation-byte mutation controls passed
for the controller, eUSB2 PHY and charging modules. This comparison does not
establish complete kernel ABI or runtime compatibility.
The reference normal `modules.load` explicitly names 54 of the 79 candidates,
but not the DWC3 MSM controller; its recovery list names all 79. List
membership does not establish actual load order, dependency resolution at
runtime or successful probe.
Read-only inspection of the running phone's vendor `modules.load` found 345
unique names, including 26 of these candidates and DWC3 MSM. One candidate
appears in both normal and vendor lists; together the lists name all 79.
The vendor loader references blocklists, and the Android init rules contain
conditional loader services. These observations do not prove which service
ran, which modules passed filtering, or a safe native load policy.
The retained reference modules are therefore the preferred baseline for
further offline USB investigation, not an approved handset load list.
Loaded names and on-disk hashes do not prove which files were loaded, and
matching sections, release strings or import CRCs do not establish relocation
behavior, complete ABI, probe-order, charging or hardware safety. The phone
checks read module metadata and hashes only; temporary ADB root was removed
afterward.

The retained reference vendor ramdisk was decoded locally without extracting
symlinks or device nodes. Its 374 modules match 18,400 versioned imports
against the selected candidate symbol table with zero missing exports and
zero CRC mismatches; reference vermagic matches the candidate release.
All 374 reference module files are present in the selected 530-module profile.
Both reference load lists resolve with `modprobe --show-depends` against the
offline profile: 123 normal entries and 374 recovery entries, with no failures.
No modules were loaded during that offline comparison, and the Android load
lists were not installed as an automatic Linux startup policy. Normal entries
are module names, whereas the
recovery list uses `.ko` filenames; literal filename comparison is insufficient.
This is stronger early-module compatibility evidence, not a complete compiler,
KCFI, runtime or full reference ABI certification.
Reference and candidate configurations both enable `CONFIG_CFI_CLANG` and
shadow-call-stack protection, disable permissive CFI, and select `CONFIG_LTO_NONE`.
Matching these settings does not establish matching generated KCFI type IDs.

The selected applied DT explicitly names firmware for IPA, EVA, secure
processor/VM loaders and the Goodix touchscreen. Relevant names include
`ipa_fws`, `evass`, `spss1p.mdt`, `trustedvm`, `oemvm`, `cpusys_vm` and
`goodix_firmware_spi.bin`. These are a scoped inventory, not a complete firmware
manifest. Subsequent private firmware acquisition is documented below; a module
or DT property alone does not prove Linux firmware loading or working
touch/display/USB.

#### Offline firmware lookup audit

The pinned drivers were traced beyond DT property names into actual firmware
requests, then the candidate filenames were checked inside the original
read-only base rootfs namespace, before adding any firmware overlay.
Absolute symlinks therefore resolve inside Debian, not against
the build VM. Known-present `regulatory.db` and Intel topology files provide
positive controls for the lookup method; they are not Qualcomm phone firmware.

| Selected DT consumer | Source-derived candidate | Original base rootfs |
|---|---|---|
| IPA, MDT branch | `ipa_fws.mdt` | Missing; loading also depends on runtime GSI state |
| EVA/CVP | `evass.mbn` (not bare `evass` or `evass.mdt`) | Missing |
| Secure VM loaders | `trustedvm.mdt`, `oemvm.mdt`, `cpusys_vm.mdt` | Missing; DT availability is not proof that each VM must start |
| SPSS | `spss1d.mdt`, `spss1t.mdt`, `spss1p.mdt` | Missing; dev/test/prod selection depends on hardware fuses |

The separate `qcom,ipa_fws` PIL node and the Goodix Berlin SPI node are disabled
in the selected applied tree, including inherited status checks. The available
touchscreen candidate is `synaptics,tcm-spi-hbp`, matched by the pinned
`oplus/kernel/touchpanel/synaptics_hbp/syna_tcm2_platform_spi.c` driver.
The disabled Goodix update filename must not be treated as the active
touchscreen requirement.

The Synaptics source registers a Linux input device and parses `REPORT_TOUCH`
into native input events (`syna_tcm2.c:1110,1484-1495`). Enabled report types can
instead be routed exclusively to a userspace queue when concurrent reporting
is disabled (`1439-1468`); the driver name alone does not establish that an
Android HAL is required. Actual controller/configuration behavior is untested.
The active node's `firmware_name` value `AA545` contributes manufacturing/version
metadata, not a request filename. The shared touch helper derives
`tp/<matched project directory>/FW_<chip name>_<panel vendor>.img` from project
and display-panel matching (`touch_custom/touch.c:105-121,153-166`).
The connect path creates firmware-update work, but its startup queue operation
is commented out (`syna_tcm2.c:2904-2909`); this is not evidence of unconditional
startup flashing. Firmware-update entry points remain outside the nonwriting
diagnostic procedure. Actual panel/image selection, firmware activation and
physical input/routing validation are still outstanding.

The existing 530-module declaration audit was reused and its declared record
rechecked against the selected module. Only `r8152.ko` declares firmware:
seven Realtek USB-Ethernet files, also absent from the rootfs. These declarations
are neither a complete manifest nor proof that that optional adapter is needed.
All 16 scoped candidate filenames were absent, including alternatives and the
disabled Goodix update candidate; this is **not 16 mandatory handset blobs**.
The retained reference vendor ramdisk contains no regular files under a
`firmware` directory. No proprietary firmware was copied during that initial
audit, and redistribution has not been authorized.

Pinned `drivers/base/firmware_loader/main.c` tries the filesystem first
(lines 921 and 940-947). The retained
`sysctl.kernel.firmware_config.force_sysfs_fallback=1` setting does **not** bypass
a successful filesystem lookup; it can enable sysfs fallback after a failure,
subject to the request flags and security checks. No native fallback upload
service has been validated, and changing this flag cannot supply missing blobs.
That initial audit could not enumerate MDT/MBN split segments without actual
firmware; subsequent structural segment checks are documented below and do not
establish OEM authenticity. The detailed base-rootfs audit is retained in
`out/firmware-readiness-current/rootfs-lookup/report.json` on the build VM.

The initial unprivileged ADB attempt reverified the running CPH2583/pineapple/project
22877 handset and matching kernel. `/odm/firmware` exposes Iris7 display and
TFA audio firmware names; `tp/22825` exposes S3910 production and HBP image
variants matching the source-derived project directory. Android `.so` libraries
and factory/test images were not copied or executed.
Directory listing is not file-read authorization: `stat` on `iris7.fw` and
SHA256 reads of `FW_S3910_SAMSUNG.img` fail with `Permission denied`.
The vendor firmware directories are also inaccessible to unprivileged ADB.
The allowlisted collector stopped with no firmware bytes copied and retained
its failure manifest privately outside the repository. No ADB root, rooting
image, phone reboot, firmware/partition write or calibration read was attempted.
Privileged acquisition was not attempted until the user subsequently explicitly
authorized rooted ADB. That authorization is limited to read-only acquisition,
not firmware programming or a phone boot experiment.

#### Authorized private firmware acquisition and overlay

After explicit authorization, temporary existing-OS rooted ADB collected
45 allowlisted files, totaling 6,973,371 bytes, from the verified running
CPH2583/pineapple/project 22877 handset with the matching kernel. Every file's
device-before, local-copy and device-after SHA256 and byte count agree.
The set includes production S3910 panel/HBP images, Iris7/TFA firmware,
IPA and CPU-system-VM MDT/segments, EVA MBN/MDT/segments, and the original
`spss1p.mbn`. Android shared libraries and factory/test images were excluded.
No calibration partitions, firmware programming or phone reboot were involved.
ADB was returned to unprivileged UID 2000 and the phone remained booted.

The first collection stopped on empty EVA segment placeholders. Verified files
were preserved and rechecked during resume. ELF inspection confirms that
`evass.b10` through `evass.b17` correspond to zero-file-size program headers,
not missing required data. The pinned loader skips reads for zero-file-size
loadable segments and zero-fills their memory where applicable.
IPA, CPU-system-VM and EVA MDT split dependencies and exact segment sizes pass;
EVA and SPSS MBNs pass the corresponding monolithic ELF bounds checks.
These are format/dependency checks, not hardware PAS or OEM signature
authentication.

A private root-owned native firmware companion overlay contains all 45 files
under `usr/lib/firmware`, preserving original filenames. Its compressed size
is 2,926,927 bytes and SHA256 is
`946eee90e336a0261f558b3f6a794f71642572c24590c608a8f99e9a9c0e1c6f`.
It was transferred only to the local ARM64 VM, unpacked into isolated staging
and tested with the read-only Debian namespace: all 45 files resolve through
`/lib/firmware` with matching hashes, while baseline regulatory/topology files
remain available. Archive ownership/types and every payload were checked.
The original approximately 1.8 GiB rootfs archive still passes its original
SHA256; neither it nor the installed rootfs was replaced.

A separate private firmware-integrated successor archive was then assembled
with eight `pigz` workers, without replacing the original archive or installed
rootfs. It contains all 45 verified firmware payloads with root ownership,
the same shell and 530-module Kiwi profile, and unchanged overlapping directory
ownership/modes. Gzip integrity and the original archive's SHA256 pass.
An independent streaming read of the final compressed artifact also verifies
all 45 firmware hashes/sizes, 530 unique module paths, shell hash and overlapping
directory metadata, without extracting files or interacting with the phone.
The successor is 1,865,802,573 bytes with SHA256
`db62b96691b93ba4a821625d87e1823658fe2f6f9575ca4a4f10a4df22c4b978`.
Its archive, checksum, integration report and compressed-archive validation
report are retained privately in
`out/rootfs-trixie-firmware-current` on the build VM. This is rootfs packaging,
not a boot image, phone deployment or firmware-activation test.

`trustedvm.mdt`, `oemvm.mdt` and the three audited SPSS `.mdt` names were not
available in the scoped source directories. They include conditional/alternative
requests; the available `spss1p.mbn` was not silently renamed to satisfy a
different request. Final required firmware/loader selection remains necessary;
the successor integrates the acquired set, not a complete certified device manifest.
The acquisition is provenance from the working handset, not independently
authenticated OEM release provenance. Blobs/package remain private, outside
the source publication, with no redistribution clearance.
The overlay is not a boot image, has not been deployed to the phone, and does
not establish driver binding, firmware activation or physical functionality.
Guest staging evidence is in `out/firmware-native-overlay-current`.

#### Conditional loader and startup review

Six relevant driver files were checked byte-for-byte against the pinned kernel
and module Git blobs. The selected applied DT hash matches the earlier inventory.
The review narrows request triggers; it does not establish which processors or
VMs are required for a functioning phone.

- Gunyah secure-VM firmware loading is reached through userspace
  `GH_VM_SET_FW_NAME`, then `gh_vm_ioctl_set_fw_name` and the secure loader.
  The loader requests `<registered firmware-name>.mdt`; its examined probe
  registers memory/device/virtio properties without a direct firmware request.
  `trustedvm.mdt` and `oemvm.mdt` remain missing if those paths are requested;
  `cpusys_vm.mdt` is present in the private firmware set.
- The SPSS remoteproc descriptor uses `spss.mdt` as its default and explicitly
  sets `auto_boot=false`. The utilities probe selects a DT filename and replaces
  the remoteproc filename; that operation is not itself `rproc_boot`.
  The default `spss.mdt` is also absent from the merged native firmware namespace.
- Normal SPSS fuse branches select production for `00`/`11` and test for
  `01`/`10`. Although the development filename is read from DT, these branches
  do not select development. Emulation can override selection to test or
  `nospss`; actual fuse/emulation state was not measured.
- In the audited SPCOM driver, `qcom,boot-enabled` sets an internal
  `subsys_req` flag during probe, not a direct remoteproc boot.
  Its two `rproc_boot` call sites are userspace restart-command/ioctl handlers.
  Neither those controls nor remoteproc start/firmware sysfs writes have been
  exercised. Other platform/runtime behavior remains outside this review.

Read-only native namespace checks confirm the conditional `.mdt` files are
missing, while the collected `cpusys_vm.mdt`, `spss1p.mbn` and baseline
`regulatory.db` are present. The MBN has not been renamed or aliased.
These are not unconditional startup firmware requirements in the audited paths;
missing images remain unresolved dependencies if those paths are used.
Evidence, source hashes/excerpts, DT properties and lookup results are retained
in `out/firmware-readiness-current/loader-selection-current/report.json`.
No rootfs/firmware modification or phone operation was performed by this review.

External-module compilation supports `--jobs 1-18` (default one), applied
within each target while preserving the pinned BoardConfig dependency order.
The current build resumed with eight workers without rebooting the VM.
After the existing target has drained, `--resume --jobs 8` skips only a
successful prefix recorded in `out/external-build-progress.json`; failed,
reordered or missing progress is rejected. Resume preserves existing target
logs and uses incremental make outputs. Never run overlapping module builders
against the same output tree.
All eight focused external-module tests passed on ARM64. The previous make
target drained before its dispatcher was terminated; the replacement resumed
the nine-target successful prefix, completed dataipa incrementally, and was
verified running `make -j8` for datarmnet with concurrent compiler processes.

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

The OnePlus session now selects normal renderer discovery rather than forcing
llvmpipe. The shared session retains software rendering by default for the
virtual phone. If the handset's normal renderer fails, an administrator can
set `MOBILE_OS_RENDERER=software` in a systemd drop-in for
`mobile-os-shell.service`, reload systemd, and restart the service. This does
not establish that either rendering path works on the handset.

On the OnePlus service, first startup displays a short safety and setup notice;
it links to Settings, and acknowledgement is saved per user. It is not a
provisioning wizard: it does not configure a password, locale, time zone,
network or accounts, and it does not verify hardware or emergency calling. An
unreadable or unsavable acknowledgement is reported rather than silently treated
as complete. Existing settings and credentials are unchanged.
An isolated ARM64 Xvfb session exercised the notice, its Settings link and
acknowledgement; the notice stayed dismissed after restarting with the same
state. This is not a full systemd boot or a handset display/touch test.
The later final ARM64 shell build passed the retained Debian rootfs loader's
`--verify` and `--list` checks in a private mount namespace. Its SHA256 is
`ea7a253692ece065b2301ed158e035d207de9769803b56f92e4d03d356e1dfc9`.
The retained rootfs archive has not been rebuilt with these changes and is not
an installable handset image.
On 2026-12-06, a read-only package database check of the retained rootfs
directory also found Dunst, GNOME Calendar, GNOME Clocks and GNOME Weather
absent; the separate QEMU preview does not update it.
The redesigned ARM64 release shell subsequently passed the retained rootfs
loader's `--verify` and `--list` checks and opened in an isolated ARM X11
session with the first-run notice. Its SHA256 is
`94a8753fe4208f1316ac8b2d67650077f69ed7aa99368ceba88f04c7d6945026`.
The guest's 8,246 tracked Makepad files and 85 workspace inputs matched the
local files by SHA256; 77 ARM runtime and installer tests passed. These checks
do not establish a complete image or physical handset compatibility.

A separate clean Debian trixie rootfs was subsequently rebuilt with the
redesigned shell and current packages. Its 1,634,545,156-byte archive has
SHA256 `f19a98c0cad46c42896da994da431e34ea60baab1c7c7a133ffa02b6d288aa31`.
Validation checked 18 package statuses, an empty package audit, seven enabled
services, the empty machine ID, cleaned pseudo-filesystem mounts, shell
dependency resolution, archive integrity and 12 installed runtime asset hashes.
An isolated ARM64 Xvfb session acknowledged first-run guidance and reported
GNOME Calendar as the active contained app. Its immediately captured surface
was black, so visible Calendar rendering remains unverified. Portal and
system-service warnings were present. This archive does not include the
candidate handset modules or private firmware and is not a bootable image;
neither this smoke test nor archive checks establish handset readiness.

The retained private `/data` backup archive fails independent gzip CRC and
length checks and must not be used as a restore source. The `/metadata` archive
passes the gzip check, which does not establish completeness or restorability.
Application exports and independently stored, verified backups remain required
before any destructive phone work.

Read-only inspection of the running Android configuration found its module
loader selection property empty. The matching early-init branch requests the
GKI loader before starting the vendor loader. The loader scripts themselves
were not readable by the ordinary ADB shell, so their module order and actual
probe sequence remain unknown. This is not a safe native USB load recipe.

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
Wayland, since the selected app clients and the keyboard require X11. It installs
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

## Repository status

This repository contains the shell with its apps, the Makepad checkout, and the
OnePlus 12 port: the first process, the kernel, kernel module and boot image
builds, and the display, sound and modem support. Finished images, proprietary
firmware and calibration data are not in it. "Native boot status" below says what
works on the phone. `os/oneplus12/build-kernel.sh` builds the phone's kernel on Linux
x86_64 from the pinned sources that `os/oneplus12/fetch-sources.py` fetches; the head of
the script names the tools it needs. The phone starts with the device tree and the driver
modules that LineageOS ships. The one kernel module of the port is `display-compat.c`: it
supplies what the display driver asks of drivers that TabulaOS does not load, and
`patch-module-abi.py` gives its exported symbols the version numbers that this driver expects.

The rest of this section describes the Linux userspace, which
also runs without the port; its first parts are in `os/oneplus12/`:

- `build-shell-arm64.sh`, in `os/virtual-phone/`, cross-compiles the Makepad shell, which
  hosts its apps in a single window, for AArch64 Linux on an x86_64 host.
- `build-rootfs.sh` assembles a Debian ARM64 root-filesystem directory and tar
  archive with the shell, its X11/Openbox session, and standard Linux service
  packages.
- `install-userspace.sh` installs the shell as an X11/Openbox kiosk session on an
  already-running, native ARM64 Debian/systemd system, enables standard Linux
  Wi-Fi/Bluetooth/modem services, and does not modify kernel or boot
  partitions.
- `mobile-os-shell.service` starts the shell from `graphical.target`.

Home tiles launch open-source Linux clients in a contained X11 window.
The legacy Email, CEF Browser, Music, Files, Camera/Photos, Phone/Messages,
shared preview implementations, and built-in key-grid keyboard have been removed.
Since 2027-01-01 every tile on Home opens an app of the shell's own. Linux clients in a contained window remain
for PDF files, CSV and other text files, sound files and office documents, and for the sign-in of Google and Microsoft.

```sh
cargo test
cargo run --bin mobile-os-shell
```

Home's calendar zone and its time open Tabula Chronos; tapping the weather opens Tabula
Cumulo. `chronos-service.py` runs with the shell. It reads and changes the calendars of Evolution
Data Server on a thread of its own, works out the reminders of the next eight days, and passes them
on, with alarms and timers, to `clock-service.py`, which keeps all of them in `clock-service.json`.
`clock-service.py run` watches them: as a system service
where there is systemd, and as a part of the session on the OnePlus 12.
`clock-service.py present` shows the alert above every app and repeats the sound until
somebody answers or ten minutes have passed. An alert that was due while the device was
off is only shown. Sound errors are reported. On the OnePlus 12 an alert also lights a
dark screen, with a boot image from 2026-12-29 or later. A timer's alert was
tried on the phone with its screen on. Timers go by the time since the start of the phone and, after a restart, by the
clock; a forward clock jump can skip an alarm.

`ECalClient` needs care in three places. Its range call for all instances leaves out the days
of a series that differ from it, so each series is asked for on its own. A day that is made to differ
needs the time zone on its `RECURRENCE-ID`, or it is added beside the day that it should replace. And
times of an event only name their zone, which has to be fetched from the calendar.
"Updating the Linux userspace" below tells how an existing installation gets a
newer shell with its helpers, services and settings.
Cumulo takes over the US ZIP code that the older weather on Home had. HERE uses IP geolocation (ipwho.is),
not the satellite receiver. See `docs/ui-prototype.html` for a non-production interface
mockup. The shell implements the reorganized Home, bottom navigation and a
persisted light/dark palette. Home app tiles are ordered by confirmed launches
from Home, counted locally in `state/app-usage.txt`; tied or unused apps retain
the initial estimated order. Legacy controls and the theme
switch stay in fixed positions. Client applications retain their own toolkit
layouts. Newly launched GTK 3 and GTK 4 clients receive a scoped theme with
Home's gray, underlined header bars and standard toolkit controls. This does
not change the user's global GTK configuration. Apps using other toolkits,
their own styles, existing processes or D-Bus activation may not follow it.
GTK test forms and Geary/Calculator startup were exercised in an isolated ARM
X11 session. VLC's Qt interface stayed light in a separate dark-theme test,
even when the Qt GTK platform integration was enabled; no unsupported global
Qt configuration is forced. Individual app functions and handset rendering
remain unverified.
The X11 session
uses Dunst for compact application notifications. A critical notification
persists until dismissed or withdrawn by its sender; no notification wake
or physical-device behavior has been validated.

Shell state is stored below `$XDG_DATA_HOME/mobile-os-shell` or
`~/.local/share/mobile-os-shell`; `MOBILE_OS_DATA_DIR` overrides the root.
Clients manage their own mail, files, music libraries, photos and messages.
Existing legacy data is not deleted or migrated automatically. Calls/SMS and
camera capture still depend on separately validated Linux modem/camera drivers.

Contained clients require an **X11 session**. Without one, client tiles report
"<name> unavailable: <error>", and no on-screen keyboard appears. Hardware typing
remains available for shell fields.

The shell is cross-compiled on a Linux x86_64 host. Install Rust stable there, and
prepare the cross compiler and the ARM64 sysroot with the first two commands of
"Rebuilding the boot bundle on a Linux x86_64 host" below. Then build the shell:

```sh
rustup target add aarch64-unknown-linux-gnu
bash os/virtual-phone/build-shell-arm64.sh --release
```

The rootfs builder takes the shell from `target/aarch64-unknown-linux-gnu/release/`,
where that command leaves it. It needs an ARM64 Linux build environment and rejects
other hosts; enabling QEMU binfmt on an x86 host does not remove that requirement.
Install the rootfs tools there:

```sh
sudo apt-get update
sudo apt-get install debootstrap pigz binutils
```

The rootfs builder defaults to Debian Trixie; set `DEBIAN_SUITE=bookworm`
explicitly when a Bookworm rootfs is required:

```sh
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

Build the shell for ARM64 as described above:

```sh
bash os/virtual-phone/build-shell-arm64.sh --release
```

The alternative `install-userspace.sh` path can provision a **separately
booted Debian ARM64/systemd Linux installation**. Copy the shell binary and the
repository's `os`, `scripts`, and `makepad/widgets/resources` directories
(preserving their relative layout) to that system.
After reviewing the installer and
confirming that replacing the default graphical session with the kiosk is
intended, run:

```sh
sudo env MOBILE_OS_INSTALL_CONFIRM=1 \
  sh os/oneplus12/install-userspace.sh \
  /path/to/mobile-os-shell
```

The installer enables `graphical.target` as the default, starts the shell in an
X11/Openbox session, and enables NetworkManager, BlueZ, and ModemManager. This
is a system configuration change, but it does not write partitions. Keep a
working recovery path; the command is not applicable to OxygenOS or Android.

Both deployment paths install the native-app host with the other helpers
and the power policy under
`/usr/local/lib/mobile-os-shell/runtime` and the relevant system directories.
There is no CEF library download, distribution argument, resource copy or
`MAKEPAD_CEF_DIST_DIR` environment variable. The runtime installer's `--check`
validates required source assets without writing the destination; without an option
it refuses to overwrite an existing runtime, which `--app-runtime-update` replaces.

Package lists include Python/AT-SPI, X11 host utilities, the clients
below, and shared desktop libraries. Reader helper routes remain available to
external callers, but the shell has no legacy Files/preview entry point.
Contained apps and the keyboard remain **X11-only**.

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

The following app tiles launch an open-source client from Home through
`native-app-host.py --kind <app>` with no `--file`. Their positions change with
confirmed local launch counts; widget IDs identify grid slots, not fixed apps.

| Home tile | Client id | Client (ARM64 Linux package) |
|---|---|---|
| COURIER, also a slate on Home | `courier` | Tabula Courier (built into the shell): calls, texts, email and contacts |
| CAMERA | `camera` | Tabula Vision's camera (built into the shell) |
| VISION, also a slate on Home | `photos` | Tabula Vision (built into the shell): photos and videos |
| ZEPHYR | `music` | Tabula Zephyr (built into the shell) |
| ALMANAC | `almanac` | Tabula Almanac (built into the shell) |
| COMPASS, also a slate on Home | `maps` | Tabula Compass (built into the shell); eSpeak NG (`espeak-ng`) speaks its directions |
| CITADEL, also a slate on Home | `files` | Tabula Citadel (built into the shell): files and archives |
| FOLIO, also a slate on Home | `notes` | Tabula Folio (built into the shell): notes, checklists, drafts and text files |
| ABACUS | `calculator` | Tabula Abacus (built into the shell); SymPy (`python3-sympy`) does its algebra |
| BEACON | `browser` | Tabula Beacon (built into the shell); WebKitGTK (`gir1.2-webkit2-4.1`) draws its pages |
| SETTINGS, also a slate on Home | `settings` | Tabula's settings (built into the shell); GNOME Online Accounts keeps the accounts |
| CHRONOS, also the calendar zone on Home | `chronos` | Tabula Chronos (built into the shell): calendar, world clocks, alarms and timers |
| CUMULO, also the weather on Home | `weather` | Tabula Cumulo (built into the shell) |
| REMUS, also a slate on Home | `remus` | Tabula Remus (built into the shell), with `tabula-remus-transport` from `crates/remus-native` |

The tile Tabula Hardware / Power opens the same settings.

#### Shared contacts

Courier reads and changes the Evolution Data Server address books, by default
`system-address-book`. Contacts made earlier in GNOME Contacts, Calls, Chatty or
Geary are in the same book, so they appear in Courier. The service opens a book
with `BookClient.connect_sync(source, 2**32 - 1)`: any shorter wait is waited out in
full even by the local book, which made every change take 10 seconds.

Links are routed by `mobileos-mimeapps.list`. GNOME Web is no longer installed, and neither is
`60_mobile-os-apps.gschema.override` with its settings; a phone that still has them can lose both.
Gnote is not either; Folio copies its notes once and opens `.md`, `.markdown` and `.txt` files. GNOME Maps is no longer installed either; Compass opens `geo:` links. It needs
`org.freedesktop.ModemManager1.Location` in `mobile-os-hardware.rules` where ModemManager has the receiver.

On this phone ModemManager offers only cell ids (`3gpp-lac-ci`): it looks for the modem's location
service (QMI service 16) when it starts, and the modem offers that later. So `compass-service.py`
talks to the service itself over QRTR, with `qmi.py` of the modem's helpers. What it took, on 2026-12-31:

- Registering for positions (0x21) is refused with error 48 unless the client type (field 0x11) is 1.
- Starting (0x22) was refused with error 46, because the receiver was locked for everybody (0x3B says 4).
  Lock type 3 (0x3A) opens it for the phone and keeps the network out, as ModemManager does elsewhere.
  Compass sets 4 again when it stops.
- After that the engine came on and reported every second. Indoors it listed 38 satellites and heard three
  of them at 22 to 30 dB-Hz. A position needs four.

X11's pointer follows only the first finger. For two-finger zoom, Compass and the graphs of Abacus
open a second connection to the X server while they are shown and listen to XInput's raw touch events
(`src/pinch.rs`).

GNOME Calendar and GNOME Clocks are no longer installed either. Chronos uses the same calendars,
and takes the alarms and cities of GNOME Clocks over while its settings are still there.
Neither is GNOME Calculator; Abacus has taken its place. Its history is not taken over.
Thunar, Xarchiver, GNOME Weather and Blueman are no longer installed: Citadel, Cumulo and Settings do their work. Citadel
lists drives that are mounted, but nothing mounts one on the phone yet. `gir1.2-gweather-4.0` stays for the cities of Chronos.

Remus has lost its GTK window: `scripts/remus-service.py` keeps the code that talked to the keyring and
the transport, and `src/remus/` draws. Its entries in the keyring are the same, so identity, contacts and messages stay. The installers
no longer put `tabula-remus`, `voice_call.py` and `remus-logo.png` into `/usr/local/bin`; a phone that still has them can lose them.
GNOME Contacts is no longer installed. A phone that still has it also keeps
`/usr/local/share/dbus-1/services/org.gnome.Contacts.service`, whose request is
now refused, so nothing can open it outside the shell.

Before Courier, VM QA on 2026-11-03 used a test contact created through the EDS D-Bus API.
It appeared in Contacts, in the Phone Contacts tab with its number, and as
live EDS address-book views opened by Chatty and Geary. The VM has no modem
or SMS account, which disables Chatty's new-chat button, and Geary has no
account configured, so their contact pickers could not be exercised in the
UI there.

#### WebKit sandbox

WebKit runs its web processes under bubblewrap, and the sandbox stays
enabled, for Beacon as before for GNOME Web. Two VM-only causes made GNOME Web abort on open (SIGTRAP):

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
  clients, and `beacon-service.py` does the same before it opens a page.

The shell now logs the full host stderr to the journal
(`mobile-os-shell: <app> host failed: ...`) and shows the last stderr line on
Home. The host also replaces a stale handoff socket left by a killed host.

GNOME Web replaced desktop Firefox, and Beacon GNOME Web. Courier replaced Thunderbird and later Geary;
no Android runtime or Android app is involved. Old Thunderbird/Firefox profiles are preserved,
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
than replacing an existing caller page. Single-window apps such as Maps
are brought back to the foreground when reused. An app that a link opened inside
another one stays there: its tile shows it, and Back returns to the app with the
link (`surface-*.holds` and `native-app-open.py --client`). Hidden startup windows are
tracked without forcing focus; navigation and Back use visible windows only.
Closing the shell first requests
the top client window to close first. Failures appear as "<name> unavailable: <error>" in Home's
status line; no shell implementation is substituted.

`native-app-open.py`, a desktop-specific MIME default, and the host's same-user
mode-0600 Unix socket route HTTP/HTTPS links, `mailto`, `sms`, `geo`, local folders,
and supported document/image/media/archive attachments. Files remain accessible
to native file choosers and application Open/Save dialogs. `tel`, `sms` and
`mailto` links fill in a draft in Courier; a link alone never dials or sends. Requests
use argument arrays, not a shell; unknown schemes/types fail visibly rather than
opening an uncontained app. GNOME Online Accounts' own OAuth callback handlers
are not replaced. This is native URI/file integration, not an Android share sheet
or a claim that every application's proprietary sharing feature is supported.

Settings exposes Online accounts for provider browser sign-in. Courier reads the mail
accounts that are added there, also plain IMAP and SMTP ones. No provider's sign-in has
been tested with a real account, and Exchange is not supported. GTK portal services and the MobileOS GTK portal preference
are installed for native file selection and OpenURI operations.

Courier's calls and texts work on the OnePlus 12, see
[the modem](#the-modem-calls-and-texts-over-lte). Its cameras run with Android's driver and
camera service, see [the cameras](#the-cameras). Where those are not installed, Vision says that
no camera was found.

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
this repository does not embed that window manager; Settings uses NetworkManager.

## ARM64 virtual-phone test target

### Standalone Mobile OS QEMU image

The current VM is `~/mobile-os-qemu/mobile-os.qcow2`. It boots directly into
Mobile OS at 448x1000, using the bundled ARM64 Linux kernel and initramfs.
There is no Ubuntu desktop, LightDM login, cloud-init seed server or source
checkout required at runtime. Linux remains the kernel and system-service
foundation; Mobile OS is the default graphical system session.

Start with `bash scripts/virtual-phone.sh run` on a Linux host. `check` verifies boot
assets; `ssh` uses the local private key with a dedicated known-hosts file;
`checkpoint` and `restore` are described under "Safe checkpoints" below (see `-h`
for options). The launcher selects
a PipeWire or PulseAudio audio backend and a GTK display window, and
`scripts/test-virtual-phone.sh` covers its validation and snapshot behavior.
The GTK window uses zoom-to-fit, preserving the guest's portrait aspect ratio
when resized. The virtual session selects the 448 x 1000 display mode at
startup; the shared handset session does not force that mode. Existing VM
images need the updated virtual session service, session script and display
mode helper installed before this startup behavior applies.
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
build guest, and the Clock presenter dependencies `python3-gi`,
`gir1.2-gtk-3.0`, `pulseaudio-utils` and `sound-theme-freedesktop`.
The packaged session starts Xorg, a minimal Openbox window
manager (no desktop/panels), PulseAudio, Mobile OS and Onboard.
Native windows are withdrawn from Openbox before reparenting, avoiding the
window-manager race that otherwise leaves contained apps blank.

Verified on ARM64 QEMU: direct boot into the 448x1000 fullscreen shell,
packaged fonts, PulseAudio connection, contained GNOME Calculator at 448x938,
Onboard show/hide, and Back closing the client. The native-host suite passes
15 tests; Windows launcher syntax and offline checkpoint/restore tests pass.

#### Rebuilding the boot bundle on a Linux x86_64 host (2026-12-06)

Development moved to a Linux x86_64 host; the Windows machine and its
artifacts are no longer available. The bundle can be recreated locally
without an ARM64 virtual machine, using a qemu-user ARM64 build root:

```sh
sudo apt install debootstrap qemu-user-static binfmt-support gcc-aarch64-linux-gnu
sudo bash os/virtual-phone/provision-build-root.sh ~/mobile-os-build/rootfs
bash os/virtual-phone/build-shell-arm64.sh
# Generate a dedicated key first if SSH access is desired; omit the last
# argument below otherwise.
ssh-keygen -t ed25519 -f ~/mobile-os-build/id_ed25519
sudo bash os/virtual-phone/build-bundle-linux.sh ~/mobile-os-build/rootfs \
  ~/mobile-os-build/out target/aarch64-unknown-linux-gnu/debug/mobile-os-shell \
  ~/mobile-os-build/id_ed25519.pub
mkdir ~/mobile-os-qemu
sudo install -o "$(id -un)" -g "$(id -gn)" -m 0644 \
  ~/mobile-os-build/out/bundle/{mobile-os.qcow2,kernel.gz,initrd.img,SHA256SUMS,build-info.txt} \
  ~/mobile-os-qemu/
install -m 0600 ~/mobile-os-build/id_ed25519 ~/mobile-os-qemu/id_ed25519
scripts/virtual-phone.sh check -d ~/mobile-os-qemu
```

`provision-build-root.sh` debootstraps Ubuntu noble arm64 and installs the
same package set as the former build guest, including the kernel used for
direct `-kernel` boot. `build-shell-arm64.sh` cross-compiles the shell on
the host against that root as sysroot, embedding the packaged asset path.
`build-bundle-linux.sh` runs the unchanged `build-image.sh` inside the build
root, where `uname -m` reports aarch64 and `QEMU_UNAME` pins `uname -r` to
the build root's kernel release. Copy the finished `bundle/` contents and the
optional key pair to `~/mobile-os-qemu` and launch with
`scripts/virtual-phone.sh`.

qemu-user emulation runs package maintainer scripts and `build-image.sh`
under binfmt; this reproduces the image's file contents but is not evidence
of native-hardware behavior, and each rebuilt bundle still requires the
documented QEMU boot verification before use.

On 2026-12-07 the locally rebuilt bundle passed `qemu-img check` and booted
headlessly on this Linux host. Key-based SSH reached an AArch64 guest, and
the X11 shell window was viewable, fullscreen and 448 x 1000. The shell,
Openbox and Onboard processes started; application interaction and audio were
not tested. The session journal reported missing PAM/locale files. A guest
power-off request from SSH required authentication and the monitor power-down
request did not stop the guest; the guest was synced and QEMU was stopped via
its monitor, so a clean guest shutdown was not verified. The disk passed
`qemu-img check` afterward. None of these checks validate handset hardware.

The virtual build now includes the `rtc-pl031` driver in its initramfs and
enables systemd-timesyncd. This fixes a missing QEMU hardware clock that
previously left the guest date incorrect and caused HTTPS certificate errors.
In an isolated guest the RTC and NTP were active and an HTTPS request succeeded.
Home backgrounds the current contained app rather than requesting it to close;
selecting the same tile resumes it, while Back requests a normal close. The
current host still supports one app session at a time: return to the open app
and close it before starting a different one. In ARM software emulation a
first app launch can take several minutes; Calculator was tested opening,
backgrounding and resuming, but this does not certify every client.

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

```sh
bash scripts/virtual-phone.sh checkpoint -n known-good
bash scripts/virtual-phone.sh restore -n known-good
bash scripts/virtual-phone.sh run
```

Restore discards guest-disk changes since that checkpoint, including guest
files and app data. These are disk-only offline checkpoints, not suspended
CPU/device-state snapshots. Both operations reject a locked/running disk.
Use a new checkpoint name for each baseline. Run launcher regression tests
with `bash scripts/test-virtual-phone.sh`; they verify actual byte restoration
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
| Clock | Three-second timer reached its finished state; daily alarm was saved and persisted in this earlier test | At that time, no system notification or device wake existed and the timer required the shell; the later system service supports visual and sound alerts but not suspend wake |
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
| Calls and SMS | ModemManager D-Bus API, with the modem exposed through a supported Linux modem protocol/driver | Texts and calls work over LTE, with sound; see [the modem](#the-modem-calls-and-texts-over-lte) and [the sound of calls](#the-sound-of-calls) |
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

The OnePlus 12 runs without systemd. There the shell ends, and then `native-init.c`
restarts the phone. For **Shut down** the shell first creates the file that
`TABULA_POWER_OFF` names, and `native-init.c` switches the phone off. A boot image from
before 2026-12-29 does not set that variable, and the shell then says that it cannot switch
the phone off. Holding Power for four seconds leads to the bootloader. In QEMU, this boot
program and the phone's kernel switched off, or restarted after **Restart** and after a crash of
the desktop. Neither button has been tried on the phone yet. With a charger connected, the
phone may start again after it was switched off.

The rest of this section is about systems with systemd. There the shell remains
unprivileged, and confirmed actions call systemd/logind. A narrowly scoped Polkit rule allows
only the local, active `mobile` user session to request ordinary restart or
power-off; it does not bypass inhibitors or grant general administrative
access. Denials are displayed and logged. This is not an unsaved-document
shutdown coordinator.
If a contained reader is open, the menu requests its normal close first and
waits for any unsaved-document dialog before showing power controls.

Both Linux deployment paths install the permission rule. These controls do
not modify LineageOS or the Android power menu; systemd power management still works
outside the shell via administrative tools.
Validation included four runtime deployment tests, Linux compile/build, shell syntax,
and live keyboard-menu rendering. No real restart or power-off was executed during
validation.

Until 2026-12-29, `mobile-os-power-keys.service` also opened these controls when Power
and Volume Up were held for two seconds. It was removed together with its monitor: the
phone has no systemd that could start it, and the virtual phone's image contained it
without starting it. On the phone, `native-init.c` reads the Power key itself; see
"Native boot status" below.

### Updating the Linux userspace

Both the rootfs builder and native Debian installer install
`os/oneplus12/update-userspace.sh` as `/usr/local/sbin/mobile-os-update`.
This operates on TabulaOS and on other Linux targets, not on LineageOS/Android.
For shell-only changes that retain runtime dependencies and data compatibility:

```sh
# Transfer the ARM64 binary using the target's established SSH connection.
# Obtain the expected hash from the trusted release/build host, not the download.
sudo mobile-os-update install /path/to/mobile-os-shell EXPECTED_SHA256
# Restart the phone. If Home then fails, restore the previous executable and restart again:
sudo mobile-os-update rollback
```

With systemd, `sudo systemctl restart mobile-os-shell.service` is enough instead of the
restart, and `sudo journalctl -u mobile-os-shell.service` shows its messages. The OnePlus 12
has no systemd: use **Restart** in Settings. The log there is `/var/log/direct-xinit.log`.

The updater checks the expected SHA256 and AArch64 ELF architecture, stages
the executable in a hash-addressed release directory, and atomically switches the
executable symlink. It keeps the current release and the one before it, and deletes older
ones. It serializes updates with a lock, refuses repeated installation of the current hash,
and validates the prior executable's hash on rollback. If another installer has put a plain
file in the place of the symlink, that file becomes a release first, so a rollback returns to
it. The updater does not restart the UI itself,
modify user data, install dependencies, or flash boot/firmware partitions.
Keep a working diagnostic/SSH channel while restarting the UI.

Hash verification requires a trusted hash delivery channel; it is not a
signature system. Only root should run the updater. Binary rollback does not
undo application-data migrations or ensure library compatibility. Dependency
or schema changes require a separately reviewed migration/release plan.
The updater leaves everything else unchanged. The helper programs, session files, keyboard,
themes, file types, services and rules come from the source folder with
`sudo sh os/oneplus12/install-runtime.sh "" --app-runtime-update`. Install both when the
sources changed both, then run `sudo systemctl daemon-reload` where there is systemd, and
restart. The option `--packages` lists the packages that they need. A rollback of the
shell does not bring the former helpers back: copy `/usr/local/lib/mobile-os-shell/runtime`
first.
A release is written to disk before the symlink changes. Nothing goes back to the previous
release by itself; on the OnePlus 12 repeated crashes lead to the bootloader ("Native boot
status").
`scripts/test-update-userspace.py` runs the updater in a temporary folder: update, repeated
install, rollback and back again, a plain file in the place of the symlink, a wrong hash, a
program for another processor, and a previous release that is damaged.

Kernel/initramfs/module/rootfs upgrades remain a separate release tier:
build and retain a complete matched image set with source revisions, manifests
and hashes; preserve the working recovery environment and calibration backup;
test the new images and the exact fallback procedure before device writes.
Do not infer that Android's A/B OTA protocol automatically supports a Debian
rootfs. Native partition layout, slot activation, boot-success marking, and
fallback still need implementation and validation. Never distribute a generic
flashing script or firmware downgrade as a userspace update.

#### Dual-boot storage and activation design (2026-12-05)

The preferred deployment is dual boot, preserving LineageOS as the primary
recovery target. Read-only phone topology shows separate A/B Android boot,
`init_boot`, `vendor_boot`, recovery and logical-dynamic-super partitions.
It does not show a spare physical partition for a TabulaOS root filesystem.
The shared `userdata` volume is mounted over a 456 GiB dynamic volume; direct
use or repartitioning of it was not attempted.

The safe candidate design is:

1. keep the current Android slot and all seven retained boot/recovery artifacts
   unchanged;
2. qualify a separate TabulaOS boot image set for the inactive slot only;
3. store TabulaOS in a dedicated image or logical volume backed by a
   deliberately reserved region, never by arbitrary writes through Android
   userdata;
4. implement an explicit boot chooser without weakening AVB or changing
   firmware verification policy;
5. require ADB/USB or UART proof, recovery-image health and A/B slot rollback
   before activating it;
6. preserve Android access to the shared userdata volume until a dedicated
   filesystem and encryption boundary are qualified.

No dual-boot partition was resized, no slot was changed and no Android or
TabulaOS image was written. This design reduces replacement risk but does not
yet provide a verified boot menu or a partition layout that the bootloader
accepts.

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

The diagnostic init and this builder were removed on 2026-12-29. `native-init.c` and
`os/oneplus12/build-native-initramfs.sh` took their place.

`os/oneplus12/build-diagnostic-initramfs.sh` builds a static AArch64 `/init`
from `diagnostic-init.c`, a root-owned newc archive, a gzip copy, and SHA256
checksums in a new output directory. It refuses to overwrite existing output.
Pass `--legacy-lz4` after the directory to also produce and roundtrip-check a
legacy-LZ4 archive; this requires the `lz4` and `cmp` tools.
Run on ARM64 Linux with a native C compiler or x86_64 Linux with
`aarch64-linux-gnu-gcc` and ARM64 static C libraries. `CC` may select another
compiler executable; the resulting static binary must still be AArch64.
On x86_64, run the self-test with QEMU user emulation:

```sh
sh os/oneplus12/build-diagnostic-initramfs.sh /path/to/new-output
qemu-aarch64 /path/to/new-output/root/init --self-test
```

The diagnostic archive is a development artifact, not an installable image.
On ARM64, run the init self-test directly instead of using `qemu-aarch64`.

On 2026-12-12, a cross-built archive passed checksums, gzip and legacy-LZ4
roundtrips, and the init self-test under QEMU user emulation. A diskless,
networkless QEMU `virt` boot with Ubuntu's generic ARM64 6.8 kernel reached
the diagnostic PID 1 waiting loop without init mount or console errors.
This tests neither the handset kernel nor physical hardware or recovery.

By default, PID 1 attempts only devtmpfs/proc/sysfs mounts, connects the kernel
console, reports kernel/architecture, and waits. The explicit virtual USB test
option is described above. Init does not mount block devices or start Android,
a UI, USB ADB, networking, or radios. It is not a complete boot image and
must not be flashed directly.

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

Since 2026-12-29, `os/oneplus12/build-kernel.sh KERNEL_SOURCES NEW_OUTPUT` does these
configuration steps, merges `os/oneplus12/diagnostic-kernel.config` last, and builds
the kernel and its modules. With `--configure-only` it stops after the configuration.
On 2026-12-29 that configuration was the same, byte for byte, as the one the phone's
kernel was built with. The build itself was not repeated with this script; its `make`
command is the one that built the phone's kernel.

The installed kernel's embedded configuration was extracted from the verified
LineageOS boot image, without reading or writing the handset. It is retained
as `out/lineage-reference.config`, SHA256
`33281c8b60f96682d179745f7a6dc43595c59ef9706530c64404a1898d195fad`.
Comparing enabled/value settings found ten differences, involving host link
probes, BTF/pahole capability, Rust availability, and UAPI header tests.
Therefore the matching release string alone does **not** establish an
identical configuration or reproducible full build.

Both installed and host-baseline kernels have `CONFIG_DEVTMPFS` disabled.
The diagnostic init attempts to mount devtmpfs to provide device nodes, so
`os/oneplus12/diagnostic-kernel.config` intentionally enables it in a
**separate diagnostic configuration**. It leaves automatic devtmpfs mounting
disabled: the diagnostic PID 1 explicitly mounts `/dev`. Merge this fragment
after the baseline fragments in a separate output directory and rerun
`olddefconfig` and the core-object test. Preserve the baseline for comparison.
The later official-kernel QEMU experiment above reached the waiting loop
without devtmpfs, but device-node and console availability on the handset
remain unproven.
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

The host command was the following. The script was removed on 2026-12-29: the phone
loads the driver modules that LineageOS ships.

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

### Native boot status (2026-12-27)

TabulaOS starts natively on the OnePlus 12 from slot A and the reserved extent
in `super`. **Slot A is the default as of v43.** The bootloader reported
`current-slot: a`, both slots successful and neither unbootable. LineageOS
remains on B. No Android startup or host connection is needed for normal boots.

- Press Power briefly to blank the panel and block touches; press again to
  restore the previous brightness. This is not suspend or a security lock.
- Hold Power for four seconds to restart into the bootloader. With only this
  phone attached, `fastboot reboot` keeps Tabula as the default. To switch back
  to LineageOS, use `fastboot set_active b` then `fastboot reboot`. To restore
  Tabula, select `a` instead. Do not relock the bootloader.
- Verify the slot with `fastboot getvar current-slot` and
  `fastboot getvar slot-successful:a` in the **bootloader** (`is-userspace: no`).
  On this phone FastbootD reported the opposite success flags.
- Do not install a LineageOS update while TabulaOS is on slot A, and switch off the
  search for updates in LineageOS. Android writes an update to the other slot. The
  package contains `boot`, `init_boot`, `vendor_boot`, `dtbo` and `vbmeta`, and no
  partition table tells Android that the root of TabulaOS lies in `super`, so it may
  put its own data there. This follows from how Android updates; it was not tried.

`native-init.c` accepts `TABULA-PRIMARY ` in the same 4 KiB request record as
`TABULA-RUN-ONCE `, followed by the clock offset and time zone options. Start
with the returns counter at zero. Primary requests persist, ignore the trial
time limit and keep the watchdog running. After three consecutive unconfirmed
starts the next attempt requests the bootloader instead of looping. One-shot
requests are still consumed and do not mark a trial successful.

A boot image from 2026-12-29 or later has these rules too. They passed in QEMU with the
phone's kernel, and **have not run on the phone yet**:

- **Crashes.** The counter goes back to zero two minutes after Home appeared, or when the
  user chose Restart or Shut down. A desktop that ends sooner counts as a failed start, so
  after three of them the phone stops in the bootloader. Starting it from there tries again.
  Ending `xinit` by hand counts as a crash too.
- **No request.** The phone restarts seven times, and the eighth start stops in the
  bootloader. The bootloader gives a slot that was never confirmed seven tries, so such a
  slot returns to Android instead. If the storage does not appear within 30 seconds or
  cannot be read, the phone goes to the bootloader at once.
- **Disk check.** The root is mounted read-only first and checked with its own
  `e2fsck -p`. That took less than 0.2 seconds for a clean one, and 3 to 10 seconds after
  the kernel had noted an error. After a repair the phone restarts once. A check that fails,
  or takes longer than a minute, does not stop the start. What `e2fsck -p` leaves alone
  needs a repair by hand. `/var/log/tabula-native-boot.log` has the result of each start,
  and record block 25 that of the last check that found something.
- **Power** held for four seconds leads to the bootloader during the check as well.
- **Calls and alarms** light a screen that Power has blanked. Courier's service and the clock
  each leave a note in `/run/user/1000`: `tabula-wake-call` or `tabula-wake-clock`, and
  `tabula-rest-call` or `tabula-rest-clock` when nobody answered. The screen goes dark again
  after the last of them, unless somebody has touched it.
- **Data** is written to disk once a minute, and before every restart. A crash of the kernel
  can lose the last 35 seconds or so.

For primary boots, supply `QBOOTCTL=/path/to/arm64/qbootctl` to
`install-native.sh` (tested with [qbootctl 0.2.2](https://gitlab.com/sdm845-mainline/qbootctl)
built statically). After the Home window appears, `native-session.sh` checks
it again after three seconds. `native-hardware.sh confirm-boot` checks slot A
and the input devices, exposes only the boot partition pair to qbootctl, marks
A successful if needed and verifies the result. This checks X11 visibility,
not the physical panel. Check the screen on the phone as well.

After the desktop, `native-hardware.sh` starts the battery's processor, Wi-Fi and the
network. It starts NetworkManager and `pd-mapper` again if they end, up to five times. The
phone's clock chip cannot be set, so Android supplies the difference to the right time in the
request record. If `chrony` is installed, it gets the time from the internet, and the
difference is then kept in `/var/lib/tabula-clock` for the next start. That worked in the
emulated phone. chrony has not run on the phone yet.

`mobile-os-session.sh` starts the window manager, notifications, the clock and the volume
keys, and starts each of them again if it fails. The pause before that doubles each time, from
one second to eight and a half minutes, and is short again for a part that has run for ten
minutes. If the shell ends, the phone restarts.

A full storage does not stop the phone. The keyboard's files lie in memory, calls and alarms
go on, Courier says that it cannot save anything, and Vision can still delete. Programs can
end when they cannot write to their log, so `native-session.sh` gives
`/var/log/direct-xinit.log` one megabyte of its own at every start. This was tried in the
emulated phone and with a simulated modem.

On two v42 starts, both display pipes reported success but only half the
loader appeared and the screen went black. v43 uses one full-width pipe in
both the loader and Xorg, retaining the completed-frame copies. Home and
Power off/on were confirmed on the phone. `TABULA_SPLIT_DISPLAY=1` is now a
compile-time experiment only; thin lines may still occur on the single pipe.

The panel tree allows 7.3 ms to send a picture at 60 and 120 Hz, and 9.0 ms at
90 Hz. One pipe at the display clock's 514 MHz limit needs 8.9 ms, so only 90 Hz
leaves enough time. `native-session.sh` switches to it once Home is up. The live
switch worked on 2026-12-27 without driver errors, and the owner said the screen
looks good. It also switched by itself after a restart. Do not use 120 Hz with one pipe.

**Correction:** the 2026-12-25 notes said the panel offers 1080x2400 modes.
That came from the wrong panel driver. The panel is
`mdss_dsi_panel_AA545_P_3_A0005_dsc_cmd`, 1440x3168 in command mode. Modules do
not receive kernel command-line parameters by themselves, so `native-init.c`
passes them, including the panel name.

Confirmed on the phone, runs v37 to v41:

- display, touch, on-screen keyboard, clock, battery level and charging color;
- the boot animation (`boot-animation.c`), shown until Home is drawn;
- all 16 apps on Home, which open their window in 0.5 to 0.9 seconds;
- Wi-Fi with a WPA3 login, and internet access: Maps downloads its map;
- return to Android at the time limit or with the power button.

Problems seen on the phone, and what fixed them:

| Seen on the phone | Cause | Change |
| --- | --- | --- |
| A garbled line half way down, and torn pictures while something moves | One display pipe needs 8.8 ms to send a picture, but the panel redraws itself in 8.3 ms and overtakes it. Two pipes need 6.7 ms (measured), as in Android. | `display.c`; `xorg-oneplus12.c` also sends finished copies only |
| Home stays black after leaving an app | Makepad ignored X11's request to redraw what the app had covered | `xlib_app.rs` in `makepad/platform/src/os/linux/x11` |
| Home tiles stay lit | The app that opens stops their fade half way | `src/main.rs` |
| Wi-Fi login times out | wpa_supplicant 2.10 expects the driver's login type in the other byte order | `wpa-oneplus12.c` |
| No Wi-Fi device | This phone's driver reads `wlan/WCNSS_qcom_cfg.ini`, not Qualcomm's usual path. It also asks the modem, which is not started, for the Wi-Fi address. | `wifi-address.c`, `native-hardware.sh`, `tabula-network.conf` |
| Most apps do not open | Home tiles ignored any tap longer than half a second, and each frame took over a second. Slight movement also turned a tap into a scroll. | `src/main.rs`; `button.rs` and `scroll_bar.rs` in `makepad/widgets/core/src` |
| Buttons ignore the finger for a while, and then work again | Seen on 2026-12-31. The screen bends around its sides, where the hand that holds the phone touches it. X11 gives programs without touch support only the first finger, so with one resting there no tap reached the shell: 0 of 30 in a test with touches sent through the touchscreen device | `touch-oneplus12.c` keeps back a finger that lands on the outer 2.7 mm until it moves, which is a swipe, or soon leaves, which is a tap. One that stays is never passed on: 100 of 100 taps then arrived. The owner has tried it since: much better |
| Apps draw line by line | Xorg waited for the panel after every batch of drawing | `xorg-oneplus12.c` sends pictures from its own thread |

The kernel refuses atomic display changes to programs whose name starts with an
X unless they ask for version 2 of that feature; `display.c` does.

### The large storage (2027-01-01)

The root of TabulaOS has 8 GiB inside `super`, and there is no room to enlarge it. Since 2027-01-01 the files of
the user lie on a partition of their own. `userdata`, the last partition on `sda`, was 489 GB for Android. It now
has 16 GiB, and the rest is `tabula_home`, with 472 GB. **That erased Android's data**, with the owner's consent.

- Only the two copies of the partition table on `sda` were written. Blocks have 4096 bytes there, and the table
  has room for 32 partitions. Every other entry stayed the same to the byte. `super`, in use as the root, was not
  touched, and neither were the boot slots, which are on another disk (`sde`).
- The start of the small `userdata` holds only zeros. Android's fstab says `formattable`, so Android should format
  an empty one by itself; otherwise the recovery's factory reset does. **That start of Android is not tried yet.**
  Do not make `userdata` smaller than Android needs, or remove it: it is still the recovery system, and the
  cameras use its system files in `super`.
- `native-storage.sh` runs before the desktop, finds the partition by its name, checks it with `e2fsck -p`, and
  mounts it on `/home`. An ext4 with the label `TABULA_NEW` gets a copy of `/home` first, and is used only if the
  names, sizes, owners, rights and times of all files are right; then its label becomes `TABULA_HOME`. To prepare one:
  `mkfs.ext4 -L TABULA_NEW -m 0.5 -i 65536 /dev/NAME`, and restart.
- If the partition is missing or damaged, the desktop starts with the `/home` of the root, and a message says that
  the files are not attached. `/home/.moved` on the root tells that they belong on the partition.

The change was practised in QEMU with the phone's kernel and partition table on an empty disk of the same size:
the split, the move, two normal starts, one with a damaged partition, and one after its repair. On the phone, moving
3 GB made that start about three seconds longer. The storage is not encrypted, as before.

### Touch input and keyring prompts (userspace update)

Onboard discovery checks the registered service's process before probing other
connections. The native app host limits accessibility waits, centers transient
dialogs above the keyboard, and launches Gallery at 2x rather than 3x to keep
its toolbar actions visible. Other apps keep the session scale.
GNOME Web 46 reports its page fields in logical, window-relative coordinates.
The host converts taps and keyboard bounds to those units, leaves room for
the navigation bar, and ignores a container focus event while the WebKit
entry is still focused. This lets a second tap reopen a dismissed keyboard.

Install `gir1.2-gcr-3` (including `gir1.2-gck-1`) with the native session.
The local `org.gnome.keyring.SystemPrompter` service uses GNOME's GCR dialog
and adds touch keys inside it. The dialog retains its input grab: use **Cancel**
to return to the app, not Home or the external keyboard. Passwords stay in
GCR's masked entries. Remus loads the identity outside the GTK event loop
and offers a retry after cancellation rather than treating a locked keyring
as an empty one. The native client now uses messages, calls, contacts and
social tabs, with connection controls and experimental limitations in Settings.

Faults reported on the phone with v44, and the v45 changes for them:

- Home was blank after leaving Messages while it was still opening. The app
  host had stalled with its window above Home. The shell now hides that window
  itself, and the host shows it only once an app window exists.
- The keyring prompt opened behind the fullscreen shell and held all input, so
  the system looked frozen. The prompt is now attached to the shell window.
- Keyboard letter pop-ups were too large and text was hard to edit. Pop-ups are
  off, keys are larger, and an editing row replaces word suggestions.
- Text in web pages was small. GNOME Web now defaults to 125% zoom and a
  16-pixel minimum font size.

Local testing also found lost typing in lower web page fields. A page selects
its field on press, but the host returned X11 focus to the app on release. When
the keyboard opened between the two, it covered the pressed point and the host
ignored the release. The host now takes focus back from the shell as soon as an
app reports an editable field, and never from another window such as the
keyring prompt.

v45 first ran on the phone on 2026-12-27. The owner reported that Home started
normally, but found four faults. They were reproduced on the phone over SSH by
sending touches through its touchscreen device, and fixed:

- **The browser and keyboard froze after some typing.** Onboard 1.4.1 names each
  touch by the text of a Python object, which changes between press and release.
  It then never sees the release, and ignores Hide. It also took fast typing for
  a window gesture and dropped letters. `os/keyboard/onboard-launcher.py`
  corrects both before it starts Onboard.
- **A field did not reopen the keyboard after Hide or Home.** The touchscreen
  sends no raw button events, so the host never saw taps on a field that already
  had focus. It now also follows raw touches, and ignores those that travel like
  a scroll. It keeps a browser's field across Home, because lookups by point
  miss fields inside a page.
- **The keyring prompt could not be typed in.** Its keys followed one finger at a
  time, so 10 overlapping taps entered one letter. The normal keyboard also
  stayed visible, although the prompt blocks it. Each key now acts when a finger
  lands. The prompt fills the screen, with its keys at the bottom, and puts the
  normal keyboard underneath until it closes.
- **Apps needed a small scroll first.** "Settings & all apps" opened its list
  below the edge of the screen. The list now scrolls into view.

Messages did not open for the owner. The likely cause is that the app host
looked once for the shell window and gave up; it now repeats the search. This
failure was seen on a PC, not on the phone.

With the fixes, the phone received all 160 letters typed by simulated touches,
80 of them overlapping. The owner then tested the phone by hand and confirmed
that typing, the app list, Messages and the keyring prompt all work.

These are userspace-only changes. A phone-sized X11 test is not a physical
touchscreen test. Preserve the persistent boot request and existing keyrings
when updating an installed system.

### Tabula Zephyr and sound

Zephyr, the music player built into the shell, replaced Lollypop on 2026-12-27.
It reads the `Music` folder and plays MP3, FLAC and Ogg Vorbis itself, so music
goes on at Home and behind other apps. On the phone it opened, listed a file and
played it in full into a temporary recording output.

PulseAudio's "Dummy Output" discards sound, so Zephyr ignores it, says that there
is no speaker, and starts when a real output appears. Makepad did not listen for
such changes; `pulse_audio.rs` now does. USB-C and Bluetooth sound are untested.

**The built-in speaker works and starts with the phone.** The owner heard a clean
test tone on 2026-12-27, and it started by itself after a restart that day, 19
seconds in. The owner also said that music sounds good. The parts are in
`os/oneplus12/audio/`.

To install sound, set `TABULA_AUDIO=/path/to/bundle` for `install-native.sh`, or for
`install-userspace.sh` and `build-rootfs.sh`, which run it. Without it they install
everything else and warn. `install-audio.sh` checks the whole bundle before it changes
anything. The bundle holds what cannot be in this repository:

| Folder | Contents |
| --- | --- |
| `modules/` | The audio kernel modules, built for the phone's exact kernel, and `order`, which lists them in loading order |
| `dsp/` | The speaker protection and effect plug-ins from the phone's `/odm/lib/rfsa/adsp` |
| `etc/` | The phone's `acdb/` calibration, `card-defs.xml` and `tfa98xx.cnt` |
| `lib/`, `bin/` | The AudioReach, FastRPC and tinyalsa libraries, `adsprpcd` and `tabula-speaker`, built for ARM64 |

- `native-session.sh` runs `autostart.sh` once Home is up, first for sound and then for
  the modem. It waits until the start of the phone is marked successful, and keeps a note
  on disk while the drivers load. If that crashed the phone, the next start leaves that
  part out and the one after tries again. The log is `/var/log/tabula-audio.log`.
- `start-audio.sh` loads the audio modules, starts the DSP's file service and the
  player, and adds an output called "Speaker" to PulseAudio at 40%.
- `speaker.c` builds the Qualcomm AudioReach playback graph with the phone's
  calibration. It refuses to play without the amplifiers' voltage and current
  feedback, which the speaker protection needs. `call.c` belongs to the same program;
  see [the sound of calls](#the-sound-of-calls).
- `record.c`, in the same program too, gives Vision the sound for its videos. Whoever connects
  to `/run/tabula-audio/microphone` gets what two microphones hear, in packets of 20 ms with
  the time of their first sample. The microphones are on only while somebody is connected. A
  call ends a recording's sound, and none begins during a call. PulseAudio has no microphone on
  this phone. The videos of the test runs on 2026-12-31 had sound from beginning to end, and the
  owner confirmed that evening that it is in step with the picture, and that calls still work.
- `fastrpc-downstream.c` connects the open FastRPC library to the vendor kernel.
- `audio_pkt_dlkm` must load with gprbus `drivers_autoprobe` off and be bound once.
  Unbinding it loses the DSP's replies until the phone restarts.
- Without `hdmi_dlkm`, `machine_dlkm` waits forever and no sound card appears.
- Calibration volume `a4000000` runs backwards: 0 is full and 15 is muted.

**Never use the `TFA` calibration mixer controls, and never read
`/proc/tfa98xx-*/R`.** Even reading that file starts a calibration that writes the
amplifiers' permanent memory.

The volume keys change the volume of the current output by 5% and repeat while
held. `volume-key-monitor.py` runs as the phone user and shows the level in a
notification. It ignores the keys while Power is held. `native-session.sh` lets that
user read the three button devices only; the touchscreen stays private to root.

Not confirmed on the phone yet:

- An app no longer appears at its own size for a moment before it fills the
  screen. `openbox.xml` opens it behind Home, and `native-app-host.py` brings
  forward windows that no app claims.
- The weather on Home. The v41 run was ended after 10 of the 16 apps.

`native-self-test.py` taps through every app and checks the panel and the
network on the phone itself. It runs when a start is armed with
`tabula.selftest=1`, or with a list of apps such as `tabula.selftest=courier,maps`.
The emulator (QEMU with the phone's kernel, a simulated panel and touchscreen)
has no Wi-Fi and does not show faults in the timing of the real panel.

Proprietary firmware, Wi-Fi drivers and calibration files come from the phone's
own partitions and are not in this repository. Installing them and the extra
packages is still a manual step.

### The modem: calls and texts over LTE

**Calls, with sound, and texts work in both directions.** Do not rely on this phone for
emergency calls.

On 2026-12-28 the modem ran under Tabula for about ten minutes without a crash and
accepted the SIM card. It was registered on LTE for less than a minute, then had only
limited service. Android's drivers and services showed two missing parts:

- **The driver of the modem's data path, `ipanetm.ko`.** `ipam.ko`, which Wi-Fi also
  needs, holds the code but only this small module starts it. Without it the modem gets
  no answer about its data path.
- **Service 770.** Many carriers offer calls and texts only over LTE (IMS). The modem
  has the calling system inside, but asks the phone to open the connection and to report
  its address. On Android `ims-dataservice-daemon` does this; here it is `ims-service.py`.

With both, calls and texts are available about 20 seconds after `start-modem start`.
On the evening of 2026-12-28, on the owner's carrier:

- The first call from Tabula rang after 2 seconds and was answered after 6. Tabula ended
  it 6 seconds later, and Courier listed it.
- A text was sent from Courier, and the answer arrived ten seconds later.
- The network also sent messages without words, which ask the phone to contact the
  carrier's device management. More come every few minutes because nothing answers.
  Courier leaves them out.
- After the radio was switched off and on in the way Settings does it, calls were
  available again within 3 seconds.
- The modem ran for 16 minutes without a crash or a kernel fault, and the partitions with
  the phone's identity were unchanged.
- After a restart of the phone the modem started by itself, and calls were available 63
  seconds after the start of the kernel.
- The modem alone was stopped and started, as the kernel does after a crash. Calls were
  available again after 19 seconds.

On 2026-12-29 an incoming call was shown, rang and was answered, and the owner made two
calls.

What to expect:

- About ten seconds after the connection first opens it closes once, while ModemManager
  sets up the modem. It is back about four seconds later.
- The modem looks for service 770 once, when it starts. **After `ims-service.py` is
  restarted, the modem has to be stopped and started too**; turning the radio off and on
  is not enough.
- The modem always answers 63 for the largest size of its data, whatever it is asked. The
  driver sets the real limit on the phone's end of the path, so `ims-service.py` does not
  look at that number.
- ModemManager 1.23 fails at first to delete a text that came over LTE ("Couldn't delete
  1 parts"), because the modem never stored it. The second try works, so Courier asks
  twice. It also compares the sender, the words and the time, so that a text that stays
  listed is not saved again.
- The modem announces an incoming call with a state that libqmi 1.35 does not know (11).
  ModemManager 1.23 ended at such a state, so the call was not shown and Settings said that
  the modem was off. `call-states.c`, a small library loaded into ModemManager, now
  replaces unknown states.
- Without ModemManager there are no calls or texts, so `start-modem manager` starts it
  again whenever it ends. ModemManager looks for the modem only when it starts. So after a
  crash of the modem, `start-modem watch` ends it once `ims-service.py` reports that the
  modem is ready.

The modem starts with the phone, about 20 seconds after sound. If the phone crashes within
a minute of that, the next start leaves the modem out and the one after tries again. A
restart or a shut-down in that minute is no crash. Until 2026-12-29 it counted as one: when
the session ends, xinit hangs up on its processes, and that ended `autostart.sh` before it
had removed its note. A phone that was restarted twice within a minute came up without the
modem. `autostart.sh` now ignores the hang-up and removes the note as soon as the phone's
start program asks it to end.

A start can also end with the modem running and the SIM left out. That was first seen on
2026-12-29, when the modem was started by hand 54 minutes after the phone. The modem had
read the card and found its two applications, but had opened no main session on it.
ModemManager then reports the SIM as missing ("GW primary session index unknown",
`sim-missing`) and never asks again, so the phone has no network. The logs of the helpers
show nothing unusual up to that point, and the cause inside the modem is not known.
Stopping the modem and starting it again cured it. So before it starts ModemManager,
`start-modem.sh` now asks the modem whether the SIM is in use, and writes the answer to
`/var/log/tabula-modem.log`. `sim-status.py` asks for the card status of the modem's SIM
service (QMI service 11, message 0x2F). If a card with applications is there and has no
main session after ten seconds, the modem is stopped and started once more, and only
once. No card, a card that cannot be read, and a question without an answer are no
reasons for that. In a good start the session is there within a second after the modem's
services appear; in its first moment the modem can still report no card at all. On the
phone the check ran in good starts first, on 2026-12-30: a start of the modem by hand, and
starts of the whole phone. Each time the log said "SIM: in use (ready)" five seconds after
"starting the modem", and the phone was back on the network as before. Until then the stop
and the second start had run against a simulated modem only.

**The fault came back at a start of the phone on 2026-12-31, and the check put it right by
itself.** Fifteen seconds after "starting the modem" the log said "SIM: there, but the modem
has not taken it into use" and "the modem starts once more, because it left the SIM out".
The modem was stopped ("the phone's identity partitions are unchanged") and started again
eight seconds later, and five seconds after that the log said "SIM: in use (ready)". The
phone registered at home on LTE, and calls and texts over LTE were available 101 seconds
after its start. So the fault was no single event: it has been seen twice now, on
2026-12-29 and on 2026-12-31.

The logs are `/var/log/tabula-modem.log`, `tabula-ims.log`, `tabula-modem-watch.log` and
`tabula-modem-manager.log`, which lists the states of each call without its number. To keep
the modem off, move `/usr/local/lib/tabula-modem/bin/start-modem` away.

| File | Purpose |
| --- | --- |
| `start-modem.sh` | `start-modem start` or `stop`. Protects the storage, loads the driver, then starts the helpers, the modem and ModemManager, and keeps ModemManager running. Starts the modem once more if it left the SIM out. Switches off a modem that crashes three times in ten minutes |
| `sim-status.py` | Tells `start-modem.sh` whether the modem has taken the SIM into use. It asks one question and prints states only, never the numbers of a card or of a subscriber |
| `ims-service.py` | Opens the calling connection for the modem, and logs whether calls and texts are available. It gives the modem no internet connection and never logs addresses. It also asks for the ringing tone, and runs `mobile_data.py` |
| `qmi.py` | The modem's messages (QMI), for both of these |
| `mobile_data.py`, `data-path.c` | The internet over the SIM card, see below |
| `build-helpers.sh` | Builds `rmtfs` and `tqftpserv`, which hand the modem its storage and files. Ubuntu 24.04's versions are too old: the modem crashed about ten times in a row. Also builds `call-states.so` and `data-path` |
| `call-states.c` | Keeps an incoming call from ending ModemManager |
| `85-tabula-modem.rules` | Keeps NetworkManager and ModemManager away from the data path |
| `install-modem.sh` | Installs all of it from a bundle (`TABULA_MODEM=/path/to/bundle` for `install-native.sh`) with `bin/rmtfs`, `bin/tqftpserv`, `bin/data-path`, `lib/call-states.so` and `modules/ipanetm.ko`, which must match the phone's exact kernel |

Rules that protect the phone:

- **Never let anything write `modemst1`, `modemst2`, `fsg`, `fsc`, `oplusstanvbk_*` or
  `oplusdycnvbk`.** They hold the phone's identity (IMEI) and calibration, and Android
  uses them too. `start-modem.sh` makes them read-only, runs `rmtfs` with `-r`, and
  compares them when the modem stops.
- **Never take `rmnet_ipa0` down and up again.** The driver enables its receive queue
  twice and the kernel stops.
- **Never use the first version of the driver's data format commands** (`0x89FD` with
  `0x0006` or `0x0007`). With this phone's device tree they leave the size of the receive
  buffers at zero. `ims-service.py` uses the second version (`0x89FE`), as Android does.
- The driver also stops the kernel when the modem answers its first message wrongly.
  Try a new version by hand before it starts with the phone.

### Mobile data

**No data has gone over it on the phone yet.** It was tested on a PC with a simulated modem and the
real NetworkManager. On the phone it has been switched on, and waits while Wi-Fi is connected. The first use on the phone needs the owner's yes, because it can cost money.

Settings has the buttons "On" and "Off" under MOBILE DATA. It is off until somebody
switches it on, and it remembers that after a restart. Even then it opens only while
nothing else, such as Wi-Fi, leads to the internet, and never while roaming.

- `mobile_data.py` runs inside `ims-service.py`, because only one program can own the data
  path to the modem. It asks the modem for the carrier's internet connection, with IPv4 and
  IPv6 if the carrier has both.
- `data-path` moves the packets between the modem and `mobile0`, a tunnel. Android has a
  kernel module for this (`rmnet`), and the kernel of TabulaOS does not.
- NetworkManager treats `mobile0` like any other network, so GNOME's apps know that they
  are online. `tabula-network.conf` allows that.
- **A mobile network can give the phone an address that everybody can reach**, and the
  phone has no firewall. So `data-path` lets in only answers: no new TCP connections, and
  UDP only to the ports that Linux hands out when a program asks something.
- The modem usually knows the right network of the carrier. If "On" ends with an error,
  enter the carrier's APN in the field below the buttons.
- For some seconds after its start the modem refuses to say whether it is registered (error 74).
  Until 2026-12-31 the program did not ask again after that, so the Settings slate said "No
  service" beside "LTE", which ModemManager reports, until the next restart. Now it asks again
  every ten seconds, and the phone showed the right state 68 seconds after its start.
- "Radio off" ends mobile data, and calls and texts too. GNOME Settings has a switch for
  mobile data as well, but that one does not work here.
- `/var/log/tabula-ims.log` tells what happens, without addresses. The switch is kept in
  `/var/lib/tabula-modem/mobile-data.json`.

If the carrier offers only IPv6, programs that know only IPv4 stay offline.

### Emergency calls

**Nobody has tried an emergency call with Tabula, so do not rely on it.** Such a test can be
arranged: many emergency centres accept a test call after asking them on their normal
number, as [911.gov](https://911.gov/calling-911/frequently-asked-questions) says for the
United States. Never dial an emergency number to try something out.

What was built after Android's own programs and tested with a simulated modem:

- Courier tries an emergency number even without a SIM card or a network, and switches the
  radio on first if it is off. ModemManager decides which numbers it allows then: 112 and
  911, and without a SIM card also 000, 08, 110, 118, 119 and 999.
- For an emergency the modem can ask for a connection of its own. `ims-service.py` opens it
  with the modem's emergency profile, or makes one. The profile tells the carrier that the
  call is an emergency.
- While the radio was off, ModemManager does not report how such a call goes. Courier then
  shows "Calling…" until HANG UP is pressed.

### The sound of calls

**Both sides hear each other.** On 2026-12-29 the owner confirmed that calls, SPEAKER,
MUTE and the volume keys work.

The modem and the audio processor pass the voices to each other. `os/oneplus12/audio/call.c`
builds the two chains between them and the phone: from the modem to the earpiece or the
loudspeakers, and from two microphones to the modem. It is part of `tabula-speaker`, which
also plays music, because only one program at a time can use the audio library (AGM).

- Courier's service connects to the socket `/run/tabula-audio/call` and sends `earpiece` or
  `speaker`, with ` muted` after it to silence the microphones. The sound lasts as long as
  the connection, so the microphones do not stay on if the service ends. While an incoming
  call rings they are off.
- Every call starts at the earpiece. The volume keys send `louder` or `quieter` over a
  connection of their own. Music waits until the call has ended.
- In a call the loudspeakers have the same protection as for music. If they cannot start,
  Courier says so and goes back to the earpiece.
- If a call gets no sound at all, Courier says that too, and tries five times.
- While the other phone rings, most networks send a ringing tone, but some leave it to the
  phone. The modem reports this, and `ims-service.py` then sends `ringing`. The tone is
  North America's (440 and 480 Hz, on for 2 of every 6 seconds). It has not been heard on
  the phone yet, so its loudness may need a change (`RING_LEVEL` in `call.c`).
- `/run/tabula-speaker.log` tells when the sound goes on and off. The kernel logs "SWR CMD
  Ignored" whenever the microphones start; they work all the same.
- To try the sound without a call, connect to the socket as the phone's user and send
  `earpiece muted`. The answer must be `ok`.
- `call.c` uses the modem's first voice line, `0x11c05000`. Other lines, such as a second
  SIM card's, have other numbers.

Not there yet, or not tried:

- Headphones and Bluetooth in a call, and callers who hide their number.

### Drawing with the processor

Until 2027-01-01 no driver for the graphics chip ran on Tabula, and without it Mesa still paints with the processor (llvmpipe). A
whole screen has 4.6 million pixels, and until 2026-12-31 all of them were painted and copied for
every change, even when only a button lit up. That made the buttons of every app slow to respond.
Slow processor speeds were not the cause: all cores run at full speed all the time.

- **Only what has changed is painted** (`makepad/platform/src/os/linux/repaint.rs`). A window
  remembers what its last picture was painted from. If its buffer still holds that picture
  (`EGL_EXT_buffer_age`), the next one paints only the parts where something else is drawn now.
  In every case of doubt the window is painted whole, as it always is with `MAKEPAD_PAINT_WHOLE=1`.
- **Pictures reach the X server through shared memory** (`os/oneplus12/shm-oneplus12.c`). Mesa,
  cairo and GStreamer use System V shared memory for that, which Android's kernel does not have,
  so every picture of 18 MB went through a socket: 10.4 ms each. The library, which
  `native-session.sh` loads into the programs of the desktop, gives them memory in a file without
  a name, and gives the X server the file: 2.2 ms. Where the kernel has such memory of its own,
  the library leaves the work to it.
- **The shaders do less for each pixel.** Values that are the same for a whole rectangle are not
  worked out anew for each of its pixels (`flat` in `shader_glsl.rs`), invisible backgrounds are
  gone, and the large clock is kept as a picture.
- **The camera's preview is not painted by the shell at all.** To enlarge thirty pictures a second
  took the shell 2.8 of the eight cores, about 3.5 with all the rest. After two minutes the
  processor had 92 to 96 degrees Celsius, and the sensor nearest to the skin 51. So Vision's
  service opens a window within the shell's, over the empty place on the page, and GStreamer
  enlarges the pictures and copies them there (`Finder` in `scripts/vision-service.py`). That
  takes 0.8 of a core with everything that the camera needs, at the same thirty pictures: 56 to 68
  degrees after two minutes, and 38 at the skin. The window asks for no touches, so the shell gets
  them. It goes the moment the page does. Without X11 the shell paints the preview as before.

Measured on the phone on 2026-12-31 with simulated touches: a button of the camera page begins to
change 1 to 3 ms after the finger comes down, and the page has its new look 6 to 17 ms after the
finger lifts. Before, the pictures of the preview kept it waiting.

A video that is played in Vision still goes through the shell's painting.

### The graphics chip, Bluetooth, sensors, NFC and USB drives (2027-01-01)

`os/oneplus12/install-devices.sh ROOT BUNDLE` installs the first four; `install-native.sh` calls it if
`TABULA_DEVICES` names the bundle. The bundle holds what may not be passed on: modules of the phone's exact
kernel, signed with its key, firmware, and the settings of the sensors. The script's first lines list them.

**Graphics chip.** `msm_kgsl.ko` is Android's driver for the Adreno 750. Mesa's Turnip (Vulkan) speaks to it, and
Zink makes OpenGL of that. `graphics/build-mesa.sh` builds Mesa 26.3.3 with `mesa-kgsl.patch`:

- Xorg here has no DRI3, so every picture went through the server's socket, about 50 a second. Turnip now takes
  memory of the program (`VK_EXT_external_memory_host`), and pictures reach the server as shared memory.
- The registers of the render backend (0x8800 to 0x8eff) that Turnip sets once are left alone. Writing to them gave
  "AHB bus error" in the kernel's log, one register after the other.
- Build for a Cortex-A78. The cores know SVE2, but this kernel does not allow it: "Illegal instruction".

Only the shell draws with the chip (`src/graphics.rs`); what it starts, such as the pages of Beacon, uses the
processor as before. `start-graphics.sh` leaves a note before it loads the driver and takes it away once Home has
run for 20 seconds. If it finds one, the last start crashed, and this one draws with the processor.
For the same movement the shell needed 180 ms of the processor's time instead of 5,940, and showed 35 to 39
pictures for 41 steps of a finger instead of 21.

**Bluetooth** is part of the Wi-Fi chip. `bluetooth-chip.py` powers it over `/dev/btpower`, gives it its firmware
from the partition `bluetooth_a` or `_b`, and passes packets between its serial port and Linux, because the
chip sleeps and wakes by bytes of its own. Its address is made from the Wi-Fi's. Settings remembers the switch in
`bluetooth-on`. Music needs PulseAudio's `pulseaudio-module-bluetooth`. Calls are not carried to a headset.
Never use btpower's ioctl `0xbfc1`: it stops the kernel on purpose.

**Sensors** belong to the audio processor (ADSP). `start-sensors.sh` copies the factory's measurements once from the
partition `persist`, which is only ever mounted with `ro,noload`, and starts Qualcomm's `adsprpcd sensorspd`, which
reads files for the ADSP. This must happen right after the ADSP's start: eleven minutes later it found no sensor. So the
script loads `frpc-adsprpc.ko` itself, which the sound would only load later, and `start-audio.sh` no longer takes the
sensors' `adsprpcd` for its own.
`sensor-service.py` asks for values over QRTR while somebody needs them: Courier in a call, Compass, and the
automatic brightness, which uses the light sensor at the back, as the one under the screen also sees the screen.

**NFC.** `nfc-service.py` speaks NCI to the NXP chip over `/dev/nq-nci` and reads tags of type 2 and 4. It writes
nothing to the chip's settings, and leaves its secure element alone.

**USB drives.** The ADSP decides about the USB socket; `otg_switch` lets it feed a device.
`drives/87-tabula-drives.rules` calls `usb-drive.sh`, which only accepts what hangs on USB: the phone's own storage
is `/dev/sd*` as well. NTFS needs `ntfs-3g`. Citadel's button runs its `eject` through `pkexec`.

On the phone, after a normal start: the chip drew Home; light, heading and the automatic brightness worked; Bluetooth and NFC
could be switched on and off; and images of FAT, exFAT, NTFS and ext4 drives were opened and written by the same script.
Citadel's pages of a PDF came after 0.1 seconds and those of a small Word file after 0.9. Not tried: a real drive, a tag,
a paired device, and a call held to the ear.

### Positions indoors (2027-01-01)

Compass asks the modem's location service (QMI service 16) over QRTR. Android also gives that service a file with
predicted orbits, and Tabula did not: message 0x37 (validity of the orbits) answered with 0 hours from 1980.
Message 0x35, the older way to give them, is refused with error 94 (not supported). Message 0xA7 takes
`xtra3Mgrbeji.bin` from `path1.xtracloud.net` in parts of 1,024 bytes, and 0x37 then answers with 168 hours. They are gone after a
restart of the phone, so Compass asks each time it opens and gives them again. On the phone that worked by itself. The satellites come in the list with tag 0x11
of event 0x25, 29 bytes each.

Indoors the receiver heard one to four satellites at 18 to 33 dB-Hz with the orbits, and found no position in four
minutes. So Compass can also ask beaconDB by the Wi-Fi networks nearby, if the user agrees, and passes the answer to the
receiver with message 0x39.

### Text with thousands of different characters

Makepad keeps the pictures of characters in one store, which holds about 5,300 of them at
the phone's scale. An email with more than that made it empty the store and start again
without end, and Home no longer reacted. Local changes in `makepad/draw/src` prevent that:

- `text/fonts.rs` and `text/font_atlas.rs`: a store that was just emptied is not emptied
  again. What does not fit is left out.
- `shader/draw_text.rs`: light letters have no faint box around them.

`draw_plain_letters()` in `src/main.rs` also switches off a second, finer kind of pictures
(MSDF). Makepad computed them, and they took most of the room, but they were never shown.
Courier draws only the part of a long email or text that is on the screen (`pieces()` in
`src/list.rs`).

### The cameras

**The front camera and the main camera on the back gave photos and videos on 2026-12-30, in a
trial by hand. The parts that give them to the Vision app are on the phone since that day. The
first opening of the camera in Vision restarted the phone, and so did the second: a helper of
udev had opened a camera device while its driver was loading. That is repaired, and since
2026-12-31 the owner uses both cameras in Vision: "camera works". It was slow, and its videos had
no sound. What was done about both has been measured on the phone, and waits for the owner's word.**

No open driver knows this phone's camera sensors and its image processor. Android's driver and
Android's camera service do, so Tabula uses both as the phone's own Android has them, read from
slot B and never written. The parts are in `os/oneplus12/camera/`.

- **The drivers** are loaded into Tabula's kernel, which is the kernel that Android runs:
  `ipclite`, `synx-driver`, `smmu_proxy_dlkm` and `camera`. The 57 other modules that `camera.ko`
  needs were loaded already when the cameras were tried. If one is missing, `camera-steps` names
  it and loads nothing.
- **The camera service** (`vendor.qti.camera.provider-service_64`) runs in a sealed corner of
  Tabula, a container that `tabula-android` makes. Android's two service managers and its
  graphics buffer service run there too, and so does `tabula-camera`, a program of our own. It
  asks the service for pictures over the service's stable interface (camera provider and device,
  version 2) and writes them into a pipe.
- **Vision's service** (`scripts/vision-service.py`) runs as the phone's user and can do none of
  this. It asks `camera-service.py`, which the session starts as root, over the socket
  `/run/tabula-camera/socket`, and gets the reading end of the pipe: frames of 1280x720 (NV12)
  and a note of how far the picture must be turned. Closing the connection switches the camera
  off. One camera is on at a time.

Until Vision asks for a camera, nothing is loaded and nothing runs but the service that listens.
At the first request after a start of the phone, `camera-steps` does this:

1. `check` attaches Android's partitions read-only and compares 25 files, the drivers and
   programs that all of this relies on, with the checksums of the ones that the cameras were
   tried with (`android-files.sha256`). With another Android the cameras stay off.
2. It runs `seal` in the corner, which tries from inside what the corner must refuse. If one
   thing is not refused, the cameras stay off.
3. `drivers` makes sure that udev would not open the new devices, waits until sound and the
   modem have finished starting, loads the four drivers and waits for the stabilizer check to
   end (see the rules below). They stay loaded until the phone restarts.

At a request, `corner` makes sure that the cameras' devices are still root's alone and starts the
corner. `tabula-camera serve` runs in it and takes one request for a camera after the other.
Vision lets go of a camera by closing its end of the pipe: `tabula-camera` then closes the camera.

Android's camera service needs some seconds to start, so **the corner stays for five minutes after
its last camera**. No camera is on meanwhile. The other camera, or the same one again, then shows
its first picture after a quarter to a third of a second. Before that use, `look` sees again
that the devices are root's alone and that the kernel has reported no fault. When Vision opens, it
asks for the corner ahead (`{"do": "prepare"}`), which starts only if the drivers are loaded
already. After the five minutes the corner ends, and `release` detaches the partitions again.

When a call begins or the phone is switched off, `corner` is asked to end
(TERM). It asks `tabula-camera` to close the camera, and ends the corner itself only if that is
still there ten seconds later. Such a request can come twice at almost the same moment: when the
phone is switched off, its start program asks every program, and the service asks its step. The
shell (dash) then gives the command that is just ending, in what it does about the first
request, the exit status from before that request. A test that held looked failed that way, and
the step never asked anything of its corner: about once in ten thousand times on a PC, with two
requests one right after the other. So what `corner` does about a request decides nothing by an
exit status (`case` in place of `[ ... ] ||`), and `test-camera-steps.py` sends the second
request at a chosen moment: before each command of what the step does about the first.

**What the corner has.** Android's programs run in it as root, with these limits:

- A file tree of its own: Android's `system`, `system_ext`, `vendor` and `odm`, its linker and
  C library, and our programs, all read-only, and a folder in memory as `/data`. None of Tabula's
  files are in it. What its programs leave in `/data` stays until the phone restarts, and they
  are root there. So outside the corner that folder is root's alone, and neither the launcher nor
  the service follows a link in it.
- Processes of its own, and a network of its own with nothing in it, not even the connection of
  a computer to itself. Nothing leaves the phone from there, and it cannot reach programs of
  Tabula that listen on a socket without a file, as the X server does.
- A `/dev` of its own with the camera drivers' devices, the memory for pictures, binder devices
  of its own, Android's shared memory, and `null`, `zero`, `full`, `random`, `urandom` and `tty`.
  No storage, no sound, no input and no kernel log.
- `/sys` and `/proc/sys` are read-only. Of the rest of `/proc` it has its own processes and 26
  entries of the kernel itself, such as `meminfo` (`proc-kept.h`). Everything else there is
  covered, a folder by an empty one and a file by the null device. That is where the phone
  maker's drivers put their own files: for the charger, the SIM cards, the loudspeakers'
  amplifiers and the cameras' stabilizers among others. A driver can add such files whenever it
  loads, so the launcher looks again ten times a second while the corner runs.
- No sockets to the modem, the sound processor and the sensors. The kernel does not keep that
  kind of socket (QRTR) to a network, so a system call filter refuses it, and with it the queues
  of requests (io_uring) through which a socket can be opened without the call for one. No device
  of the compute processor, and none of the secure world. The filter also refuses the call that
  reads the kernel's log, which this kernel allows every program.
- Few privileges: no driver loading, no mounting, no device nodes, no clock, no network settings,
  no restart, and no opening of a file by its number, which would reach files outside the tree.

**What Android's camera service needs there.** Each of these kept it from working:

- Android's programs open their shared memory under a second name: `/dev/ashmem` followed by the
  id of this start of the kernel. Without that node no camera opens ("Unable to stat ashmem
  device"). The launcher makes it.
- `persist.vendor.camera.enablePeripheralService=0`. Otherwise the service asks a helper of the
  secure world whether a camera is locked there, every 300 ms and for ever, and never appears.
- `persist.vendor.camera.disableCVPDriver=1`. Otherwise a step of the preview for motion analysis
  opens `/dev/cvp`, whose driver Tabula does not load, and every frame comes back as an error.
- `persist.vendor.camera.enableNCSService=0`. Otherwise the service tries for 36 seconds at each
  start to reach the phone's motion sensors over QRTR.
- The service asks a helper on the sensor processor for its list of cameras. The corner keeps that
  processor away, and the helper's library waited two seconds before it said that there is no such
  helper. `preload.c` says so at once.
- The phone maker's configuration says how faces are found in the preview. For every camera but
  the front one that is a kind that runs on the compute processor, which Tabula leaves off: the
  service ended itself at the first frame of a back camera ("BITML init failed, fatal!"). So the
  corner gets its own version of `/odm/etc/camera/CameraHWConfiguration.config`, in which every
  camera has the plain kind. `tabula-android run --instead FOLDER` lays it over Android's file in
  the corner only.
- The objects that the service calls back must carry the mark of Android's vendor half
  (`-DBINDER_STABILITY_SUPPORT` and `include/android/binder_stability.h`). Without it every call
  back is refused.
- The service takes a request only at the pace of its frames, and lets the caller wait until then.
  `tabula-camera` sends the requests from a thread of their own. When one thread did both, finished
  pictures waited behind the next request, two then came at once, and one of them was lost.
- The service ends itself when its caller has gone ("abort the provider"). So `tabula-camera` stays
  as long as the corner does.
- Android's camera libraries name three of the phone maker's entries in `/proc`. `cam_kern_fb`
  is the camera driver's: they report faults there, to a program that Tabula does not run. In the
  corner it is the null device, which takes what is written and gives nothing back, as the real
  one does. `boost_pool` and `oplus_scheduler`, where they would ask for memory and processor
  time ahead of other programs, do not exist: no driver of this phone's Android makes them.

The three settings are Android's own. `properties` holds them, and `preload.c`, which is loaded
into every program of the corner, gives them out after those of Android's `build.prop` files.

| File | Purpose |
| --- | --- |
| `tabula-android.c` | The launcher. `mount` attaches the partitions of slot B, `drivers` and `firmware` load driver modules from there and let the kernel find firmware files, `run` runs a program in the corner, and `release` detaches everything |
| `preload.c` | Stands in for what a running Android offers its programs: the properties, SELinux, the log and the answer about the helper above |
| `proc-kept.h` | The entries of `/proc` that the corner keeps |
| `seal.c` | Tries from inside what the corner must refuse, and says "seal: holds" only if everything was refused. None of its attempts could change anything if one were allowed |
| `tabula-camera.cpp` | Our camera program. `list` says the cameras, `frames` takes some and says what they hold, `stream` writes frames until its reader leaves or it is asked to stop, and `serve` stays for one camera after the other. It never uses the flash |
| `corner-start.sh` | Runs in the corner: starts Android's services, then our program |
| `properties` | The three settings above |
| `android-files.sha256` | The checksums of the 25 files of Android |
| `camera-steps.sh` | The steps `check`, `drivers`, `corner`, `look` and `release` |
| `86-tabula-camera.rules` | A udev rule that keeps the cameras' devices root's alone from the moment they appear |
| `60-persistent-v4l.rules` | Holds no rule. In `/etc/udev/rules.d` it takes the place of udev's own file of that name, whose helper opens every new video device |
| `camera-service.py` | The service for Vision. It runs the steps, hands over the pipe, switches the camera off, and ends the corner when nobody has used it for five minutes |
| `build-camera.sh` | Builds the bundle on a PC with Android's NDK. Its head says what else it needs |
| `install-camera.sh` | Installs all of it from the bundle (`TABULA_CAMERA=/path/to/bundle` for `install-native.sh`). It loads no driver and starts nothing |

The bundle holds the launcher, our three programs for the corner, and `ld.config.txt`, the list
of where Android's programs find their libraries. The phone's Android writes that list for itself
(`linkerconfig`), so it is not in this repository. The service's log is
`/var/log/tabula-camera.log`. The logs of the corner are in `/run/tabula-camera/log`, in memory.
To keep the cameras off, move `/usr/local/lib/tabula-camera/bin/camera-service` away.

Rules that protect the phone:

- **Nothing may open a camera device while `camera.ko` loads.** The driver puts the device of
  its image processor into `/dev` a few milliseconds before the driver behind it is ready, and
  an opening in that gap stops the kernel: `cam_icp_subdev_open` calls through an empty
  pointer. On Android only the camera service opens these devices. On Tabula udev did: its
  rules file `60-persistent-v4l.rules` runs a helper, `v4l_id`, on every new video device, and
  the helper opens the device to ask what it can do. Tabula's file of the same name in
  `/etc/udev/rules.d` holds no rule and stands in the place of udev's, so the helper is not
  run. What goes with it are the links under `/dev/v4l` and the `ID_V4L_*` notes on video
  devices, which nothing on Tabula uses. `camera-steps drivers` looks first, through udev's
  folders in udev's order, whether a rules file that udev reads still runs the helper. If one
  does, it names the file and loads nothing, and Vision says that the camera did not start.
  Whoever loads the drivers by hand (`tabula-android drivers`) has to look too.
- **Never interrupt the stabilizer check, and never restart the phone while it runs.** When
  `camera.ko` loads, it compares the firmware of the tele camera's stabilizer with its own copy,
  as it does at every start of Android, and writes it again only if the two differ. On
  2026-12-30 both had the same version, also the focus motor's, and nothing was written.
  `camera-steps drivers` waits up to forty seconds for the end of the check and uses no camera
  before. If the check has not ended by then, Vision says so, and that the phone must not be
  restarted or switched off meanwhile. The next try looks again.
- **Never write to slot B, and do not update the Android there.** The launcher attaches it
  through read-only windows. After an update the checksums no longer fit.
- **Do not open the secure world, the compute processor or QRTR to the corner** to make
  something work. The settings above are there so that the camera service does without them.
- A driver that fails can restart the phone. While the drivers load, and for twenty seconds
  after, a note lies on disk. If it is still there at the next first request, that one is left
  out, and the one after it loads them again. Switching the phone off or restarting it in that
  time is no crash: the note goes the moment the phone asks its programs to end. After a fault of
  the kernel the cameras stay off until the phone restarts.
- Sound and the modem keep such notes too while they start with the phone. The cameras wait
  until neither is starting, so that a crash is put down to the part that caused it.
- The devices that the drivers add belong to root alone. The phone's user is in the group
  `video`, and GStreamer opens every `/dev/video*` that it may open. A udev rule keeps them
  root's from the moment they appear. `camera-steps` makes sure of it after every driver and
  before every use of a camera, and uses no camera if one stays open to others.
- **`camera.ko` puts two files into `/proc` that every program may write:** `OIS/OISControl` and
  `OIS/OISControl_tele`. What is written there goes into the memory of a stabilizer. Android
  keeps its programs from such files with SELinux, which Tabula does not have. `camera-steps
  drivers` makes them, and `cam_kern_fb`, root's alone, and uses no camera if that fails.
- **No camera during a call.** While a camera is on, the service looks for a call every two
  seconds, and switches the camera off when one begins. What a camera does to a call has not
  been tried.
- `tabula-camera` keeps the flash off and sends no request that could light it.

The cameras, as Android's camera service lists them. Vision offers the two that were tried:

| Name | Faces | Turned | Sensor | Lens | |
| --- | --- | --- | --- | --- | --- |
| `device@1.1/vendor_qti/0` | back | 90 | 4096x3072 | 6.06 mm | Several sensors, focus motor, flash |
| `device@1.1/vendor_qti/1` | front | 270 | 3280x2464 | 3.23 mm | Fixed focus, no flash. "Front camera" |
| `device@1.1/vendor_qti/2` | back | 90 | 4096x3072 | 6.06 mm | Focus motor, flash. "Back camera" |
| `device@1.1/vendor_qti/3` | back | 90 | 4000x3000 | 2.62 mm | Focus motor, flash |
| `device@1.1/vendor_qti/4` | back | 90 | 4640x3488 | 13.30 mm | Focus motor, flash |
| `device@1.1/vendor_qti/5` | back | 90 | 4096x3072 | 6.06 mm | Several sensors, focus motor, flash |

What ran on the phone on 2026-12-30, each step started by hand:

- The four drivers loaded within a second, with no fault of the kernel.
- Thirty frames came from each of the two cameras: 16 a second from the front camera in the
  light of a room, and 30 a second from the main camera on the back.
- A second copy of Vision's service read the pipe as its camera, and took one photo and one
  video of four seconds without sound from each camera. The owner said that the four files are
  good, and that Vision's Photos and Videos show them properly on the phone.

**The fault of 2026-12-30.** The camera for Vision was installed that afternoon.
`camera-service.py` and `camera-steps.sh` had passed their tests on a PC
(`scripts/test-camera-service.py`, `test-camera-steps.py`, `test-install-camera.py`,
`test-build-camera.py`) and in an emulated phone: QEMU with the phone's kernel and a copy of
Android's partitions, in which a stand-in plays Android's camera service. On the phone they had
not run, and the emulated phone has no udev. The owner's first opening of the camera page
restarted the phone, and so did the second.

- Both times the kernel had gone down: the boot log had no line of a session that ended, and
  the power chip's lines in the kernel's log said "WARM_RESET", where an ordinary restart says
  "HARD_RESET". The phone restarts about seven seconds after its kernel stops, so the time of
  such a restart says little about the moment of the fault.
- The same sequence was then run under supervision, with the kernel told to write a fault down
  and go on (`panic_on_oops` at 0) and a program that copied the kernel's log to a PC line by
  line. Its first run named the fault: "Unable to handle kernel paging request at virtual
  address fffffffffffffffc", "Internal error: Oops", `Comm: v4l_id`, `pc :
  cam_icp_subdev_open+0x120/0x1dc [camera]`, 81 ms after the camera driver's first line. So
  the kernel stopped while the driver loaded, before any camera was opened.
- In the driver's source (`drivers/cam_icp/cam_icp_subdev.c`), `cam_icp_component_bind` makes
  the device with `cam_subdev_probe()`, and only afterwards does `cam_node_init()` fill in what
  the device's open function calls through.
- In the trial by hand the same helper had opened the same device a moment later, when it was
  ready. That was luck, and the line "FW download failed" in that day's log was its trace.
- With udev's rules file switched off, the back camera came on twice through the installed
  service that evening: the first frame 11.2 seconds after the request when the drivers had to
  be loaded first, and 5.7 seconds with the drivers loaded.

What follows from it is the first of the rules above, and a rule for the work itself: a change
to the camera's steps or to the corner gets a supervised run on the phone before it is left for
use there.

What ran on the phone on 2026-12-31, with the repair installed and after a restart: 141 seconds
after the phone's start a test program asked the camera service, which the session had
started, for the back camera, as Vision's service does.

- `check` found the 25 files of Android to be the tried ones, and the seal held in the corner
  as it is now. (In the trial the corner still shared the phone's network, had one privilege
  more, the one to open a file by its number, saw all of `/proc`, could read the kernel's log,
  and could have asked for a queue of requests. `seal` tries all five. The launcher also made
  the folders of the corner's `/data` from outside then, where a link that a program of the
  corner had left would have led it into Tabula's files. It makes them from inside now.)
- The four drivers loaded with no fault of the kernel and no line of udev's helper, where the
  run that named the fault had 23 of those. The stabilizer check ended with both versions the
  same. No device was found open to other programs, so the udev rule works, and the
  stabilizers' control files in `/proc` were root's alone afterwards.
- Thirty frames of 1280x720 came through the pipe, the first one 11.3 seconds after the
  request. Nothing was kept of them. When the program left, the service switched the camera off
  and the corner ended by itself. The note on disk was gone within a minute after the load.
- An hour later the same program asked for the front camera, with the drivers still loaded:
  thirty frames again, the first one 5.5 seconds after the request, and no fault of the kernel.

**Quicker, on 2026-12-31.** That morning the owner used the camera page and found it slow to load
and slow to switch, and its videos silent. Each change since then had a supervised run on the phone
before it was left for use there, with Vision's service and on Vision's page, and none of them had
a fault of the kernel. The test's photos and videos were deleted unseen.

| From the request to the first picture | Before | Now |
| --- | --- | --- |
| First camera after a start of the phone | 11.8 s | 5.5 and 6.6 s |
| The other camera, or the page again within five minutes | 7.6 s | 0.23 to 0.34 s |

- The preview shows an even thirty pictures a second, where it was 18 to 23.
- In the last run's videos all pictures lie 27 to 40 ms apart, with sound from beginning to end.
- A picture is 39 to 58 ms old when `tabula-camera` hands it on. The recording moves its sound by
  50 ms so that lips and words agree, and the owner finds that they do.
- The corner ended by itself five minutes after the last camera.

What has not run on the phone:

- A request in the first two minutes after a start, when `drivers` waits for sound and the
  modem. The word about a stabilizer check that has not ended. The note at an ordinary restart
  while the drivers load. The camera going off when a call begins. These passed their tests on
  a PC with stand-ins.
- The four other cameras, a photo in the sensor's full size (a photo is a frame of the stream),
  and what a camera that is on does to a call.

Not there: focus by touch, zoom, the flash and a choice of exposure.

Lines that look like faults and are none:

- When the drivers load: values that the drivers look for in the device tree and do without
  (`get ... failed rc:-22, default 0`).
- At each start of the camera service: `No free index available`, and `vendor_id: 0x38 expected
  vendor_id 0x34` of a sensor that is found all the same. The service also prints most of what
  it says as errors (`E CamX : [ERROR]`) when all is well.
- When the front camera stops: `Failed in Driver cmd: 1` of its sensor.
- At the end of the corner: `Cannot Send, Core 5 is Inactive`, `Failed to send SSR update to
  core 5`, and "release invoked associated userspace process has died".

Lines that are a warning:

- When the drivers load: `Invalid ioctl cmd`, `Wrong ioctl`, `Invalid command`, or "FW download
  failed" of the image processor. A program is opening the new devices, as udev's helper did.
  With Tabula's rules file in place there are none.

## Device safety

The documented bootloader unlock command is `fastboot flashing unlock`.
Unlocking erases user data. Do not run unlock, partition writes, or image
flashing as part of development setup without a verified backup, a known-good
recovery path, and explicit user confirmation. Initial bring-up should use
build and boot validation steps that do not write to the device.


### Mobile OS on-screen keyboard

Since 2026-12-31 the keyboard is Tabula's own (`src/keyboard/`). Before that it was
[Onboard](https://launchpad.net/onboard), which the sections below still name where they
tell what was tested then. A phone that still has Onboard can lose it.

Its first version read a drawn word only when the finger set off at once. A finger that
rested on the first letter for a quarter of a second and then went slowly got the long
press's other characters instead: "hello there we going home" became "-5 we &-" on the phone.
Now a finger on its way does not count as resting, a word begins after 30 units (of a key's
48) instead of 42, and a finger that leaves the other characters draws after all. The same
slow strokes, sent through the touchscreen's device, then gave all five words.

The shell starts itself a second time, as `mobile-os-shell --keyboard FOLDER`, so that
typing goes on while the shell draws, and a fault in one does not end the other. They talk in
lines of JSON over the standard input and output. The shell tells the kind of the field,
whether it is empty and whether words may be learned from it, and where the keyboard has to
be; the keyboard tells how high it wants to be. It draws with the processor, only what has
changed, into an undecorated X11 window named `Tabula Keyboard` that no window manager
touches. It lies over the panel that the shell leaves free, and is unmapped when hidden.

It never takes the focus. Characters go through XTest to the window that has it; those that the
keyboard map lacks, such as emoji, are put on spare keycodes first. Fingers are read with XInput2
touch events, each by itself, so two thumbs can overlap. A finger that came down elsewhere is
none of its business. The phone ticks under a key with the vibration motor
(`qcom-hv-haptics`), which `native-session.sh` opens to the group `input` at the start.
Its driver ignores the request to stop an effect, and starts the timer that ends a constant one when
that is loaded, not when it is played: one that is loaded ahead vibrates until the phone restarts.
So each tick is the driver's own pattern of 13 ms, and is removed after it.

The words lie in a tree of letters. For each letter typed, the search follows the place that can
still lead to the best word, weighing how far the finger was from each key, the usual
slips of spelling, how common a word is and how often it follows the one before. That takes
0.4 ms a letter on a PC. Learned words and choices are in `words.json` and `settings.json` in
`<data root>/keyboard`, for the user only.

If the keyboard ends, the panel closes, and the next tap on Keyboard or on a text field starts it
again. Without X11 `DISPLAY` there is no on-screen keyboard. Home/Back navigation remains
available, and ordinary hardware typing works.

The bottom toolbar offers Keyboard, plus Hide when it is ready, alongside Home/Back.
Text fields of the shell, of web pages and of contained clients open it. Hide remains
dismissed for the current focus; selecting the same field again or changing fields opens it
again. A tap on the toolbar takes the focus from a contained client, and the host gives it back.
GTK 4 does not say where a field is, nor that one has the cursor from the beginning; for a
long text that fills its window the host finds out by itself, and for others the
Keyboard button helps.

The native focus worker uses AT-SPI focus events and XInput2 pointer releases;
Rust IPC parsing and visibility state live in `src/keyboard/focus.rs`. Accessibility is restricted
to the launched process session; only focus serial/editability/window IDs, the kind of the field
and whether it is empty are published locally, not document contents or keystrokes. The session requires
Python GI, AT-SPI, libXi/XInput2 2.1 and the clients' accessibility bridges. The keyboard resizes the
contained surface above its panel; shell forms keep a scrollable viewport that
reveals the focused field. When the native surface shrinks, the host tries
AT-SPI's scroll-to operation and, when unsupported, adjusts an exposed
vertical scrollbar for the focused field. This is best effort: apps without
usable accessibility scrolling can still leave fields clipped. A GTK 3
scrollable form was exercised in an isolated ARM X11 host; this does not
certify every app or the handset. Toolbar pointer routing preserves text-field focus.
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
resizes all contained windows above the keyboard without closing the app.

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

Superseded on 2027-01-01: Settings signs in by itself, and `gnome-control-center`, its D-Bus override and the patch are gone.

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
`keep-online-account-dialog-open.patch`.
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
