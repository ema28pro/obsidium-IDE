<#
.SYNOPSIS
Measures editor startup time and memory use over the spawned process tree.

.DESCRIPTION
For each run, bench-editor.ps1 starts the specified executable and polls every
50 ms until a process in the spawned process tree has a visible main window
(MainWindowHandle -ne 0). It records the elapsed milliseconds, waits
SettleSeconds, then sums the following over the whole process tree:

  - WorkingSetPrivate from Win32_PerfFormattedData_PerfProc_Process
  - PrivateBytes from Win32_PerfFormattedData_PerfProc_Process
  - Process count

Descendants are discovered from Win32_Process using ParentProcessId and are
checked against CreationDate so reused PIDs are not mistaken for tree members.
After measuring, only the spawned process tree is closed: CloseMainWindow is
called on tree members with a main window, the script waits up to 5 seconds,
and then Stop-Process is used on the PIDs recorded for that run. Processes that
already existed before the run are never touched.

If the spawned process tree becomes empty before any main window appears (for
example, the executable handed off to an already running instance), the script
fails with a clear error message.

By default the script prints one object per run followed by a median object as
a table. Use -Json to print the results as JSON instead.

.PARAMETER Name
A label for this benchmark (included in each result row).

.PARAMETER Exe
Path to the executable to benchmark.

.PARAMETER Args
Optional argument list passed to the executable on every run.

.PARAMETER Runs
Number of runs to perform. Default is 3. Must be at least 1.

.PARAMETER SettleSeconds
Seconds to wait after the main window appears before measuring memory.
Default is 8.

.PARAMETER TimeoutSeconds
Seconds to wait for a visible main window before failing. Default is 30.

.PARAMETER Json
Print the run objects and the final median object as JSON instead of a table.

.EXAMPLE
.\scripts\bench-editor.ps1 -Name "my-editor" -Exe "C:\Apps\Editor\editor.exe"

.EXAMPLE
.\scripts\bench-editor.ps1 -Name "my-editor" -Exe ".\editor.exe" -Args "--new-window" -Runs 5 -Json

.NOTES
Requires Windows PowerShell 5.1. Only the process tree spawned by this script
is closed; pre-existing processes are left alone.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Name,

    [Parameter(Mandatory = $true)]
    [string]$Exe,

    [Parameter(Mandatory = $false)]
    [string[]]$Args = @(),

    [Parameter(Mandatory = $false)]
    [int]$Runs = 3,

    [Parameter(Mandatory = $false)]
    [int]$SettleSeconds = 8,

    [Parameter(Mandatory = $false)]
    [int]$TimeoutSeconds = 30,

    [Parameter(Mandatory = $false)]
    [switch]$Json
)

$ErrorActionPreference = 'Stop'

# Note: $Args is the automatic variable in PowerShell, so always read the
# bound -Args parameter through $PSBoundParameters.
$argumentList = @()
if ($PSBoundParameters.ContainsKey('Args')) {
    $boundArgs = $PSBoundParameters['Args']
    if ($null -ne $boundArgs) {
        $argumentList = @($boundArgs)
    }
}

if ([string]::IsNullOrWhiteSpace($Name)) {
    throw "-Name must not be empty."
}
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
    throw "Executable not found: $Exe"
}
$resolvedExe = (Resolve-Path -LiteralPath $Exe).Path
if ($Runs -lt 1) {
    throw "-Runs must be at least 1."
}
if ($SettleSeconds -lt 0) {
    throw "-SettleSeconds must be 0 or greater."
}
if ($TimeoutSeconds -lt 1) {
    throw "-TimeoutSeconds must be at least 1."
}

$script:IdentityToleranceTicks = [int64]500000  # 50 ms tolerance for matching creation times
$script:CloseWaitSeconds = 5
$script:PollIntervalMs = 50

function ConvertTo-CreationTicks {
    param(
        [Parameter(Mandatory = $false)]
        [object]$Value
    )

    if ($null -eq $Value) {
        return [int64]0
    }
    if ($Value -is [datetime]) {
        return ([datetime]$Value).ToUniversalTime().Ticks
    }
    return ([datetime]$Value).ToUniversalTime().Ticks
}

