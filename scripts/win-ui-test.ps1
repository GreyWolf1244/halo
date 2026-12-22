<#
  Windows UI test on a real desktop (GitHub's windows runner has one).

  1. Pill: the "Halo pill" window must be visible, sized to the work area,
     and actually draw the pill (screenshot of the pill's spot differs from
     the same spot after Halo quits). It must still be there after the mouse
     hovers it (click-through toggling) and after the hotkey is pressed
     (with no models downloaded that shows the pill's error state).
  2. Key recording (Settings > Hold-to-talk key > Change): a real mouse click
     on Change, then a key, with Halo's own window in front, and again with
     another window in front. settings.json must hold the new key each time.
     Esc must cancel recording without changing the key.
  3. Dictation key (Right Alt held): with Halo's own window in front and with
     Notepad in front, the pill must enter its listening state (with no models
     that is the "Speech model not downloaded" error), exactly once per press.
     Then insertion into Halo's own onboarding test box: HALO_TEST_TRANSCRIPT
     makes dictation "hear" a fixed sentence without mic or model, and the
     box must end up holding it. Esc while held cancels (nothing inserted).
     Diagnostics (never fail the run): the same press with the page fallback
     off, with low-level hooks in another process installed before Halo and
     after Halo is in front, to show which hooks run while Halo is in front.
     (Dec 2026 on the runner: none run, Halo's included, unless a hook from
     another process was installed after Halo came to the front.)

  Usage: scripts/win-ui-test.ps1 -Exe path\to\halo.exe -Out screens [-Only pill|keys|dict]
  Exit code 0 = every check passed. Prints a diagnostic table either way.
#>
param(
  [Parameter(Mandatory = $true)][string]$Exe,
  [string]$Out = "screens",
  [string]$Only = "",
  [int]$KeyDelayMs = 700,
  [switch]$NoFail
)
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
Add-Type -AssemblyName System.Drawing

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class W {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool GetLayeredWindowAttributes(IntPtr h, out uint key, out byte alpha, out uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  public static List<IntPtr> Windows(uint pid) {
    var list = new List<IntPtr>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid) list.Add(h); return true; }, IntPtr.Zero);
    return list;
  }
  public static string Text(IntPtr h) { var s = new StringBuilder(256); GetWindowText(h, s, 256); return s.ToString(); }
  public static string Cls(IntPtr h) { var s = new StringBuilder(256); GetClassName(h, s, 256); return s.ToString(); }
  public static uint Pid(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
  public static void Click(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(80); mouse_event(2, 0, 0, 0, UIntPtr.Zero); System.Threading.Thread.Sleep(60); mouse_event(4, 0, 0, 0, UIntPtr.Zero); }
  public static void Key(byte vk, bool down, bool ext) { keybd_event(vk, (byte)MapVirtualKey(vk, 0), (uint)((down ? 0 : 2) | (ext ? 1 : 0)), UIntPtr.Zero); }
  public static void Tap(byte vk, bool ext, int holdMs) { Key(vk, true, ext); System.Threading.Thread.Sleep(holdMs); Key(vk, false, ext); }
}
"@
[W]::SetProcessDPIAware() | Out-Null

$fails = New-Object System.Collections.ArrayList
function Check($ok, $what) {
  if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; [void]$fails.Add($what) }
}

$dataDir = Join-Path $env:APPDATA "app.halo.dictation"
$settingsPath = Join-Path $dataDir "settings.json"

function Seed() {
  New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
  # Onboarded (so Settings opens straight away), Right Alt, no models.
  '{ "onboarded": true, "user_name": "CI", "hotkey_vk": 165, "hotkey_mods": 0 }' | Set-Content -Encoding UTF8 $settingsPath
}
function HotkeyVk() { (Get-Content $settingsPath -Raw | ConvertFrom-Json).hotkey_vk }

