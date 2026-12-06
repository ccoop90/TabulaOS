# TabulaOS

A native ARM64 Linux mobile OS project with a portrait-oriented shell written
in Rust and Makepad, native Linux applications, and an experimental OnePlus 12
CPH2583 (`waffle`) port.

**Development prototype: not ready for handset installation.** The virtual
phone is a test environment, not proof of working phone hardware. The userspace
does not include an Android framework, Android apps, or Android system services.
The handset kernel is Android-derived for device-specific support.

## Documentation

- [OS specification sheet](docs/mobile-os-spec-sheet.md)
- [OnePlus 12 bring-up and safety gates](docs/oneplus-12-linux-bringup.md)

## Current handset milestone (2026-11-16 UTC)

- The candidate kernel reaches diagnostic PID 1 in diskless QEMU; this is not
  handset-driver validation.
- Native module profiles, the Debian rootfs archive and isolated graphical
  session startup have passed their documented checks.
- The primary rollback target is the working LineageOS installation. Its
  matching signed bundle and a bootloader-to-Android return were verified.
- The RAM-console marker was not observable after a LineageOS reboot.
  Reliable native diagnostics and RAM-only generic/vendor ramdisk selection
  remain gates before an experimental candidate boot.

Private firmware, device captures, boot images and rootfs archives are not
included in this source repository.

## Source layout

- `src/`: Rust shell, navigation, settings and native-client integration.
- `scripts/`: native-app host, handoff, hardware helpers, QA and VM launchers.
- `os/virtual-phone/`: ARM64 virtual-phone image and session tooling.
- `os/oneplus12/`: pinned native compiler, kernel, device-tree, module and
  rootfs preparation.
- `makepad/`: Makepad source snapshot, including the local integration changes.
  Upstream base: `https://github.com/makepad/makepad`,
  revision `71c9ddcbb9c01dd208f99621fdd71024a5d35c65`.

The published source snapshot excludes build outputs, downloaded binaries,
nested duplicate checkouts and machine-specific editor configuration. It
retains third-party license and attribution files. No license is newly assigned
to the project-owned code; dependency licenses remain applicable.

## Development

For the shell on a supported desktop with Rust and the platform dependencies:

```sh
cargo check
cargo test --bin mobile-os-shell
cargo run --bin mobile-os-shell
```

Native-client containment and the Onboard keyboard require a Linux X11
session and the installed runtime packages. A desktop shell build alone does
not install them or produce a bootable phone OS.

On a Linux host, `scripts/virtual-phone.sh` launches an existing virtual-phone
boot bundle (default `~/mobile-os-qemu`); the PowerShell launchers remain for
Windows hosts. The bundle itself can be rebuilt on a Linux x86_64 host with
the `os/virtual-phone` scripts `provision-build-root.sh`,
`build-shell-arm64.sh` and `build-bundle-linux.sh`; see the bring-up
documentation for the procedure and its limits.

Handset preparation scripts are intended for an ARM64 Linux build host.
Read the bring-up documentation before running them. Rootfs archives and
unsigned offline reference reconstructions are not installable handset images.
Physical-device boot or partition writes require a separately reviewed,
explicitly authorized procedure and a verified recovery path.