function Test-SameCreation {
    param(
        [int64]$A,
        [int64]$B
    )

    $diff = $A - $B
    if ($diff -lt 0) { $diff = -$diff }
    return ($diff -le $script:IdentityToleranceTicks)
}

function Test-IsBaselineProcess {
    param(
        [int]$ProcessId,
        [int64]$CreationTicks,
        [hashtable]$Baseline
    )

    if (-not $Baseline.ContainsKey($ProcessId)) {
        return $false
    }
    return (Test-SameCreation ([int64]$Baseline[$ProcessId]) $CreationTicks)
}

function Get-BaselineProcesses {
    $baseline = @{}
    $processes = Get-CimInstance -ClassName Win32_Process -Property ProcessId,CreationDate -ErrorAction Stop
    foreach ($p in $processes) {
        $procId = [int]$p.ProcessId
        $ticks = ConvertTo-CreationTicks $p.CreationDate
        $baseline[$procId] = [int64]$ticks
    }
    return $baseline
}

function Get-ProcessTreeSnapshot {
    param(
        [hashtable]$RunInfo,
        [object[]]$ProcessTable
    )

    $byPid = @{}
    foreach ($p in $ProcessTable) {
        $procId = [int]$p.ProcessId
        $ticks = ConvertTo-CreationTicks $p.CreationDate
        $byPid[$procId] = [pscustomobject]@{
            ProcessId       = $procId
            ParentProcessId = [int]$p.ParentProcessId
            CreationTicks   = [int64]$ticks
            Name            = [string]$p.Name
        }
    }

    $known = $RunInfo.Known
    $rootPid = [int]$RunInfo.RootPid
    $rootTicks = [int64]$RunInfo.RootTicks

    # Normalize the root creation time from Win32_Process when it is still alive.
    if ($byPid.ContainsKey($rootPid)) {
        $rootRow = $byPid[$rootPid]
        if (Test-SameCreation $rootRow.CreationTicks $rootTicks) {
            $RunInfo.RootTicks = [int64]$rootRow.CreationTicks
            $rootTicks = [int64]$rootRow.CreationTicks
            $known[$rootPid] = [int64]$rootRow.CreationTicks
        }
    }

    if (-not $known.ContainsKey($rootPid)) {
        $known[$rootPid] = [int64]$RunInfo.RootTicks
    }

    $tree = @{}

    # Seed with the root process, if it is still alive and still the same process.
    if ($byPid.ContainsKey($rootPid)) {
        $rootRow = $byPid[$rootPid]
        if (Test-SameCreation $rootRow.CreationTicks ([int64]$RunInfo.RootTicks)) {
            if (-not (Test-IsBaselineProcess $rootPid $rootRow.CreationTicks $RunInfo.Baseline)) {
                $tree[$rootPid] = [int64]$rootRow.CreationTicks
            }
        }
    }

    # Seed with any previously recorded tree members still alive with the same identity.
    foreach ($key in @($known.Keys)) {
        $knownPid = [int]$key
        if (-not $byPid.ContainsKey($knownPid)) {
            continue
        }
        $current = $byPid[$knownPid]
        $knownTicks = [int64]$known[$key]
        if (-not (Test-SameCreation $current.CreationTicks $knownTicks)) {
            continue
        }
        if (Test-IsBaselineProcess $knownPid $current.CreationTicks $RunInfo.Baseline) {
            continue
        }
        $tree[$knownPid] = [int64]$current.CreationTicks
    }

    # Expand descendants repeatedly using ParentProcessId plus CreationDate checks.
    $changed = $true
    while ($changed) {
        $changed = $false
        foreach ($p in $byPid.Values) {
            if ($tree.ContainsKey($p.ProcessId)) {
                continue
            }
            if (-not $known.ContainsKey($p.ParentProcessId)) {
                continue
            }

            $parentPid = [int]$p.ParentProcessId
            $parentTicks = [int64]$known[$parentPid]

            # If a process currently exists at the parent PID, it must be the
            # same parent identity; otherwise the PID was reused.
            if ($byPid.ContainsKey($parentPid)) {
                $currentParent = $byPid[$parentPid]
                if (-not (Test-SameCreation $currentParent.CreationTicks $parentTicks)) {
                    continue
                }
            }

            if ($p.CreationTicks -lt ($parentTicks - $script:IdentityToleranceTicks)) {
                continue
            }
            if (Test-IsBaselineProcess $p.ProcessId $p.CreationTicks $RunInfo.Baseline) {
                continue
            }

            $tree[$p.ProcessId] = [int64]$p.CreationTicks
            $known[$p.ProcessId] = [int64]$p.CreationTicks
            $changed = $true
        }
    }

    $result = @()
    foreach ($treePid in $tree.Keys) {
        if ($byPid.ContainsKey($treePid)) {
            $result += $byPid[$treePid]
        }
    }
    return @($result)
}

