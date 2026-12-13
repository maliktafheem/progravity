# Progravity uninstall checks for a fresh test user (docs/release.md section 4). Run as that user:
#   runas /user:ProgravityTest "powershell -NoProfile -ExecutionPolicy Bypass -File <path>\uninstall-check.ps1 kept"
# Modes: link (make a junction the remover must not follow, then open the uninstaller), kept, deleted.
# Results go to C:\Users\Public\progravity-uninstall-<mode>.txt. Names and flags only, never file contents.
param([string]$Mode = 'kept')
$out = "C:\Users\Public\progravity-uninstall-$Mode.txt"
& {
  "== $Mode  user: $env:USERNAME  $(Get-Date -Format s)"
  if ($Mode -eq 'link') {
    New-Item -ItemType Directory "$env:USERPROFILE\Documents\keep-me" -Force | Out-Null
    Set-Content "$env:USERPROFILE\Documents\keep-me\file.txt" 'keep'
    New-Item -ItemType Junction -Path "$env:USERPROFILE\.progravity\link-test" -Target "$env:USERPROFILE\Documents\keep-me" | Out-Null
    "link made: $(Test-Path "$env:USERPROFILE\.progravity\link-test\file.txt")"
    # Then open the uninstaller from the installed-app entry (the folder name may have a space or a non-ASCII letter).
    $entry = Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue | Where-Object DisplayName -like 'Progravity*' | Select-Object -First 1
    $install = $entry.InstallLocation.Trim('"')
    "uninstaller: $install\uninstall.exe"
    Start-Process (Join-Path $install 'uninstall.exe')
    return
  }
  "install folders    : $((Get-ChildItem $env:LOCALAPPDATA -Directory -Filter 'Pr*gravity*' -ErrorAction SilentlyContinue).Name -join ', ')"
  "start menu entry   : $([bool](Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter 'Progravity*.lnk' -ErrorAction SilentlyContinue))"
  "desktop shortcut   : $(Test-Path "$([Environment]::GetFolderPath('Desktop'))\Progravity.lnk")"
  "uninstall entry    : $([bool](Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* -ErrorAction SilentlyContinue | Where-Object DisplayName -like 'Progravity*'))"
  "chat link handler  : $(Test-Path HKCU:\Software\Classes\progravity-chat)"
  "notification id    : $(Test-Path HKCU:\Software\Classes\AppUserModelId\com.progravity.app)"
  "data .progravity   : $(Test-Path "$env:USERPROFILE\.progravity")"
  "roaming bundle dir : $(Test-Path "$env:APPDATA\com.progravity.app")"
  "local bundle dir   : $(Test-Path "$env:LOCALAPPDATA\com.progravity.app")"
  "keep-me file       : $(Test-Path "$env:USERPROFILE\Documents\keep-me\file.txt")"
  "project hello.txt  : $(Test-Path "$env:USERPROFILE\Documents\hello.txt")"
  "toast settings key : $(Test-Path HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\com.progravity.app)"
  "cloudflared folder : $(Test-Path "$env:USERPROFILE\.cloudflared")"
  "processes          : $((Get-Process progravity, cloudflared -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$env:LOCALAPPDATA*" }).Count)"
} *>&1 | Out-File $out -Encoding utf8
