<#
Standalone Mobile OS ARM64 virtual phone; not a Snapdragon hardware emulator.
Boots the packaged disk directly, without the old Ubuntu desktop/build VM.
Shut down the guest before checkpoint or restore. SSH is public-key only.
#>
param(
    [ValidateSet('run', 'check', 'ssh', 'checkpoint', 'restore')]
    [string]$Action = 'run',
    [string]$Dir = (Join-Path $env:USERPROFILE 'mobile-os-qemu'),
    [int]$Memory = 6144,
    [int]$Cpus = 4,
    [string]$CheckpointName = 'baseline'
)
$ErrorActionPreference = 'Stop'
switch ($Action) {
    'run' {
        & (Join-Path $PSScriptRoot 'mobile-os-qemu.ps1') -Dir $Dir -Memory $Memory -Cpus $Cpus
    }
    'check' {
        & (Join-Path $PSScriptRoot 'mobile-os-qemu.ps1') -Dir $Dir -CheckOnly
    }
    'ssh' {
        ssh -i (Join-Path $Dir 'id_ed25519') `
            -o "UserKnownHostsFile=$(Join-Path $Dir 'known_hosts')" `
            -o StrictHostKeyChecking=accept-new -p 2224 mobile@127.0.0.1
        if ($LASTEXITCODE -ne 0) { throw 'Mobile OS SSH session failed.' }
    }
    default {
        if ($CheckpointName -notmatch '^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$') {
            throw 'CheckpointName must contain only letters, numbers, underscores, and hyphens.'
        }
        $disk = Join-Path $Dir 'mobile-os.qcow2'
        $lock = [IO.File]::Open($disk, 'Open', 'ReadWrite', 'None')
        $lock.Dispose()
        $operation = if ($Action -eq 'restore') { '-a' } else { '-c' }
        & 'C:\Program Files\qemu\qemu-img.exe' snapshot $operation $CheckpointName $disk
        if ($LASTEXITCODE -ne 0) { throw 'Offline snapshot failed; shut down the VM first.' }
    }
}