function Get-TreeLiveProcess {
    param(
        [object[]]$TreeRows,
        [hashtable]$Baseline
    )

    $live = @()
    foreach ($row in $TreeRows) {
        if (Test-IsBaselineProcess $row.ProcessId $row.CreationTicks $Baseline) {
            continue
        }
        $gp = Get-Process -Id $row.ProcessId -ErrorAction SilentlyContinue
        if ($null -eq $gp) {
            continue
        }
        $gpTicks = $null
        try {
            $gpTicks = ([datetime]$gp.StartTime).ToUniversalTime().Ticks
        } catch {
            $gpTicks = $null
        }
        if ($null -eq $gpTicks) {
            continue
        }
        if (-not (Test-SameCreation ([int64]$gpTicks) $row.CreationTicks)) {
            continue
        }
        $live += [pscustomobject]@{
            Process  = $gp
            Row      = $row
        }
    }
    return @($live)
}

function Refresh-RecordedTree {
    param(
        [hashtable]$RunInfo
    )

    try {
        $table = Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,CreationDate,Name -ErrorAction Stop
        $null = @(Get-ProcessTreeSnapshot -RunInfo $RunInfo -ProcessTable $table)
    } catch {
        # Best effort refresh; recorded identities remain valid.
    }
}

function Stop-ProcessTree {
    param(
        [hashtable]$RunInfo
    )

    if ($null -eq $RunInfo) {
        return
    }

    Refresh-RecordedTree -RunInfo $RunInfo

    # Ask windows to close gracefully. Only touch recorded identities that are
    # still alive, not pre-existing, and match their recorded CreationDate.
    $knownKeys = @($RunInfo.Known.Keys)
    foreach ($key in $knownKeys) {
        $procId = [int]$key
        $expectedTicks = [int64]$RunInfo.Known[$key]
        if (Test-IsBaselineProcess $procId $expectedTicks $RunInfo.Baseline) {
            continue
        }
        $gp = Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($null -eq $gp) {
            continue
        }
        $gpTicks = $null
        try {
            $gpTicks = ([datetime]$gp.StartTime).ToUniversalTime().Ticks
        } catch {
            $gpTicks = $null
        }
        if ($null -eq $gpTicks) {
            continue
        }
        if (-not (Test-SameCreation ([int64]$gpTicks) $expectedTicks)) {
            continue
        }
        $handle = [IntPtr]::Zero
        try {
            $handle = $gp.MainWindowHandle
        } catch {
            $handle = [IntPtr]::Zero
        }
        if ($handle -ne [IntPtr]::Zero) {
            try {
                [void]$gp.CloseMainWindow()
            } catch {
                # Fall through to the forced stop after the wait.
            }
        }
    }

    # Wait up to 5 seconds for all recorded tree processes to exit.
    $deadline = [DateTime]::UtcNow.AddSeconds($script:CloseWaitSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        $anyAlive = $false
        foreach ($key in @($RunInfo.Known.Keys)) {
            $procId = [int]$key
            $expectedTicks = [int64]$RunInfo.Known[$key]
            if (Test-IsBaselineProcess $procId $expectedTicks $RunInfo.Baseline) {
                continue
            }
            $gp = Get-Process -Id $procId -ErrorAction SilentlyContinue
            if ($null -eq $gp) {
                continue
            }
            $gpTicks = $null
            try {
                $gpTicks = ([datetime]$gp.StartTime).ToUniversalTime().Ticks
            } catch {
                $gpTicks = $null
            }
            if ($null -eq $gpTicks) {
                continue
            }
            if (Test-SameCreation ([int64]$gpTicks) $expectedTicks) {
                $anyAlive = $true
                break
            }
        }
        if (-not $anyAlive) {
            break
        }
        Start-Sleep -Milliseconds 100
    }

    # Record any descendants spawned during shutdown, then stop whatever is left.
    Refresh-RecordedTree -RunInfo $RunInfo
    foreach ($key in @($RunInfo.Known.Keys)) {
        $procId = [int]$key
        $expectedTicks = [int64]$RunInfo.Known[$key]
        if (Test-IsBaselineProcess $procId $expectedTicks $RunInfo.Baseline) {
            continue
        }
        $gp = Get-Process -Id $procId -ErrorAction SilentlyContinue
        if ($null -eq $gp) {
            continue
        }
        $gpTicks = $null
        try {
            $gpTicks = ([datetime]$gp.StartTime).ToUniversalTime().Ticks
        } catch {
            $gpTicks = $null
        }
        if ($null -eq $gpTicks) {
            continue
        }
        if (-not (Test-SameCreation ([int64]$gpTicks) $expectedTicks)) {
            continue
        }
        try {
            Stop-Process -Id $procId -Force -ErrorAction SilentlyContinue
        } catch {
            # Process may have exited between the check and Stop-Process.
        }
    }

    $RunInfo.Closed = $true
}

