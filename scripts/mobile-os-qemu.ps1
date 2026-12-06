<#
Boot the self-contained ARM64 Mobile OS bundle, without a cloud image/seed or desktop.
The bundle contains mobile-os.qcow2, kernel.gz, initrd.img and SHA256SUMS.
#>
param(
    [string]$Dir = $(if (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'mobile-os.qcow2')) {
        $PSScriptRoot
    } else { Join-Path $env:USERPROFILE 'mobile-os-qemu' }),
    [int]$Memory = 6144,
    [int]$Cpus = 4,
    [int]$SshPort = 2224,
    [int]$MonitorPort = 4444,
    [switch]$Headless,
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'
$qemu = 'C:\Program Files\qemu\qemu-system-aarch64.exe'
foreach ($port in @($SshPort, $MonitorPort)) {
    if ($port -lt 1024 -or $port -gt 65535) { throw 'Ports must be between 1024 and 65535.' }
}
if ($SshPort -eq $MonitorPort) { throw 'SSH and monitor ports must differ.' }
if ($Memory -lt 1024 -or $Cpus -lt 1) { throw 'Use at least 1024 MB RAM and one CPU.' }
foreach ($name in @('mobile-os.qcow2', 'kernel.gz', 'initrd.img', 'SHA256SUMS')) {
    if (-not (Test-Path -LiteralPath (Join-Path $Dir $name) -PathType Leaf)) {
        throw "Boot bundle file missing: $name. Build it with os\virtual-phone\build-image.sh."
    }
}
# The root disk is writable and changes after boot; verify immutable boot assets.
$sums = Get-Content -LiteralPath (Join-Path $Dir 'SHA256SUMS')
foreach ($name in @('kernel.gz', 'initrd.img')) {
    $entry = $sums | Where-Object { $_ -match "^[a-f0-9]{64}  $([regex]::Escape($name))$" }
    if (@($entry).Count -ne 1) { throw "Missing or duplicate checksum: $name" }
    if ((Get-FileHash -LiteralPath (Join-Path $Dir $name) -Algorithm SHA256).Hash -ne $entry.Substring(0, 64)) {
        throw "Checksum mismatch: $name"
    }
}
if ($CheckOnly) {
    Write-Output 'PASS: ARM64 standalone boot bundle and boot-asset checksums.'
    return
}
if (-not (Test-Path -LiteralPath $qemu)) { throw 'Install QEMU first.' }
$display = if ($Headless) { 'none' } else { 'sdl' }
$arguments = @(
    '-name', 'Mobile OS ARM64',
    '-machine', 'virt',
    '-accel', 'tcg,thread=multi',
    '-cpu', 'max',
    '-m', $Memory,
    '-smp', $Cpus,
    '-kernel', (Join-Path $Dir 'kernel.gz'),
    '-initrd', (Join-Path $Dir 'initrd.img'),
    '-append', 'root=/dev/vda rw rootwait console=ttyAMA0 net.ifnames=0 quiet',
    '-drive', "file=$(Join-Path $Dir 'mobile-os.qcow2'),if=virtio,format=qcow2",
    '-netdev', "user,id=n0,hostfwd=tcp:127.0.0.1:$SshPort-:22",
    '-device', 'virtio-net-pci,netdev=n0',
    '-device', 'virtio-gpu-pci,xres=448,yres=1000',
    '-device', 'qemu-xhci',
    '-device', 'usb-tablet',
    '-device', 'usb-kbd',
    '-audiodev', 'dsound,id=snd0',
    '-device', 'intel-hda',
    '-device', 'hda-duplex,audiodev=snd0',
    '-display', $display,
    '-serial', "file:$(Join-Path $Dir 'serial.log')",
    '-monitor', "tcp:127.0.0.1:$MonitorPort,server=on,wait=off"
)
& $qemu @arguments
if ($LASTEXITCODE -ne 0) { throw "Mobile OS QEMU exited with code $LASTEXITCODE." }
