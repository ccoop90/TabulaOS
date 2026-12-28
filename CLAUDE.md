# TabulaOS

TabulaOS is a native Linux phone OS. Its first device is the OnePlus 12. It has a
Rust/Makepad home shell (`mobile-os-shell`) on X11 with Openbox, an Onboard keyboard,
GTK/GNOME apps embedded by a Python app host, and the Remus messenger (GTK/Python
client with a Rust transport).

## Layout

- `src/`: shell. `main.rs` contains the UI and navigation, `native_apps.rs` handles app surfaces and Home hiding, and `onboard.rs` controls the keyboard.
- `scripts/native-app-host.py`: embeds GTK apps under the shell. Tests are `scripts/test-*.py`.
- `apps/remus-native/`: native Remus client. `crates/remus-*`: Remus Rust code.
- `os/oneplus12/`: phone boot, init, display, installers, keyring prompt, and schemas. `os/virtual-phone/`: session, Openbox, and build scripts.
- `os/keyboard/`: Onboard theme and the editing row (`Editing.xml`/`.svg`, embedded in the shell).
- `docs/oneplus-12-linux-bringup.md`: full device bring-up log.
- `makepad/`: vendored Makepad. Do not edit it unless the task requires it.

## Build and test

```
cargo build --offline --release --bin mobile-os-shell                # host
bash os/virtual-phone/build-shell-arm64.sh --release --offline       # phone (ARM64)
cargo test --offline --bin mobile-os-shell -- onboard:: native_apps::
/usr/bin/python3 scripts/test-native-app-host.py                     # run each scripts/test-*.py directly
(cd apps/remus-native && /usr/bin/python3 -m unittest test_client)
git -c core.whitespace=cr-at-eol diff --check
```

- Run the Python tests with `/usr/bin/python3 <file>`. Unittest discovery misses hyphenated file names.
- Makepad's existing `suspicious_runtime_symbol_definitions` warnings are old.

## Conventions

- Push ongoing work to `master`. Never change `main`. Do not commit `.vscode/settings.json`.
- Keep each file's existing line endings. `README.md`, `os/keyboard/Gboard.theme`, and
  `scripts/test-onboard-service.py` use CRLF. `.gitattributes` forces LF for `*.sh`.
- Never commit credentials, proprietary firmware, device calibration files, deployment archives, or screenshots of personal data.

## Device safety

- Ask the owner before rebooting the phone, taking it over, or turning off Wi-Fi.
- Keep the Android recovery OS on slot B.
- Never request or print Wi-Fi, keyring, or Remus secrets.
- Physical behavior is confirmed only by the owner. Xvfb tests do not prove touchscreen behavior.
