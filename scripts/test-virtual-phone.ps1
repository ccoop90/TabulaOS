$ErrorActionPreference = 'Stop'
$qemuDir = 'C:\Program Files\qemu'
$launcher = Join-Path $PSScriptRoot 'virtual-phone.ps1'
foreach ($file in @('limbo-vm.ps1', 'virtual-phone.ps1', 'mobile-os-qemu.ps1')) {
    $tokens = $null
    $errors = $null
    [Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $PSScriptRoot $file), [ref]$tokens, [ref]$errors) | Out-Null
    if ($errors.Count) { throw ($errors | Out-String) }
}

$dir = Join-Path ([IO.Path]::GetTempPath()) ("virtual-phone-test-" + [guid]::NewGuid())
$disk = Join-Path $dir 'mobile-os.qcow2'
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    & (Join-Path $qemuDir 'qemu-img.exe') create -f qcow2 $disk 16M
    if ($LASTEXITCODE -ne 0) { throw 'Test disk creation failed.' }
    & (Join-Path $qemuDir 'qemu-io.exe') -f qcow2 -c 'write -P 0x11 0 4096' $disk
    if ($LASTEXITCODE -ne 0) { throw 'Initial disk write failed.' }
    & $launcher -Action checkpoint -Dir $dir -CheckpointName test
    & (Join-Path $qemuDir 'qemu-io.exe') -f qcow2 -c 'write -P 0x22 0 4096' $disk
    if ($LASTEXITCODE -ne 0) { throw 'Changed disk write failed.' }
    & $launcher -Action restore -Dir $dir -CheckpointName test
    & (Join-Path $qemuDir 'qemu-io.exe') -f qcow2 -c 'read -P 0x11 0 4096' $disk
    if ($LASTEXITCODE -ne 0) { throw 'Checkpoint did not restore original disk contents.' }

    $lock = [IO.File]::Open($disk, 'Open', 'ReadWrite', 'None')
    try {
        $rejected = $false
        try { & $launcher -Action restore -Dir $dir -CheckpointName test }
        catch [IO.IOException] { $rejected = $true }
        if (-not $rejected) { throw 'Launcher accepted a locked disk.' }
    } finally { $lock.Dispose() }

    $rejected = $false
    try { & $launcher -Action checkpoint -Dir $dir -CheckpointName '../invalid' }
    catch {
        if ($_.Exception.Message -notlike '*CheckpointName must*') { throw }
        $rejected = $true
    }
    if (-not $rejected) { throw 'Invalid checkpoint name was accepted.' }
    Write-Output 'PASS: launcher syntax, checkpoint/restore data integrity, locked disk and invalid-name rejection.'
} finally {
    Remove-Item -LiteralPath $disk -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $dir
}
