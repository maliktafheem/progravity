# Only on a disposable Windows runner. The installer uses the current user's profile and registry.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Requires a hosted runner' }
$homeData = Join-Path $env:USERPROFILE '.progravity'
$install = Join-Path $env:LOCALAPPDATA 'Progravity'
if ((Test-Path $homeData) -or (Test-Path $install)) { throw 'Expected a fresh user' }
$bundle = Resolve-Path 'src-tauri/target/release'
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$new = @(Get-ChildItem "$bundle/bundle/nsis/*-setup.exe")
if ($new.Count -ne 1) { throw 'Expected one installer' }

function Invoke-Setup($file, $arguments) {
    $proc = Start-Process -FilePath $file -ArgumentList $arguments -PassThru -WindowStyle Hidden
    if (!$proc.WaitForExit(120000)) { $proc.Kill(); throw 'Installer timed out' }
    if ($proc.ExitCode -ne 0) { throw "Installer returned $($proc.ExitCode)" }
}
function Confirm-Install {
    foreach ($binary in 'progravity-cli.exe','progravity.exe') {
        if ((Get-FileHash "$install/$binary").Hash -ne (Get-FileHash "$bundle/$binary").Hash) { throw "Wrong $binary" }
    }
    $key = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Progravity'
    if ($key.DisplayVersion -ne $version) { throw 'Wrong installed version' }
}
function Confirm-Removal([bool]$keep) {
    foreach ($i in 1..200) {
        if (!(Test-Path $install) -and (Test-Path $homeData) -eq $keep -and
            !(Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Progravity')) { break }
        Start-Sleep -Milliseconds 200
    }
    if (Test-Path $install) {
        Get-ChildItem $install -Recurse -Force | Select-Object Name
        throw 'Installation files remained'
    }
    if ((Test-Path "$homeData/check") -ne $keep -or (Test-Path $homeData) -ne $keep) { throw 'Wrong data choice' }
    if (Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Progravity') { throw 'Uninstall entry remained' }
    if ($keep -and !(Test-Path "$deep/check")) { throw 'The project copy was removed' }
    if (!(Test-Path "$env:RUNNER_TEMP/keep/check")) { throw 'Followed a junction' }
}
# Use the last published release recorded in the tree. Verify the download before executing it.
$old = Join-Path $env:RUNNER_TEMP previous.exe
Invoke-WebRequest 'https://github.com/maliktafheem/progravity/releases/download/v1.5.4/Progravity_1.5.4_x64-setup.exe' -OutFile $old
if ((Get-FileHash $old).Hash -ne 'f4b4222555e721a4d078e88a846ea4d020515d419a6c84379d2d351575f1ec1b') { throw 'Previous installer hash mismatch' }
Invoke-Setup $old '/S'
# A fresh profile refuses --background until local clients are enabled. Leave setup
# incomplete so the app stays offline and wait for the bridge before upgrading.
New-Item $homeData -ItemType Directory -Force | Out-Null
Set-Content "$homeData/settings.json" '{"localBridgeEnabled":true,"updateCheck":false}' -Encoding utf8NoBOM
$clients = @()
try {
    $tray = Start-Process "$install/progravity.exe" '--background' -PassThru -WindowStyle Hidden
    foreach ($i in 1..150) {
        if (Test-Path "$homeData/bridge.token") { break }
        Start-Sleep -Milliseconds 200
    }
    if (!(Test-Path "$homeData/bridge.token")) { throw 'Tray app did not start the bridge' }
    foreach ($i in 1..2) {
        $info = [Diagnostics.ProcessStartInfo]::new("$install/progravity-cli.exe", 'acp')
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $info.RedirectStandardOutput = $true
        $client = [Diagnostics.Process]::Start($info)
        $clients += $client
        $client.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":1}}')
        if (!$client.StandardOutput.ReadLineAsync().WaitAsync([TimeSpan]::FromSeconds(10)).Result.Contains('agentInfo')) { throw 'ACP failed to start' }
    }
    if ($tray.HasExited) { throw 'Tray app exited early' }
    Invoke-Setup $new[0].FullName '/S /UPDATE'
    Confirm-Install
    if (!(Get-ChildItem "$install/progravity-cli.old-*.exe")) { throw 'Did not exercise a locked CLI' }
    foreach ($client in $clients) { if ($client.HasExited) { throw 'Update stopped a CLI' } }
    New-Item "$homeData/check" -ItemType File -Force | Out-Null
    New-Item "$env:RUNNER_TEMP/keep/check" -ItemType File -Force | Out-Null
    New-Item "$homeData/link" -ItemType Junction -Target "$env:RUNNER_TEMP/keep" | Out-Null
    $deep = "$homeData/copies/" + ('x' * 160) + '/' + ('y' * 160)
    New-Item "$deep/check" -ItemType File -Force | Out-Null
    Invoke-Setup "$install/uninstall.exe" '/S'
    Confirm-Removal $true
} finally {
    foreach ($client in $clients) {
        $client.StandardInput.Close()
        if (!$client.WaitForExit(5000)) { $client.Kill() }
    }
}
Invoke-Setup $new[0].FullName '/S'
Confirm-Install
$tray = Start-Process "$install/progravity.exe" '--background' -PassThru -WindowStyle Hidden
Start-Sleep -Seconds 3
if ($tray.HasExited) { throw 'Tray app exited early' }
Invoke-Setup "$install/uninstall.exe" '/S /DELETEAPPDATA'
Confirm-Removal $false
