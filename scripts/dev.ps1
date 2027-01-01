#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName='Scene')]
param(
    [Parameter(ParameterSetName='Scene')][ValidatePattern('^[a-z0-9_]+$')][string]$Scene = 'ingame',
    [Parameter(ParameterSetName='Scene')][switch]$Snap,
    [Parameter(ParameterSetName='Live', Mandatory)][switch]$Live,
    [Parameter(ParameterSetName='Live')][switch]$AllowSocialActions,
    [Parameter(ParameterSetName='Live')][switch]$SeedMock,
    [Parameter(ParameterSetName='Replay', Mandatory)]
    [ValidateSet('client-only','history','lifecycle','blocking')][string]$Replay,
    [Parameter(ParameterSetName='Scene')][Parameter(ParameterSetName='Live')][switch]$Watch,
    [Parameter(ParameterSetName='Scene')][Parameter(ParameterSetName='Live')][switch]$Perf
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/build-env.ps1"

function Stop-OrbDevChild {
    if (!$child) { return }
    if (!$child.HasExited) {
        $null = $child.CloseMainWindow()
        if (!$child.WaitForExit(2000)) { $child.Kill(); $child.WaitForExit() }
    }
    $child.Dispose()
}

Push-Location "$PSScriptRoot/.."
$child = $null
$exe = $null
$watchers = @()
$prefix = "orb-$([guid]::NewGuid())"
try {
    Initialize-OrbBuild
    if ($AllowSocialActions) {
        if (!$Live) { throw 'Social actions require -Live.' }
        Write-Warning 'Chat, blocks, friend requests and party actions affect your signed-in Riot account.'
    }
    if ($Replay) {
        $suite, $test = switch ($Replay) {
            'client-only' { 'offline_replay', 'client_only_recovery' }
            'history'     { 'offline_replay', 'history_query_replay' }
            'lifecycle'   { 'offline_replay', 'real_service_handlers_capture_and_deterministically_replay_full_lifecycle' }
            'blocking'    { 'block_player', 'block_resolves_the_full_id_before_a_single_puuid_post' }
        }
        $result = Invoke-OrbCargo test --locked --profile ci-test --test $suite $test '--' --exact
        $result
        if (!($result -match '^test result: ok\. 1 passed;')) { throw "Replay did not run: $test" }
        return
    }

    if ($Watch) {
        # Watch only inputs. Cargo writes thousands of files under target during a build.
        foreach ($path in 'src','assets','Cargo.toml','Cargo.lock','build.rs','.cargo') {
            $item = Get-Item $path
            $watcher = if ($item.PSIsContainer) {
                [IO.FileSystemWatcher]::new($item.FullName)
            } else {
                [IO.FileSystemWatcher]::new($item.DirectoryName, $item.Name)
            }
            $watcher.IncludeSubdirectories = $item.PSIsContainer
            $watchers += $watcher
            foreach ($eventName in 'Changed','Created','Deleted','Renamed','Error') {
                Register-ObjectEvent $watcher $eventName -SourceIdentifier "$prefix-$path-$eventName" | Out-Null
            }
            $watcher.EnableRaisingEvents = $true
        }
    }

    $features = if ($Perf) { 'tooling,perf-monitor' } else { 'tooling' }
    if ($Snap) {
        $shots = New-Item -ItemType Directory -Force 'artifacts/dev'
        $capture = Join-Path $shots.FullName $Scene
    }
    # Prune private OrbDev copies left behind by dead watcher sessions.
    foreach ($stale in Get-ChildItem 'target/orb-dev' -Directory -ErrorAction SilentlyContinue) {
        if ($stale.Name -match '^\d+$' -and [int]$stale.Name -ne $PID -and !(Get-Process -Id ([int]$stale.Name) -ErrorAction SilentlyContinue)) {
            Remove-Item -LiteralPath $stale.FullName -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    $dir = New-Item -ItemType Directory -Force "target/orb-dev/$PID"
    $exe = Join-Path $dir.FullName 'OrbDev.exe'
    do {
        cargo build --locked --bin orb --features $features --target-dir target
        if (!$LASTEXITCODE) {
            Stop-OrbDevChild
            $child = $null
            Copy-Item target/debug/orb.exe $exe -Force
            $start = [Diagnostics.ProcessStartInfo]::new($exe)
            $start.UseShellExecute = $false
            $start.WorkingDirectory = $PWD.Path
            $start.Environment['ORB_DEV'] = if ($AllowSocialActions) { 'live-social' } elseif ($Live) { 'live' } else { 'scene' }
            $start.Environment['ORB_DEV_REV'] = git rev-parse --short HEAD
            if ($SeedMock) {
                $start.Environment['ORB_DEV_SEED'] = '1'
            }
            if (!$Live) {
                $start.ArgumentList.Add('--scene')
                $start.ArgumentList.Add($Scene)
            }
            if ($Snap) {
                foreach ($arg in '--settle','--scale','1','--snap',"$capture.png",'--tree',"$capture.json") {
                    $start.ArgumentList.Add($arg)
                }
                Write-Host "Rendering $capture.png"
            }
            $child = [Diagnostics.Process]::Start($start)
        } elseif (!$Watch) {
            throw 'Orb Dev build failed.'
        }
        if (!$Watch) {
            $child.WaitForExit()
            if ($child.ExitCode) { throw "Orb Dev exited with code $($child.ExitCode)." }
            break
        }
        Write-Host 'Watching Orb sources. Press Ctrl+C to stop.'
        while (!(Get-Event -SourceIdentifier "$prefix-*" -ErrorAction SilentlyContinue)) {
            Wait-Event -Timeout 1 | Out-Null
        }
        Start-Sleep -Milliseconds 250
        Get-Event -SourceIdentifier "$prefix-*" | Remove-Event
    } while ($true)
} finally {
    foreach ($watcher in $watchers) { $watcher.Dispose() }
    Get-EventSubscriber -SourceIdentifier "$prefix-*" -ErrorAction SilentlyContinue | Unregister-Event
    Get-Event -SourceIdentifier "$prefix-*" -ErrorAction SilentlyContinue | Remove-Event
    Stop-OrbDevChild
    if ($exe -and (Test-Path -LiteralPath $exe)) { Remove-Item -LiteralPath $exe }
    if ($exe -and (Test-Path -LiteralPath $dir.FullName)) { [IO.Directory]::Delete($dir.FullName) }
    Pop-Location
}
