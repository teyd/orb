#requires -Version 7.0
param([switch]$Full)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/build-env.ps1"
Push-Location "$PSScriptRoot/.."
try {
    Initialize-OrbBuild
    Invoke-OrbCargo fmt --all '--' --check
    Invoke-OrbCargo lint
    # Discover every integration test. Live probes are individually marked #[ignore].
    Invoke-OrbCargo test-fast
    if ($Full) {
        Invoke-OrbRune check --pins-only
        Invoke-OrbCargo clippy --locked --all-targets --all-features '--' -D warnings
        Invoke-OrbCargo test --locked --features tooling --test dev_profile
        & "$PSScriptRoot/test-sessions.ps1" -Runs 200
        Invoke-OrbCargo test-scale
        & "$PSScriptRoot/test-ui.ps1"
    }
    Write-Host 'Local checks passed.'
} finally {
    Pop-Location
}