function Dump($p, $tag) {
  Write-Host "--- windows of halo ($tag) ---"
  foreach ($h in [W]::Windows([uint32]$p.Id)) {
    $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
    $ex = [W]::GetWindowLong($h, -20)
    $k = 0; $a = 0; $f = 0; $lay = [W]::GetLayeredWindowAttributes($h, [ref]$k, [ref]$a, [ref]$f)
    "{0,-12} vis={1,-5} rect={2},{3} {4}x{5} ex=0x{6:X8} layeredAttrs={7}(alpha={8},flags={9}) title='{10}'" -f [W]::Cls($h), [W]::IsWindowVisible($h), $r.L, $r.T, ($r.R - $r.L), ($r.B - $r.T), $ex, $lay, $a, $f, [W]::Text($h) | Write-Host
  }
}
function Pill($p) { [W]::Windows([uint32]$p.Id) | Where-Object { [W]::Text($_) -eq "Halo pill" } | Select-Object -First 1 }
function Main($p) { [W]::Windows([uint32]$p.Id) | Where-Object { [W]::Text($_) -eq "Halo" -and [W]::IsWindowVisible($_) } | Select-Object -First 1 }

function Shot($name) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size)
  $g.Dispose()
  $bmp.Save((Join-Path $Out "$name.png"))
  return $bmp
}
Add-Type -AssemblyName System.Windows.Forms

# The idle pill sits centred on the bottom edge of the work area, 14 px in.
function PillBox() {
  $wa = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
  $cx = [int]($wa.Left + $wa.Width / 2)
  return @{ X = $cx - 70; Y = $wa.Bottom - 70; W = 140; H = 66; CX = $cx; CY = $wa.Bottom - 14 - 15 }
}
function PixDiff($a, $b, $box) {
  $n = 0; $tot = 0
  for ($x = $box.X; $x -lt $box.X + $box.W; $x += 2) {
    for ($y = $box.Y; $y -lt $box.Y + $box.H; $y += 2) {
      $p = $a.GetPixel($x, $y); $q = $b.GetPixel($x, $y); $tot++
      if ([Math]::Abs($p.R - $q.R) + [Math]::Abs($p.G - $q.G) + [Math]::Abs($p.B - $q.B) -gt 30) { $n++ }
    }
  }
  return [double]$n / $tot
}

