# Starts the installed Progravity for this user with a local debugging port (127.0.0.1:9334 only),
# so scripts/smoke.mjs can watch it (PROGRAVITY_DEVTOOLS_PORT=9334). Run as the test user with runas.
Get-Process progravity -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -ge 0 } | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep 2
$entry = Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue | Where-Object DisplayName -like 'Progravity*' | Select-Object -First 1
$exe = Join-Path $entry.InstallLocation.Trim('"') 'progravity.exe'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9334'
Start-Process $exe
