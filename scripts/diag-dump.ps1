# TEMPORARY DIAGNOSTIC (#439): remove before merge.
# Prints the thread stacks of the ssh.exe and conhost.exe started under the
# test process given (noninvasive cdb, Microsoft's public symbols).
param([int]$TestPid)
$cdb = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Debuggers' -Recurse -Filter cdb.exe -ErrorAction SilentlyContinue |
  Sort-Object { if ($_.FullName -match '\\arm64\\') { 0 } elseif ($_.FullName -match '\\x64\\') { 1 } else { 2 } } |
  Select-Object -First 1
"cdb: $($cdb.FullName)"
$all = Get-CimInstance Win32_Process
function Children($id) { $all | Where-Object { $_.ParentProcessId -eq $id } }
$queue = @(Children $TestPid)
$found = @()
while ($queue.Count -gt 0) {
  $p, $queue = $queue
  $found += $p
  $queue += @(Children $p.ProcessId)
}
foreach ($p in $found) {
  "=== $($p.Name) pid $($p.ProcessId) parent $($p.ParentProcessId): $($p.CommandLine)"
  if ($cdb -and ($p.Name -in @('ssh.exe', 'conhost.exe', 'OpenConsole.exe'))) {
    & $cdb.FullName -pv -p $p.ProcessId -y 'srv*C:\symbols*https://msdl.microsoft.com/download/symbols' -c '.reload /f ssh.exe; ~*kn 40; qd' 2>&1 |
      Select-String -NotMatch '^\s*$' | ForEach-Object { $_.Line }
  }
}
