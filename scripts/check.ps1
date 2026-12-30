#requires -Version 7.0
param([switch]$Full)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/build-env.ps1"
Push-Location "$PSScriptRoot/.."
try {
    Initialize-OrbBuild
    Invoke-OrbCargo fmt --all '--' --check
    Invoke-OrbCargo clippy --locked --profile ci-test --all-targets '--' -D warnings
    # Discover every integration test. Live probes are individually marked #[ignore].
    Invoke-OrbCargo test --locked --profile ci-test '--' --skip sqlite_5k_matches_50k_players_scale_benchmark
    if ($Full) {
        Invoke-OrbCargo clippy --locked --all-targets --all-features '--' -D warnings
        Invoke-OrbCargo test --locked --features tooling --test dev_profile
        & "$PSScriptRoot/test-sessions.ps1" -Runs 200
        Invoke-OrbCargo test --locked --test sqlite_scale_bench '--' --nocapture
        & "$PSScriptRoot/test-ui.ps1"
    }
    Write-Host 'Local checks passed.'
} finally {
    Pop-Location
}
