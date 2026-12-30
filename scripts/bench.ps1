<#
.SYNOPSIS
Reusable automated benchmark harness for Orb (production release startup time, idle CPU, and RAM).

.DESCRIPTION
Runs controlled, repeatable measurements against any Orb release binary using isolated test data
(APPDATA / LOCALAPPDATA / USERPROFILE) and a local loopback HTTP sink proxy so no user credentials
are read and no external network requests ever leave the machine.

Measures:
  - Binary size on disk (bytes / MiB)
  - Startup time to first visible uncloaked Win32 window (ms) & WaitForInputIdle (ms)
  - Startup CPU time (User + Kernel ms) up to first visible window and at settle checkpoint
  - Active settled RAM (t = SettleSeconds) and Post-Rest Idle RAM (t = RestSeconds):
      * Private Commit (PrivateUsage)
      * Private Working Set (PrivateWorkingSetSize, matches Windows Task Manager "Memory")
      * Total Working Set (WorkingSetSize)
      * Peak Working Set (PeakWorkingSetSize)
      * OS Thread count and Handle count
  - Steady-state Idle CPU over IdleWindowSeconds (after rest settles):
      * Exact Kernel+User CPU ms consumed during the idle window
      * % of 1 logical CPU core and % of total CPU
      * Blocked external HTTP requests observed by the loopback sink proxy

.EXAMPLE
# Benchmark the v0.4.2 baseline binary (clean & seeded profiles)
powershell -ExecutionPolicy Bypass -File scripts/bench.ps1 `
    -Exe artifacts\bench\v0.4.2\extracted\current\orb.exe `
    -Label v0.4.2-clean -Profile clean -Runs 5 -Legacy

# Compare two JSON reports
powershell -ExecutionPolicy Bypass -File scripts/bench.ps1 `
    -CompareBase artifacts\bench\v0.4.2-clean.json `
    -CompareHead artifacts\bench\opt-clean.json
