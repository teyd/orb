# Execute the SQLite comparison without requiring a generated baseline for normal builds.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $reference = git show v0.5.0:src/storage.rs
    if ($LASTEXITCODE -ne 0) { throw 'Fetch the v0.5.0 tag before running this benchmark.' }
    $dir = New-Item -ItemType Directory -Force target/orb-bench
    $source = ($reference -join "`n") -replace 'crate::', 'orb::'
    [IO.File]::WriteAllText((Join-Path $dir.FullName 'storage_v050.rs'), $source, [Text.UTF8Encoding]::new($false))
    $name = "storage_bench_$PID"
    $driver = Join-Path (Resolve-Path tests).Path "$name.rs"
    if (Test-Path -LiteralPath $driver) { throw "Existing benchmark driver at $driver" }
    try {
        '#[path = "bench/storage.rs"] mod storage;' | Set-Content -LiteralPath $driver -Encoding ascii
        cargo test --locked --profile ci-test --test $name -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) { throw 'SQLite benchmark failed.' }
    } finally {
        Remove-Item -LiteralPath $driver -ErrorAction SilentlyContinue
    }
} finally {
    Pop-Location
}
