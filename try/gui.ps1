param([string]$exe, [string]$part = 'main')
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices;
public static class U {
  public delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern uint GetWindowDisplayAffinity(IntPtr h, out uint a);
  public struct R { public int l, t, r, b; }
}
'@
[U]::SetProcessDPIAware() | Out-Null
function Windows-Of($id) {
  $found = New-Object System.Collections.ArrayList
  [U]::EnumWindows({ param($h, $l) $p = 0; [U]::GetWindowThreadProcessId($h, [ref]$p) | Out-Null
    if ($p -eq $id) { $c = New-Object Text.StringBuilder 200; [U]::GetClassNameW($h, $c, 200) | Out-Null; $t = New-Object Text.StringBuilder 200; [U]::GetWindowTextW($h, $t, 200) | Out-Null
      $r = New-Object U+R; [U]::GetWindowRect($h, [ref]$r) | Out-Null; $a = 0; [U]::GetWindowDisplayAffinity($h, [ref]$a) | Out-Null
      $found.Add([pscustomobject]@{ H = $h; Class = "$c"; Title = "$t"; Shown = [U]::IsWindowVisible($h); X = $r.l; Y = $r.t; W = $r.r - $r.l; Hi = $r.b - $r.t; Affinity = $a }) | Out-Null }
    $true }, [IntPtr]::Zero) | Out-Null
  $found
}
function Shot($name) {
  Start-Sleep -Milliseconds 900
  $b = [Windows.Forms.SystemInformation]::VirtualScreen
  $i = New-Object Drawing.Bitmap $b.Width, $b.Height
  $g = [Drawing.Graphics]::FromImage($i); $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $i.Size)
  $i.Save("$PWD\$name.png", [Drawing.Imaging.ImageFormat]::Png)
  Write-Output "SHOT $name $($b.Width)x$($b.Height)"
}
function Keys($k) { [Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds 300 }
(Get-CimInstance Win32_OperatingSystem).Caption
if ($part -eq 'sign') {
  foreach ($net in 'instagram', 'messenger') {
    $i = New-Object Diagnostics.ProcessStartInfo (Resolve-Path "$exe\still-app.exe"), "--helper $net"
    $i.RedirectStandardInput = $true; $i.RedirectStandardOutput = $true; $i.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($i)
    for ($n = 0; $n -lt 15; $n++) { Start-Sleep 2; $w = Windows-Of $p.Id | Where-Object Class -eq 'still-sign-in'; if ($w.Title -match 'at \S') { break } }
    $w | Format-Table -AutoSize | Out-String -Width 200
    if ($p.HasExited) { Write-Output "exited $($p.ExitCode)" }
    Get-ChildItem "$env:LOCALAPPDATA\still" -ErrorAction SilentlyContinue | Out-String
    $p.StandardInput.Close(); Start-Sleep 3
    Write-Output "gone: $($p.HasExited), said: '$($p.StandardOutput.ReadToEnd())'"
  }
  exit 0
}
if ($part -eq 'again') {
  $app = Start-Process "$exe\still-app.exe" -PassThru; Start-Sleep 5
  "first:"; Windows-Of $app.Id | Where-Object { $_.Shown -and $_.Title -eq 'still' } | Format-Table -AutoSize | Out-String -Width 200
  Shot 'first'
  $n = Start-Process notepad -PassThru; Start-Sleep 3
  "behind:"; Windows-Of $app.Id | Where-Object { $_.Shown -and $_.Title -eq 'still' } | Format-Table -AutoSize | Out-String -Width 200
  $two = Start-Process "$exe\still-app.exe" -PassThru; Start-Sleep 3
  "second gone: $($two.HasExited) $($two.ExitCode)"
  "again:"; Windows-Of $app.Id | Where-Object { $_.Shown -and $_.Title -eq 'still' } | Format-Table -AutoSize | Out-String -Width 200
  # Let words and pictures be seen, and be in a screenshot.
  Keys ','; Shot 'panel-settings'; Keys '{ESC}'
  Keys '^{ENTER}'; Start-Sleep 1; Shot 'first-window'
  Keys 'w'; Shot 'link'
  Stop-Process $app, $n -ErrorAction SilentlyContinue
  Get-ChildItem "$env:LOCALAPPDATA\still" | Out-String
  exit 0
}
if ($part -eq 'terminal') {
  $t = Start-Process "$exe\still.exe" -ArgumentList '--demo' -PassThru
  Start-Sleep 5; Shot 'terminal'
  Keys '{ENTER}'; Keys '{ENTER}'
  Set-Clipboard "first line`r`nsecond line`r`nthird"
  Keys '^v'; Start-Sleep 1
  Shot 'pasted'
  Keys '{ENTER}'; Shot 'pasted2'
  Write-Output "terminal running: $(!$t.HasExited)"
  Stop-Process $t -ErrorAction SilentlyContinue
  exit 0
}
$app = Start-Process "$exe\still-app.exe" -ArgumentList '--demo', '--window' -PassThru
Start-Sleep 4
Windows-Of $app.Id | Where-Object Shown | Format-Table -AutoSize | Out-String -Width 200
Shot 'window'
Keys '{ENTER}'; Keys '{ENTER}'; Keys 'hello from Windows'; Keys '^a'; Shot 'selected'
Keys '^x'; Write-Output "clipboard: $(Get-Clipboard)"
Keys '{ESC}'; Keys '{ESC}'; Keys '?'; Shot 'help'; Keys '{ESC}'
Stop-Process $app; Start-Sleep 1

$app = Start-Process "$exe\still-app.exe" -ArgumentList '--demo' -PassThru
Start-Sleep 4
$all = Windows-Of $app.Id; $all | Format-Table -AutoSize | Out-String -Width 200
$tray = ($all | Where-Object Class -eq 'tray_icon_app' | Select-Object -First 1).H
function Tap { [U]::PostMessageW($tray, 6002, [IntPtr]::Zero, [IntPtr]0x201) | Out-Null; [U]::PostMessageW($tray, 6002, [IntPtr]::Zero, [IntPtr]0x202) | Out-Null }
Shot 'tray'
Tap; Start-Sleep 1; Windows-Of $app.Id | Where-Object Shown | Format-Table -AutoSize | Out-String -Width 200
Shot 'panel'
$w = Windows-Of $app.Id | Where-Object { $_.Shown -and $_.Title -eq 'still' } | Select-Object -First 1
if ($w) {
  # Drag the left edge out.
  [U]::SetForegroundWindow($w.H) | Out-Null
  [U]::SetCursorPos($w.X + 2, $w.Y + 100) | Out-Null; Start-Sleep -Milliseconds 200
  [U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 200
  for ($i = 0; $i -lt 8; $i++) { [U]::mouse_event(1, -20, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 60 }
  [U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 500
  Windows-Of $app.Id | Where-Object Shown | Format-Table -AutoSize | Out-String -Width 200
}
Keys '^{ENTER}'; Shot 'promoted'
Windows-Of $app.Id | Where-Object Shown | Format-Table -AutoSize | Out-String -Width 200
Keys ','; Shot 'settings'
[U]::PostMessageW($tray, 6002, [IntPtr]::Zero, [IntPtr]0x205) | Out-Null; Shot 'menu'
Keys '{ESC}'
Write-Output "running: $(!$app.HasExited)"
Stop-Process $app -ErrorAction SilentlyContinue
exit 0
