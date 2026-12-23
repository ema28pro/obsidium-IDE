#Requires -Version 7.0
# Mide rendimiento y memoria de Obsidium y VS Code desde fuera por arbol de procesos.
param(
    [Parameter(Mandatory)][string]$ObsidiumExe,
    [Parameter(Mandatory)][string]$VSCodeExe,
    [Parameter(Mandatory)][string]$Carpeta,
    [Parameter(Mandatory)][string]$SalidaDir,
    [string]$ObsidiumArchivo = '',
    [string]$VSCodeArchivo = '',
    [string]$ObsidiumVersion = '',
    [string]$VSCodeVersion = '',
    [string]$CarpetaEtiqueta = '',
    [int]$Vueltas = 5,
    [string]$JsExe = '',
    [switch]$EnMiPC
)

$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -and -not $EnMiPC) {
    throw 'Por seguridad este script solo se ejecuta en GitHub Actions o con -EnMiPC.'
}

$ObsidiumExe = (Resolve-Path $ObsidiumExe).Path
$VSCodeExe = (Resolve-Path $VSCodeExe).Path
$Carpeta = (Resolve-Path $Carpeta).Path
New-Item -ItemType Directory -Force $SalidaDir | Out-Null
$SalidaDir = (Resolve-Path $SalidaDir).Path

if (-not $JsExe) {
    $bunJunto = Join-Path (Split-Path $ObsidiumExe -Parent) 'bun.exe'
    if (Test-Path $bunJunto) { $JsExe = $bunJunto }
    elseif (Get-Command node -ErrorAction SilentlyContinue) { $JsExe = 'node' }
    elseif (Get-Command bun -ErrorAction SilentlyContinue) { $JsExe = 'bun' }
    else { throw 'No se encontro bun ni node para ejecutar confiar.mjs' }
}

$ConfiarScript = Join-Path $PSScriptRoot 'confiar.mjs'
if (-not (Test-Path $ConfiarScript)) { throw "Falta $ConfiarScript" }

