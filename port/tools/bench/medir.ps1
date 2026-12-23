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
    [ValidateSet('sin-extensiones', 'con-extensiones')]
    [string]$Perfil = 'sin-extensiones',
    [int]$Vueltas = 5,
    [string]$JsExe = '',
    [switch]$SinAhorro,
    [switch]$EnMiPC
)

$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -and -not $EnMiPC) {
    throw 'Por seguridad este script solo se ejecuta en GitHub Actions o con -EnMiPC.'
}

$ObsidiumExe = (Resolve-Path $ObsidiumExe).Path
$VSCodeExe = (Resolve-Path $VSCodeExe).Path

# En una PC con dueno, cada editor estrena perfil: una copia de Obsidium con otro identificador (misma longitud) guarda sus datos aparte.
$ObsidiumId = 'com.fixerr.obsidium'
$casaVSCode = ''
if ($EnMiPC) {
    if (Get-Process obsidium, Code -ErrorAction SilentlyContinue) { throw 'Cierra Obsidium y VS Code antes de medir.' }
    $latin = [System.Text.Encoding]::Latin1
    $texto = $latin.GetString([System.IO.File]::ReadAllBytes($ObsidiumExe))
    if ([regex]::Matches($texto, 'com\.fixerr\.obsidium').Count -ne 1) { throw 'Se esperaba el identificador una sola vez en obsidium.exe' }
    $ObsidiumId = 'com.fixerr.medidium'
    $copia = Join-Path (Split-Path $ObsidiumExe -Parent) 'obsidium-medicion.exe'
    [System.IO.File]::WriteAllBytes($copia, $latin.GetBytes($texto.Replace('com.fixerr.obsidium', $ObsidiumId)))
    $ObsidiumExe = $copia
    foreach ($base in $env:APPDATA, $env:LOCALAPPDATA) {
        if (Test-Path (Join-Path $base $ObsidiumId)) { throw "Ya existe $(Join-Path $base $ObsidiumId): borralo para empezar con un perfil nuevo" }
    }
    # VS Code guarda datos compartidos en la carpeta del usuario aunque se le de otro perfil.
    $casaVSCode = Join-Path $env:TEMP "bench-casa-$PID"
    New-Item -ItemType Directory -Force $casaVSCode | Out-Null
}
$ObsidiumNombre = Split-Path $ObsidiumExe -Leaf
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

        // WM_SYSCOMMAND con SC_MINIMIZE o SC_RESTORE, como el boton de la ventana.
        public static bool PostMinimize(IntPtr hWnd, bool minimize) {
            return PostMessageW(hWnd, 0x0112, (IntPtr)(minimize ? 0xF020 : 0xF120), IntPtr.Zero);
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
    # Sin lectura devuelve $null, nunca 0: pareceria que no gasta memoria.
    if (-not $Pids -or $Pids.Count -eq 0) { return $null }
    $filter = ($Pids | ForEach-Object { "IDProcess=$_" }) -join ' OR '
    $rows = Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter $filter -Property IDProcess, WorkingSetPrivate -ErrorAction SilentlyContinue
    if (-not $rows) { return $null }
    $sum = ($rows | Measure-Object -Property WorkingSetPrivate -Sum).Sum
    if (-not $sum) { return $null }
    return [double]$sum / 1MB
}

