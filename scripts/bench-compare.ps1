<#
.SYNOPSIS
  Old-versus-new comparison of two Seek builds under identical conditions.

.DESCRIPTION
  Measures startup, hotkey-to-launcher, keystroke-to-results, private working
  set and idle CPU for two builds, alternating their order (A B, B A, ...) so
  drift in machine load cancels out. Both builds run one at a time, each in its
  own portable folder with its own index of the same files.

  Setup (once):
    $root\old\seek.exe   the baseline build (e.g. built from the release tag)
    $root\new\seek.exe   the build under test
    an empty file named seek.portable next to each seek.exe
    Start each build once and wait for the first index to finish, then quit.

  Run it on an idle machine and do not touch the keyboard or mouse: it injects
  Alt+Space and keystrokes into whatever has focus. Results are written as
  CSV (build, metric, round, value); compute p50/p95/p99 from them.

  Timings come from SEEK_TRACE=1 (in-app, written to seek.log) and from the
  outside: process start until the first log line, and hotkey until a window
  of the process becomes visible.

.EXAMPLE
  .\bench-compare.ps1 -Root D:\SeekBench -Phase all -Rounds 12 -Startups 50
#>
param(
  [string]$Root = 'D:\SeekBench',
  [string]$Phase = 'all',          # startup | latency | memory | all
  [int]$Rounds = 12,               # latency rounds per build
  [int]$Startups = 50,             # startup launches per build
  [int]$HotkeysPerRound = 25,
  [int]$MemReps = 3,
  [int]$MemWindow = 40,            # seconds per idle window
  [string]$Out = (Join-Path $Root 'results')
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Out -Force | Out-Null
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Diagnostics; using System.Threading;
public static class In {
  [StructLayout(LayoutKind.Sequential)] public struct KI { public ushort vk; public ushort scan; public uint flags; public uint time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] public struct MI { public int dx; public int dy; public uint data; public uint flags; public uint time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] public struct U { [FieldOffset(0)] public KI ki; [FieldOffset(0)] public MI mi; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public U u; }
  [DllImport("user32.dll", SetLastError=true)] static extern uint SendInput(uint n, INPUT[] i, int size);
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  static INPUT K(ushort vk, bool up) { var i = new INPUT(); i.type = 1; i.u.ki.vk = vk; i.u.ki.flags = up ? 2u : 0u; return i; }
  static INPUT C(char c, bool up) { var i = new INPUT(); i.type = 1; i.u.ki.scan = c; i.u.ki.flags = 4u | (up ? 2u : 0u); return i; }
  public static void Chord(ushort mod, ushort key) { var a = new INPUT[]{ K(mod,false), K(key,false), K(key,true), K(mod,true) }; SendInput(4, a, Marshal.SizeOf(typeof(INPUT))); }
  public static void Key(ushort vk) { var a = new INPUT[]{ K(vk,false), K(vk,true) }; SendInput(2, a, Marshal.SizeOf(typeof(INPUT))); }
  public static void Ch(char c) { var a = new INPUT[]{ C(c,false), C(c,true) }; SendInput(2, a, Marshal.SizeOf(typeof(INPUT))); }
  public static int Visible(uint pid) { int n = 0; EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) n++; return true; }, IntPtr.Zero); return n; }
  public static uint ForegroundPid() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p; }
  static double ms(long t) { return t * 1000.0 / Stopwatch.Frequency; }
  // Sends Alt+Space and returns ms until a new visible window of pid exists (or -1).
  public static double HotkeyOpen(uint pid, int timeoutMs) {
    int before = Visible(pid); long t0 = Stopwatch.GetTimestamp();
    Chord(0x12, 0x20);
    while (ms(Stopwatch.GetTimestamp() - t0) < timeoutMs) { if (Visible(pid) > before) return ms(Stopwatch.GetTimestamp() - t0); }
    return -1;
  }
  public static bool WaitHidden(uint pid, int timeoutMs) {
    long t0 = Stopwatch.GetTimestamp();
    while (ms(Stopwatch.GetTimestamp() - t0) < timeoutMs) { if (Visible(pid) == 0) return true; Thread.Sleep(5); }
    return false;
  }
  public static void Type(string s, int delay) { foreach (char c in s) { Ch(c); Thread.Sleep(delay); } }
}
'@