# Bloque P/Invoke unico para arbol de procesos, tiempos de CPU, memoria privada y ventanas.
if (-not ('BenchWin.TreeTracker' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace BenchWin {
    public struct ProcKey : IEquatable<ProcKey> {
        public uint Pid;
        public long CreationTime;
        public ProcKey(uint pid, long creationTime) { Pid = pid; CreationTime = creationTime; }
        public bool Equals(ProcKey other) { return Pid == other.Pid && CreationTime == other.CreationTime; }
        public override bool Equals(object obj) { return obj is ProcKey k && Equals(k); }
        public override int GetHashCode() { return unchecked((int)(Pid * 397) ^ CreationTime.GetHashCode()); }
    }

    public sealed class TreeTracker : IDisposable {
        private const uint TH32CS_SNAPPROCESS = 0x00000002;
        private const uint PROCESS_TERMINATE = 0x0001;
        private const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x1000;
        private const uint WM_CLOSE = 0x0010;
        private const uint GW_OWNER = 4;

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct PROCESSENTRY32W {
            public uint dwSize;
            public uint cntUsage;
            public uint th32ProcessID;
            public IntPtr th32DefaultHeapID;
            public uint th32ModuleID;
            public uint cntThreads;
            public uint th32ParentProcessID;
            public int pcPriClassBase;
            public uint dwFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
            public string szExeFile;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct RECT {
            public int Left;
            public int Top;
            public int Right;
            public int Bottom;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct PROCESS_MEMORY_COUNTERS_EX {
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

        private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr CreateToolhelp32Snapshot(uint dwFlags, uint th32ProcessID);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        private static extern bool Process32FirstW(IntPtr hSnapshot, ref PROCESSENTRY32W lppe);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        private static extern bool Process32NextW(IntPtr hSnapshot, ref PROCESSENTRY32W lppe);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool CloseHandle(IntPtr hObject);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetProcessTimes(IntPtr hProcess, out long lpCreationTime, out long lpExitTime, out long lpKernelTime, out long lpUserTime);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool TerminateProcess(IntPtr hProcess, uint uExitCode);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool K32GetProcessMemoryInfo(IntPtr Process, out PROCESS_MEMORY_COUNTERS_EX ppsmemCounters, uint cb);

        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr hWnd);

        [DllImport("user32.dll")]
        private static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

        [DllImport("user32.dll")]
        private static extern IntPtr GetWindow(IntPtr hWnd, uint uCmd);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

        private readonly uint _rootPid;
        private readonly Dictionary<uint, long> _active = new Dictionary<uint, long>();
        private readonly Dictionary<uint, long[]> _exited = new Dictionary<uint, long[]>();
        private readonly Dictionary<ProcKey, IntPtr> _handles = new Dictionary<ProcKey, IntPtr>();
        private readonly Dictionary<ProcKey, long> _cpuTicks = new Dictionary<ProcKey, long>();

        public TreeTracker(uint rootPid) {
            _rootPid = rootPid;
            IntPtr h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, rootPid);
            if (h != IntPtr.Zero) {
                if (GetProcessTimes(h, out long ct, out long et, out long kt, out long ut)) {
                    var key = new ProcKey(rootPid, ct);
                    _handles[key] = h;
                    _cpuTicks[key] = kt + ut;
                    if (et == 0) {
                        _active[rootPid] = ct;
                    } else {
                        _exited[rootPid] = new long[] { ct, et };
                    }
                } else {
                    CloseHandle(h);
                }
            }
        }

        public int ActiveCount { get { return _active.Count; } }

        public uint[] ActivePids() {
            var arr = new uint[_active.Count];
            _active.Keys.CopyTo(arr, 0);
            return arr;
        }

        public void Sample() {
            var snap = new List<uint[]>(128);
            var snapPids = new HashSet<uint>();
            IntPtr hSnap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if (hSnap != IntPtr.Zero && hSnap != new IntPtr(-1)) {
                try {
                    var pe = new PROCESSENTRY32W();
                    pe.dwSize = (uint)Marshal.SizeOf<PROCESSENTRY32W>();
                    if (Process32FirstW(hSnap, ref pe)) {
                        do {
                            snap.Add(new uint[] { pe.th32ProcessID, pe.th32ParentProcessID });
                            snapPids.Add(pe.th32ProcessID);
                        } while (Process32NextW(hSnap, ref pe));
                    }
                } finally {
                    CloseHandle(hSnap);
                }
            }

            long nowFt = DateTime.UtcNow.ToFileTimeUtc();
            var toMove = new List<uint>();
            foreach (var kv in _active) {
                var key = new ProcKey(kv.Key, kv.Value);
                if (_handles.TryGetValue(key, out IntPtr h)) {
                    if (GetProcessTimes(h, out _, out long et, out long kt, out long ut)) {
                        long total = kt + ut;
                        if (!_cpuTicks.TryGetValue(key, out long prev) || total > prev) {
                            _cpuTicks[key] = total;
                        }
                        if (et != 0 || !snapPids.Contains(kv.Key)) {
                            _exited[kv.Key] = new long[] { kv.Value, et != 0 ? et : nowFt };
                            toMove.Add(kv.Key);
                        }
                    } else if (!snapPids.Contains(kv.Key)) {
                        _exited[kv.Key] = new long[] { kv.Value, nowFt };
                        toMove.Add(kv.Key);
                    }
                }
            }
            foreach (uint p in toMove) {
                _active.Remove(p);
            }

            var rejected = new HashSet<uint>();
            bool changed = true;
            while (changed) {
                changed = false;
                for (int i = 0; i < snap.Count; i++) {
                    uint pid = snap[i][0];
                    uint ppid = snap[i][1];
                    if (pid == 0 || _active.ContainsKey(pid) || rejected.Contains(pid)) {
                        continue;
                    }
                    long pStart = 0;
                    long pEnd = long.MaxValue;
                    bool parentKnown = false;
                    if (_active.TryGetValue(ppid, out long actStart)) {
                        pStart = actStart;
                        parentKnown = true;
                    } else if (_exited.TryGetValue(ppid, out long[] exBounds)) {
                        pStart = exBounds[0];
                        pEnd = exBounds[1];
                        parentKnown = true;
                    }
                    if (!parentKnown) {
                        continue;
                    }

                    IntPtr h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
                    if (h == IntPtr.Zero) {
                        rejected.Add(pid);
                        continue;
                    }
                    if (!GetProcessTimes(h, out long ct, out long et, out long kt, out long ut) || ct < pStart || ct > pEnd) {
                        CloseHandle(h);
                        rejected.Add(pid);
                        continue;
                    }

                    var key = new ProcKey(pid, ct);
                    if (_handles.ContainsKey(key)) {
                        CloseHandle(h);
                    } else {
                        _handles[key] = h;
                    }
                    long total = kt + ut;
                    if (!_cpuTicks.TryGetValue(key, out long prev) || total > prev) {
                        _cpuTicks[key] = total;
                    }
                    if (et == 0) {
                        _active[pid] = ct;
                        changed = true;
                    } else {
                        _exited[pid] = new long[] { ct, et };
                        rejected.Add(pid);
                    }
                }
            }
        }

        public double TotalCpuSeconds() {
            long ticks = 0;
            foreach (long v in _cpuTicks.Values) {
                ticks += v;
            }
            return ticks / 10000000.0;
        }

        public long TotalPrivateBytes() {
            long sum = 0;
            uint size = (uint)Marshal.SizeOf<PROCESS_MEMORY_COUNTERS_EX>();
            foreach (var kv in _active) {
                var key = new ProcKey(kv.Key, kv.Value);
                if (_handles.TryGetValue(key, out IntPtr h)) {
                    var pmc = new PROCESS_MEMORY_COUNTERS_EX();
                    pmc.cb = size;
                    if (K32GetProcessMemoryInfo(h, out pmc, size)) {
                        sum += (long)pmc.PrivateUsage.ToUInt64();
                    }
                }
            }
            return sum;
        }

        public IntPtr FindVisibleWindow(int minWidth, int minHeight) {
            IntPtr found = IntPtr.Zero;
            EnumWindowsProc cb = (hWnd, lParam) => {
                if (!IsWindowVisible(hWnd)) { return true; }
                GetWindowThreadProcessId(hWnd, out uint pid);
                if (!_active.ContainsKey(pid)) { return true; }
                if (GetWindowRect(hWnd, out RECT r)) {
                    if ((r.Right - r.Left) >= minWidth && (r.Bottom - r.Top) >= minHeight) {
                        found = hWnd;
                        return false;
                    }
                }
                return true;
            };
            EnumWindows(cb, IntPtr.Zero);
            GC.KeepAlive(cb);
            return found;
        }

        public IntPtr FindMainWindow() {
            IntPtr best = IntPtr.Zero;
            long bestScore = -1;
            EnumWindowsProc cb = (hWnd, lParam) => {
                if (!IsWindowVisible(hWnd)) { return true; }
                GetWindowThreadProcessId(hWnd, out uint pid);
                if (!_active.ContainsKey(pid)) { return true; }
                if (GetWindowRect(hWnd, out RECT r)) {
                    long w = r.Right - r.Left;
                    long h = r.Bottom - r.Top;
                    if (w < 200 || h < 200) { return true; }
                    long score = w * h;
                    if (GetWindow(hWnd, GW_OWNER) == IntPtr.Zero) { score += 100000000L; }
                    if (pid == _rootPid) { score += 1000000000L; }
                    if (score > bestScore) {
                        bestScore = score;
                        best = hWnd;
                    }
                }
                return true;
            };
            EnumWindows(cb, IntPtr.Zero);
            GC.KeepAlive(cb);
            return best;
        }

        public static bool PostClose(IntPtr hWnd) {
            return PostMessageW(hWnd, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
        }

        public void KillRemaining() {
            foreach (var kv in new Dictionary<uint, long>(_active)) {
                IntPtr h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, false, kv.Key);
                if (h != IntPtr.Zero) {
                    try {
                        if (GetProcessTimes(h, out long ct, out _, out _, out _) && ct == kv.Value) {
                            TerminateProcess(h, 1);
                        }
                    } finally {
                        CloseHandle(h);
                    }
                }
            }
        }

        public void Dispose() {
            foreach (IntPtr h in _handles.Values) {
                if (h != IntPtr.Zero) {
                    CloseHandle(h);
                }
            }
            _handles.Clear();
        }
    }
}
'@
}

function Get-WorkingSetPrivateMB {
    param([uint32[]]$Pids)
    if (-not $Pids -or $Pids.Count -eq 0) { return 0.0 }
    $filter = ($Pids | ForEach-Object { "IDProcess=$_" }) -join ' OR '
    $rows = Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter $filter -Property IDProcess, WorkingSetPrivate -ErrorAction SilentlyContinue
    if (-not $rows) { return 0.0 }
    $sum = ($rows | Measure-Object -Property WorkingSetPrivate -Sum).Sum
    if (-not $sum) { return 0.0 }
    return [double]$sum / 1MB
}

function Start-AppProcess {
    param([string]$Exe, [string[]]$LaunchArgs)
    $psi = [System.Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in $LaunchArgs) { [void]$psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    return [System.Diagnostics.Process]::Start($psi)
}

function Close-TrackedTree {
    param([BenchWin.TreeTracker]$Tracker)
    $Tracker.Sample()
    if ($Tracker.ActiveCount -eq 0) { return @{ ok = $true; cierre_s = 0.0; error = $null } }
    $hwnd = $Tracker.FindMainWindow()
    if ($hwnd -eq [IntPtr]::Zero) {
        $Tracker.KillRemaining()
        return @{ ok = $false; cierre_s = $null; error = 'No se encontro ventana principal para cerrar' }
    }
    $closeSw = [System.Diagnostics.Stopwatch]::StartNew()
    [void][BenchWin.TreeTracker]::PostClose($hwnd)
    while ($Tracker.ActiveCount -gt 0 -and $closeSw.Elapsed.TotalSeconds -lt 20.0) {
        Start-Sleep -Milliseconds 50
        $Tracker.Sample()
    }
    if ($Tracker.ActiveCount -eq 0) {
        return @{ ok = $true; cierre_s = [Math]::Round($closeSw.Elapsed.TotalSeconds, 3); error = $null }
    }
    $Tracker.KillRemaining()
    return @{ ok = $false; cierre_s = $null; error = 'No cerro en 20 s tras WM_CLOSE' }
}

function Invoke-Warmup {
    param(
        [string]$Programa,
        [string]$Exe,
        [string[]]$BaseArgs,
        [int]$CdpPort,
        [string]$CapturaPath
    )
    Write-Host "Calentamiento de $Programa..."
    $policyPath = 'HKLM:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
    $policyExisted = Test-Path $policyPath
    $usedEnvPolicy = $false
    $launchArgs = @($BaseArgs)
    $tracker = $null
    $renderer = ''

    try {
        if ($Programa -eq 'obsidium') {
            try {
                New-Item -Force $policyPath | Out-Null
                Set-ItemProperty $policyPath 'obsidium.exe' "--remote-debugging-port=$CdpPort"
            } catch {
                $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$CdpPort"
                $usedEnvPolicy = $true
            }
        } else {
            $launchArgs += "--remote-debugging-port=$CdpPort"
        }

        $proc = Start-AppProcess -Exe $Exe -LaunchArgs $launchArgs
        $tracker = [BenchWin.TreeTracker]::new([uint32]$proc.Id)

        $jsOut = & $JsExe $ConfiarScript $CdpPort $CapturaPath
        if ($LASTEXITCODE -ne 0) {
            throw "Fallo confiar.mjs en $Programa (codigo $LASTEXITCODE)"
        }
        $lastLine = ($jsOut | Select-Object -Last 1)
        try {
            $info = $lastLine | ConvertFrom-Json
            if ($info.renderer) { $renderer = [string]$info.renderer }
        } catch {}

        $cierre = Close-TrackedTree -Tracker $tracker
        if (-not $cierre.ok) {
            throw "Calentamiento de $Programa no cerro limpio: $($cierre.error)"
        }
    } finally {
        if ($Programa -eq 'obsidium') {
            if ($usedEnvPolicy) {
                Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
            } else {
                if ($policyExisted) {
                    Remove-ItemProperty $policyPath 'obsidium.exe' -ErrorAction SilentlyContinue
                } else {
                    Remove-Item $policyPath -Recurse -ErrorAction SilentlyContinue
                }
            }
        }
        if ($tracker) {
            if ($tracker.ActiveCount -gt 0) { $tracker.KillRemaining() }
            $tracker.Dispose()
        }
        Start-Sleep -Seconds 2
    }
    return $renderer
}

function Invoke-Sample {
    param(
        [string]$Programa,
        [string]$Exe,
        [string[]]$LaunchArgs,
        [int]$Vuelta,
        [int]$OrdenEnVuelta
    )
    Write-Host "Vuelta $Vuelta ($OrdenEnVuelta/2): $Programa"
    $tracker = $null
    $failReason = $null
    $ventanaS = $null
    $listaS = $null
    $cpuS = $null
    $mem60 = $null
    $res60 = $null
    $procs60 = $null
    $picoMb = 0.0
    $reposoPct = $null
    $cierreS = $null

    try {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $proc = Start-AppProcess -Exe $Exe -LaunchArgs $LaunchArgs
        $tracker = [BenchWin.TreeTracker]::new([uint32]$proc.Id)
        $lastMemPollS = -1.0

        # Fase 1: esperar primera ventana visible con tamano real sondeando cada 20 ms.
        while ($sw.Elapsed.TotalSeconds -lt 120.0) {
            $tracker.Sample()
            if ($tracker.ActiveCount -eq 0) {
                $failReason = 'El proceso termino antes de mostrar ventana'
                break
            }
            $hwnd = $tracker.FindVisibleWindow(200, 200)
            if ($hwnd -ne [IntPtr]::Zero) {
                $ventanaS = $sw.Elapsed.TotalSeconds
                break
            }
            if (($sw.Elapsed.TotalSeconds - $lastMemPollS) -ge 1.0) {
                $ws = Get-WorkingSetPrivateMB $tracker.ActivePids()
                if ($ws -gt $picoMb) { $picoMb = $ws }
                $lastMemPollS = $sw.Elapsed.TotalSeconds
            }
            Start-Sleep -Milliseconds 20
        }

        if ($null -eq $ventanaS -and -not $failReason) {
            $failReason = 'No mostro ventana visible en 120 s'
        }

        # Fase 2: esperar calma (2 s seguidos < 10% de un nucleo en tramos de 0.5 s) y foto de 60 s.
        if (-not $failReason) {
            $prevCpu = $tracker.TotalCpuSeconds()
            $prevTime = $sw.Elapsed.TotalSeconds
            $calmStreak = 0
            $calmStartS = $null
            $calmStartCpu = $null
            $cpu45 = $null
            $t45 = $null
            $cpu60 = $null
            $t60 = $null

            while ($true) {
                if (($null -ne $listaS) -and ($null -ne $mem60)) { break }
                if ($sw.Elapsed.TotalSeconds -ge 120.0 -and $null -eq $listaS) {
                    $failReason = 'No se calmo en 120 s'
                    break
                }

                Start-Sleep -Milliseconds 500
                $tracker.Sample()
                $curTime = $sw.Elapsed.TotalSeconds
                $curCpu = $tracker.TotalCpuSeconds()

                if ($tracker.ActiveCount -eq 0) {
                    $failReason = 'Todos los procesos terminaron inesperadamente'
                    break
                }

                if ($null -eq $listaS) {
                    $dt = $curTime - $prevTime
                    $dCpu = $curCpu - $prevCpu
                    $pct = if ($dt -gt 0) { ($dCpu / $dt) * 100.0 } else { 999.0 }
                    if ($pct -lt 10.0) {
                        if ($calmStreak -eq 0) {
                            $calmStartS = $prevTime
                            $calmStartCpu = $prevCpu
                        }
                        $calmStreak++
                        if ($calmStreak -ge 4 -and ($curTime - $calmStartS) -ge 2.0) {
                            $listaS = $calmStartS
                            $cpuS = $calmStartCpu
                        }
                    } else {
                        $calmStreak = 0
                        $calmStartS = $null
                        $calmStartCpu = $null
                    }
                }

                if (($curTime - $lastMemPollS) -ge 1.0) {
                    $ws = Get-WorkingSetPrivateMB $tracker.ActivePids()
                    if ($ws -gt $picoMb) { $picoMb = $ws }
                    $lastMemPollS = $curTime
                }

                if (($null -eq $cpu45) -and ($curTime -ge 45.0)) {
                    $cpu45 = $curCpu
                    $t45 = $curTime
                }

                if (($null -eq $mem60) -and ($curTime -ge 60.0)) {
                    $cpu60 = $curCpu
                    $t60 = $curTime
                    $pids60 = $tracker.ActivePids()
                    $procs60 = $pids60.Count
                    $mem60 = Get-WorkingSetPrivateMB $pids60
                    if ($mem60 -gt $picoMb) { $picoMb = $mem60 }
                    $lastMemPollS = $curTime
                    $res60 = [double]$tracker.TotalPrivateBytes() / 1MB
                    if ($null -ne $cpu45 -and ($t60 - $t45) -gt 0) {
                        $reposoPct = (($cpu60 - $cpu45) / ($t60 - $t45)) * 100.0
                    }
                }

                $prevCpu = $curCpu
                $prevTime = $curTime
            }
        }

        # Fase 3: cierre limpio con WM_CLOSE.
        $cierre = Close-TrackedTree -Tracker $tracker
        if ($cierre.ok) {
            $cierreS = $cierre.cierre_s
        } elseif (-not $failReason) {
            $failReason = $cierre.error
        }
    } catch {
        if (-not $failReason) { $failReason = [string]$_.Exception.Message }
    } finally {
        if ($tracker) {
            if ($tracker.ActiveCount -gt 0) { $tracker.KillRemaining() }
            $tracker.Dispose()
        }
        Start-Sleep -Seconds 2
    }

    $valida = ($null -eq $failReason) -and ($null -ne $ventanaS) -and ($null -ne $listaS) -and ($null -ne $mem60) -and ($null -ne $cierreS)
    if (-not $valida -and -not $failReason) { $failReason = 'Muestra incompleta' }

    return [ordered]@{
        vuelta = $Vuelta
        orden_en_vuelta = $OrdenEnVuelta
        valida = [bool]$valida
        error = $failReason
        ventana_s = if ($null -ne $ventanaS) { [Math]::Round($ventanaS, 3) } else { $null }
        lista_s = if ($null -ne $listaS) { [Math]::Round($listaS, 3) } else { $null }
        cpu_s = if ($null -ne $cpuS) { [Math]::Round($cpuS, 3) } else { $null }
        memoria_mb = if ($null -ne $mem60) { [Math]::Round($mem60, 2) } else { $null }
        reservada_mb = if ($null -ne $res60) { [Math]::Round($res60, 2) } else { $null }
        procesos = $procs60
        pico_mb = if ($picoMb -gt 0) { [Math]::Round($picoMb, 2) } else { $null }
        reposo_pct = if ($null -ne $reposoPct) { [Math]::Round($reposoPct, 2) } else { $null }
        cierre_s = if ($null -ne $cierreS) { [Math]::Round($cierreS, 3) } else { $null }
    }
}

function Get-DirSizeMB {
    param([string]$Dir)
    $sum = (Get-ChildItem $Dir -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if (-not $sum) { return 0.0 }
    return [Math]::Round(([double]$sum / 1MB), 2)
}

function Get-FileSizeMB {
    param([string]$FilePath)
    if (-not $FilePath -or -not (Test-Path $FilePath)) { return $null }
    return [Math]::Round(([double](Get-Item $FilePath).Length / 1MB), 2)
}

# Datos propios y persistentes de VS Code aislados de los datos del usuario.
$vsBaseData = Join-Path $env:TEMP "bench-vscode-$PID"
$vsUserData = Join-Path $vsBaseData 'user-data'
$vsExtDir = Join-Path $vsBaseData 'extensions'
if (Test-Path $vsBaseData) { Remove-Item $vsBaseData -Recurse -Force }
New-Item -ItemType Directory -Force $vsUserData, $vsExtDir | Out-Null

$obsArgs = @($Carpeta)
# La bienvenida del primer uso tapa la pregunta de confianza: sin ninguna de las dos, la carpeta queda de confianza como en Obsidium.
$vsArgs = @('--user-data-dir', $vsUserData, '--extensions-dir', $vsExtDir, '--disable-updates', '--skip-welcome', '--disable-workspace-trust', $Carpeta)

$muestrasObs = [System.Collections.Generic.List[object]]::new()
$muestrasVs = [System.Collections.Generic.List[object]]::new()
$renderers = [System.Collections.Generic.List[string]]::new()

try {
    $rObs = Invoke-Warmup -Programa 'obsidium' -Exe $ObsidiumExe -BaseArgs $obsArgs -CdpPort 9333 -CapturaPath (Join-Path $SalidaDir 'calentamiento-obsidium.png')
    if ($rObs) { $renderers.Add($rObs) }

    $rVs = Invoke-Warmup -Programa 'vscode' -Exe $VSCodeExe -BaseArgs $vsArgs -CdpPort 9334 -CapturaPath (Join-Path $SalidaDir 'calentamiento-vscode.png')
    if ($rVs) { $renderers.Add($rVs) }

    for ($v = 1; $v -le $Vueltas; $v++) {
        $orden = if ($v % 2 -eq 1) { @('obsidium', 'vscode') } else { @('vscode', 'obsidium') }
        for ($idx = 0; $idx -lt $orden.Count; $idx++) {
            $prog = $orden[$idx]
            if ($prog -eq 'obsidium') {
                $m = Invoke-Sample -Programa 'obsidium' -Exe $ObsidiumExe -LaunchArgs $obsArgs -Vuelta $v -OrdenEnVuelta ($idx + 1)
                $muestrasObs.Add($m)
            } else {
                $m = Invoke-Sample -Programa 'vscode' -Exe $VSCodeExe -LaunchArgs $vsArgs -Vuelta $v -OrdenEnVuelta ($idx + 1)
                $muestrasVs.Add($m)
            }
        }
    }
} finally {
    if (Test-Path $vsBaseData) { Remove-Item $vsBaseData -Recurse -Force -ErrorAction SilentlyContinue }
}

$cpuInfo = Get-CimInstance Win32_Processor | Select-Object -First 1
$csInfo = Get-CimInstance Win32_ComputerSystem
$osInfo = Get-CimInstance Win32_OperatingSystem
$gpuNames = ((Get-CimInstance Win32_VideoController).Name | Where-Object { $_ }) -join ', '

$rendererPrincipal = ($renderers | Where-Object { $_ } | Select-Object -First 1)
if (-not $rendererPrincipal) { $rendererPrincipal = 'desconocido' }
$tipoDibujo = if ($rendererPrincipal -match 'SwiftShader|Microsoft Basic Render|llvmpipe|Software|WARP') {
    "por procesador ($rendererPrincipal)"
} elseif ($rendererPrincipal -eq 'sin WebGL' -or $rendererPrincipal -eq 'desconocido') {
    $rendererPrincipal
} else {
    "por GPU ($rendererPrincipal)"
}

if (-not $ObsidiumVersion) {
    $ObsidiumVersion = (Get-Item $ObsidiumExe).VersionInfo.ProductVersion
}
if (-not $VSCodeVersion) {
    $VSCodeVersion = (Get-Item $VSCodeExe).VersionInfo.ProductVersion
}
if (-not $CarpetaEtiqueta) {
    $CarpetaEtiqueta = Split-Path $Carpeta -Leaf
}

$resultado = [ordered]@{
    fecha = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    carpeta = $CarpetaEtiqueta
    carpeta_ruta = $Carpeta
    vueltas = $Vueltas
    maquina = [ordered]@{
        cpu = ($cpuInfo.Name ?? 'desconocido').Trim()
        nucleos_logicos = [Environment]::ProcessorCount
        ram_gb = [Math]::Round(([double]$csInfo.TotalPhysicalMemory / 1GB), 1)
        windows = "$($osInfo.Caption.Trim()) ($($osInfo.Version))"
        gpu = $gpuNames
        dibujo = $tipoDibujo
    }
    programas = [ordered]@{
        obsidium = [ordered]@{
            nombre = 'Obsidium'
            version = $ObsidiumVersion
            descarga_mb = Get-FileSizeMB $ObsidiumArchivo
            descarga_formato = '.7z'
            instalado_mb = Get-DirSizeMB (Split-Path $ObsidiumExe -Parent)
            muestras = $muestrasObs.ToArray()
        }
        vscode = [ordered]@{
            nombre = 'VS Code'
            version = $VSCodeVersion
            descarga_mb = Get-FileSizeMB $VSCodeArchivo
            descarga_formato = '.zip'
            instalado_mb = Get-DirSizeMB (Split-Path $VSCodeExe -Parent)
            muestras = $muestrasVs.ToArray()
        }
    }
}

$jsonPath = Join-Path $SalidaDir 'resultados.json'
$resultado | ConvertTo-Json -Depth 6 | Set-Content -Path $jsonPath -Encoding utf8

$validasObs = @($muestrasObs | Where-Object { $_.valida }).Count
$validasVs = @($muestrasVs | Where-Object { $_.valida }).Count
if ($validasObs -lt 3 -or $validasVs -lt 3) {
    throw "Muestras validas insuficientes (Obsidium: $validasObs/$Vueltas, VS Code: $validasVs/$Vueltas; minimo 3)"
}
