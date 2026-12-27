# The installer check on a clean Windows (#139): run by
# scripts/sandbox-inside.ps1 inside Windows Sandbox, never on a computer of
# someone's (it ticks "Delete the application data" and empties the app's
# entries in Credential Manager).
#
#   sandbox-installer.ps1 -Old <older setup.exe> -New <setup.exe>
#
# 1. scripts/check-installer.ps1 as it is (install, upgrade, uninstall, a
#    passive upgrade in another folder; it puts everything back).
# 2. Then what only a throwaway Windows allows: install -New silently, start
#    the installed app and wait for its window, put two saved logins of the
#    app's and one of another program in Credential Manager, upgrade over
#    itself in passive mode as the updater would, then uninstall through the
#    uninstaller's window with "Delete the application data" ticked (driven
#    with UI Automation) and list what is left: the install folder, the
#    uninstall entry, the vendor keys, the shortcuts, the data folders, the
#    app's entries in Credential Manager (the other program's must stay) and
#    the uninstaller's copies in the temp folder.
#
# The exit code is 0 only if check-installer.ps1 passed and nothing of the
# app's is left.

param(
  [Parameter(Mandatory = $true)][string]$Old,
  [Parameter(Mandatory = $true)][string]$New,
  # The update-path check (#88), when given: the folder scripts/update-path-build.mjs
  # made, the mapped node.exe and the folder the check's server log goes to.
  [string]$UpdateFolder = "",
  [string]$Node = "",
  [string]$Out = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$tauri = Get-Content (Join-Path $root "src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
$product = $tauri.productName
$publisher = $tauri.bundle.publisher
$identifier = $tauri.identifier
# The former identifiers (#185), oldest first, as the core defines them;
# what a release keeps is under the oldest (the newer ones were never
# released).
$formerList = [regex]::Match((Get-Content (Join-Path $root "crates\core\src\data_folders\former_name.rs") -Raw), 'pub const FORMER_IDENTIFIERS: &\[&str\] = &\[([^\]]*)\];').Groups[1].Value
$formers = @([regex]::Matches($formerList, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
if ($formers.Count -eq 0) { throw "the core defines no FORMER_IDENTIFIERS" }
$former = $formers[0]
$install = Join-Path $env:LOCALAPPDATA $product
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$product"
$vendorKeys = @("HKCU:\Software\$publisher", "HKCU:\Software\$($former.Split('.')[1])") | Select-Object -Unique
$dataFolders = @(@($identifier) + $formers | ForEach-Object { (Join-Path $env:APPDATA $_), (Join-Path $env:LOCALAPPDATA $_) })
$problems = New-Object System.Collections.Generic.List[string]

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -Namespace Win32 -Name Box -MemberDefinition @'
[DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
'@
# Credential Manager as the app writes and reads it (a generic credential,
# kept for this computer): the login of 1b is written in the app's own
# format, so the move of its JSON is checked, not that of cmdkey's.
Add-Type -Namespace Win32 -Name Credentials -MemberDefinition @'
[StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
public struct CREDENTIAL {
  public uint Flags; public uint Type; public string TargetName; public string Comment;
  public long LastWritten; public uint CredentialBlobSize; public IntPtr CredentialBlob;
  public uint Persist; public uint AttributeCount; public IntPtr Attributes;
  public string TargetAlias; public string UserName;
}
[DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
static extern bool CredWriteW(ref CREDENTIAL credential, uint flags);
[DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
static extern bool CredReadW(string target, uint type, uint flags, out IntPtr credential);
[DllImport("advapi32.dll")]
static extern void CredFree(IntPtr buffer);
public static void Write(string target, string user, string comment, byte[] blob) {
  var credential = new CREDENTIAL { Type = 1, TargetName = target, Comment = comment, UserName = user, Persist = 2, CredentialBlobSize = (uint)blob.Length };
  credential.CredentialBlob = Marshal.AllocHGlobal(blob.Length);
  try {
    Marshal.Copy(blob, 0, credential.CredentialBlob, blob.Length);
    if (!CredWriteW(ref credential, 0)) { throw new System.ComponentModel.Win32Exception(); }
  } finally { Marshal.FreeHGlobal(credential.CredentialBlob); }
}
public static byte[] Read(string target) {
  IntPtr found;
  if (!CredReadW(target, 1, 0, out found)) { return null; }
  try {
    var credential = (CREDENTIAL)Marshal.PtrToStructure(found, typeof(CREDENTIAL));
    var blob = new byte[credential.CredentialBlobSize];
    Marshal.Copy(credential.CredentialBlob, blob, 0, blob.Length);
    return blob;
  } finally { CredFree(found); }
}
'@
$automation = [System.Windows.Automation.AutomationElement]

function Problem([string]$text) { $problems.Add($text); Write-Output "PROBLEM: $text" }

function Step([string]$text) { Write-Output ""; Write-Output "=== $text" }

function Elapsed($started) { [int]((Get-Date) - $started).TotalSeconds }

# A top-level window whose name matches, within $seconds, or $null.
function WaitWindow([string]$like, [int]$seconds) {
  $deadline = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $deadline) {
    $windows = $automation::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($window in $windows) { if ($window.Current.Name -like $like) { return $window } }
    Start-Sleep -Milliseconds 300
  }
  return $null
}

# A control of $window by its text (any type, & left out), with a window
# handle of its own, or $null.
function Control($window, [string]$name) {
  $all = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
  $all | Where-Object { ($_.Current.Name -replace '&', '') -eq $name -and $_.Current.NativeWindowHandle -ne 0 -and $_.Current.IsEnabled } | Select-Object -First 1
}

# Clicks a button as Windows does for a click (BM_CLICK, posted: the
# uninstaller's buttons start long work).
function Press($window, [string]$name, [int]$seconds = 20) {
  $deadline = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $deadline) {
    $button = Control $window $name
    if ($button) {
      [void][Win32.Box]::PostMessage([IntPtr]$button.Current.NativeWindowHandle, 0x00F5, [IntPtr]0, [IntPtr]0)
      return
    }
    Start-Sleep -Milliseconds 300
  }
  throw "no $name button in $($window.Current.Name): $(Texts $window)"
}

function Texts($window) {
  $all = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
  ($all | ForEach-Object { $_.Current.Name } | Where-Object { $_ }) -join " | "
}

function Run([string]$exe, [string]$arguments, [string]$what) {
  $started = Get-Date
  $process = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru -Wait
  Start-Sleep -Seconds 2
  while (Get-Process | Where-Object { $_.ProcessName -match '^(Un|Un_.*|Au_)$' -and $_.StartTime -ge $started }) { Start-Sleep -Milliseconds 500 }
  Write-Output ">>> $what : exit code $($process.ExitCode), $(Elapsed $started) s"
}

function CredentialEntries {
  & cmdkey.exe /list | Where-Object { $_ -match 'Target:' } | ForEach-Object { ($_ -replace '^\s*Target:\s*', '') -replace '^LegacyGeneric:target=', '' }
}

function Leftovers([string]$title) {
  Step $title
  $left = @()
  if (Test-Path $install) {
    $left += "install folder $install : $((Get-ChildItem $install -Recurse -Force | ForEach-Object { $_.FullName.Substring($install.Length + 1) }) -join ', ')"
  }
  if (Test-Path $uninstallKey) { $left += "uninstall entry $uninstallKey" }
  foreach ($key in $vendorKeys) {
    if (Test-Path $key) { $left += "vendor key $key : $((Get-ChildItem $key -Recurse | ForEach-Object Name) -join ', ') $((Get-ItemProperty $key -ErrorAction SilentlyContinue | Out-String) -replace '\s+', ' ')" }
  }
  foreach ($folder in $dataFolders) {
    if (Test-Path $folder) { $left += "data folder $folder : $((Get-ChildItem $folder -Force | ForEach-Object Name) -join ', ')" }
  }
  $links = @()
  $links += Get-ChildItem (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs") -Recurse -Filter "$product*.lnk" -ErrorAction SilentlyContinue
  $links += Get-ChildItem ([Environment]::GetFolderPath("Desktop")) -Filter "$product*.lnk" -ErrorAction SilentlyContinue
  foreach ($link in $links) { $left += "shortcut $($link.FullName)" }
  foreach ($entry in CredentialEntries) {
    if ($entry -like "$identifier*") { $left += "Credential Manager entry $entry" }
  }
  $temp = @(Get-ChildItem $env:TEMP -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^~nsu.*\.tmp$|^(Un|Un_.*|Au_)\.exe$' } | ForEach-Object Name)
  if ($temp.Count) { Write-Output "the uninstaller's files left in the temp folder (Windows' own clean-up removes them): $($temp -join ', ')" }
  if ($left.Count) { foreach ($item in $left) { Problem "left after the data-deleting uninstall: $item" } } else { Write-Output "nothing of $product is left" }
}

# --- 1. The installer check of #111 -------------------------------------------

Step "scripts/check-installer.ps1 -Old $Old -New $New"
$started = Get-Date
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "scripts\check-installer.ps1") -Old $Old -New $New
$checked = $LASTEXITCODE
Write-Output ">>> check-installer.ps1: exit code $checked, $(Elapsed $started) s"
if ($checked -ne 0) { Problem "check-installer.ps1 failed" }

# --- 1b. An upgrade over a version that kept its data in the roaming folder ----
#
# Up to 0.4.1 config backups, kept job results and the Python environment
# were in the roaming data folder; the first start of a later version moves
# them to the local one (#128). Here the older release is installed and
# started once, files are put where it kept them, the new release is
# installed over it and started, and every file must then be in the local
# folder, the same bytes, and gone from the roaming one. What stays in the
# roaming folder (the settings) must still be there.
#
# An older release from 0.9.0 on already keeps its data under the app's own
# name (#185), each thing in its place: the files are put there, and nothing
# may move or change.

# Every file below $folder: its path from there and its SHA-256.
# Every file under $folder with its hash; the mark of the kept runs'
# one-time clean-up (#94), which the first start writes in jobs\, left out.
function Tree([string]$folder) {
  if (-not (Test-Path $folder)) { return @() }
  @(Get-ChildItem $folder -Recurse -File -Force | Where-Object { $_.Name -ne ".secret-answers-cleaned" } | Sort-Object FullName | ForEach-Object {
      "$($_.FullName.Substring($folder.Length + 1)) $((Get-FileHash $_.FullName -Algorithm SHA256).Hash)"
    })
}

# Starts the installed app, waits for its window, leaves it $seconds, closes it.
function StartAndClose([string]$what, [int]$seconds) {
  $app = Join-Path $install "$product.exe"
  if (-not (Test-Path $app)) { throw "no $app ($what)" }
  $started = Get-Date
  $process = Start-Process -FilePath $app -PassThru
  $window = WaitWindow "$product*" 60
  if ($window) { Write-Output "$what shows its window after $(Elapsed $started) s" } else { Problem "$what showed no window within 60 s" }
  Start-Sleep -Seconds $seconds
  if (-not $process.HasExited) {
    $process.CloseMainWindow() | Out-Null
    if (-not $process.WaitForExit(10000)) { Stop-Process -Id $process.Id -Force; Write-Output "$what did not close on its window's close: ended" }
  }
  Start-Sleep -Seconds 2
}

try {
  Step "the data of an older version is whole after the first start of the new one (#128, #185)"
  # Up to 0.8.1 a release keeps its data under the former identifier; the new
  # one moves it under its own (#185), then the three of #128 from the
  # roaming folder to the local one.
  $roaming = Join-Path $env:APPDATA $identifier
  $local = Join-Path $env:LOCALAPPDATA $identifier
  $formerRoaming = Join-Path $env:APPDATA $former
  $formerLocal = Join-Path $env:LOCALAPPDATA $former
  Run $Old "/S" "install the older release silently"
  StartAndClose "the older release" 5
  # Which of the names the older release uses: the folders it made say so.
  $moves = (Test-Path $formerRoaming) -or (Test-Path $formerLocal)
  if (-not $moves -and -not (Test-Path $roaming) -and -not (Test-Path $local)) { throw "the older release made no data folder under $former or $identifier" }
  $oldName = if ($moves) { $former } else { $identifier }
  $oldRoaming = if ($moves) { $formerRoaming } else { $roaming }
  # Where the three of #128 are put.
  $oldData = if ($moves) { $formerRoaming } else { $local }
  Write-Output "the older release keeps its data under ${oldName}: $(if ($moves) { 'the new one must move it' } else { 'nothing may move' })"
  $settingsBefore = @(Get-ChildItem $oldRoaming -Force -ErrorAction SilentlyContinue | ForEach-Object Name)
  Write-Output "the older release left in ${oldRoaming}: $($settingsBefore -join ', ')"

  # What a version up to 0.4.1 kept there, made up: nested folders, a name
  # with a space and one outside ASCII, an empty file, a file of 3 MiB.
  $moved = @("configs", "jobs", "python")
  $seed = @{
    "configs\ws-1\core-sw1\2026-11-01_10-00-00.cfg" = "hostname core-sw1`r`n!`r`nend`r`n"
    "configs\ws-1\core-sw1\2026-11-02_10-00-00.cfg" = "hostname core-sw1`r`ninterface Gi0/1`r`n!`r`nend`r`n"
    "configs\ws-1\edge r2\2026-11-01_10-00-00.cfg"  = "hostname edge-r2`n"
    "configs\ws-1\z$([char]0xFC)rich-fw\latest.cfg"  = "set system host-name zurich`n"
    "jobs\ws-1\2026-11-03_09-00-00\run.yaml"        = "hosts: []`n"
    "jobs\ws-1\2026-11-03_09-00-00\output\r1.txt"   = "r1# show version`n"
    "jobs\ws-1\2026-11-03_09-00-00\output\empty.txt" = ""
    "python\pyvenv.cfg"                             = "home = C:\nowhere`n"
    "python\Lib\site-packages\marker.txt"           = "moved with the rest`n"
  }
  foreach ($path in $seed.Keys) {
    $file = Join-Path $oldData $path
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $file) | Out-Null
    [System.IO.File]::WriteAllText($file, $seed[$path], (New-Object System.Text.UTF8Encoding($false)))
  }
  $big = Join-Path $oldData "jobs\ws-1\2026-11-03_09-00-00\output\big.txt"
  $bytes = New-Object byte[] (3 * 1024 * 1024)
  (New-Object System.Random 128).NextBytes($bytes)
  [System.IO.File]::WriteAllBytes($big, $bytes)

  # And one thing that stays in the roaming folder: a trusted host key.
  New-Item -ItemType Directory -Force -Path $oldRoaming | Out-Null
  $oldKept = Join-Path $oldRoaming "known_hosts"
  $kept = Join-Path $roaming "known_hosts"
  [System.IO.File]::WriteAllText($oldKept, "[192.0.2.10]:22 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIDkjyJ0Q7mqyl3W7Xk9oQqk0dA4mS8pV0mJbq0dY3x7N`n", (New-Object System.Text.UTF8Encoding($false)))
  $keptHash = (Get-FileHash $oldKept -Algorithm SHA256).Hash
  # A vault file (its bytes only: the app opens it only when asked to
  # unlock it), and what the older release itself wrote there (its
  # preferences and state): every file of the roaming folder by its hash.
  [System.IO.File]::WriteAllBytes((Join-Path $oldRoaming "credentials.vault"), [byte[]](1..200 | ForEach-Object { $_ }))
  $roamingFiles = @(Get-ChildItem $oldRoaming -File -Force | Where-Object { $_.Name -notlike ".data-*.lock" } | ForEach-Object { "$($_.Name) $((Get-FileHash $_.FullName -Algorithm SHA256).Hash)" })
  Write-Output "files of ${oldRoaming}: $(($roamingFiles | ForEach-Object { $_.Split(' ')[0] }) -join ', ')"
  # A saved login, written as the older release writes one.
  $login = [System.Text.Encoding]::UTF8.GetBytes('{"scope":"ws-1","profile":{"name":"core","username":"noc","auth":{"kind":"password","password":"sandbox-test-only"},"enable_secret":null}}')
  [Win32.Credentials]::Write("${oldName}:ws-1:core", "noc", "Credential profile (written by the app; edit it there)", $login)
  $before = @{}
  foreach ($name in $moved) { $before[$name] = Tree (Join-Path $oldData $name) }
  Write-Output "put in ${oldData}: $(($moved | ForEach-Object { "$_ ($($before[$_].Count) files)" }) -join ', ')"
  # The older release itself, kept aside to be started after the move.
  $oldCopy = Join-Path $env:TEMP "older-release"
  Copy-Item $install $oldCopy -Recurse -Force

  # As the in-app updater runs the new installer (passive, `/UPDATE`).
  Run $New "/P /UPDATE" "install the new release over it as the updater does"
  # Where nothing has to move, an update that never happened would look like
  # one that kept everything.
  $newVersion = ([string](Get-Item $New).VersionInfo.ProductVersion).Trim()
  $installed = [string](Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue).DisplayVersion
  if (-not $newVersion -or $installed -ne $newVersion) { throw "the update did not happen: installed is '$installed', the new release is '$newVersion'" }
  Write-Output "installed version after the update: $installed"
  StartAndClose "the new release, first start" 8

  $movedLogin = [Win32.Credentials]::Read("${identifier}:ws-1:core")
  if ($null -eq $movedLogin) { Problem "the saved login is not under ${identifier}:ws-1:core after the first start" }
  elseif ([System.Convert]::ToBase64String($movedLogin) -ne [System.Convert]::ToBase64String($login)) { Problem "the saved login under $identifier is not the one written under $oldName" }
  else { Write-Output "the saved login is under ${identifier}:ws-1:core, the same bytes" }
  if ($null -ne [Win32.Credentials]::Read("${former}:ws-1:core")) { Problem "the saved login is still under ${former}:ws-1:core after the first start" }
  # The vault and the host keys by their bytes; what the app may rewrite
  # when it starts (its preferences, its state) by its presence.
  $roamingNow = @(Get-ChildItem $roaming -File -Force -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Name) $((Get-FileHash $_.FullName -Algorithm SHA256).Hash)" })
  foreach ($file in $roamingFiles) {
    $name = $file.Split(' ')[0]
    if ($name -in "credentials.vault", "known_hosts") {
      if ($file -notin $roamingNow) { Problem "$name is not in $roaming with the same bytes after the first start" }
    } elseif (-not (Test-Path (Join-Path $roaming $name))) { Problem "$name is not in $roaming after the first start" }
  }
  Write-Output "every file of the older release's roaming folder is in ${roaming}, the vault and known_hosts with the same bytes: $($roamingFiles.Count) files"

  foreach ($name in $moved) {
    $now = @(Tree (Join-Path $local $name))
    $old = Join-Path $roaming $name
    if (Compare-Object $before[$name] $now) {
      Problem "$name is not whole in $local after the first start: was $($before[$name].Count) files, is $($now.Count); differences: $((Compare-Object $before[$name] $now | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join '; ')"
    } elseif (Test-Path $old) {
      Problem "$name is in $local, the same bytes, but still in ${roaming} too: $((Get-ChildItem $old -Recurse -Force | ForEach-Object Name) -join ', ')"
    } else {
      Write-Output "$name is whole in ${local}: $($now.Count) files, the same bytes, none left in $roaming"
    }
  }
  # In place of each former folder, the note that says where the data went
  # (no such folder at all where nothing had to move).
  foreach ($folder in $formerRoaming, $formerLocal) {
    if (-not $moves) { if (Test-Path $folder) { Problem "$folder appeared, though the older release kept nothing there" } }
    elseif (Test-Path $folder -PathType Leaf) { Write-Output "$folder is the note: $((Get-Content $folder -Raw) -replace '\s+', ' ')" }
    elseif (Test-Path $folder) { Problem "$folder is still a folder after the first start: $((Get-ChildItem $folder -Force | ForEach-Object Name) -join ', ')" }
    else { Problem "$folder is gone, and no note stands in its place" }
  }
  if (-not (Test-Path $kept)) { Problem "known_hosts is not in $roaming after the first start" }
  elseif ((Get-FileHash $kept -Algorithm SHA256).Hash -ne $keptHash) { Problem "known_hosts in $roaming changed at the first start" }
  else { Write-Output "known_hosts stayed in $roaming, unchanged" }
  $settingsAfter = @(Get-ChildItem $roaming -Force -ErrorAction SilentlyContinue | ForEach-Object Name)
  # What the older release kept in its roaming folder is in the new one.
  $lost = @($settingsBefore | Where-Object { $_ -notin $moved -and $_ -notin $settingsAfter })
  if ($lost.Count) { Problem "gone from $roaming after the first start: $($lost -join ', ')" }
  Write-Output "in $roaming now: $($settingsAfter -join ', ')"
  Write-Output "in $local now: $((Get-ChildItem $local -Force -ErrorAction SilentlyContinue | ForEach-Object Name) -join ', ')"

  # A second start finds nothing to move and changes nothing.
  $settled = @{}
  foreach ($name in $moved) { $settled[$name] = Tree (Join-Path $local $name) }
  StartAndClose "the new release, second start" 5
  foreach ($name in $moved) {
    if (Compare-Object $settled[$name] (Tree (Join-Path $local $name))) { Problem "$name in $local changed at the second start" }
    if (Test-Path (Join-Path $roaming $name)) { Problem "$name is back in $roaming after the second start" }
  }
  Write-Output "a second start changed nothing"

  if ($moves) {
    # The older release started after the move: it cannot make its folder
    # where the note stands, so it must not begin again with empty folders;
    # nothing of the moved data changes.
    $movedNow = @{}
    foreach ($name in $moved) { $movedNow[$name] = Tree (Join-Path $local $name) }
    $oldApp = Join-Path $oldCopy "$product.exe"
    $started = Get-Date
    $process = Start-Process -FilePath $oldApp -PassThru
    $window = WaitWindow "$product*" 20
    Start-Sleep -Seconds 5
    $shown = if ($window) { "showed a window" } else { "showed no window within 20 s" }
    $ended = if ($process.HasExited) { "ended by itself, exit code $($process.ExitCode)" } else { "was still running" }
    Write-Output "the older release started after the move $shown and $ended after $(Elapsed $started) s"
    # What it says (0.8.1: WebView2 cannot use its folder, where the note
    # stands), then its message closed so that no later step meets it.
    $windows = $automation::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($other in $windows) {
      try {
        if ($other.Current.ClassName -eq "#32770" -and (Control $other "OK")) {
          Write-Output "the older release said: $(Texts $other)"
          Press $other "OK"
        }
      } catch {}
    }
    if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force }
    Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($oldCopy) } | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
    foreach ($folder in $formerRoaming, $formerLocal) {
      if (Test-Path $folder -PathType Container) { Problem "the older release made a folder at $folder after the move: $((Get-ChildItem $folder -Force | ForEach-Object Name) -join ', ')" }
      elseif (-not (Test-Path $folder -PathType Leaf)) { Problem "the note at $folder is gone after the older release started" }
    }
    foreach ($name in $moved) {
      if (Compare-Object $movedNow[$name] (Tree (Join-Path $local $name))) { Problem "$name in $local changed when the older release started" }
    }
    if ($null -eq [Win32.Credentials]::Read("${identifier}:ws-1:core")) { Problem "the saved login is gone after the older release started" }
    Write-Output "the older release found the notes, made no folder and changed none of the moved data"
  }
} catch {
  Problem "the data check stopped: $($_.Exception.Message)"
}

# --- 2. What only a throwaway Windows allows ---------------------------------

try {
  Step "install the new release silently, start the app"
  Run $New "/S" "install silently"
  $app = Join-Path $install "$product.exe"
  if (-not (Test-Path $app)) { throw "no $app after the install" }
  $started = Get-Date
  $process = Start-Process -FilePath $app -PassThru
  $window = WaitWindow "$product*" 60
  if ($window) {
    Write-Output "the installed app shows its window '$($window.Current.Name)' after $(Elapsed $started) s"
    Start-Sleep -Seconds 5
    $engine = @(Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'" | Where-Object { $_.ParentProcessId -eq $process.Id })
    Write-Output "its WebView2 browser processes: $($engine.Count)"
  } else {
    Problem "the installed app showed no window within 60 s (running: $(-not $process.HasExited))"
  }
  foreach ($folder in $dataFolders) {
    Write-Output "data folder $folder after the start: $(if (Test-Path $folder) { (Get-ChildItem $folder -Force | ForEach-Object Name) -join ', ' } else { 'none' })"
  }
  if (-not $process.HasExited) {
    $process.CloseMainWindow() | Out-Null
    if (-not $process.WaitForExit(10000)) { Stop-Process -Id $process.Id -Force; Write-Output "the app did not close on its window's close: ended" }
  }

  Step "saved logins in Credential Manager"
  # Test values: names as the app's keychain makes them (KeychainStore,
  # `<identifier>:<scope>:<name>` and `<identifier>.secret:<scope>:<name>`),
  # and one of another program, which must stay.
  & cmdkey.exe /generic:"${identifier}:installer-check:lab" /user:engineer /pass:sandbox-test-only | Out-Null
  & cmdkey.exe /generic:"${identifier}.secret:installer-check:token" /user:token /pass:sandbox-test-only | Out-Null
  & cmdkey.exe /generic:"another-program:keep-me" /user:someone /pass:sandbox-test-only | Out-Null
  Write-Output "entries now: $((CredentialEntries) -join ', ')"

  Step "upgrade over itself in passive mode (as the updater runs the installer)"
  Run $New "/P" "passive upgrade"

  Step "uninstall through its window, with Delete the application data ticked"
  $started = Get-Date
  # The binary's test variable left in the user's environment, naming the
  # other program's prefix: the uninstaller must not pass it on (its logins
  # must stay, checked below).
  $env:ENODIX_KEYCHAIN_PREFIX = "another-program"
  Start-Process -FilePath (Join-Path $install "uninstall.exe")
  Remove-Item Env:ENODIX_KEYCHAIN_PREFIX
  $window = WaitWindow "*Uninstall*" 60
  if (-not $window) { throw "the uninstaller's window did not show" }
  $mainHandle = $window.Current.NativeWindowHandle
  # Tauri's page adds the box with CreateWindowEx (a BUTTON with
  # BS_AUTOCHECKBOX) and reads it with BM_GETCHECK when the page is left:
  # it is found by its text and ticked with BM_SETCHECK.
  $box = $null
  $deadline = (Get-Date).AddSeconds(20)
  while (-not $box -and (Get-Date) -lt $deadline) {
    $all = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    $box = $all | Where-Object { $_.Current.Name -like "Also delete*" -and $_.Current.NativeWindowHandle -ne 0 } | Select-Object -First 1
    if (-not $box) { Start-Sleep -Milliseconds 300 }
  }
  if (-not $box) { throw "no box on the uninstaller's first page: $(Texts $window)" }
  Write-Output "the box says: $($box.Current.Name)"
  $handle = [IntPtr]$box.Current.NativeWindowHandle
  [void][Win32.Box]::SendMessage($handle, 0x00F1, [IntPtr]1, [IntPtr]0) # BM_SETCHECK
  Write-Output "ticked: $([Win32.Box]::SendMessage($handle, 0x00F0, [IntPtr]0, [IntPtr]0) -eq [IntPtr]1)" # BM_GETCHECK
  Press $window "Uninstall"
  # The keychain's clean-up says so in a message box when it fails.
  $deadline = (Get-Date).AddSeconds(120)
  $finished = $false
  while (-not $finished -and (Get-Date) -lt $deadline) {
    $windows = $automation::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($other in $windows) {
      try {
        if ($other.Current.ClassName -eq "#32770" -and $other.Current.NativeWindowHandle -ne $mainHandle -and (Control $other "OK")) {
          Problem "the uninstaller showed a message: $(Texts $other)"
          Press $other "OK"
        }
      } catch {}
    }
    try {
      $close = Control $window "Close"
      if ($close) {
        Write-Output "the uninstaller's last page: $(Texts $window)"
        [void][Win32.Box]::PostMessage([IntPtr]$close.Current.NativeWindowHandle, 0x00F5, [IntPtr]0, [IntPtr]0)
        $finished = $true
      }
    } catch { $finished = $true } # the window is gone
    Start-Sleep -Milliseconds 300
  }
  if (-not $finished) { Problem "the uninstaller did not finish within 120 s" }
  while (Get-Process | Where-Object { $_.ProcessName -match '^(Un|Un_.*|Au_)$' }) { Start-Sleep -Milliseconds 500 }
  Write-Output ">>> uninstalled through the window in $(Elapsed $started) s"

  Leftovers "what the uninstall with the data box ticked left"
  $entries = @(CredentialEntries)
  if ($entries -notcontains "another-program:keep-me") { Problem "the other program's Credential Manager entry is gone" }
  else { Write-Output "the other program's Credential Manager entry stayed" }
} catch {
  Problem "the sandbox checks stopped: $_"
}

# --- 3. The update path (#88) -------------------------------------------------
#
# Only with -UpdateFolder. An OLD copy (version 0.0.1) is installed; it was
# built, like the NEW one, with the public halves of two throwaway test keys
# (a release key and a spare key, #175) and the
# address https://localhost:<port>/latest.json (the release script's
# build-time settings, scripts/update-path-build.mjs), so the real
# keys are never involved. This Windows trusts a certificate made here for
# localhost, and the mapped Node serves the files over https
# (scripts/update-path-server.mjs).
#   a. The server offers an OLDER signed installer under version 99.0.0: the
#      app shows the notice, Install and restart fails on the signature's
#      version, and the installed copy stays at the old version.
#   b. The server offers the NEW installer, signed for its version: the same
#      click downloads it, checks the signature, runs the installer
#      passively, and the new version starts on its own.
#   c. The old copy again, offered the same NEW installer signed by the SPARE
#      key, as after the release key was lost (#175): it updates itself just
#      as in b.

if ($UpdateFolder) {
  $debugPort = 9334
  $webviewPolicy = "HKLM:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments"
  $served = Join-Path $UpdateFolder "served"
  $serverLog = Join-Path $Out "update-server.log"
  $serverProcess = $null
  $certificate = $null
  $drive = Join-Path $root "scripts\update-path-drive.mjs"

  function InstalledVersion { (Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue).DisplayVersion }

  # The app, started the way a user would; its DevTools port is opened
  # through the machine's WebView2 policy (every process here is elevated,
  # and WebView2 ignores the environment variable then, as in the smoke test).
  function StartInstalledApp([string]$what) {
    Write-Host "starting $what"
    # The app's own messages (it has no log file: they go to stderr) are kept
    # and shown when the check fails (ShowAppLogs).
    $script:appRuns++
    $script:appStdout = Join-Path $env:TEMP "app-$($script:appRuns).out"
    $script:appStderr = Join-Path $env:TEMP "app-$($script:appRuns).err"
    $script:appLogs += @($script:appStdout, $script:appStderr)
    $process = Start-Process -FilePath (Join-Path $install "$product.exe") -PassThru -RedirectStandardOutput $script:appStdout -RedirectStandardError $script:appStderr
    $window = WaitWindow "$product*" 60
    if ($window) { Write-Host "$what shows its window" } else { Problem "$what showed no window within 60 s" }
    return $process
  }

  $script:appRuns = 0
  $script:appLogs = @()
  function ShowAppLogs {
    foreach ($file in $script:appLogs) {
      $text = Get-Content $file -Raw -ErrorAction SilentlyContinue
      Write-Host "--- $file : $(if ($text) { "`n" + $text.TrimEnd() } else { 'empty' })"
    }
    foreach ($folder in $dataFolders) {
      if (Test-Path $folder) { Write-Host "--- data folder $folder : $((Get-ChildItem $folder -Recurse -File -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName.Substring($folder.Length + 1) }) -join ', ')" }
    }
  }

  function StopInstalledApp {
    Get-Process -Name $product -ErrorAction SilentlyContinue | ForEach-Object {
      $_.CloseMainWindow() | Out-Null
      if (-not $_.WaitForExit(10000)) { Stop-Process -Id $_.Id -Force }
    }
    Start-Sleep -Seconds 3
  }

  function Drive([string]$command) {
    # The driver runs with a deadline of its own (its steps are logged on
    # stderr); if it overruns, it is ended and what it logged is shown.
    $outFile = Join-Path $env:TEMP "drive-$command.out"
    $errFile = Join-Path $env:TEMP "drive-$command.err"
    Remove-Item $outFile, $errFile -ErrorAction SilentlyContinue
    Write-Host "driver: $command (deadline 150 s)"
    $driver = Start-Process -FilePath $Node -ArgumentList @($drive, $command, $debugPort) -PassThru -WindowStyle Hidden -RedirectStandardOutput $outFile -RedirectStandardError $errFile
    # Without the handle read before the process ends, ExitCode is $null in Windows PowerShell.
    $null = $driver.Handle
    $finished = $driver.WaitForExit(150000)
    if (-not $finished) { Stop-Process -Id $driver.Id -Force -ErrorAction SilentlyContinue }
    $said = (Get-Content $errFile -Raw -ErrorAction SilentlyContinue)
    if ($said) { Write-Host $said.TrimEnd() }
    if (-not $finished) { throw "update-path-drive.mjs $command did not end within 150 s (see its log above)" }
    if ($driver.ExitCode -ne 0) { throw "update-path-drive.mjs $command failed (exit code $($driver.ExitCode))" }
    return ((Get-Content $outFile) | Select-Object -Last 1 | ConvertFrom-Json)
  }

  # The installed old copy is offered the new release by $manifest and
  # installs it by itself.
  function UpdatesItself([string]$manifest) {
    Copy-Item (Join-Path $UpdateFolder $manifest) (Join-Path $served "latest.json") -Force
    $started = Get-Date
    $null = StartInstalledApp "the old copy"
    $notice = Drive "notice"
    Write-Output "the update notice: $($notice | ConvertTo-Json -Compress)"
    if ($notice.version -ne $info.newVersion -or -not $notice.install) { Problem "the notice was not an offer of $($info.newVersion): $($notice | ConvertTo-Json -Compress)" }
    $clicked = Drive "install"
    if ($clicked.error) { Problem "installing the update showed an error: $($clicked.error)" }
    $deadline = (Get-Date).AddSeconds(300)
    while ((InstalledVersion) -ne $info.newVersion -and (Get-Date) -lt $deadline) { Start-Sleep -Seconds 2 }
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Process | Where-Object { $_.ProcessName -match '^(Un|Un_.*|Au_)$' -or $_.ProcessName -like '*-setup' }) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    if (Get-Process | Where-Object { $_.ProcessName -match '^(Un|Un_.*|Au_)$' -or $_.ProcessName -like '*-setup' }) { Problem "the installer was still running 120 s after the version changed" }
    Write-Output "installed version: $(InstalledVersion), $(Elapsed $started) s after the start"
    if ((InstalledVersion) -ne $info.newVersion) { Problem "the old copy did not update itself to $($info.newVersion) (installed: '$(InstalledVersion)')" }
    # The installer starts the new version again, as the updater's restart does.
    $window = WaitWindow "$product*" 90
    $running = @(Get-Process -Name $product -ErrorAction SilentlyContinue)
    if (-not $window -or $running.Count -eq 0) { Problem "the new version did not start again after the update" } else { Write-Output "the new version started again by itself" }
    $fileVersion = (Get-Item (Join-Path $install "$product.exe")).VersionInfo.ProductVersion
    Write-Output "$product.exe is version $fileVersion"
    if ($fileVersion -notlike "$($info.newVersion)*") { Problem "$product.exe is version $fileVersion, not $($info.newVersion)" }
  }

  try {
    $info = Get-Content (Join-Path $UpdateFolder "update-test.json") -Raw | ConvertFrom-Json
    $oldInstaller = Join-Path $UpdateFolder $info.oldInstaller.Replace("/", "\")
    $port = $info.port

    Step "update path: a certificate for localhost, the release server and the WebView2 port"
    $password = ConvertTo-SecureString "update-path-test" -AsPlainText -Force
    $certificate = New-SelfSignedCertificate -DnsName localhost -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy Exportable -NotAfter (Get-Date).AddDays(2) -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.1")
    $pfx = Join-Path $UpdateFolder "localhost.pfx"
    $cer = Join-Path $UpdateFolder "localhost.cer"
    Export-PfxCertificate -Cert $certificate -FilePath $pfx -Password $password | Out-Null
    Export-Certificate -Cert $certificate -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    New-Item -ItemType Directory -Force $served | Out-Null
    Copy-Item (Join-Path $UpdateFolder "old") (Join-Path $served "old") -Recurse -Force
    Copy-Item (Join-Path $UpdateFolder "new") (Join-Path $served "new") -Recurse -Force
    Copy-Item (Join-Path $UpdateFolder "latest-forged.json") (Join-Path $served "latest.json") -Force
    $serverProcess = Start-Process -FilePath $Node -ArgumentList @((Join-Path $root "scripts\update-path-server.mjs"), $served, $port, $pfx, "update-path-test", $serverLog) -PassThru -WindowStyle Hidden
    $deadline = (Get-Date).AddSeconds(20)
    while (-not ((Test-Path $serverLog) -and (Get-Content $serverLog -Raw) -match "listening") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
    $answered = (Invoke-WebRequest -Uri "https://localhost:$port/latest.json" -UseBasicParsing).Content | ConvertFrom-Json
    Write-Output "the server answers over https with a certificate this Windows trusts: version $($answered.version)"
    New-Item -Path $webviewPolicy -Force | Out-Null
    New-ItemProperty -Path $webviewPolicy -Name "$product.exe" -Value "--remote-debugging-port=$debugPort" -Force | Out-Null

    if (Test-Path $install) { throw "an installation is there before the update check starts: $install" }
    Step "update path: install the old copy ($($info.oldVersion)) silently"
    Run $oldInstaller "/S" "install the old copy"
    Write-Output "installed version: $(InstalledVersion)"
    if ((InstalledVersion) -ne $info.oldVersion) { Problem "the old copy is version '$(InstalledVersion)', not $($info.oldVersion)" }

    Step "update path (a): an older signed installer offered as version $($info.forgedVersion) is refused"
    $null = StartInstalledApp "the old copy"
    $notice = Drive "notice"
    Write-Output "the update notice: $($notice | ConvertTo-Json -Compress)"
    if ($notice.version -ne $info.forgedVersion -or -not $notice.install) { Problem "the notice for the forged manifest was not an offer of $($info.forgedVersion): $($notice | ConvertTo-Json -Compress)" }
    $clicked = Drive "install"
    Write-Output "after Install and restart the window says: $($clicked.error)"
    # The plugin's own refusal (tauri-plugin-updater 2.14.1, SignedVersionMismatch): "The update was signed for version X but the update endpoint announced version Y".
    if (-not $clicked.error) { Problem "installing the forged update showed no error" }
    elseif ($clicked.error -notmatch "signed for version $([regex]::Escape($info.oldVersion))") { Problem "installing the forged update failed, but not on the signed version: $($clicked.error)" }
    Start-Sleep -Seconds 15
    Write-Output "installed version after the forged offer: $(InstalledVersion)"
    if ((InstalledVersion) -ne $info.oldVersion) { Problem "the forged offer changed the installed version to '$(InstalledVersion)'" }
    if (-not (Get-Process -Name $product -ErrorAction SilentlyContinue)) { Problem "the old copy is no longer running after the refused update" }
    StopInstalledApp

    Step "update path (b): the old copy updates itself to $($info.newVersion)"
    UpdatesItself "latest-good.json"
    $log = Get-Content $serverLog -Raw
    if ($log -notmatch "GET /new/") { Problem "the server never saw the new installer asked for" }

    Step "update path (c): the old copy updates itself to $($info.newVersion), signed by the spare key"
    StopInstalledApp
    Run (Join-Path $install "uninstall.exe") "/S" "uninstall the updated copy"
    Run $oldInstaller "/S" "install the old copy again"
    if ((InstalledVersion) -ne $info.oldVersion) { Problem "the old copy, installed again, is version '$(InstalledVersion)', not $($info.oldVersion)" }
    UpdatesItself "latest-spare.json"
    Write-Output "the server's log:`n$(Get-Content $serverLog -Raw)"
  } catch {
    Problem "the update path check stopped: $($_.Exception.Message)"
    try { ShowAppLogs } catch { Write-Host "the app's logs could not be shown: $($_.Exception.Message)" }
  } finally {
    # Each step on its own: one failing must not leave the others undone.
    try { StopInstalledApp } catch { Problem "cleanup: the app was not stopped: $($_.Exception.Message)" }
    try { if ($serverProcess) { Stop-Process -Id $serverProcess.Id -Force -ErrorAction SilentlyContinue } } catch { Problem "cleanup: the server was not stopped: $($_.Exception.Message)" }
    try { if (Test-Path (Join-Path $install "uninstall.exe")) { Run (Join-Path $install "uninstall.exe") "/S" "uninstall after the update check" } } catch { Problem "cleanup: the uninstall failed: $($_.Exception.Message)" }
    try { if ($certificate) { Remove-Item "Cert:LocalMachineRoot$($certificate.Thumbprint)" -ErrorAction SilentlyContinue } } catch { Problem "cleanup: the trusted certificate was not removed: $($_.Exception.Message)" }
    try { if ($certificate) { Remove-Item "Cert:LocalMachineMy$($certificate.Thumbprint)" -ErrorAction SilentlyContinue } } catch { Problem "cleanup: the certificate was not removed: $($_.Exception.Message)" }
    try { Remove-Item $webviewPolicy -Recurse -ErrorAction SilentlyContinue } catch { Problem "cleanup: the WebView2 policy was not removed: $($_.Exception.Message)" }
  }
}

Step "result"
if ($problems.Count) {
  Write-Output "$($problems.Count) problem(s):"
  foreach ($problem in $problems) { Write-Output "  $problem" }
  exit 1
}
Write-Output "the installer check passed on a clean Windows"
exit 0