function Get-Median {
    param(
        [double[]]$Values
    )

    $sorted = @($Values | Sort-Object)
    $count = $sorted.Count
    if ($count -eq 0) {
        return [double]0
    }
    if (($count % 2) -eq 1) {
        $mid = [int](($count - 1) / 2)
        return [double]$sorted[$mid]
    }
    $hi = [int]($count / 2)
    $lo = $hi - 1
    return (([double]$sorted[$lo] + [double]$sorted[$hi]) / 2.0)
}

$results = @()
$timeoutMs = $TimeoutSeconds * 1000

for ($run = 1; $run -le $Runs; $run++) {
    $runInfo = $null
    try {
        $baseline = Get-BaselineProcesses

        $startParams = @{
            FilePath = $resolvedExe
            PassThru = $true
        }
        if ($argumentList.Count -gt 0) {
            $startParams['ArgumentList'] = [string[]]$argumentList
        }

        $launchUtcTicks = [DateTime]::UtcNow.Ticks
        $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
        $proc = Start-Process @startParams
        if ($null -eq $proc) {
            throw "Failed to start executable: $resolvedExe"
        }
        $rootPid = [int]$proc.Id

        $rootTicks = $null
        try {
            $rootTicks = ([datetime]$proc.StartTime).ToUniversalTime().Ticks
        } catch {
            $rootTicks = $null
        }
        if ($null -eq $rootTicks) {
            try {
                $probe = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId = $rootPid" -Property ProcessId,CreationDate -ErrorAction Stop
                if ($null -ne $probe) {
                    $rootTicks = ConvertTo-CreationTicks $probe.CreationDate
                }
            } catch {
                $rootTicks = $null
            }
        }
        if ($null -eq $rootTicks) {
            # The root exited before its creation time could be read. Use a
            # lower bound just before launch so any surviving children can still
            # be identified by ParentProcessId, then the empty-tree check fires.
            $rootTicks = [int64]($launchUtcTicks - 10000000)
        }

        $runInfo = @{
            RootPid   = [int]$rootPid
            RootTicks = [int64]$rootTicks
            Known     = @{}
            Baseline  = $baseline
            Closed    = $false
        }
        $runInfo.Known[$rootPid] = [int64]$rootTicks

        $windowFound = $false
        $windowMs = [int64]0

        while ($true) {
            $pollStartMs = $stopwatch.ElapsedMilliseconds

            $table = Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,CreationDate,Name -ErrorAction Stop
            $treeRows = @(Get-ProcessTreeSnapshot -RunInfo $runInfo -ProcessTable $table)
            if ($treeRows.Count -eq 0) {
                $stopwatch.Stop()
                throw "Process tree for '$Name' (started PID $rootPid) became empty before any main window appeared. The executable may have handed over to an already running instance."
            }

            $live = @(Get-TreeLiveProcess -TreeRows $treeRows -Baseline $baseline)
            foreach ($item in $live) {
                $gp = $item.Process
                $handle = [IntPtr]::Zero
                try {
                    $handle = $gp.MainWindowHandle
                } catch {
                    $handle = [IntPtr]::Zero
                }
                if ($handle -ne [IntPtr]::Zero) {
                    $stopwatch.Stop()
                    $windowFound = $true
                    $windowMs = [int64]$stopwatch.ElapsedMilliseconds
                    break
                }
            }
            if ($windowFound) {
                break
            }

            if ($stopwatch.ElapsedMilliseconds -ge $timeoutMs) {
                $stopwatch.Stop()
                throw "Timed out after $timeoutMs ms waiting for a visible main window from '$Name' ($resolvedExe)."
            }

            $spentMs = $stopwatch.ElapsedMilliseconds - $pollStartMs
            $sleepMs = $script:PollIntervalMs - $spentMs
            if ($sleepMs -gt 0) {
                Start-Sleep -Milliseconds ([int][math]::Ceiling($sleepMs))
            }
        }

        if ($SettleSeconds -gt 0) {
            Start-Sleep -Seconds $SettleSeconds
        }

        # Measure the current tree after settling.
        $table = Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,CreationDate,Name -ErrorAction Stop
        $measureRows = @(Get-ProcessTreeSnapshot -RunInfo $runInfo -ProcessTable $table)
        if ($measureRows.Count -eq 0) {
            throw "Process tree for '$Name' exited during the settle period before memory could be measured."
        }

        $perfTable = Get-CimInstance -ClassName Win32_PerfFormattedData_PerfProc_Process -ErrorAction Stop
        $perfById = @{}
        foreach ($perfRow in $perfTable) {
            $perfId = 0
            if ([int]::TryParse([string]$perfRow.ID, [ref]$perfId)) {
                $perfById[$perfId] = $perfRow
            }
        }

        $totalWorkingSetPrivate = [int64]0
        $totalPrivateBytes = [int64]0
        foreach ($row in $measureRows) {
            if ($perfById.ContainsKey($row.ProcessId)) {
                $perfRow = $perfById[$row.ProcessId]
                $totalWorkingSetPrivate += [int64]$perfRow.WorkingSetPrivate
                $totalPrivateBytes += [int64]$perfRow.PrivateBytes
            }
        }

        $results += [pscustomobject]@{
            Name                   = $Name
            Run                    = $run
            WindowMs               = [int64]$windowMs
            PrivateWorkingSetBytes = [int64]$totalWorkingSetPrivate
            PrivateBytes           = [int64]$totalPrivateBytes
            ProcessCount           = [int]$measureRows.Count
        }

        Stop-ProcessTree -RunInfo $runInfo
        $runInfo = $null
    } finally {
        if ($null -ne $runInfo) {
            try {
                Stop-ProcessTree -RunInfo $runInfo
            } catch {
                # Preserve the original failure.
            }
        }
    }
}

$medianObject = [pscustomobject]@{
    Name                   = $Name
    Run                    = 'median'
    WindowMs               = [math]::Round((Get-Median -Values @($results | ForEach-Object { [double]$_.WindowMs })), 2)
    PrivateWorkingSetBytes = [math]::Round((Get-Median -Values @($results | ForEach-Object { [double]$_.PrivateWorkingSetBytes })), 2)
    PrivateBytes           = [math]::Round((Get-Median -Values @($results | ForEach-Object { [double]$_.PrivateBytes })), 2)
    ProcessCount           = [math]::Round((Get-Median -Values @($results | ForEach-Object { [double]$_.ProcessCount })), 2)
}
$results += $medianObject

if ($Json) {
    $jsonText = ConvertTo-Json -InputObject @($results) -Depth 5
    Write-Output $jsonText
} else {
    $tableText = @($results) | Format-Table -AutoSize | Out-String -Width 4096
    Write-Output $tableText
}