#>
[CmdletBinding()]
param(
    [string]$Exe = "target\release\orb.exe",
    [switch]$Legacy,
    [ValidatePattern('^[a-zA-Z0-9_.-]+$')][string]$Label = "current",
    [ValidateSet("clean", "seeded")]
    [string]$Profile = "clean",
    [int]$Warmup = 1,
    [int]$Runs = 5,
    [int]$SettleSeconds = 3,
    [int]$RestSeconds = 13,
    [int]$IdleWindowSeconds = 10,
    [string]$OutDir = "artifacts\bench",
    [string]$CompareBase,
    [string]$CompareHead
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

# --- Compare mode ---
if ($CompareBase -and $CompareHead) {
    $base = Get-Content -Raw $CompareBase | ConvertFrom-Json
    $head = Get-Content -Raw $CompareHead | ConvertFrom-Json

    function Fmt-Ratio([double]$b, [double]$h, [switch]$LowerIsBetter) {
        if ($h -le 0 -and $b -le 0) { return "1.00x (0.0%)" }
        if ($h -le 0) { return "inf (-100.0%)" }
        if ($b -le 0) { return "n/a" }
        $ratio = $b / $h
        $pct = (($h - $b) / $b) * 100.0
        return ("{0:F2}x ({1:+0.0;-0.0;0.0}%)" -f $ratio, $pct)
    }

    Write-Host ""
    Write-Host "=== Orb Benchmark Comparison ===" -ForegroundColor Cyan
    Write-Host ("Base: {0} ({1}, profile={2}, runs={3})" -f $base.label, $base.exe, $base.profile, $base.runs)
    Write-Host ("Head: {0} ({1}, profile={2}, runs={3})" -f $head.label, $head.exe, $head.profile, $head.runs)
    Write-Host ""

    $rows = @(
        [pscustomobject]@{ Metric = "Binary Size (MiB)";          Base = ("{0:F2}" -f $base.binary_mib);                          Head = ("{0:F2}" -f $head.binary_mib);                          Delta = (Fmt-Ratio $base.binary_mib $head.binary_mib -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Startup Visible med (ms)";   Base = ("{0:F1}" -f $base.summary.first_visible_ms.median);     Head = ("{0:F1}" -f $head.summary.first_visible_ms.median);     Delta = (Fmt-Ratio $base.summary.first_visible_ms.median $head.summary.first_visible_ms.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Startup InputIdle med (ms)"; Base = ("{0:F1}" -f $base.summary.input_ready_ms.median);       Head = ("{0:F1}" -f $head.summary.input_ready_ms.median);       Delta = (Fmt-Ratio $base.summary.input_ready_ms.median $head.summary.input_ready_ms.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Startup CPU @vis med (ms)";  Base = ("{0:F1}" -f $base.summary.cpu_at_visible_ms.median);    Head = ("{0:F1}" -f $head.summary.cpu_at_visible_ms.median);    Delta = (Fmt-Ratio $base.summary.cpu_at_visible_ms.median $head.summary.cpu_at_visible_ms.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Startup CPU @3s med (ms)";   Base = ("{0:F1}" -f $base.summary.cpu_at_settle_ms.median);     Head = ("{0:F1}" -f $head.summary.cpu_at_settle_ms.median);     Delta = (Fmt-Ratio $base.summary.cpu_at_settle_ms.median $head.summary.cpu_at_settle_ms.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM @3s Private WS (MiB)";   Base = ("{0:F2}" -f $base.summary.settle_private_ws_mib.median); Head = ("{0:F2}" -f $head.summary.settle_private_ws_mib.median); Delta = (Fmt-Ratio $base.summary.settle_private_ws_mib.median $head.summary.settle_private_ws_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM @3s Private Commit";     Base = ("{0:F2}" -f $base.summary.settle_private_commit_mib.median); Head = ("{0:F2}" -f $head.summary.settle_private_commit_mib.median); Delta = (Fmt-Ratio $base.summary.settle_private_commit_mib.median $head.summary.settle_private_commit_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM @3s Working Set (MiB)";  Base = ("{0:F2}" -f $base.summary.settle_working_set_mib.median); Head = ("{0:F2}" -f $head.summary.settle_working_set_mib.median); Delta = (Fmt-Ratio $base.summary.settle_working_set_mib.median $head.summary.settle_working_set_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM Idle Private WS (MiB)";  Base = ("{0:F2}" -f $base.summary.idle_private_ws_mib.median);  Head = ("{0:F2}" -f $head.summary.idle_private_ws_mib.median);  Delta = (Fmt-Ratio $base.summary.idle_private_ws_mib.median $head.summary.idle_private_ws_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM Idle Private Commit";    Base = ("{0:F2}" -f $base.summary.idle_private_commit_mib.median); Head = ("{0:F2}" -f $head.summary.idle_private_commit_mib.median); Delta = (Fmt-Ratio $base.summary.idle_private_commit_mib.median $head.summary.idle_private_commit_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "RAM Idle Working Set (MiB)"; Base = ("{0:F2}" -f $base.summary.idle_working_set_mib.median); Head = ("{0:F2}" -f $head.summary.idle_working_set_mib.median); Delta = (Fmt-Ratio $base.summary.idle_working_set_mib.median $head.summary.idle_working_set_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Peak Working Set (MiB)";     Base = ("{0:F2}" -f $base.summary.peak_working_set_mib.median); Head = ("{0:F2}" -f $head.summary.peak_working_set_mib.median); Delta = (Fmt-Ratio $base.summary.peak_working_set_mib.median $head.summary.peak_working_set_mib.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Idle CPU ms / 10s med";      Base = ("{0:F2}" -f $base.summary.idle_cpu_ms.median);          Head = ("{0:F2}" -f $head.summary.idle_cpu_ms.median);          Delta = (Fmt-Ratio $base.summary.idle_cpu_ms.median $head.summary.idle_cpu_ms.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Idle CPU Mcycles/10s med";   Base = ("{0:F2}" -f $base.summary.idle_cpu_mcycles.median);     Head = ("{0:F2}" -f $head.summary.idle_cpu_mcycles.median);     Delta = (Fmt-Ratio $base.summary.idle_cpu_mcycles.median $head.summary.idle_cpu_mcycles.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Idle CPU % (1 core) med";    Base = ("{0:F3}%" -f $base.summary.idle_cpu_pct_1core.median);  Head = ("{0:F3}%" -f $head.summary.idle_cpu_pct_1core.median);  Delta = (Fmt-Ratio $base.summary.idle_cpu_pct_1core.median $head.summary.idle_cpu_pct_1core.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Threads @Idle med";          Base = ("{0:F0}" -f $base.summary.idle_threads.median);         Head = ("{0:F0}" -f $head.summary.idle_threads.median);         Delta = (Fmt-Ratio $base.summary.idle_threads.median $head.summary.idle_threads.median -LowerIsBetter) }
        [pscustomobject]@{ Metric = "Handles @Idle med";          Base = ("{0:F0}" -f $base.summary.idle_handles.median);         Head = ("{0:F0}" -f $head.summary.idle_handles.median);         Delta = (Fmt-Ratio $base.summary.idle_handles.median $head.summary.idle_handles.median -LowerIsBetter) }
    )
    $rows | Format-Table -AutoSize
    exit 0
}

$exePath = (Resolve-Path $Exe).Path
if (-not (Test-Path $exePath)) {
    throw "Executable not found: $Exe"
}

if ($Legacy -and (Get-Process -Name "orb" -ErrorAction SilentlyContinue)) {
    throw "Legacy builds share the installed Orb mutex. Benchmark the current build to run side by side."
}
$profileFolder = if ($Legacy) { 'Orb' } else { 'OrbDev' }

# --- Embedded Win32 P/Invoke + Loopback Proxy Helper ---
$csharp = @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class OrbBenchProbe
{
    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    private static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out int pvAttribute, int cbAttribute);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetProcessTimes(IntPtr hProcess, out long creation, out long exit, out long kernel, out long user);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool QueryProcessCycleTime(IntPtr ProcessHandle, out ulong CycleTime);

    [DllImport("psapi.dll", SetLastError = true)]
    private static extern bool GetProcessMemoryInfo(IntPtr Process, out PROCESS_MEMORY_COUNTERS_EX2 ppsmemCounters, uint cb);

    [DllImport("psapi.dll", EntryPoint = "GetProcessMemoryInfo", SetLastError = true)]
    private static extern bool GetProcessMemoryInfoEx(IntPtr Process, out PROCESS_MEMORY_COUNTERS_EX ppsmemCounters, uint cb);

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct PROCESS_MEMORY_COUNTERS_EX
    {
        public uint cb;
        public uint PageFaultCount;
        public UIntPtr PeakWorkingSetSize;
        public UIntPtr WorkingSetSize;
        public UIntPtr QuotaPeakPagedPoolUsage;
        public UIntPtr QuotaPagedPoolUsage;
        public UIntPtr QuotaPeakNonPagedPoolUsage;
        public UIntPtr QuotaNonPagedPoolUsage;
        public UIntPtr PagefileUsage;
        public UIntPtr PeakPagefileUsage;
        public UIntPtr PrivateUsage;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PROCESS_MEMORY_COUNTERS_EX2
    {
        public uint cb;
        public uint PageFaultCount;
        public UIntPtr PeakWorkingSetSize;
        public UIntPtr WorkingSetSize;
        public UIntPtr QuotaPeakPagedPoolUsage;
        public UIntPtr QuotaPagedPoolUsage;
        public UIntPtr QuotaPeakNonPagedPoolUsage;
        public UIntPtr QuotaNonPagedPoolUsage;
        public UIntPtr PagefileUsage;
        public UIntPtr PeakPagefileUsage;
        public UIntPtr PrivateUsage;
        public UIntPtr PrivateWorkingSetSize;
        public ulong SharedCommitUsage;
    }

    public class MemSample
    {
        public long WorkingSetBytes;
        public long PeakWorkingSetBytes;
        public long PrivateCommitBytes;
        public long PrivateWorkingSetBytes;
        public uint PageFaultCount;
        public double CpuTotalMs;
        public ulong CpuCycles;
        public int Threads;
        public int Handles;
    }

    public static IntPtr FindVisibleMainWindow(int pid)
    {
        IntPtr found = IntPtr.Zero;
        uint target = (uint)pid;
        EnumWindows((hWnd, lParam) =>
        {
            uint winPid;
            GetWindowThreadProcessId(hWnd, out winPid);
            if (winPid != target) return true;
            if (!IsWindowVisible(hWnd)) return true;
            int cloaked = 0;
            if (DwmGetWindowAttribute(hWnd, 14 /* DWMWA_CLOAKED */, out cloaked, sizeof(int)) == 0 && cloaked != 0)
                return true;
            RECT r;
            if (!GetWindowRect(hWnd, out r)) return true;
            if ((r.Right - r.Left) >= 100 && (r.Bottom - r.Top) >= 100)
            {
                found = hWnd;
                return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static double GetCpuTotalMs(Process p)
    {
        long c, e, k, u;
        if (GetProcessTimes(p.Handle, out c, out e, out k, out u))
        {
            return (k + u) / 10000.0;
        }
        return p.TotalProcessorTime.TotalMilliseconds;
    }

    public static ulong GetCpuCycles(Process p)
    {
        ulong cycles = 0;
        if (QueryProcessCycleTime(p.Handle, out cycles)) return cycles;
        return 0;
    }

    public static MemSample SampleMemory(Process p)
    {
        p.Refresh();
        var s = new MemSample();
        s.CpuTotalMs = GetCpuTotalMs(p);
        s.CpuCycles = GetCpuCycles(p);
        s.Threads = p.Threads.Count;
        s.Handles = p.HandleCount;

        var ex2 = new PROCESS_MEMORY_COUNTERS_EX2();
        ex2.cb = (uint)Marshal.SizeOf(typeof(PROCESS_MEMORY_COUNTERS_EX2));
        if (GetProcessMemoryInfo(p.Handle, out ex2, ex2.cb))
        {
            s.WorkingSetBytes = (long)ex2.WorkingSetSize;
            s.PeakWorkingSetBytes = (long)ex2.PeakWorkingSetSize;
            s.PrivateCommitBytes = (long)ex2.PrivateUsage;
            s.PrivateWorkingSetBytes = (long)ex2.PrivateWorkingSetSize;
            s.PageFaultCount = ex2.PageFaultCount;
            return s;
        }

        var ex = new PROCESS_MEMORY_COUNTERS_EX();
        ex.cb = (uint)Marshal.SizeOf(typeof(PROCESS_MEMORY_COUNTERS_EX));
        if (GetProcessMemoryInfoEx(p.Handle, out ex, ex.cb))
        {
            s.WorkingSetBytes = (long)ex.WorkingSetSize;
            s.PeakWorkingSetBytes = (long)ex.PeakWorkingSetSize;
            s.PrivateCommitBytes = (long)ex.PrivateUsage;
            s.PrivateWorkingSetBytes = (long)ex.PrivateUsage;
            s.PageFaultCount = ex.PageFaultCount;
        }
        return s;
    }

    public static void CloseWindowGracefully(IntPtr hWnd)
    {
        if (hWnd != IntPtr.Zero)
        {
            PostMessage(hWnd, 0x0010 /* WM_CLOSE */, IntPtr.Zero, IntPtr.Zero);
        }
    }

    public class RunMetrics
    {
        public double FirstVisibleMs;
        public double InputReadyMs;
        public double CpuAtVisibleMs;
        public MemSample AtSettle;
        public MemSample AtRestStart;
        public MemSample AtRestEnd;
        public double IdleWallMs;
        public double IdleCpuMs;
        public ulong IdleCpuCycles;
        public int ProxyHits;
        public bool ExitedEarly;
    }

    public class LoopbackSinkProxy : IDisposable
    {
        private readonly TcpListener _listener;
        private readonly Thread _thread;
        private volatile bool _stop;
        public int Port { get; private set; }
        public int Hits;

        public LoopbackSinkProxy()
        {
            _listener = new TcpListener(IPAddress.Loopback, 0);
            _listener.Start();
            Port = ((IPEndPoint)_listener.LocalEndpoint).Port;
            _thread = new Thread(Run) { IsBackground = true };
            _thread.Start();
        }

        private void Run()
        {
            byte[] resp = Encoding.ASCII.GetBytes(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            while (!_stop)
            {
                try
                {
                    if (!_listener.Pending())
                    {
                        Thread.Sleep(5);
                        continue;
                    }
                    using (var client = _listener.AcceptTcpClient())
                    {
                        Interlocked.Increment(ref Hits);
                        client.ReceiveTimeout = 200;
                        client.SendTimeout = 200;
                        var stream = client.GetStream();
                        byte[] buf = new byte[1024];
                        try { stream.Read(buf, 0, buf.Length); } catch { }
                        try { stream.Write(resp, 0, resp.Length); stream.Flush(); } catch { }
                    }
                }
                catch { }
            }
        }

        public void Dispose()
        {
            _stop = true;
            try { _listener.Stop(); } catch { }
            try { _thread.Join(500); } catch { }
        }
    }

    public static RunMetrics MeasureOnce(
        string exePath,
        string appData,
        string localAppData,
        string userProfile,
        int settleSeconds,
        int restSeconds,
        int idleWindowSeconds)
    {
        var m = new RunMetrics();
        using (var proxy = new LoopbackSinkProxy())
        {
            string proxyUrl = "http://127.0.0.1:" + proxy.Port;
            var psi = new ProcessStartInfo
            {
                FileName = exePath,
                WorkingDirectory = Path.GetDirectoryName(exePath),
                UseShellExecute = false,
            };
            psi.EnvironmentVariables["APPDATA"] = appData;
            psi.EnvironmentVariables["ORB_DEV"] = "bench";
            psi.EnvironmentVariables["LOCALAPPDATA"] = localAppData;
            psi.EnvironmentVariables["USERPROFILE"] = userProfile;
            psi.EnvironmentVariables["HTTP_PROXY"] = proxyUrl;
            psi.EnvironmentVariables["HTTPS_PROXY"] = proxyUrl;
            psi.EnvironmentVariables["ALL_PROXY"] = proxyUrl;
            psi.EnvironmentVariables["http_proxy"] = proxyUrl;
            psi.EnvironmentVariables["https_proxy"] = proxyUrl;
            psi.EnvironmentVariables["all_proxy"] = proxyUrl;
            psi.EnvironmentVariables["NO_PROXY"] = "127.0.0.1,localhost";
            psi.EnvironmentVariables["no_proxy"] = "127.0.0.1,localhost";

            var sw = Stopwatch.StartNew();
            using (var proc = Process.Start(psi))
            {
                IntPtr hwnd = IntPtr.Zero;
                while (sw.ElapsedMilliseconds < 15000)
                {
                    if (proc.HasExited)
                    {
                        m.ExitedEarly = true;
                        return m;
                    }
                    hwnd = FindVisibleMainWindow(proc.Id);
                    if (hwnd != IntPtr.Zero)
                    {
                        m.FirstVisibleMs = sw.Elapsed.TotalMilliseconds;
                        m.CpuAtVisibleMs = GetCpuTotalMs(proc);
                        break;
                    }
                    Thread.Sleep(0);
                }

                if (hwnd == IntPtr.Zero)
                {
                    try { proc.Kill(); } catch { }
                    m.ExitedEarly = true;
                    return m;
                }

                proc.WaitForInputIdle(5000);
                m.InputReadyMs = sw.Elapsed.TotalMilliseconds;

                // Wait until SettleSeconds after process start
                int toSettle = (int)Math.Max(0, settleSeconds * 1000.0 - sw.Elapsed.TotalMilliseconds);
                if (toSettle > 0) Thread.Sleep(toSettle);
                if (proc.HasExited) { m.ExitedEarly = true; return m; }
                m.AtSettle = SampleMemory(proc);

                // Wait until RestSeconds after process start (past Rune's 10s REST_AFTER trim)
                int toRest = (int)Math.Max(0, restSeconds * 1000.0 - sw.Elapsed.TotalMilliseconds);
                if (toRest > 0) Thread.Sleep(toRest);
                if (proc.HasExited) { m.ExitedEarly = true; return m; }

                var idleSw = Stopwatch.StartNew();
                m.AtRestStart = SampleMemory(proc);

                Thread.Sleep(idleWindowSeconds * 1000);
                if (proc.HasExited) { m.ExitedEarly = true; return m; }

                m.AtRestEnd = SampleMemory(proc);
                idleSw.Stop();

                m.IdleWallMs = idleSw.Elapsed.TotalMilliseconds;
                m.IdleCpuMs = Math.Max(0.0, m.AtRestEnd.CpuTotalMs - m.AtRestStart.CpuTotalMs);
                m.IdleCpuCycles = m.AtRestEnd.CpuCycles >= m.AtRestStart.CpuCycles
                    ? (m.AtRestEnd.CpuCycles - m.AtRestStart.CpuCycles)
                    : 0UL;
                m.ProxyHits = proxy.Hits;

                // Clean shutdown
                CloseWindowGracefully(hwnd);
                if (!proc.WaitForExit(3000))
                {
                    try { proc.Kill(); proc.WaitForExit(2000); } catch { }
                }
            }
        }
        return m;
    }
}
"@

if (-not ("OrbBenchProbe" -as [type])) {
    Add-Type -TypeDefinition $csharp
}

# --- Isolated fixture seeding ---
function Write-SyntheticPng([string]$Path, [int]$Width, [int]$Height, [int]$Seed) {
    Add-Type -AssemblyName System.Drawing
    $bmp = New-Object System.Drawing.Bitmap($Width, $Height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $r = ($Seed * 53) % 200 + 30
    $gr = ($Seed * 97) % 200 + 30
    $b = ($Seed * 131) % 200 + 30
    $g.Clear([System.Drawing.Color]::FromArgb(255, $r, $gr, $b))
    $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb(220, 255 - $r, 255 - $gr, 255 - $b), 3)
    $g.DrawEllipse($pen, 4, 4, [Math]::Max(4, $Width - 8), [Math]::Max(4, $Height - 8))
    $g.DrawLine($pen, 0, 0, $Width, $Height)
    $pen.Dispose()
    $g.Dispose()
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Remove-OrbBenchProfile([string]$Path) {
    if (!(Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path
    if ($item.Parent.FullName -ne $scratch.FullName -or $item.Name -notin 'template','work' -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Unexpected benchmark profile path: $Path"
    }
    Remove-Item -LiteralPath $item.FullName -Recurse -Force
}

function Prepare-ProfileTemplate([string]$TemplateRoot, [string]$ProfileName) {
    $roaming = Join-Path $TemplateRoot "Roaming"
    $local = Join-Path $TemplateRoot "Local"
    $userProf = Join-Path $TemplateRoot "UserProfile"
    $orbRoaming = Join-Path $roaming $profileFolder
    $orbLocal = Join-Path $local $profileFolder
    New-Item -ItemType Directory -Force -Path $orbRoaming, $orbLocal, $userProf | Out-Null

    # Deterministic config.toml (SolidDark, diagnostic_logging off, no external side effects)
    $configToml = @"
# Orb benchmark isolated configuration
account_manager_enabled = true
launch_valorant_on_switch = true
autostart = false
start_minimized = false
diagnostic_logging = false
auto_updates = false
streamer_mode = true
window_material = "SolidDark"
ui_density = "Compact"
dodge_list_enabled = true
rename_history_enabled = true
dodge_toast_enabled = false
twitch_live_enabled = false
match_history_depth = 10
"@
    Set-Content -Path (Join-Path $orbRoaming "config.toml") -Value $configToml -Encoding UTF8

    if ($ProfileName -eq "seeded") {
        $manifest = "BENCHMANIFEST0001"
        $assetsRoot = Join-Path $orbLocal "assets\$manifest"
        $agentsDir = Join-Path $assetsRoot "agents"
        $tiersDir = Join-Path $assetsRoot "tiers"
        $mapsDir = Join-Path $assetsRoot "maps"
        New-Item -ItemType Directory -Force -Path $agentsDir, $tiersDir, $mapsDir | Out-Null

        # Generate realistic cached PNG counts & dimensions (27 agents @ 256x256, 28 tiers @ 64x64, 18 maps @ 456x100)
        $agentsMap = @{}
        for ($i = 0; $i -lt 27; $i++) {
            $uuid = ("a0000000-0000-0000-0000-{0:d12}" -f $i)
            Write-SyntheticPng (Join-Path $agentsDir "$uuid.png") 256 256 ($i + 1)
            $agentsMap[$uuid] = @{
                uuid = $uuid
                display_name = "Agent$i"
                role_name = "Initiator"
                display_icon_url = $null
            }
        }
        $tiersMap = @{}
        for ($t = 0; $t -le 27; $t++) {
            Write-SyntheticPng (Join-Path $tiersDir "$t.png") 64 64 ($t + 100)
            $tiersMap["$t"] = @{
                tier = $t
                tier_name = "Tier $t"
                small_icon_url = $null
            }
        }
        $mapsMap = @{}
        for ($m = 0; $m -lt 18; $m++) {
            $mname = "map$m"
            Write-SyntheticPng (Join-Path $mapsDir "$mname.png") 456 100 ($m + 200)
            $murl = "/game/maps/$mname/$mname"
            $mapsMap[$murl] = @{
                uuid = ("b0000000-0000-0000-0000-{0:d12}" -f $m)
                display_name = "Map$m"
                map_url = $murl
                list_view_icon_url = $null
            }
        }
        # Realistic skin_levels (900 entries) and bundles (120 entries) in catalog_v3 JSON
        $skinsMap = @{}
        for ($s = 0; $s -lt 900; $s++) {
            $suuid = ("c0000000-0000-0000-0000-{0:d12}" -f $s)
            $skinsMap[$suuid] = @{
                level_uuid = $suuid
                display_name = "Synthetic Skin Vandal $s"
                content_tier_uuid = "d0000000-0000-0000-0000-000000000001"
                display_icon_url = $null
            }
        }
        $bundlesMap = @{}
        for ($b = 0; $b -lt 120; $b++) {
            $buuid = ("e0000000-0000-0000-0000-{0:d12}" -f $b)
            $bundlesMap[$buuid] = @{
                uuid = $buuid
                display_name = "Synthetic Bundle $b"
                display_icon_url = $null
            }
        }
        $catalogObj = @{
            manifest_id = $manifest
            riot_client_version = "release-13.11-shipping-8-6022148"
            agents = $agentsMap
            maps_by_url = $mapsMap
            tiers = $tiersMap
            skin_levels = $skinsMap
            content_tiers = @{
                "d0000000-0000-0000-0000-000000000001" = @{
                    uuid = "d0000000-0000-0000-0000-000000000001"
                    dev_name = "Premium"
                    highlight_rgb = 13659349
                }
            }
            bundles = $bundlesMap
            queues = @{ competitive = "Competitive"; unrated = "Unrated"; swiftplay = "Swiftplay" }
            updated_at = 1766950000
        }
        $catalogJson = ($catalogObj | ConvertTo-Json -Depth 6 -Compress).Replace("'", "''")

        # Seed realistic SQLite DB (500 players + alias history, 20 dodged, 200 recorded matches)
        $dbPath = Join-Path $orbLocal "data.db"
        $sqlPath = Join-Path $TemplateRoot "seed.sql"
        $sb = New-Object System.Text.StringBuilder
        [void]$sb.AppendLine("PRAGMA journal_mode = WAL;")
        [void]$sb.AppendLine("PRAGMA synchronous = OFF;")
        [void]$sb.AppendLine("BEGIN;")
        [void]$sb.AppendLine(@"
CREATE TABLE IF NOT EXISTS players (
    puuid TEXT PRIMARY KEY,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    last_incognito INTEGER NOT NULL DEFAULT 0,
    last_seen_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS riot_id_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    puuid TEXT NOT NULL REFERENCES players(puuid) ON DELETE CASCADE,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    first_seen_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    UNIQUE(puuid, game_name, tag_line)
);
CREATE INDEX IF NOT EXISTS idx_riot_id_history_puuid ON riot_id_history(puuid, last_seen_at DESC);
CREATE TABLE IF NOT EXISTS dodge_list (
    puuid TEXT PRIMARY KEY REFERENCES players(puuid) ON DELETE CASCADE,
    reason TEXT NOT NULL DEFAULT 'None',
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS match_cache (
    match_id TEXT PRIMARY KEY,
    queue_id TEXT NOT NULL DEFAULT '',
    started_at INTEGER NOT NULL DEFAULT 0,
    payload_zstd BLOB NOT NULL,
    cached_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS static_cache (
    cache_key TEXT PRIMARY KEY,
    manifest_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS accounts (
    puuid TEXT PRIMARY KEY,
    game_name TEXT NOT NULL,
    tag_line TEXT NOT NULL,
    region TEXT NOT NULL DEFAULT '',
    shard TEXT NOT NULL DEFAULT '',
    account_level INTEGER,
    current_tier INTEGER,
    current_rr INTEGER,
    peak_tier INTEGER,
    session_blob_dpapi BLOB,
    session_saved_at INTEGER,
    rank_updated_at INTEGER,
    last_used_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS recorded_matches (
    match_id TEXT NOT NULL,
    self_puuid TEXT NOT NULL,
    self_riot_id TEXT NOT NULL DEFAULT '',
    map_id TEXT NOT NULL DEFAULT '',
    queue_id TEXT NOT NULL DEFAULT '',
    server_label TEXT NOT NULL DEFAULT '',
    is_ffa INTEGER NOT NULL DEFAULT 0,
    self_team TEXT NOT NULL DEFAULT 'Unknown',
    self_agent_id TEXT NOT NULL DEFAULT '',
    outcome TEXT NOT NULL DEFAULT 'Unknown',
    ally_rounds INTEGER,
    enemy_rounds INTEGER,
    self_kills INTEGER,
    self_deaths INTEGER,
    self_assists INTEGER,
    started_at INTEGER NOT NULL,
    finalized INTEGER NOT NULL DEFAULT 0,
    roster_json TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (match_id, self_puuid)
);
CREATE INDEX IF NOT EXISTS idx_recorded_matches_started ON recorded_matches(started_at DESC, match_id, self_puuid);
"@)

        for ($p = 0; $p -lt 500; $p++) {
            $puuid = ("p0000000-0000-0000-0000-{0:d12}" -f $p)
            $ts = 1766950000 - ($p * 600)
            [void]$sb.AppendLine("INSERT INTO players VALUES ('$puuid', 'Player$p', 'EUW', 0, $ts);")
            [void]$sb.AppendLine("INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at) VALUES ('$puuid', 'Player$p', 'EUW', $($ts - 10000), $ts);")
            if ($p % 5 -eq 0) {
                [void]$sb.AppendLine("INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at) VALUES ('$puuid', 'OldAlias$p', 'OLD', $($ts - 50000), $($ts - 20000));")
            }
            if ($p -lt 20) {
                [void]$sb.AppendLine("INSERT INTO dodge_list VALUES ('$puuid', '', 'Synthetic bench note $p', $($ts - 1000), $ts);")
            }
        }

        # 200 recorded matches with 10-player rosters
        for ($m = 0; $m -lt 200; $m++) {
            $mid = ("m0000000-0000-0000-0000-{0:d12}" -f $m)
            $ts = 1766950000 - ($m * 3600)
            $roster = @()
            for ($slot = 0; $slot -lt 10; $slot++) {
                $pidx = ($m * 3 + $slot) % 500
                $ppuuid = ("p0000000-0000-0000-0000-{0:d12}" -f $pidx)
                $auuid = ("a0000000-0000-0000-0000-{0:d12}" -f (($m + $slot) % 27))
                $team = if ($slot -lt 5) { "Blue" } else { "Red" }
                $roster += @{
                    puuid = $ppuuid
                    riot_id = "Player$pidx#EUW"
                    incognito = $false
                    hide_account_level = $false
                    account_level = 120 + $slot
                    team = $team
                    role = "Player"
                    is_self = ($slot -eq 0)
                    character_id = $auuid
                    recorded_tier = 18
                    recorded_rr = 50
                    kills = 15
                    deaths = 12
                    assists = 5
                }
            }
            $rosterJson = ($roster | ConvertTo-Json -Depth 4 -Compress).Replace("'", "''")
            $mapUrl = "/game/maps/map$($m % 18)/map$($m % 18)"
            $selfAgent = ("a0000000-0000-0000-0000-{0:d12}" -f ($m % 27))
            $outcome = if ($m % 2 -eq 0) { "Win" } else { "Loss" }
            [void]$sb.AppendLine("INSERT INTO recorded_matches VALUES ('$mid', 'p0000000-0000-0000-0000-000000000000', 'Player0#EUW', '$mapUrl', 'competitive', 'Frankfurt', 0, 'Blue', '$selfAgent', '$outcome', 13, 9, 18, 12, 6, $ts, 1, '$rosterJson');")
        }

        [void]$sb.AppendLine("INSERT INTO static_cache VALUES ('catalog_v3', '$manifest', '$catalogJson', 1766950000);")
        [void]$sb.AppendLine("COMMIT;")
        [System.IO.File]::WriteAllText($sqlPath, $sb.ToString(), [System.Text.Encoding]::UTF8)

        & sqlite3 $dbPath ".read $($sqlPath.Replace('\', '/'))"
        if ($LASTEXITCODE -ne 0) {
            throw "sqlite3 failed while seeding benchmark database"
        }
        Remove-Item -Force $sqlPath
    }
}

function Copy-ProfileToWork([string]$TemplateRoot, [string]$WorkRoot) {
    Remove-OrbBenchProfile $WorkRoot
    Copy-Item -Recurse -Force -LiteralPath $TemplateRoot -Destination $WorkRoot
}

function Compute-Stats([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    $n = $sorted.Count
    $sum = 0.0
    foreach ($v in $sorted) { $sum += $v }
    $mean = $sum / $n
    $med = if ($n % 2 -eq 1) { $sorted[[int][Math]::Floor($n / 2)] } else { ($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2.0 }
    $p95Idx = [Math]::Min($n - 1, [int][Math]::Ceiling(0.95 * $n) - 1)
    return [ordered]@{
        min    = [Math]::Round($sorted[0], 3)
        median = [Math]::Round($med, 3)
        mean   = [Math]::Round($mean, 3)
        p95    = [Math]::Round($sorted[$p95Idx], 3)
        max    = [Math]::Round($sorted[$n - 1], 3)
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$outDirAbs = (Resolve-Path $OutDir).Path
$scratch = New-Item -ItemType Directory -Path (Join-Path $outDirAbs "profile-$([guid]::NewGuid())")
$templateRoot = Join-Path $scratch.FullName 'template'
$workRoot = Join-Path $scratch.FullName 'work'

Write-Host "Preparing isolated '$Profile' profile template..." -ForegroundColor Cyan
Prepare-ProfileTemplate -TemplateRoot $templateRoot -ProfileName $Profile

$binaryBytes = (Get-Item $exePath).Length
$binaryMib = [Math]::Round($binaryBytes / 1048576.0, 3)
$logicalCpus = [Environment]::ProcessorCount

Write-Host ("Benchmarking '{0}' ({1}, {2:F2} MiB) | profile={3} | warmup={4} | runs={5}" -f $Label, $exePath, $binaryMib, $Profile, $Warmup, $Runs) -ForegroundColor Cyan

for ($w = 1; $w -le $Warmup; $w++) {
    Write-Host ("  [warmup {0}/{1}] running..." -f $w, $Warmup)
    Copy-ProfileToWork $templateRoot $workRoot
    $wm = [OrbBenchProbe]::MeasureOnce(
        $exePath,
        (Join-Path $workRoot "Roaming"),
        (Join-Path $workRoot "Local"),
        (Join-Path $workRoot "UserProfile"),
        $SettleSeconds,
        $RestSeconds,
        3
    )
    if ($wm.ExitedEarly) { throw "Warmup run exited early!" }
    Write-Host ("    warmup visible={0:F1} ms | idle_pws={1:F2} MiB | proxy_hits={2}" -f $wm.FirstVisibleMs, ($wm.AtRestEnd.PrivateWorkingSetBytes / 1048576.0), $wm.ProxyHits)
    Start-Sleep -Milliseconds 400
}

$samples = @()
for ($i = 1; $i -le $Runs; $i++) {
    Write-Host ("  [run {0}/{1}] measuring (settle={2}s, rest={3}s, idle_window={4}s)..." -f $i, $Runs, $SettleSeconds, $RestSeconds, $IdleWindowSeconds)
    Copy-ProfileToWork $templateRoot $workRoot
    $m = [OrbBenchProbe]::MeasureOnce(
        $exePath,
        (Join-Path $workRoot "Roaming"),
        (Join-Path $workRoot "Local"),
        (Join-Path $workRoot "UserProfile"),
        $SettleSeconds,
        $RestSeconds,
        $IdleWindowSeconds
    )
    if ($m.ExitedEarly) { throw "Measured run $i exited early!" }

    $idlePct1Core = ($m.IdleCpuMs / $m.IdleWallMs) * 100.0
    $idlePctTotal = $idlePct1Core / $logicalCpus

    $rec = [ordered]@{
        run                       = $i
        first_visible_ms          = [Math]::Round($m.FirstVisibleMs, 3)
        input_ready_ms            = [Math]::Round($m.InputReadyMs, 3)
        cpu_at_visible_ms         = [Math]::Round($m.CpuAtVisibleMs, 3)
        cpu_at_settle_ms          = [Math]::Round($m.AtSettle.CpuTotalMs, 3)
        settle_private_ws_mib     = [Math]::Round($m.AtSettle.PrivateWorkingSetBytes / 1048576.0, 3)
        settle_private_commit_mib = [Math]::Round($m.AtSettle.PrivateCommitBytes / 1048576.0, 3)
        settle_working_set_mib    = [Math]::Round($m.AtSettle.WorkingSetBytes / 1048576.0, 3)
        settle_threads            = $m.AtSettle.Threads
        settle_handles            = $m.AtSettle.Handles
        idle_private_ws_mib       = [Math]::Round($m.AtRestEnd.PrivateWorkingSetBytes / 1048576.0, 3)
        idle_private_commit_mib   = [Math]::Round($m.AtRestEnd.PrivateCommitBytes / 1048576.0, 3)
        idle_working_set_mib      = [Math]::Round($m.AtRestEnd.WorkingSetBytes / 1048576.0, 3)
        peak_working_set_mib      = [Math]::Round($m.AtRestEnd.PeakWorkingSetBytes / 1048576.0, 3)
        idle_threads              = $m.AtRestEnd.Threads
        idle_handles              = $m.AtRestEnd.Handles
        idle_wall_ms              = [Math]::Round($m.IdleWallMs, 3)
        idle_cpu_ms               = [Math]::Round($m.IdleCpuMs, 3)
        idle_cpu_mcycles          = [Math]::Round($m.IdleCpuCycles / 1000000.0, 3)
        idle_cpu_pct_1core        = [Math]::Round($idlePct1Core, 4)
        idle_cpu_pct_total        = [Math]::Round($idlePctTotal, 4)
        proxy_hits                = $m.ProxyHits
    }
    $samples += [pscustomobject]$rec
    Write-Host ("    vis={0:F1}ms | @3s PWS={1:F2}MiB Commit={2:F2}MiB WS={3:F2}MiB | @idle PWS={4:F2}MiB Commit={5:F2}MiB WS={6:F2}MiB | idleCPU={7:F2}ms ({8:F2}Mcyc) | thr={9} hdl={10} proxy={11}" -f `
        $rec.first_visible_ms, $rec.settle_private_ws_mib, $rec.settle_private_commit_mib, $rec.settle_working_set_mib, `
        $rec.idle_private_ws_mib, $rec.idle_private_commit_mib, $rec.idle_working_set_mib, `
        $rec.idle_cpu_ms, $rec.idle_cpu_mcycles, $rec.idle_threads, $rec.idle_handles, $rec.proxy_hits)
    Start-Sleep -Milliseconds 400
}

$summary = [ordered]@{
    first_visible_ms          = Compute-Stats ($samples | ForEach-Object { [double]$_.first_visible_ms })
    input_ready_ms            = Compute-Stats ($samples | ForEach-Object { [double]$_.input_ready_ms })
    cpu_at_visible_ms         = Compute-Stats ($samples | ForEach-Object { [double]$_.cpu_at_visible_ms })
    cpu_at_settle_ms          = Compute-Stats ($samples | ForEach-Object { [double]$_.cpu_at_settle_ms })
    settle_private_ws_mib     = Compute-Stats ($samples | ForEach-Object { [double]$_.settle_private_ws_mib })
    settle_private_commit_mib = Compute-Stats ($samples | ForEach-Object { [double]$_.settle_private_commit_mib })
    settle_working_set_mib    = Compute-Stats ($samples | ForEach-Object { [double]$_.settle_working_set_mib })
    idle_private_ws_mib       = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_private_ws_mib })
    idle_private_commit_mib   = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_private_commit_mib })
    idle_working_set_mib      = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_working_set_mib })
    peak_working_set_mib      = Compute-Stats ($samples | ForEach-Object { [double]$_.peak_working_set_mib })
    idle_cpu_ms               = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_cpu_ms })
    idle_cpu_mcycles          = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_cpu_mcycles })
    idle_cpu_pct_1core        = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_cpu_pct_1core })
    idle_cpu_pct_total        = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_cpu_pct_total })
    idle_threads              = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_threads })
    idle_handles              = Compute-Stats ($samples | ForEach-Object { [double]$_.idle_handles })
}

$report = [ordered]@{
    schema_version      = 1
    timestamp_utc       = (Get-Date).ToUniversalTime().ToString("o")
    label               = $Label
    exe                 = $exePath
    binary_bytes        = $binaryBytes
    binary_mib          = $binaryMib
    profile             = $Profile
    warmup              = $Warmup
    runs                = $Runs
    settle_seconds      = $SettleSeconds
    rest_seconds        = $RestSeconds
    idle_window_seconds = $IdleWindowSeconds
    os_version          = [Environment]::OSVersion.VersionString
    logical_cpus        = $logicalCpus
    summary             = $summary
    samples             = $samples
}

$reportPath = Join-Path $outDirAbs "$Label.json"
$report | ConvertTo-Json -Depth 6 | Set-Content -Path $reportPath -Encoding UTF8

Remove-OrbBenchProfile $workRoot
Remove-OrbBenchProfile $templateRoot
[IO.Directory]::Delete($scratch.FullName)

Write-Host ""
Write-Host "=== Summary: $Label ($Profile, n=$Runs) ===" -ForegroundColor Green
Write-Host ("  Binary Size:           {0:F2} MiB ({1} bytes)" -f $binaryMib, $binaryBytes)
Write-Host ("  Startup Visible (med): {0:F1} ms  [min={1:F1}, max={2:F1}]" -f $summary.first_visible_ms.median, $summary.first_visible_ms.min, $summary.first_visible_ms.max)
Write-Host ("  Startup CPU @vis:      {0:F1} ms  | @3s: {1:F1} ms" -f $summary.cpu_at_visible_ms.median, $summary.cpu_at_settle_ms.median)
Write-Host ("  RAM @3s  (med):        Private WS={0:F2} MiB | Private Commit={1:F2} MiB | Working Set={2:F2} MiB" -f $summary.settle_private_ws_mib.median, $summary.settle_private_commit_mib.median, $summary.settle_working_set_mib.median)
Write-Host ("  RAM Idle (med):        Private WS={0:F2} MiB | Private Commit={1:F2} MiB | Working Set={2:F2} MiB | Peak WS={3:F2} MiB" -f $summary.idle_private_ws_mib.median, $summary.idle_private_commit_mib.median, $summary.idle_working_set_mib.median, $summary.peak_working_set_mib.median)
Write-Host ("  Idle CPU (10s med):    {0:F2} ms | {1:F2} Mcycles ({2:F3}% of 1 core, {3:F4}% total)" -f $summary.idle_cpu_ms.median, $summary.idle_cpu_mcycles.median, $summary.idle_cpu_pct_1core.median, $summary.idle_cpu_pct_total.median)
Write-Host ("  Idle Threads/Handles:  {0:F0} threads | {1:F0} handles" -f $summary.idle_threads.median, $summary.idle_handles.median)
Write-Host ("  Saved report:          {0}" -f $reportPath)
