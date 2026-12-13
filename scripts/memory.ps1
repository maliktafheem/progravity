# Memory of the running app: progravity.exe, its WebView2 processes (command line
# contains the profile folder .progravity\EBWebView) and the cloudflared it started (quick tunnel; other programs'
# cloudflared processes are left out).
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\memory.ps1
# MB = private working set (Task Manager's "Memory"); CommitMB = private bytes. Quote commit:
# Windows trims the working set of a suspended page to almost nothing (docs/development.md).
$all = Get-CimInstance Win32_Process
$app = @($all | Where-Object { $_.Name -eq 'progravity.exe' } | ForEach-Object { $_.ProcessId })
$procs = $all | Where-Object {
  $_.Name -eq 'progravity.exe' -or
  ($_.Name -eq 'cloudflared.exe' -and $app -contains $_.ParentProcessId) -or
  ($_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -like '*\.progravity\EBWebView*')
}
$perf = @{}
Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ForEach-Object { $perf[[int]$_.IDProcess] = $_.WorkingSetPrivate }
$rows = foreach ($p in $procs) {
  $type = if ($p.Name -ne 'msedgewebview2.exe') { $p.Name }
    elseif ($p.CommandLine -match '--type=(\S+)') {
      $t = $Matches[1]
      if ($p.CommandLine -match '--utility-sub-type=(\S+)') { "$t/$($Matches[1].Split('.')[-1])" } else { $t }
    } else { 'browser' }
  [pscustomobject]@{ Pid = $p.ProcessId; Type = $type; MB = [math]::Round($perf[[int]$p.ProcessId] / 1MB); CommitMB = [math]::Round($p.PrivatePageCount / 1MB) }
}
$rows | Sort-Object CommitMB -Descending | Format-Table -AutoSize | Out-String -Width 200
"Total: {0} MB working set, {1} MB commit" -f ($rows | Measure-Object MB -Sum).Sum, ($rows | Measure-Object CommitMB -Sum).Sum
