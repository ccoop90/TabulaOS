param(
    [string]$VMDirectory = "$env:USERPROFILE\mobile-os-qemu",
    [switch]$BuildShell,
    [switch]$StageClients
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$key = Join-Path $VMDirectory 'id_ed25519'
$known = 'UserKnownHostsFile=' + (Join-Path $VMDirectory 'known_hosts')
function Copy-QAFiles($files, $destination) {
    $paths = @($files | ForEach-Object { Join-Path $root $_ })
    & scp -i $key -o $known -P 2224 @paths "mobile@127.0.0.1:$destination"
    if ($LASTEXITCODE -ne 0) { throw "Cannot transfer QA files to $destination" }
}
Copy-QAFiles @(
    'scripts\native-app-host.py', 'scripts\native-app-open.py',
    'scripts\test-native-app-host.py', 'scripts\test-app-handoff.py',
    'scripts\test-install-runtime.py'
) '/home/mobile/.cache/mobile-os-build/source/scripts/'
Copy-QAFiles @('src\main.rs', 'src\native_apps.rs') '/home/mobile/.cache/mobile-os-build/source/src/'
Copy-QAFiles @(
    'os\oneplus12\install-runtime.sh', 'os\oneplus12\mobile-os-open.desktop',
    'os\oneplus12\mobileos-mimeapps.list', 'os\oneplus12\mobileos-portals.conf'
) '/home/mobile/.cache/mobile-os-build/source/os/oneplus12/'
Copy-QAFiles @('os\virtual-phone\mobile-os-session.sh', 'os\virtual-phone\update-runtime.sh') `
    '/home/mobile/.cache/mobile-os-build/source/os/virtual-phone/'
$script = @'
set -eu
cd ~/.cache/mobile-os-build/source
echo "Mobile app QA architecture: $(uname -m)"
test "$(uname -m)" = aarch64
sed -i 's/\r$//' os/oneplus12/install-runtime.sh
python3 -m unittest scripts.test-native-app-host scripts.test-app-handoff scripts.test-install-runtime
echo "Rust toolchain locations:"
command -v cargo || find /home/mobile /opt /usr/local -path /home/mobile/oneplus12-build -prune -o -type f -name cargo -print 2>/dev/null
echo "Native GUI utilities:"
command -v xwd || true
command -v convert || true
printenv DISPLAY DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR || true
ps -eo pid,args | grep '[m]obile-os-shell'
'@
if ($BuildShell) {
    $script += @'

export PATH="$HOME/.cache/mobile-os-build/rustup/toolchains/stable-aarch64-unknown-linux-gnu/bin:$PATH"
export CARGO_HOME="$HOME/.cache/mobile-os-build/cargo"
export RUSTUP_HOME="$HOME/.cache/mobile-os-build/rustup"
cargo test --offline --bin mobile-os-shell -j1
MAKEPAD_PACKAGE_DIR=/usr/local/lib/mobile-os-shell/assets cargo build --offline --release --bin mobile-os-shell -j1
sha256sum target/release/mobile-os-shell
'@
}
if ($StageClients) {
    $script += @'

python3 - <<'PY'
import os, re, shutil, subprocess
from pathlib import Path
root = Path.home() / ".cache/mobile-app-qa"
packages = root / "packages"
sysroot = root / "sysroot"
packages.mkdir(parents=True, exist_ok=True)
sysroot.mkdir(parents=True, exist_ok=True)
result = subprocess.check_output(
    ["apt-get", "-s", "--no-install-recommends", "install",
     "geary", "epiphany-browser", "gnome-online-accounts", "gnome-control-center",
     "gnome-calendar", "gnome-clocks", "gnome-weather"],
    text=True,
)
selected = re.findall(r"^Inst (\S+)(?: \[[^\]]+\])? \((\S+)", result, re.M)
if not selected:
    raise RuntimeError("No missing adaptive app packages were selected.")
print(f"Staging {len(selected)} ARM packages for non-root QA, not installing them.", flush=True)
subprocess.run(["apt-get", "download", *[f"{name}={version}" for name, version in selected]],
               cwd=packages, check=True)
for package in sorted(packages.glob("*.deb")):
    subprocess.run(["dpkg-deb", "-x", str(package), str(sysroot)], check=True)
schemas = root / "schemas"
shutil.copytree("/usr/share/glib-2.0/schemas", schemas, dirs_exist_ok=True)
shutil.copytree(sysroot / "usr/share/glib-2.0/schemas", schemas, dirs_exist_ok=True)
for schema in sysroot.rglob("*.gschema.xml"):
    shutil.copyfile(schema, schemas / schema.name)
subprocess.run(["glib-compile-schemas", str(schemas)], check=True)
environment = os.environ.copy()
library_dirs = {sysroot / "usr/lib/aarch64-linux-gnu"}
library_dirs.update(path.parent for path in sysroot.rglob("libgeary-*.so"))
library_dirs.update(path.parent for path in sysroot.rglob("libephy*.so"))
environment["LD_LIBRARY_PATH"] = ":".join(map(str, sorted(library_dirs)))
environment["GSETTINGS_SCHEMA_DIR"] = str(schemas)
environment["GI_TYPELIB_PATH"] = str(sysroot / "usr/lib/aarch64-linux-gnu/girepository-1.0")
for app in ("geary", "epiphany"):
    subprocess.run([str(sysroot / "usr/bin" / app), "--version"], env=environment, check=True)
print("Native adaptive client binaries staged; production VM untouched.", flush=True)
PY
'@
}
$encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($script.Replace("`r`n", "`n")))
& ssh -i $key -o $known -o BatchMode=yes -p 2224 mobile@127.0.0.1 "echo $encoded | base64 -d | bash"
if ($LASTEXITCODE -ne 0) { throw 'ARM64 mobile-app QA failed' }
