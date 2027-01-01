# TabulaOS

TabulaOS is a native Linux phone OS. Its first device is the OnePlus 12. It has a
Rust/Makepad home shell (`mobile-os-shell`) on X11 with Openbox, with its own apps for
calls, texts, email and contacts (Courier), music (Zephyr), and photos, videos and the
camera (Vision), offline knowledge (Almanac), notes (Folio), the web (Beacon), maps (Compass), and the calendar, clocks,
alarms and timers (Chronos), the calculator (Abacus), the weather (Cumulo), files (Citadel), private messages (Remus, with a Rust
transport) and settings. It also has a keyboard of its own. A Python app host embeds the few GTK and other Linux apps that are
left (PDF, CSV, sound files, office documents). The plan is to replace these with native ones too.

## Layout

- `src/`: shell. `main.rs` contains the UI and navigation, `native_apps.rs` handles app surfaces and Home hiding, and `trash.rs` the trash that Vision, Folio and Citadel share.
- `src/courier/`, `src/zephyr/`, `src/vision/`, `src/almanac/`, `src/folio/`, `src/beacon/`, `src/compass/`, `src/chronos/`, `src/abacus/`, `src/cumulo/`, `src/citadel/`, `src/remus/`, `src/settings/`: the shell's own apps. `src/service.rs` runs their Python helpers; Zephyr and Folio have none.
- `src/keyboard/`: the on-screen keyboard. The shell starts itself a second time with `--keyboard FOLDER`; `mod.rs` holds both sides. `words.rs` corrects, `glide.rs` reads drawn words, `typist.rs` decides what is typed, `board.rs` follows the fingers, `paint.rs` and `window.rs` draw and type under X11. `english.zst` is made by `os/keyboard/make-words.py`.
- `scripts/`: those helpers (`courier-service.py`, `vision-service.py`, `almanac-service.py`, `beacon-service.py`, `compass-service.py`, `chronos-service.py`, `abacus-service.py`, `cumulo-service.py`, `citadel-service.py`, `remus-service.py` with `remus_call.py`, `settings-service.py`), `hardware-settings.py`, `clock-service.py`, which rings Chronos's alarms, and `native-app-host.py`, which embeds GTK apps under the shell. Tests are `scripts/test-*.py`.
- `crates/remus-*`: Remus Rust code. `apps/remus-android/`, `apps/remus-relay/`: Remus for Android and its relay.
- `os/oneplus12/`: phone boot, init, display, installers, keyring prompt, and schemas. `audio/`: the speaker and the sound of calls. `modem/`: calls, texts and mobile data over LTE. `camera/`: the cameras, through Android's driver and camera service in a sealed corner.
- `os/virtual-phone/`: session, Openbox, and build scripts.
- `os/keyboard/make-words.py`: makes the keyboard's word data from public sources.
- `docs/oneplus-12-linux-bringup.md`: full device bring-up log.
- `makepad/`: vendored Makepad. Do not edit it unless the task requires it.

## Build and test

```
cargo build --offline --release --bin mobile-os-shell                # host
bash os/virtual-phone/build-shell-arm64.sh --release --offline       # phone (ARM64), and Remus' transport
cargo test --offline
/usr/bin/python3 scripts/test-native-app-host.py                     # run each scripts/test-*.py directly
gcc -Wall -Wextra -o /tmp/test scripts/test-native-init-screen.c && /tmp/test
git -c core.whitespace=cr-at-eol diff --check
```

- Run the Python tests with `/usr/bin/python3 <file>`. Unittest discovery misses hyphenated file names.
- Makepad's existing `suspicious_runtime_symbol_definitions` warnings are old.

## Conventions

- Push ongoing work to `master`. Never change `main`. Do not commit `.vscode/settings.json`.
- Keep each file's existing line endings. More than 50 files use CRLF, among them `README.md`,
  `Cargo.toml` and `scripts/hardware-settings.py`. `git ls-files --eol FILE` tells.
  `.gitattributes` forces LF for `*.sh`.
- Never commit credentials, proprietary firmware, device calibration files, deployment archives, or screenshots of personal data.

## Device safety

- Ask the owner before rebooting the phone, taking it over, or turning off Wi-Fi.
- Keep the Android recovery OS on slot B.
- Never request or print Wi-Fi, keyring, or Remus secrets.
- Ask the owner before using a camera of the phone, and again before a picture leaves the phone.
- Physical behavior is confirmed only by the owner. Xvfb tests do not prove touchscreen behavior.
