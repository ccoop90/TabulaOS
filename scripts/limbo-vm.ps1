<#
Creates and runs a QEMU Linux VM (the same engine Limbo PC Emulator wraps) for
testing the shell natively on Linux from a Windows host.

  .\scripts\limbo-vm.ps1 -Action setup   # install QEMU, fetch Ubuntu image, write cloud-init seed
  .\scripts\limbo-vm.ps1 -Action run     # boot the VM (SSH on localhost:2223)
  .\scripts\limbo-vm.ps1 -Action sync    # copy the source tree into the VM
  .\scripts\limbo-vm.ps1 -Action ssh     # open a shell in the VM

The VM is ARM64 only, matching the phone's CPU; it runs under software
emulation (TCG) and is slow. There is no x86_64 test environment.
Login: user "tester", password "tester" (SSH binds only to loopback).
Inside the VM: cd ~/mobile_os_shell; cargo build; ./target/debug/mobile-os-shell
Requires Python (for the cloud-init seed server).
#>
param(
    [ValidateSet('setup', 'run', 'sync', 'ssh', 'checkpoint', 'restore')][string]$Action = 'setup',
    [string]$Dir = (Join-Path $env:USERPROFILE 'mobile-os-virtual-phone'),
    [int]$Memory = 6144,
    [int]$Cpus = 4,
    [string]$DiskSize = '40G',
    [int]$SshPort = 2223,
    [int]$SeedPort = 8001,
    [string]$CheckpointName = 'baseline'
)
$ErrorActionPreference = 'Stop'
$qemuDir = 'C:\Program Files\qemu'
$Arch = 'aarch64'
$imageUrl = 'https://cloud-images.ubuntu.com/releases/24.04/release/ubuntu-24.04-server-cloudimg-arm64.img'
$disk = Join-Path $Dir "ubuntu-$Arch.qcow2"
$seedDir = Join-Path $Dir 'seed-aarch64'

if ($SshPort -lt 1024 -or $SshPort -gt 65535 -or $SeedPort -lt 1024 -or $SeedPort -gt 65535 -or $SshPort -eq $SeedPort) {
    throw 'SSH and seed ports must be different ports between 1024 and 65535.'
}
if ($CheckpointName -notmatch '^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$') {
    throw 'CheckpointName must contain only letters, numbers, underscores, and hyphens.'
}

function Qemu($name) { Join-Path $qemuDir $name }

function Setup {
    New-Item -ItemType Directory -Force $Dir, $seedDir | Out-Null
    if (-not (Test-Path (Qemu "qemu-system-$Arch.exe"))) {
        winget install --id SoftwareFreedomConservancy.QEMU -e --accept-source-agreements --accept-package-agreements
    }
    $base = Join-Path $Dir "base-$Arch.img"
    if (-not (Test-Path $base)) {
        # Download to a temp name so an interrupted transfer is never mistaken for a full image.
        curl.exe -L --fail --retry 5 -C - -o "$base.part" $imageUrl
        if ($LASTEXITCODE -ne 0) { throw "Image download failed." }
        $sums = (Invoke-WebRequest -UseBasicParsing -Uri 'https://cloud-images.ubuntu.com/releases/24.04/release/SHA256SUMS').Content
        if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
        $filename = 'ubuntu-24.04-server-cloudimg-arm64.img'
        $match = [regex]::Match($sums, "(?m)^([a-f0-9]{64})\s+\*?$([regex]::Escape($filename))\r?$")
        if (-not $match.Success) { throw "No Ubuntu SHA256 checksum found for $filename." }
        if ((Get-FileHash -LiteralPath "$base.part" -Algorithm SHA256).Hash -ne $match.Groups[1].Value) {
            throw 'Ubuntu image checksum mismatch; refusing to create a VM disk.'
        }
        Move-Item "$base.part" $base
    }
    if (-not (Test-Path $disk)) {
        & (Qemu 'qemu-img.exe') convert -O qcow2 $base $disk
        if ($LASTEXITCODE -ne 0) { throw 'Disk conversion failed.' }
        & (Qemu 'qemu-img.exe') resize $disk $DiskSize
        if ($LASTEXITCODE -ne 0) { throw 'Disk resize failed.' }
    }
    Set-Content (Join-Path $seedDir 'meta-data') "instance-id: mobile-os-shell-test`nlocal-hostname: shell-test"
    Set-Content (Join-Path $seedDir 'user-data') @'
#cloud-config
users:
  - name: tester
    sudo: ALL=(ALL) NOPASSWD:ALL
    shell: /bin/bash
    lock_passwd: false
    plain_text_passwd: tester
ssh_pwauth: true
package_update: true
packages: [build-essential, pkg-config, curl, git, libssl-dev, libx11-dev, libxcursor-dev, libxkbcommon-dev,
  libasound2-dev, libpulse-dev, libgl1-mesa-dev, libegl1-mesa-dev, libwayland-dev,
  libxrandr-dev, libxi-dev, libnss3, libatk1.0-0t64, libgbm1,   xfce4-session, xorg, lightdm,
    alsa-utils, sox, xdotool, onboard, onboard-data, x11-utils, x11-xserver-utils, scrot, xfce4-terminal, thunar,
    wmctrl, dbus-x11, python3-gi, python3-dbus, libglib2.0-bin, gir1.2-atspi-2.0,
    evince, mousepad, ristretto, vlc, xarchiver,
    libreoffice-gtk3, libreoffice-writer, libreoffice-calc, libreoffice-impress]
write_files:
  - path: /etc/modules-load.d/snd.conf
    content: |
      snd_hda_intel
runcmd:
  - set -e
  - [sh, -c, 'apt-get install -y "linux-modules-extra-$(uname -r)"']
  - [modprobe, snd_hda_intel]
  - [mkdir, -p, /etc/lightdm/lightdm.conf.d]
  - [sh, -c, "printf '[Seat:*]\\nuser-session=xfce\\nautologin-user=tester\\nautologin-user-timeout=0\\n' > /etc/lightdm/lightdm.conf.d/50-shell-test.conf"]
  - [systemctl, enable, lightdm.service]
  - [systemctl, start, lightdm.service]
  - [su, tester, -c, "curl https://sh.rustup.rs -sSf | sh -s -- -y"]
'@
    Write-Host "Setup done: $disk"
    Write-Host "Run with the same Dir options. SSH: 127.0.0.1:$SshPort; seed: 127.0.0.1:$SeedPort."
}