function Exe($b) { "$Root\$b\seek.exe" }
function LogPath($b) { "$Root\$b\data\seek.log" }
function Pct($v, $p) { if (-not $v -or $v.Count -eq 0) { return $null }; $s = $v | Sort-Object; $i = [math]::Min([int][math]::Round(($s.Count - 1) * $p), $s.Count - 1); [double]$s[$i] }

function Start-Seek($b, [bool]$trace) {
  Remove-Item (LogPath $b) -ErrorAction SilentlyContinue
  if ($trace) { $env:SEEK_TRACE = '1' } else { Remove-Item Env:SEEK_TRACE -ErrorAction SilentlyContinue }
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process (Exe $b) -ArgumentList '--background' -PassThru
  $ext = $null
  if ($trace) {
    while ($sw.ElapsedMilliseconds -lt 5000) {
      if ((Test-Path (LogPath $b)) -and ((Get-Item (LogPath $b)).Length -gt 0)) { $ext = $sw.Elapsed.TotalMilliseconds; break }
      Start-Sleep -Milliseconds 2
    }
  } else { Start-Sleep -Seconds 3 }
  [pscustomobject]@{ Proc = $p; ExtMs = $ext }
}
function Stop-Seek($b, $p) {
  & (Exe $b) --quit | Out-Null
  if (-not $p.WaitForExit(5000)) { Stop-Process -Id $p.Id -Force }
  Start-Sleep -Milliseconds 400
}
function Read-Trace($b, $kind) {
  $f = LogPath $b; if (-not (Test-Path $f)) { return @() }
  Get-Content $f | ForEach-Object { if ($_ -match "trace: $([regex]::Escape($kind)) (\d+) us") { [double]$Matches[1] / 1000.0 } }
}
$rows = New-Object System.Collections.Generic.List[object]
function Add-Row($build, $metric, $round, $value) { $rows.Add([pscustomobject]@{ build = $build; metric = $metric; round = $round; value = $value }) }
function Save-Rows($name) { $rows | Export-Csv "$Out\$name.csv" -NoTypeInformation }

function Cpu-Sample { (Get-Counter '\Processor(_Total)\% Processor Time' -SampleInterval 1 -MaxSamples 5).CounterSamples | ForEach-Object CookedValue }
function Order($n) { $o = @(); for ($i = 0; $i -lt $n; $i++) { if ($i % 2 -eq 0) { $o += , @('old', 'new') } else { $o += , @('new', 'old') } }; return , $o }

$noise = Cpu-Sample
Add-Row 'sys' 'cpu_total_pct_before' 0 (($noise | Measure-Object -Average).Average)

if ($Phase -in 'startup', 'all') {
  Write-Host "== startup =="
  $k = 0
  foreach ($pair in (Order $Startups)) {
    foreach ($b in $pair) {
      $s = Start-Seek $b $true
      Start-Sleep -Milliseconds 300
      $t = Read-Trace $b 'startup to ready'
      if ($t) { Add-Row $b 'startup_inapp_ms' $k ($t | Select-Object -First 1) }
      if ($s.ExtMs) { Add-Row $b 'startup_external_ms' $k $s.ExtMs }
      Stop-Seek $b $s.Proc
    }
    $k++
  }
  Save-Rows 'startup'
}