$script:launches = 0
function Launch($extra = @{}) {
  Get-Process halo -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep -Milliseconds 500
  foreach ($k in "HALO_NO_PAGE_KEYS", "HALO_TEST_TRANSCRIPT") { Remove-Item "env:$k" -ErrorAction SilentlyContinue }
  $env:HALO_START_PAGE = "settings"
  $env:HALO_DEBUG_KEYS = "1"
  foreach ($k in $extra.Keys) { Set-Item "env:$k" $extra[$k] }
  if ($extra.Count) { Write-Host ("launch {0}: {1}" -f ($script:launches + 1), (($extra.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join ' ')) }
  $script:launches++
  $script:errlog = Join-Path (Resolve-Path $Out) "halo-stderr-$($script:launches).log"
  $p = Start-Process -FilePath $Exe -PassThru -RedirectStandardError $script:errlog
  Start-Sleep -Seconds 14
  # A cold first start can take longer: wait for the pill and the main window.
  for ($i = 0; $i -lt 40 -and -not ((Pill $p) -and (Main $p)); $i++) { Start-Sleep -Milliseconds 750 }
  if ($i -gt 0) { Start-Sleep -Seconds 3; Write-Host "launch $($script:launches): waited $([int]($i * 0.75)) s more for Halo's windows" }
  return $p
}

# Settings > Hold-to-talk key > Change. A real mouse click at the button's
# spot (UI Automation into WebView2 hangs on the runner). The button is the
# right-hand control of the first Settings row: at 1024x768 the window sits at
# 0,0 and Change is at (924, 252) - measured from a screenshot - so it is
# placed relative to the window's right edge and top.
function ClickChange($p) {
  $h = Main $p
  if (-not $h) { return $false }
  $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
  $x = [Math]::Min($r.R, [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Width) - 100
  [W]::Click([int]$x, [int]($r.T + 252))
  return $true
}
# Halo's stderr so far (the file stays open by Halo; read it shared).
function LogText() {
  try {
    $fs = [System.IO.File]::Open($script:errlog, 'Open', 'Read', 'ReadWrite')
    $sr = New-Object System.IO.StreamReader($fs)
    $t = $sr.ReadToEnd(); $sr.Close(); return $t
  } catch { return "" }
}
function WaitLog($pattern, $ms = 8000) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $ms) { $m = [regex]::Match((LogText), $pattern); if ($m.Success) { return $m }; Start-Sleep -Milliseconds 200 }
  return $null
}
function WaitLogAfter($pos, $pattern, $ms = 8000) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($sw.ElapsedMilliseconds -lt $ms) { $t = LogText; if ($t.Length -gt $pos -and $t.Substring($pos) -match $pattern) { return $true }; Start-Sleep -Milliseconds 200 }
  return $false
}
# Click Halo's own title bar so its window is really in front (no control there).
function HaloInFront($p) {
  $h = Main $p
  if (-not $h) { return $false }
  $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
  [W]::Click([int](($r.L + [Math]::Min($r.R, 1000)) / 2), [int]($r.T + 16))
  Start-Sleep -Milliseconds 600
  return ([W]::Pid([W]::GetForegroundWindow()) -eq $p.Id)
}
# Hold Right Alt for $ms and return what Halo logged during the press.
function HoldDictKey($ms = 900, $shotName = "") {
  $before = (LogText).Length
  [W]::Key(0xA5, $true, $true)
  Start-Sleep -Milliseconds ([Math]::Min(500, $ms))
  if ($shotName) { Shot $shotName | Out-Null }
  Start-Sleep -Milliseconds ([Math]::Max(0, $ms - 500))
  [W]::Key(0xA5, $false, $true)
  Start-Sleep -Milliseconds 1500
  $t = LogText
  return $t.Substring([Math]::Min($before, $t.Length))
}
function Summ($t) {
  $hook = ([regex]::Matches($t, "\[halo\] hook: vk=0xa5")).Count
  $down = ([regex]::Matches($t, "dictation key down from (Hook|Page)\r?\n")).Count
  $src = ([regex]::Matches($t, "dictation key down from (\w+)\r?\n") | ForEach-Object { $_.Groups[1].Value }) -join ','
  $ign = ([regex]::Matches($t, "ignored")).Count
  return @{ Hook = $hook; Downs = $down; Src = $src; Ignored = $ign; NoModel = ($t -match 'Speech model not downloaded'); Listening = ($t -match '"phase":"listening"') }
}
function OtherWindowInFront() {
  # A plain window of another process, clicked so it is really in front.
  $n = Start-Process notepad -PassThru
  Start-Sleep -Seconds 2
  $h = $null
  for ($i = 0; $i -lt 10 -and -not $h; $i++) { $h = [W]::Windows([uint32]$n.Id) | Where-Object { [W]::IsWindowVisible($_) } | Select-Object -First 1; if (-not $h) { Start-Sleep -Milliseconds 400 } }
  if (-not $h) {
    # Windows 11 notepad hands off to another process; take whatever notepad window is up.
    $np = Get-Process notepad -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($np) { $h = [W]::Windows([uint32]$np.Id) | Where-Object { [W]::IsWindowVisible($_) } | Select-Object -First 1 }
  }
  if ($h) { $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null; [W]::Click([int](($r.L + $r.R) / 2), [int](($r.T + $r.B) / 2)) }
  Start-Sleep -Milliseconds 600
}