function Run {
    if (-not (Test-Path -LiteralPath $disk)) { throw 'VM disk missing; run setup first.' }
    if (-not (Test-Path -LiteralPath (Join-Path $seedDir 'user-data'))) { throw 'Cloud-init seed missing; run setup first.' }
    # The seed is served over HTTP so no ISO tooling is needed.
    $server = Start-Process python -ArgumentList '-m', 'http.server', $SeedPort, '--bind', '127.0.0.1', '--directory', "`"$seedDir`"" -PassThru -WindowStyle Hidden
    try {
        Start-Sleep -Seconds 1
        if ($server.HasExited) { throw 'Cloud-init seed server failed to start (port may be in use).' }
        Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$SeedPort/meta-data" | Out-Null
        $common = @('-m', $Memory, '-smp', $Cpus, '-drive', "file=$disk,if=virtio",
            '-netdev', "user,id=n0,hostfwd=tcp:127.0.0.1:$SshPort-:22", '-device', 'virtio-net-pci,netdev=n0',
            '-smbios', "type=1,serial=ds=nocloud;s=http://10.0.2.2:$SeedPort/",
            '-display', 'sdl', '-serial', "file:$(Join-Path $Dir "serial-$Arch.log")",
            '-audiodev', 'dsound,id=snd0', '-device', 'intel-hda', '-device', 'hda-duplex,audiodev=snd0', '-device', 'qemu-xhci', '-device', 'usb-tablet', '-device', 'usb-kbd')
        $fw = Join-Path $qemuDir 'share\edk2-aarch64-code.fd'
        & (Qemu 'qemu-system-aarch64.exe') -machine virt -accel tcg,thread=multi -cpu max -bios $fw -device virtio-gpu-pci,xres=900,yres=2000 @common
        if ($LASTEXITCODE -ne 0) { throw "QEMU exited with code $LASTEXITCODE." }
    } finally {
        if ($server) { Stop-Process -Id $server.Id -ErrorAction SilentlyContinue }
    }
}

function Sync {
    $root = Split-Path $PSScriptRoot -Parent
    $tar = Join-Path $Dir 'src.tar'
    tar --exclude=target --exclude=.git --exclude=makepad/local -cf $tar -C $root .
    if ($LASTEXITCODE -ne 0) { throw 'Source archive creation failed.' }
    scp -P $SshPort -o StrictHostKeyChecking=accept-new $tar tester@127.0.0.1:/tmp/src.tar
    if ($LASTEXITCODE -ne 0) { throw 'Source transfer failed.' }
    ssh -p $SshPort -o StrictHostKeyChecking=accept-new tester@127.0.0.1 'mkdir -p ~/mobile_os_shell && tar -xf /tmp/src.tar -C ~/mobile_os_shell'
    if ($LASTEXITCODE -ne 0) { throw 'Guest source extraction failed.' }
}

function Checkpoint {
    if (-not (Test-Path -LiteralPath $disk)) { throw 'VM disk missing.' }
    # The exclusive open prevents snapshotting a running VM or changing an active disk.
    $lock = [System.IO.File]::Open($disk, 'Open', 'ReadWrite', 'None')
    $lock.Dispose()
    $operation = if ($Action -eq 'restore') { '-a' } else { '-c' }
    & (Qemu 'qemu-img.exe') snapshot $operation $CheckpointName $disk
    if ($LASTEXITCODE -ne 0) { throw "Offline checkpoint operation failed; shut down the VM first." }
}

switch ($Action) {
    'setup' { Setup }
    'run' { Run }
    'sync' { Sync }
    'ssh' { ssh -p $SshPort -o StrictHostKeyChecking=accept-new tester@127.0.0.1 }
    'checkpoint' { Checkpoint }
    'restore' { Checkpoint }
}
