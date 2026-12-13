#Requires -Version 7.0
param([string]$ExeName = 'progravity.exe')

$processes = Get-CimInstance Win32_Process -Property Name, ProcessId, ParentProcessId, CreationDate, CommandLine, PrivatePageCount -ErrorAction Stop
$byId = @{}
foreach ($process in $processes) {
    $byId[$process.ProcessId] = $process
}
if ($ExeName -notin $processes.Name) {
    throw "No running process named '$ExeName'."
}

$rows = foreach ($process in $processes) {
    if ($process.Name -ne 'msedgewebview2.exe') { continue }

    $child = $process
    $ancestor = $byId[$child.ParentProcessId]
    # A newer process can have the PID of an exited parent.
    while ($ancestor -and $ancestor.CreationDate -lt $child.CreationDate) {
        if ($ancestor.Name -eq $ExeName) {
            $type = if (!$process.CommandLine) { 'unknown' }
                elseif ($process.CommandLine -cmatch '\s--type=([^\s"]+)') { $Matches[1] }
                else { 'browser' }
            $commit = $process.PrivatePageCount
            # On Windows, Private Bytes is the process's private commit charge.
            [pscustomobject]@{ PID = $process.ProcessId; Type = $type; PrivateBytes = $commit; CommitBytes = $commit }
            break
        }
        $child = $ancestor
        $ancestor = $byId[$child.ParentProcessId]
    }
}

$rows | Sort-Object CommitBytes -Descending | Format-Table -AutoSize
$total = [uint64](($rows | Measure-Object CommitBytes -Sum).Sum)
"Total: $total private bytes / $total commit bytes"