if ($Phase -in 'latency', 'all') {
  Write-Host "== latency =="
  $queries = 'report', 'notepad', 'budget', 'screensht', 'settings', 'invoice', 'chrome', 'photo'
  $r = 0
  foreach ($pair in (Order $Rounds)) {
    foreach ($b in $pair) {
      $s = Start-Seek $b $true
      $pid_ = [uint32]$s.Proc.Id
      Start-Sleep -Seconds 3           # let the index load / settle
      Remove-Item (LogPath $b) -ErrorAction SilentlyContinue
      $miss = 0
      for ($i = 0; $i -lt $HotkeysPerRound; $i++) {
        $ms = [In]::HotkeyOpen($pid_, 1500)
        if ($ms -lt 0) { $miss++ } else { Add-Row $b 'hotkey_external_ms' $r $ms }
        Start-Sleep -Milliseconds 300
        [In]::Chord(0x12, 0x20); [void][In]::WaitHidden($pid_, 1000)
        Start-Sleep -Milliseconds 200
      }
      Start-Sleep -Milliseconds 300
      foreach ($t in (Read-Trace $b 'hotkey->launcher painted')) { Add-Row $b 'hotkey_inapp_ms' $r $t }
      Add-Row $b 'hotkey_missed' $r $miss
      Remove-Item (LogPath $b) -ErrorAction SilentlyContinue
      foreach ($q in $queries) {
        [void][In]::HotkeyOpen($pid_, 1500); Start-Sleep -Milliseconds 400
        [In]::Chord(0x11, 0x41); Start-Sleep -Milliseconds 50   # Ctrl+A
        [In]::Type($q, 120)
        Start-Sleep -Milliseconds 500
        [In]::Key(0x1B); [void][In]::WaitHidden($pid_, 1000); Start-Sleep -Milliseconds 200
      }
      Start-Sleep -Milliseconds 300
      foreach ($t in (Read-Trace $b 'keystroke->results painted')) { Add-Row $b 'keystroke_inapp_ms' $r $t }
      Stop-Seek $b $s.Proc
    }
    $r++
    Write-Host "round $r/$Rounds"
  }
  Save-Rows 'latency'
}

if ($Phase -in 'memory', 'all') {
  Write-Host "== memory =="
  # Private working set of this one process. (A '\Process V2(seek*)' counter
  # would also add any other seek* process, such as seek-bench or a copy
  # that is still exiting.)
  function PWS($p) { (Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($p.Id)" -ErrorAction Stop).WorkingSetPrivate / 1MB }
  function PB($p) { $p.Refresh(); $p.PrivateMemorySize64 / 1MB }
  function Window($b, $p, $label, $rep, $secs) {
    $p.Refresh(); $cpu0 = $p.TotalProcessorTime.TotalMilliseconds; $sw = [Diagnostics.Stopwatch]::StartNew()
    $n = [int]($secs / 5)
    for ($i = 0; $i -lt $n; $i++) { Add-Row $b "mem_pws_mb_$label" $rep (PWS $p); Add-Row $b "mem_privbytes_mb_$label" $rep (PB $p); Start-Sleep -Seconds 5 }
    $p.Refresh(); $cpu1 = $p.TotalProcessorTime.TotalMilliseconds
    Add-Row $b "cpu_pct_$label" $rep (100.0 * ($cpu1 - $cpu0) / $sw.Elapsed.TotalMilliseconds)
  }
  $r = 0
  foreach ($pair in (Order $MemReps)) {
    foreach ($b in $pair) {
      $s = Start-Seek $b $false
      $p = $s.Proc; $pid_ = [uint32]$p.Id
      Start-Sleep -Seconds 17
      Window $b $p 'idle_fresh' $r $MemWindow
      [void][In]::HotkeyOpen($pid_, 1500); Start-Sleep -Milliseconds 400
      [In]::Type('report', 150); Start-Sleep -Seconds 4
      Add-Row $b 'mem_pws_mb_launcher_open' $r (PWS $p); Add-Row $b 'mem_privbytes_mb_launcher_open' $r (PB $p)
      Start-Sleep -Seconds 3
      Add-Row $b 'mem_pws_mb_launcher_open' $r (PWS $p); Add-Row $b 'mem_privbytes_mb_launcher_open' $r (PB $p)
      [In]::Key(0x1B); [void][In]::WaitHidden($pid_, 1000); Start-Sleep -Seconds 12
      Window $b $p 'idle_after_use' $r $MemWindow
      Stop-Seek $b $p
    }
    $r++
    Write-Host "mem rep $r/$MemReps"
  }
  Save-Rows 'memory'
}
$after = Cpu-Sample
Add-Row 'sys' 'cpu_total_pct_after' 0 (($after | Measure-Object -Average).Average)
Save-Rows "all_$Phase"
Write-Host "done"
