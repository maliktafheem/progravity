# Progravity fresh-user install check (docs/release.md section 4). Run as the test user:
#   runas /user:ProgravityTest "powershell -NoProfile -ExecutionPolicy Bypass -File <path>\check.ps1"
# Writes C:\Users\Public\progravity-check.txt. Reads names and sizes only, never file contents.
$out = 'C:\Users\Public\progravity-check.txt'
& {
  "== user: $env:USERNAME  $(Get-Date -Format s)"
  "== uninstall entries"
  Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue |
    Where-Object DisplayName -like 'Progravity*' |
    Select-Object DisplayName, DisplayVersion, Publisher, InstallLocation, EstimatedSize, UninstallString | Format-List | Out-String
  $loc = (Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue |
    Where-Object DisplayName -like 'Progravity*' | Select-Object -First 1).InstallLocation
  if (-not $loc) { $loc = "$env:LOCALAPPDATA\Progravity" }
  $loc = $loc.Trim('"')
  "== install folder: $loc"
  Get-ChildItem $loc -Recurse -File -ErrorAction SilentlyContinue |
    ForEach-Object { '{0,12}  {1}' -f $_.Length, $_.FullName.Substring($loc.Length) }
  "== processes"
  Get-Process progravity, cloudflared, msedgewebview2 -ErrorAction SilentlyContinue |
    Group-Object Name | ForEach-Object { "{0} x{1}  {2}" -f $_.Name, $_.Count, ($_.Group[0].Path) }
  "== start menu"
  Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter '*Progravity*' -ErrorAction SilentlyContinue | ForEach-Object FullName
  "== desktop"
  Get-ChildItem ([Environment]::GetFolderPath('Desktop')) -Filter '*Progravity*' -ErrorAction SilentlyContinue | ForEach-Object FullName
  "== data folder (top two levels, names only)"
  $d = "$env:USERPROFILE\.progravity"
  if (Test-Path $d) {
    Get-ChildItem $d -ErrorAction SilentlyContinue | ForEach-Object {
      $_.Name
      if ($_.PSIsContainer) { Get-ChildItem $_.FullName -ErrorAction SilentlyContinue | Select-Object -First 12 | ForEach-Object { "    $($_.Name)" } }
    }
    $sz = (Get-ChildItem $d -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
    "total MB: {0:N1}" -f ($sz / 1MB)
  } else { "(none)" }
  "== other Progravity leftovers in LocalAppData / Roaming"
  Get-ChildItem $env:LOCALAPPDATA, $env:APPDATA -Directory -ErrorAction SilentlyContinue | Where-Object Name -like '*rogravity*' | ForEach-Object FullName
} *>&1 | Out-File $out -Encoding utf8