# Diagnostics: a second low-level keyboard hook in another process, installed
# before any Halo starts (so it is last in the hook chain), logging every key
# and the foreground process. It shows whether keys reach low-level hooks at
# all while Halo's window is in front.
$extLog = Join-Path (Resolve-Path $Out) "ext-hook.log"
$extPs = Join-Path (Resolve-Path $Out) "ext-hook.ps1"
@'
param($LogPath)
Add-Type -TypeDefinition @"
using System; using System.IO; using System.Runtime.InteropServices;
public static class ExtHook {
  public delegate IntPtr Proc(int c, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern IntPtr SetWindowsHookEx(int id, Proc p, IntPtr h, uint t);
  [DllImport("user32.dll")] static extern IntPtr CallNextHookEx(IntPtr h, int c, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern int GetMessage(out MSG m, IntPtr h, uint a, uint b);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetModuleHandle(string n);
  [StructLayout(LayoutKind.Sequential)] public struct MSG { public IntPtr h; public uint m; public IntPtr w; public IntPtr l; public uint t; public int x; public int y; }
  static Proc keep; static string path;
  public static void Run(string p) {
    path = p; keep = Hook;
    IntPtr hk = SetWindowsHookEx(13, keep, GetModuleHandle(null), 0);
    File.AppendAllText(path, "ext-hook: installed " + (hk != IntPtr.Zero) + "\r\n");
    MSG m; while (GetMessage(out m, IntPtr.Zero, 0, 0) > 0) {}
  }
  static IntPtr Hook(int c, IntPtr w, IntPtr l) {
    if (c >= 0) {
      int vk = Marshal.ReadInt32(l); uint pid; GetWindowThreadProcessId(GetForegroundWindow(), out pid);
      try { File.AppendAllText(path, string.Format("ext-hook: vk=0x{0:x2} msg=0x{1:x4} fg_pid={2}\r\n", vk, w.ToInt64(), pid)); } catch {}
    }
    return CallNextHookEx(IntPtr.Zero, c, w, l);
  }
}
"@
[ExtHook]::Run($LogPath)
'@ | Set-Content -Encoding UTF8 $extPs
$ext = $null
try { $ext = Start-Process powershell -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $extPs, $extLog -PassThru -WindowStyle Hidden; Start-Sleep -Seconds 4 } catch { Write-Host "ext hook: $_" }
function ExtSince($n) { if (Test-Path $extLog) { $l = @(Get-Content $extLog); return @($l | Select-Object -Skip $n) } else { return @() } }
function ExtCount() { if (Test-Path $extLog) { return @(Get-Content $extLog).Count } else { return 0 } }

Seed
$p = Launch
Dump $p "after launch"

if ($Only -ne "keys") {
  $pill = Pill $p
  Check ($pill -ne $null) "pill window exists"
  if ($pill) {
    Check ([W]::IsWindowVisible($pill)) "pill window is visible"
    $r = New-Object W+RECT; [W]::GetWindowRect($pill, [ref]$r) | Out-Null
    Check ((($r.R - $r.L) -gt 200) -and (($r.B - $r.T) -gt 200)) "pill window covers the work area ($($r.R - $r.L)x$($r.B - $r.T))"
  }
  # Minimize the main window so the pill's spot shows the desktop behind it,
  # the same as after Halo quits (the reference screenshot).
  function HideMain() { $m = Main $p; if ($m) { [W]::ShowWindow($m, 6) | Out-Null }; Start-Sleep -Milliseconds 700 }
  HideMain
  $box = PillBox
  [W]::SetCursorPos(5, 5) | Out-Null
  Start-Sleep -Milliseconds 600
  $with = Shot "win-pill-idle"
  # Hover the pill (click-through switches off under the cursor), then move away.
  [W]::SetCursorPos($box.CX, $box.CY) | Out-Null
  Start-Sleep -Milliseconds 900
  $hover = Shot "win-pill-hover"
  [W]::SetCursorPos(5, 5) | Out-Null
  Start-Sleep -Milliseconds 900
  if ($pill) { Check ([W]::IsWindowVisible($pill)) "pill window still visible after hover" }
  $after = Shot "win-pill-after-hover"
  # Hotkey (Right Alt) with no models: the pill shows its error state.
  [W]::Tap(0xA5, $true, 700)
  Start-Sleep -Milliseconds 400
  HideMain   # the hotkey with no models opens Halo > Models
  $err = Shot "win-pill-hotkey"
  if ($pill) { Check ([W]::IsWindowVisible($pill)) "pill window visible after the hotkey" }
  Dump $p "after hover + hotkey"

  if ($true) {
    Get-Process halo -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Seconds 2
    $without = Shot "win-pill-none"
    $d1 = PixDiff $with $without $box; $d2 = PixDiff $hover $without $box; $d3 = PixDiff $after $without $box; $d4 = PixDiff $err $without $box
    Write-Host ("pill spot changed pixels: idle {0:P1}, hover {1:P1}, after hover {2:P1}, hotkey {3:P1}" -f $d1, $d2, $d3, $d4)
    Check ($d1 -gt 0.05) "pill is drawn (idle)"
    Check ($d3 -gt 0.05) "pill is drawn after hover"
    Check ($d4 -gt 0.05) "pill is drawn after the hotkey (error state)"
  }
}

if ($Only -ne "pill") {
  Seed
  $p = Launch
  # A: Halo in front. Click Change, press F8.
  Check (ClickChange $p) "found and clicked Settings > Change"
  Start-Sleep -Milliseconds $KeyDelayMs
  Shot "win-keys-recording" | Out-Null
  $fg = [W]::GetForegroundWindow()
  Write-Host ("foreground after click: pid {0} '{1}' (halo pid {2})" -f [W]::Pid($fg), [W]::Text($fg), $p.Id)
  [W]::Tap(0x77, $false, 60)
  Start-Sleep -Milliseconds 1500
  Shot "win-keys-focused" | Out-Null
  Check ((HotkeyVk) -eq 0x77) "records F8 with Halo's window in front (got $(HotkeyVk))"

  # B: Left Alt alone with Halo in front.
  ClickChange $p | Out-Null
  Start-Sleep -Milliseconds 700
  [W]::Tap(0xA4, $false, 80)
  Start-Sleep -Milliseconds 1500
  Check ((HotkeyVk) -eq 0xA4) "records Left Alt with Halo's window in front (got $(HotkeyVk))"
  $fg = [W]::GetForegroundWindow()
  Write-Host ("foreground after Alt: pid {0} '{1}'" -f [W]::Pid($fg), [W]::Text($fg))

  # C: Esc cancels (key stays Left Alt).
  ClickChange $p | Out-Null
  Start-Sleep -Milliseconds 700
  [W]::Tap(0x1B, $false, 60)
  Start-Sleep -Milliseconds 1000
  [W]::Tap(0x78, $false, 60)   # F9 after cancelling must not be recorded
  Start-Sleep -Milliseconds 1200
  Check ((HotkeyVk) -eq 0xA4) "Esc cancels recording (got $(HotkeyVk))"

  # D: another window in front. Click Change, then focus Notepad, press F9.
  ClickChange $p | Out-Null
  Start-Sleep -Milliseconds 500
  OtherWindowInFront
  $fg = [W]::GetForegroundWindow()
  Write-Host ("foreground before F9: pid {0} '{1}'" -f [W]::Pid($fg), [W]::Text($fg))
  [W]::Tap(0x78, $false, 60)
  Start-Sleep -Milliseconds 1500
  Check ((HotkeyVk) -eq 0x78) "records F9 with another window in front (got $(HotkeyVk))"
  Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force
  Shot "win-keys-end" | Out-Null
  Dump $p "end"
  Get-Process halo -ErrorAction SilentlyContinue | Stop-Process -Force
}

if ($Only -ne "pill" -and $Only -ne "keys") {
  $diag = New-Object System.Collections.ArrayList
  # Diagnostics first (never fail): Halo in front, page fallback off.
  foreach ($case in @(
      @{ name = "hook only (page fallback off)"; env = @{ HALO_NO_PAGE_KEYS = "1" } },
      @{ name = "hook only, plus a hook in another process installed after Halo is in front"; env = @{ HALO_NO_PAGE_KEYS = "1" }; late = $true })) {
    Seed
    $p = Launch $case.env
    $front = HaloInFront $p
    $late = $null; $lateLog = Join-Path (Resolve-Path $Out) "ext-hook-late.log"
    if ($case.late) {
      $late = Start-Process powershell -ArgumentList "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $extPs, $lateLog -PassThru -WindowStyle Hidden
      Start-Sleep -Seconds 5
      $front = $front -and ([W]::Pid([W]::GetForegroundWindow()) -eq $p.Id)
    }
    $e0 = ExtCount
    $t = HoldDictKey 900
    $s = Summ $t
    $ex = ExtSince $e0
    $extA5 = @($ex | Where-Object { $_ -match "vk=0xa5" }).Count
    $extFg = (@($ex | Where-Object { $_ -match "vk=0xa5" } | ForEach-Object { if ($_ -match "fg_pid=(\d+)") { $matches[1] } }) | Select-Object -Unique) -join ','
    $lateA5 = ""
    if ($late) { Stop-Process -Id $late.Id -Force -ErrorAction SilentlyContinue; $lateA5 = "; hook installed after Halo in front saw Right Alt $(@(Get-Content $lateLog -ErrorAction SilentlyContinue | Where-Object { $_ -match 'vk=0xa5' }).Count)x ($(@(Get-Content $lateLog -ErrorAction SilentlyContinue).Count) lines)" }
    $line = "DIAG  {0}: halo in front={1}; halo hook saw Right Alt {2}x; dictation downs {3} ({4}); hook installed before Halo saw Right Alt {5}x (fg {6}, halo {7}){8}" -f $case.name, $front, $s.Hook, $s.Downs, $s.Src, $extA5, $extFg, $p.Id, $lateA5
    Write-Host $line; [void]$diag.Add($line)
  }

  # A: Halo's own window in front: the pill enters its listening state (no models: "Speech model not downloaded"), once.
  Seed
  $p = Launch
  Check (HaloInFront $p) "dictation: Halo's window is in front"
  Start-Sleep -Milliseconds 400
  $box = PillBox
  $pre = Shot "win-dict-halo-before"
  $t = HoldDictKey 900 "win-dict-halo-held"
  $held = [System.Drawing.Image]::FromFile((Join-Path (Resolve-Path $Out) "win-dict-halo-held.png"))
  $s = Summ $t
  Write-Host ("Halo in front: hook saw Right Alt {0}x, dictation downs {1} from [{2}], ignored dupes {3}, pill changed {4:P1}" -f $s.Hook, $s.Downs, $s.Src, $s.Ignored, (PixDiff $pre $held $box))
  Check ($s.Downs -eq 1) "dictation key with Halo in front starts exactly one dictation (got $($s.Downs) from [$($s.Src)])"
  Check ($s.NoModel -or $s.Listening) "pill enters its listening / 'Speech model not downloaded' state with Halo in front"
  Check ((PixDiff $pre $held $box) -gt 0.05) "pill changes on screen while the key is held (Halo in front)"
  $held.Dispose()

  # B: Notepad in front, same press.
  OtherWindowInFront
  $fg = [W]::GetForegroundWindow()
  Write-Host ("foreground: pid {0} '{1}'" -f [W]::Pid($fg), [W]::Text($fg))
  Check ([W]::Pid($fg) -ne $p.Id) "dictation: another window is in front"
  $t = HoldDictKey 900 "win-dict-notepad-held"
  $s = Summ $t
  Write-Host ("Notepad in front: hook saw Right Alt {0}x, dictation downs {1} from [{2}]" -f $s.Hook, $s.Downs, $s.Src)
  Check ($s.Downs -eq 1) "dictation key with Notepad in front starts exactly one dictation (got $($s.Downs) from [$($s.Src)])"
  Check ($s.NoModel -or $s.Listening) "pill enters its listening / 'Speech model not downloaded' state with Notepad in front"
  Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force

  # C: insertion into Halo's own focused field (onboarding's first-dictation box).
  New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
  '{ "onboarded": false, "user_name": "CI", "hotkey_vk": 165, "hotkey_mods": 0 }' | Set-Content -Encoding UTF8 $settingsPath
  $phrase = "hello from the halo test"
  $p = Launch @{ HALO_TEST_TRANSCRIPT = $phrase; HALO_START_PAGE = "onboarding:first" }
  $m = WaitLog "page: obox (-?\d+) (-?\d+) (\d+) (\d+) dpr ([\d.]+)" 12000
  Check ($m -ne $null) "onboarding's first-dictation box is shown"
  if ($m) {
    $h = Main $p
    $pt = New-Object W+POINT; [W]::ClientToScreen($h, [ref]$pt) | Out-Null
    $dpr = [double]$m.Groups[5].Value
    $cx = $pt.X + [int](([double]$m.Groups[1].Value + [double]$m.Groups[3].Value / 2) * $dpr)
    $cy = $pt.Y + [int](([double]$m.Groups[2].Value + [double]$m.Groups[4].Value / 2) * $dpr)
    [W]::Click($cx, $cy)
    Start-Sleep -Milliseconds 700
    Check ([W]::Pid([W]::GetForegroundWindow()) -eq $p.Id) "insert test: Halo's window is in front"
    $pos = (LogText).Length
    $t = HoldDictKey 900 "win-dict-onboarding-held"
    WaitLogAfter $pos '"phase":"inserted"' 10000 | Out-Null
    Start-Sleep -Milliseconds 1500
    Check (-not ((LogText).Substring($pos) -match '"latched":true')) "a 0.9 s hold in Halo's window counts as a hold, not a hands-free tap"
    Shot "win-dict-onboarding-inserted" | Out-Null
    $s = Summ $t
    $all = LogText
    $vals = [regex]::Matches($all, 'page: obox value "(.*)"') | ForEach-Object { $_.Groups[1].Value }
    $last = if ($vals) { @($vals)[-1] } else { "" }
    Write-Host ("insert into Halo's box: downs {0} from [{1}], box now '{2}'" -f $s.Downs, $s.Src, $last)
    Check ($s.Downs -eq 1) "insert test: one dictation from one press (got $($s.Downs))"
    Check ($all -match '"phase":"inserted"') "insert test: pipeline reports the text inserted"
    Check ($last -match [regex]::Escape($phrase)) "dictation lands in Halo's own onboarding box (box: '$last')"

    # D: Esc cancels: a quick tap starts hands-free dictation, Esc stops it, nothing more is inserted.
    # (Not Esc while Right Alt is held: with Alt down that is Windows' own Alt+Esc window switch.)
    $before = (LogText).Length
    [W]::Tap(0xA5, $true, 120)
    $lat = WaitLogAfter $before '"latched":true' 5000
    Start-Sleep -Milliseconds 500
    Check $lat "a quick tap with Halo in front starts hands-free dictation"
    [W]::Tap(0x1B, $false, 60)
    Start-Sleep -Milliseconds 2500
    $t = (LogText).Substring($before)
    $vals = [regex]::Matches((LogText), 'page: obox value "(.*)"') | ForEach-Object { $_.Groups[1].Value }
    $last2 = if ($vals) { @($vals)[-1] } else { "" }
    Check ($t -match '"cancelled":true') "Esc cancels a dictation with Halo in front"
    Check (-not ($t -match '"phase":"inserted"') -and $last2 -eq $last) "nothing inserted after Esc (box: '$last2')"
  }
  Get-Process halo -ErrorAction SilentlyContinue | Stop-Process -Force
  Write-Host ""
  $diag | ForEach-Object { Write-Host $_ }
}

if ($ext) { Stop-Process -Id $ext.Id -Force -ErrorAction SilentlyContinue }
if (Test-Path $extLog) { Write-Host "--- other-process hook: $(@(Get-Content $extLog).Count) lines; first: $(@(Get-Content $extLog)[0])" }
Get-Process halo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
Get-ChildItem (Join-Path $Out "halo-stderr-*.log") -ErrorAction SilentlyContinue | ForEach-Object {
  Write-Host "--- $($_.Name) ([halo] lines)"
  Get-Content $_.FullName | Where-Object { $_ -like "*[[]halo]*" -and $_ -notlike "*level*" } | Select-Object -First 80 | ForEach-Object { Write-Host "  $_" }
}
Write-Host ""
if ($fails.Count -gt 0) {
  Write-Host "FAILED: $($fails.Count) check(s)"; $fails | ForEach-Object { Write-Host "  - $_" }
  if (-not $NoFail) { exit 1 }
} else { Write-Host "All Windows UI checks passed" }
exit 0
