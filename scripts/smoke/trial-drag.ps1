param([string]$Into, [double]$X, [double]$Y, [string]$Picture)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  public delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public struct P { public int X; public int Y; }
  public static IntPtr Find(string cls, uint pid) { IntPtr f = IntPtr.Zero; EnumWindows((h,l)=>{ if(!IsWindowVisible(h)) return true; var c=new StringBuilder(200); GetClassName(h,c,200); uint p; GetWindowThreadProcessId(h,out p); var t=new StringBuilder(200); GetWindowText(h,t,200); if((cls==null||c.ToString()==cls)&&(pid==0||p==pid)&&t.Length>0){f=h;return false;} return true;}, IntPtr.Zero); return f; }
}
"@
[W]::SetProcessDPIAware() | Out-Null
$app = (Get-Process enodix | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1)
$h = $app.MainWindowHandle
Write-Host "app window $h $($app.MainWindowTitle)"
if ($Into -eq "probe") {
  [W]::SetCursorPos(300, 340) | Out-Null; [W]::mouse_event(1,1,1,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 300
  [W]::SetCursorPos(310, 350) | Out-Null; [W]::mouse_event(1,1,1,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 500
  $c = [System.Windows.Forms.Cursor]::Position; Write-Host "probe $($c.X) $($c.Y)"
  exit 0
}
Start-Process explorer.exe $Into
$e = [IntPtr]::Zero
for ($i=0; $i -lt 60 -and $e -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 500; $e = [W]::Find("CabinetWClass", 0) }
Write-Host "explorer window $e"
$s = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "screen $($s.Width)x$($s.Height)"
Start-Sleep 2
[W]::ShowWindow($e, 9) | Out-Null
[W]::SetWindowPos($e, [IntPtr](-1), $s.Width-420, 60, 420, 500, 0x40) | Out-Null
Start-Sleep 1
$p = New-Object W+P
[W]::ClientToScreen($h, [ref]$p) | Out-Null
$fx = [int]$X; $fy = [int]$Y; $tx = $s.Width-150; $ty = 420
Write-Host "from $fx,$fy to $tx,$ty"
[W]::SetCursorPos($fx, $fy) | Out-Null; Start-Sleep -Milliseconds 300
[W]::mouse_event(2,0,0,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 200
for ($i=1; $i -le 40; $i++) { [W]::SetCursorPos([int]($fx+($tx-$fx)*$i/40), [int]($fy+($ty-$fy)*$i/40)) | Out-Null; [W]::mouse_event(1,0,0,0,[IntPtr]::Zero); Start-Sleep -Milliseconds 40 }
Start-Sleep -Milliseconds 700
function Shot($n) { $b = New-Object System.Drawing.Bitmap $s.Width, $s.Height; $g=[System.Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0,0,0,0,$b.Size); $b.Save("$Picture-$n.png") }
Shot "over"
[W]::mouse_event(4,0,0,0,[IntPtr]::Zero)
Start-Sleep 5
Shot "after"
Get-ChildItem -Recurse $Into | ForEach-Object { Write-Host "$($_.FullName) $($_.Length)" }
Get-Process explorer -ErrorAction SilentlyContinue | Out-Null
[W]::SetWindowPos($e, [IntPtr]1, 0, 0, 0, 0, 0x13) | Out-Null
(New-Object -ComObject Shell.Application).Windows() | ForEach-Object { $_.Quit() }