function Start-AppProcess {
    param([string]$Exe, [string[]]$LaunchArgs)
    $psi = [System.Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in $LaunchArgs) { [void]$psi.ArgumentList.Add($a) }
    $psi.UseShellExecute = $false
    if ($casaVSCode -and $Exe -eq $VSCodeExe) { $psi.Environment['USERPROFILE'] = $casaVSCode }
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
        [string]$CapturaPath,
        [string[]]$ExtraConfiarArgs = @()
    )
    Write-Host "Calentamiento de $Programa..."
    $policyPath = 'HKLM:\Software\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments'
    $policyExisted = Test-Path $policyPath
    $usedEnvPolicy = $false
    $launchArgs = @($BaseArgs)
    $tracker = $null
    $res = @{ renderer = ''; openedFiles = @(); activatedExtensions = @() }

    try {
        if ($Programa -eq 'obsidium') {
            try {
                if ($EnMiPC) { throw 'En una PC con dueno no se tocan las politicas' }
                New-Item -Force $policyPath | Out-Null
                Set-ItemProperty $policyPath $ObsidiumNombre "--remote-debugging-port=$CdpPort"
            } catch {
                $previo = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
                $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$CdpPort"
                $usedEnvPolicy = $true
            }
        } else {
            $launchArgs += "--remote-debugging-port=$CdpPort"
        }

        $proc = Start-AppProcess -Exe $Exe -LaunchArgs $launchArgs
        $tracker = [BenchWin.TreeTracker]::new([uint32]$proc.Id)

        $jsArgs = @($ConfiarScript, $CdpPort, $CapturaPath)
        if ($ExtraConfiarArgs.Count -gt 0) { $jsArgs += $ExtraConfiarArgs }
        $jsOut = & $JsExe @jsArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Fallo confiar.mjs en $Programa (codigo $LASTEXITCODE)"
        }
        $lastLine = ($jsOut | Select-Object -Last 1)
        try {
            $info = $lastLine | ConvertFrom-Json
            if ($info.renderer) { $res.renderer = [string]$info.renderer }
            if ($info.openedFiles) { $res.openedFiles = @($info.openedFiles | ForEach-Object { [string]$_ }) }
            if ($info.activatedExtensions) { $res.activatedExtensions = @($info.activatedExtensions | ForEach-Object { [string]$_ }) }
        } catch {}

        $cierre = Close-TrackedTree -Tracker $tracker
        if (-not $cierre.ok) {
            throw "Calentamiento de $Programa no cerro limpio: $($cierre.error)"
        }
    } finally {
        if ($Programa -eq 'obsidium') {
            if ($usedEnvPolicy) {
                $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $previo
            } else {
                if ($policyExisted) {
                    Remove-ItemProperty $policyPath $ObsidiumNombre -ErrorAction SilentlyContinue
                } else {
                    Remove-Item $policyPath -Recurse -ErrorAction SilentlyContinue
                }
            }
        }
        if ($tracker) {
            $tracker.Sample()
            if ($tracker.ActiveCount -gt 0) { $tracker.KillRemaining() }
            $tracker.Dispose()
        }
        Start-Sleep -Seconds 2
    }
    return $res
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
    $reposoTardePct = $null
    $memAntesMin = $null
    $memMin = $null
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
        } elseif ($ventanaS -ge 44.0) {
            # Las lecturas de los 45 y 60 s se toman despues de la ventana.
            $failReason = 'La ventana tardo demasiado para medir a los 45 y 60 s'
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
            $cpu90 = $null
            $t90 = $null

            while ($true) {
                if (($null -ne $listaS) -and ($null -ne $mem60) -and ($null -ne $reposoTardePct)) { break }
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

                # El pico y la memoria son de los primeros 60 s; despues solo se mira el procesador.
                if (($null -eq $mem60) -and ($curTime - $lastMemPollS) -ge 1.0) {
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
                    if ($null -eq $mem60) {
                        $failReason = 'Sin lectura de memoria a los 60 s'
                        break
                    }
                    if ($mem60 -gt $picoMb) { $picoMb = $mem60 }
                    $lastMemPollS = $curTime
                    $res60 = [double]$tracker.TotalPrivateBytes() / 1MB
                    if ($null -ne $cpu45 -and ($t60 - $t45) -gt 0) {
                        $reposoPct = (($cpu60 - $cpu45) / ($t60 - $t45)) * 100.0
                    }
                }

                # Segunda lectura en reposo: a los 45-60 s un equipo lento aun puede estar arrancando.
                if (($null -eq $cpu90) -and ($curTime -ge 90.0)) {
                    $cpu90 = $curCpu
                    $t90 = $curTime
                } elseif (($null -ne $cpu90) -and ($null -eq $reposoTardePct) -and ($curTime -ge 105.0)) {
                    $reposoTardePct = (($curCpu - $cpu90) / ($curTime - $t90)) * 100.0
                    # Memoria justo antes de minimizar y 30 s despues.
                    $memAntesMin = Get-WorkingSetPrivateMB $tracker.ActivePids()
                    $ventana = $tracker.FindMainWindow()
                    [void][BenchWin.TreeTracker]::PostMinimize($ventana, $true)
                    Start-Sleep -Seconds 30
                    $tracker.Sample()
                    $memMin = Get-WorkingSetPrivateMB $tracker.ActivePids()
                    [void][BenchWin.TreeTracker]::PostMinimize($ventana, $false)
                    Start-Sleep -Seconds 3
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
            $tracker.Sample()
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
        reposo_tarde_pct = if ($null -ne $reposoTardePct) { [Math]::Round($reposoTardePct, 2) } else { $null }
        antes_minimizar_mb = if ($null -ne $memAntesMin) { [Math]::Round($memAntesMin, 2) } else { $null }
        minimizada_mb = if ($null -ne $memMin) { [Math]::Round($memMin, 2) } else { $null }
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

Add-Type -AssemblyName System.IO.Compression.FileSystem

function Get-OpenVsxMeta {
    param([string]$ExtId)
    $parts = $ExtId.Split('.', 2)
    if ($parts.Count -ne 2 -or -not $parts[0] -or -not $parts[1]) {
        throw "Id de extension invalido: $ExtId"
    }
    $pub = $parts[0]
    $name = $parts[1]
    $urls = @(
        "https://open-vsx.org/api/$pub/$name/win32-x64",
        "https://open-vsx.org/api/$pub/$name"
    )
    foreach ($url in $urls) {
        for ($try = 1; $try -le 3; $try++) {
            try {
                $resp = Invoke-RestMethod -Uri $url -Headers @{ Accept = 'application/json' } -TimeoutSec 30
                if ($resp -and -not $resp.error -and $resp.files -and $resp.files.download) {
                    return $resp
                }
                break
            } catch {
                $code = if ($_.Exception.Response) { [int]$_.Exception.Response.StatusCode } else { $null }
                if ($code -eq 404 -or ($code -eq 400 -and $url.EndsWith('/win32-x64'))) { break }
                if ($try -eq 3) { throw "Error consultando Open VSX ($url): $($_.Exception.Message)" }
                Start-Sleep -Seconds 1
            }
        }
    }
    return $null
}

function Read-VsixPackageJson {
    param([string]$VsixPath)
    $zip = [System.IO.Compression.ZipFile]::OpenRead($VsixPath)
    try {
        $entry = $zip.Entries | Where-Object { ($_.FullName -replace '\\', '/') -eq 'extension/package.json' } | Select-Object -First 1
        if (-not $entry) { throw "El VSIX no contiene extension/package.json: $VsixPath" }
        $stream = $entry.Open()
        try {
            $reader = [System.IO.StreamReader]::new($stream, [System.Text.Encoding]::UTF8)
            try {
                return ($reader.ReadToEnd() | ConvertFrom-Json)
            } finally {
                $reader.Dispose()
            }
        } finally {
            $stream.Dispose()
        }
    } finally {
        $zip.Dispose()
    }
}

function Expand-VsixExtensionDir {
    param([string]$VsixPath, [string]$DestDir)
    if (Test-Path $DestDir) { Remove-Item $DestDir -Recurse -Force }
    New-Item -ItemType Directory -Force $DestDir | Out-Null
    $destFull = [System.IO.Path]::GetFullPath($DestDir)
    if (-not $destFull.EndsWith([System.IO.Path]::DirectorySeparatorChar)) {
        $destFull += [System.IO.Path]::DirectorySeparatorChar
    }
    $zip = [System.IO.Compression.ZipFile]::OpenRead($VsixPath)
    try {
        foreach ($entry in $zip.Entries) {
            $norm = $entry.FullName -replace '\\', '/'
            if ($norm -notmatch '^extension/(.+)$') { continue }
            $rel = $Matches[1]
            if ($rel.EndsWith('/')) { continue }
            $target = [System.IO.Path]::GetFullPath((Join-Path $destFull ($rel -replace '/', [System.IO.Path]::DirectorySeparatorChar)))
            if (-not $target.StartsWith($destFull, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Ruta insegura en VSIX: $($entry.FullName)"
            }
            $parent = Split-Path $target -Parent
            if (-not (Test-Path $parent)) { New-Item -ItemType Directory -Force $parent | Out-Null }
            $inStream = $entry.Open()
            try {
                $outStream = [System.IO.File]::Create($target)
                try {
                    $inStream.CopyTo($outStream)
                } finally {
                    $outStream.Dispose()
                }
            } finally {
                $inStream.Dispose()
            }
        }
    } finally {
        $zip.Dispose()
    }
}

function Add-InstallOrder {
    param(
        [hashtable]$PorId,
        [string]$ExtId,
        [System.Collections.Generic.HashSet[string]]$Visitando,
        [System.Collections.Generic.HashSet[string]]$Visitados,
        [System.Collections.Generic.List[object]]$Orden
    )
    if ($Visitados.Contains($ExtId) -or $Visitando.Contains($ExtId) -or -not $PorId.ContainsKey($ExtId)) { return }
    [void]$Visitando.Add($ExtId)
    foreach ($dep in $PorId[$ExtId].deps) {
        Add-InstallOrder -PorId $PorId -ExtId $dep -Visitando $Visitando -Visitados $Visitados -Orden $Orden
    }
    [void]$Visitando.Remove($ExtId)
    [void]$Visitados.Add($ExtId)
    $Orden.Add($PorId[$ExtId])
}

function Resolve-ExtensionsFromOpenVsx {
    param([string[]]$RootIds, [string]$CacheDir)
    New-Item -ItemType Directory -Force $CacheDir | Out-Null
    $rootSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    $cola = [System.Collections.Generic.Queue[string]]::new()
    $vistos = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($rid in $RootIds) {
        [void]$rootSet.Add($rid)
        if ($vistos.Add($rid)) { $cola.Enqueue($rid) }
    }

    $descargadas = [System.Collections.Generic.List[object]]::new()
    $porId = @{}

    while ($cola.Count -gt 0) {
        $reqId = $cola.Dequeue()
        $meta = Get-OpenVsxMeta -ExtId $reqId
        if (-not $meta) {
            if ($rootSet.Contains($reqId)) {
                throw "No se encontro la extension principal '$reqId' en Open VSX"
            }
            Write-Warning "Dependencia o paquete '$reqId' no encontrado en Open VSX; se omite en la descarga"
            continue
        }

        $dlUrl = [string]$meta.files.download
        $verMeta = [string]$meta.version
        $vsixPath = Join-Path $CacheDir "$($reqId.ToLowerInvariant())-$verMeta.vsix"
        & curl.exe -fsSL --retry 3 -L $dlUrl -o $vsixPath
        if ($LASTEXITCODE -ne 0) { throw "Error descargando VSIX de $reqId desde $dlUrl" }

        $shaField = [string]($meta.files.sha256 ?? '')
        if ($shaField) {
            $expectedSha = if ($shaField -match '^[0-9a-fA-F]{64}$') {
                $shaField
            } else {
                $shaRaw = (& curl.exe -fsSL --retry 3 -L $shaField) -join "`n"
                if ($LASTEXITCODE -ne 0) { throw "Error descargando sha256 de $reqId desde $shaField" }
                $m = [regex]::Match($shaRaw, '\b[0-9a-fA-F]{64}\b')
                if (-not $m.Success) { throw "Respuesta sha256 invalida para $reqId" }
                $m.Value
            }
            $actualSha = (Get-FileHash $vsixPath -Algorithm SHA256).Hash
            if ($actualSha -ne $expectedSha.ToUpperInvariant()) {
                throw "SHA-256 invalido para $reqId (esperado $expectedSha, obtenido $actualSha)"
            }
        }

        $pkg = Read-VsixPackageJson -VsixPath $vsixPath
        $pub = [string]$pkg.publisher
        $name = [string]$pkg.name
        $version = [string]$pkg.version
        $actualId = "$pub.$name".ToLowerInvariant()
        $tp = if ($meta.targetPlatform) { [string]$meta.targetPlatform } else { 'universal' }

        $deps = [System.Collections.Generic.List[string]]::new()
        foreach ($depRaw in (@($pkg.extensionDependencies) + @($pkg.extensionPack))) {
            $dep = ([string]$depRaw).Trim()
            if (-not $dep -or $dep.StartsWith('vscode.', [System.StringComparison]::OrdinalIgnoreCase)) { continue }
            $deps.Add($dep.ToLowerInvariant())
            if ($vistos.Add($dep)) { $cola.Enqueue($dep) }
        }

        $item = [pscustomobject]@{
            id = $actualId
            publisher = $pub
            name = $name
            version = $version
            targetPlatform = $tp
            vsixPath = $vsixPath
            esPrincipal = $rootSet.Contains($reqId)
            deps = $deps.ToArray()
        }
        $descargadas.Add($item)
        $porId[$actualId] = $item
    }

    $orden = [System.Collections.Generic.List[object]]::new()
    $visitando = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    $visitados = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($item in $descargadas) {
        Add-InstallOrder -PorId $porId -ExtId $item.id -Visitando $visitando -Visitados $visitados -Orden $orden
    }
    return @{ lista = $descargadas.ToArray(); orden = $orden.ToArray() }
}

function Get-InstalledExtensions {
    param([string]$Dir)
    $map = [ordered]@{}
    if (-not (Test-Path $Dir)) { return $map }
    $obsolete = @{}
    $obsPath = Join-Path $Dir '.obsolete'
    if (Test-Path $obsPath) {
        try {
            $obsJson = Get-Content $obsPath -Raw | ConvertFrom-Json -AsHashtable
            if ($obsJson) { $obsolete = $obsJson }
        } catch {}
    }
    $items = Get-ChildItem -Path $Dir -Directory -ErrorAction SilentlyContinue | Sort-Object Name
    foreach ($item in $items) {
        if ($item.Name.StartsWith('.') -or $item.Name -eq 'node_modules' -or $item.Name.EndsWith('.vsctmp')) { continue }
        if ($obsolete[$item.Name] -eq $true) { continue }
        $pkgPath = Join-Path $item.FullName 'package.json'
        if (-not (Test-Path $pkgPath)) { continue }
        try {
            $pkg = Get-Content $pkgPath -Raw | ConvertFrom-Json
            if ($pkg.publisher -and $pkg.name -and $pkg.version) {
                $id = "$($pkg.publisher).$($pkg.name)".ToLowerInvariant()
                if (-not $map.Contains($id)) { $map[$id] = [string]$pkg.version }
            }
        } catch {}
    }
    return $map
}

function Compare-ExtensionMaps {
    param(
        [System.Collections.IDictionary]$MapA,
        [string]$NameA,
        [System.Collections.IDictionary]$MapB,
        [string]$NameB
    )
    $keys = @($MapA.Keys) + @($MapB.Keys) | Sort-Object -Unique
    $diffs = [System.Collections.Generic.List[string]]::new()
    foreach ($k in $keys) {
        $inA = $MapA.Contains($k)
        $inB = $MapB.Contains($k)
        if ($inA -and -not $inB) {
            $diffs.Add("$k ($($MapA[$k])) presente en $NameA y ausente en $NameB")
        } elseif ($inB -and -not $inA) {
            $diffs.Add("$k ($($MapB[$k])) presente en $NameB y ausente en $NameA")
        } elseif ($MapA[$k] -ne $MapB[$k]) {
            $diffs.Add("$k difiere en version: $NameA=$($MapA[$k]) vs $NameB=$($MapB[$k])")
        }
    }
    return $diffs.ToArray()
}

function Find-SampleFile {
    param([string]$RootDir, [string]$Extension, [string]$ExcludeNamePattern = '')
    $found = Get-ChildItem -Path $RootDir -Recurse -File -Filter "*.$Extension" -ErrorAction SilentlyContinue |
        Where-Object {
            $_.FullName -notmatch '[\\/](\.git|node_modules)[\\/]' -and
            (-not $ExcludeNamePattern -or $_.Name -notmatch $ExcludeNamePattern)
        } |
        Sort-Object { $_.FullName.Length }, FullName |
        Select-Object -First 1
    if (-not $found) { throw "No se encontro ningun archivo .$Extension en $RootDir" }
    return $found.FullName
}

# Datos propios y persistentes de VS Code aislados de los datos del usuario.
$vsBaseData = Join-Path $env:TEMP "bench-vscode-$PID"
$vsUserData = Join-Path $vsBaseData 'user-data'
$vsExtDir = Join-Path $vsBaseData 'extensions'
$vsixDir = Join-Path $env:TEMP "bench-vsix-$PID"
$obsExtDir = Join-Path $env:APPDATA "$ObsidiumId\workbench\extensions"
if ($SinAhorro) {
    $obsUser = Join-Path $env:APPDATA "$ObsidiumId\workbench\User"
    New-Item -ItemType Directory -Force $obsUser | Out-Null
    '{"obsidium.performance.reduceMemoryWhenMinimized": false}' | Set-Content (Join-Path $obsUser 'settings.json') -Encoding utf8
}
if (Test-Path $vsBaseData) { Remove-Item $vsBaseData -Recurse -Force }
if (Test-Path $vsixDir) { Remove-Item $vsixDir -Recurse -Force }
New-Item -ItemType Directory -Force $vsUserData, $vsExtDir | Out-Null

$obsArgs = @($Carpeta)
# Sin bienvenida ni pregunta de confianza: la carpeta queda de confianza, como en Obsidium tras el calentamiento.
$vsArgs = @('--user-data-dir', $vsUserData, '--extensions-dir', $vsExtDir, '--disable-updates', '--skip-welcome', '--disable-workspace-trust', $Carpeta)

$muestrasObs = [System.Collections.Generic.List[object]]::new()
$muestrasVs = [System.Collections.Generic.List[object]]::new()
$renderers = [System.Collections.Generic.List[string]]::new()
$extRes = $null
$obsMapBefore = $null
$vsMapBefore = $null
$diferenciasFinales = @()
$obsConfiarArgs = @()
$vsConfiarArgs = @()
$pyRel = ''
$tsRel = ''
$wObs = $null
$wVs = $null

try {
    if ($Perfil -eq 'con-extensiones') {
        $extListPath = Join-Path $PSScriptRoot 'extensiones.json'
        if (-not (Test-Path $extListPath)) { throw "Falta $extListPath" }
        $rootExtIds = @(Get-Content $extListPath -Raw | ConvertFrom-Json | ForEach-Object { [string]$_ })
        if ($rootExtIds.Count -eq 0) { throw "Lista vacia en $extListPath" }

        Write-Host "Resolviendo y descargando extensiones desde Open VSX..."
        $extRes = Resolve-ExtensionsFromOpenVsx -RootIds $rootExtIds -CacheDir $vsixDir

        # Desactiva actualizacion automatica en VS Code; en Obsidium Machine/settings.json no tiene ambito Application.
        $vsUserSettingsDir = Join-Path $vsUserData 'User'
        New-Item -ItemType Directory -Force $vsUserSettingsDir | Out-Null
        @{
            'extensions.autoUpdate' = $false
            'extensions.autoCheckUpdates' = $false
        } | ConvertTo-Json | Set-Content -Path (Join-Path $vsUserSettingsDir 'settings.json') -Encoding utf8

        $vsCodeCmd = Join-Path (Split-Path $VSCodeExe -Parent) 'bin\code.cmd'
        if (-not (Test-Path $vsCodeCmd)) { throw "No se encontro $vsCodeCmd" }
        $casaReal = $env:USERPROFILE
        if ($casaVSCode) { $env:USERPROFILE = $casaVSCode }
        foreach ($ext in $extRes.orden) {
            & $vsCodeCmd --install-extension $ext.vsixPath --user-data-dir $vsUserData --extensions-dir $vsExtDir --do-not-include-pack-dependencies --force
            if ($LASTEXITCODE -ne 0) {
                throw "Fallo al instalar $($ext.id) en VS Code (codigo $LASTEXITCODE)"
            }
        }

        $env:USERPROFILE = $casaReal

        New-Item -ItemType Directory -Force $obsExtDir | Out-Null
        foreach ($ext in $extRes.orden) {
            $folderName = "$($ext.publisher).$($ext.name)-$($ext.version)".ToLowerInvariant()
            Expand-VsixExtensionDir -VsixPath $ext.vsixPath -DestDir (Join-Path $obsExtDir $folderName)
        }

        $obsMapBefore = Get-InstalledExtensions -Dir $obsExtDir
        $vsMapBefore = Get-InstalledExtensions -Dir $vsExtDir
        $expectedMap = [ordered]@{}
        foreach ($ext in $extRes.lista) { $expectedMap[$ext.id] = $ext.version }

        $allInitDiffs = @(
            Compare-ExtensionMaps -MapA $obsMapBefore -NameA 'Obsidium' -MapB $vsMapBefore -NameB 'VS Code'
            Compare-ExtensionMaps -MapA $obsMapBefore -NameA 'Obsidium' -MapB $expectedMap -NameB 'OpenVSX'
            Compare-ExtensionMaps -MapA $vsMapBefore -NameA 'VS Code' -MapB $expectedMap -NameB 'OpenVSX'
        )
        if ($allInitDiffs.Count -gt 0) {
            throw ("Desajuste de extensiones tras instalar: " + ($allInitDiffs -join '; '))
        }

        $pyFile = Find-SampleFile -RootDir $Carpeta -Extension 'py'
        $tsFile = Find-SampleFile -RootDir $Carpeta -Extension 'ts' -ExcludeNamePattern '\.d\.ts$'
        $pyRel = [System.IO.Path]::GetRelativePath($Carpeta, $pyFile).Replace('\', '/')
        $tsRel = [System.IO.Path]::GetRelativePath($Carpeta, $tsFile).Replace('\', '/')
        $vsArgs += @($pyFile, $tsFile)

        $extIdsCsv = ($extRes.lista | ForEach-Object { $_.id }) -join ','
        $obsConfiarArgs = @('--open', '--file', $pyRel, '--file', $tsRel, '--ext-ids', $extIdsCsv)
        $vsConfiarArgs = @('--file', $pyRel, '--file', $tsRel, '--ext-ids', $extIdsCsv)
    }

    $wObs = Invoke-Warmup -Programa 'obsidium' -Exe $ObsidiumExe -BaseArgs $obsArgs -CdpPort 9333 -CapturaPath (Join-Path $SalidaDir 'calentamiento-obsidium.png') -ExtraConfiarArgs $obsConfiarArgs
    if ($wObs.renderer) { $renderers.Add($wObs.renderer) }

    $wVs = Invoke-Warmup -Programa 'vscode' -Exe $VSCodeExe -BaseArgs $vsArgs -CdpPort 9334 -CapturaPath (Join-Path $SalidaDir 'calentamiento-vscode.png') -ExtraConfiarArgs $vsConfiarArgs
    if ($wVs.renderer) { $renderers.Add($wVs.renderer) }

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

    if ($Perfil -eq 'con-extensiones') {
        $obsMapAfter = Get-InstalledExtensions -Dir $obsExtDir
        $vsMapAfter = Get-InstalledExtensions -Dir $vsExtDir
        $diferenciasFinales = @(
            Compare-ExtensionMaps -MapA $obsMapBefore -NameA 'Obsidium(inicio)' -MapB $obsMapAfter -NameB 'Obsidium(fin)'
            Compare-ExtensionMaps -MapA $vsMapBefore -NameA 'VSCode(inicio)' -MapB $vsMapAfter -NameB 'VSCode(fin)'
            Compare-ExtensionMaps -MapA $obsMapAfter -NameA 'Obsidium(fin)' -MapB $vsMapAfter -NameB 'VSCode(fin)'
        )
    }
} finally {
    if (Test-Path $vsBaseData) { Remove-Item $vsBaseData -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path $vsixDir) { Remove-Item $vsixDir -Recurse -Force -ErrorAction SilentlyContinue }
    if ($casaVSCode) {
        Remove-Item $casaVSCode -Recurse -Force -ErrorAction SilentlyContinue
        foreach ($base in $env:APPDATA, $env:LOCALAPPDATA) { Remove-Item (Join-Path $base $ObsidiumId) -Recurse -Force -ErrorAction SilentlyContinue }
    }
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
    perfil = $Perfil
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

if ($Perfil -eq 'con-extensiones' -and $extRes) {
    $resultado['extensiones'] = [ordered]@{
        instaladas = @($extRes.lista | ForEach-Object {
            [ordered]@{
                id = $_.id
                version = $_.version
                plataforma = $_.targetPlatform
                principal = $_.esPrincipal
            }
        })
        activacion = [ordered]@{
            archivos = @($pyRel, $tsRel)
            obsidium = [ordered]@{
                metodo = 'Quick Open por CDP en calentamiento (restaurados en vueltas)'
                abiertos = @($wObs.openedFiles)
                indicadores = @($wObs.activatedExtensions)
            }
            vscode = [ordered]@{
                metodo = 'Argumentos CLI tras la carpeta en calentamiento y vueltas'
                abiertos = @($wVs.openedFiles)
                indicadores = @($wVs.activatedExtensions)
            }
        }
        diferencias_finales = @($diferenciasFinales)
    }
}

$jsonPath = Join-Path $SalidaDir 'resultados.json'
$resultado | ConvertTo-Json -Depth 8 | Set-Content -Path $jsonPath -Encoding utf8

$validasObs = @($muestrasObs | Where-Object { $_.valida }).Count
$validasVs = @($muestrasVs | Where-Object { $_.valida }).Count
if ($validasObs -lt 3 -or $validasVs -lt 3) {
    throw "Muestras validas insuficientes (Obsidium: $validasObs/$Vueltas, VS Code: $validasVs/$Vueltas; minimo 3)"
}
