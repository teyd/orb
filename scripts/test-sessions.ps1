# Run the pinned native Tear CLI and Orb session host without installing global tools.
param([int]$Runs = 500, [uint64]$Seed = 42, [string]$Replay)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
        $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if (!$vs) { throw 'Install Visual Studio Build Tools with the C++ x64 toolchain.' }
        Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
        Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
    }
    $metadata = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cannot locate locked Tear source.' }
    $hostManifest = ($metadata.packages | Where-Object name -eq 'tear-host').manifest_path
    $crates = Split-Path (Split-Path $hostManifest)
    $cliManifest = Join-Path $crates 'tear-cli/Cargo.toml'
    cargo build --manifest-path $cliManifest --locked --package tear-cli --target-dir target/tear-tools
    if ($LASTEXITCODE) { throw 'Tear CLI build failed.' }
    cargo build --locked --profile ci-test --example tear_sessions --target-dir target
    if ($LASTEXITCODE) { throw 'Orb session host build failed.' }
    $options = if ($Replay) { @('--replay', $Replay) } else { @('--seed', $Seed, '--runs', $Runs) }
    & ./target/tear-tools/debug/tear.exe test --host target/ci-test/examples/tear_sessions.exe --test orb-sessions @options
    if ($LASTEXITCODE) { throw 'Orb session model failed.' }
} finally {
    Pop-Location
}
