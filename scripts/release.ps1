#requires -Version 7.0
# This script only builds and verifies local files. Publishing lives in the tag workflow.
[CmdletBinding(DefaultParameterSetName='Local')]
param(
    [Parameter(Mandatory, ParameterSetName='Local')][switch]$DryRun,
    [Parameter(Mandatory, ParameterSetName='CI')][switch]$CI
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/build-env.ps1"
Push-Location "$PSScriptRoot/.."
try {
    Initialize-OrbBuild
    # Git for Windows prepends GNU tar in hooks. It treats drive letters as remote hosts.
    $tarCandidates = @((Join-Path ([Environment]::SystemDirectory) 'tar.exe'))
    $tarCandidates += (Get-Command tar.exe,bsdtar.exe -All -ErrorAction SilentlyContinue).Source
    $tar = $tarCandidates | Where-Object {
        $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) -and
            ((& $_ --version) -match 'bsdtar .*libzstd')
    } | Select-Object -First 1
    if (!$tar) { throw 'Windows packaging requires bsdtar with libzstd support.' }
    $metadata = Invoke-OrbCargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'orb').version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid Orb version.' }
    $repo = 'teyd/orb'
    if ($CI) {
        if ($env:GITHUB_REF -cne "refs/tags/v$version") { throw 'Release tag must match Cargo.toml.' }
        $repo = $env:GITHUB_REPOSITORY
    }

    Invoke-OrbCargo build --release --locked --bin orb --target-dir target --timings
    $exe = Get-Item target/release/orb.exe
    $actualVersion = & $exe.FullName --version | Out-String
    if ($LASTEXITCODE -or $actualVersion.Trim() -cne "Orb $version") { throw 'Wrong version in orb.exe.' }

    $output = if ($CI) { 'dist' } else { "artifacts/release/$version" }
    $dist = (New-Item -ItemType Directory -Force $output).FullName
    $work = (New-Item -ItemType Directory "target/pack-$([guid]::NewGuid())").FullName
    $bundle = "orb-$version-windows-x64.tar.zst"
    $tarPath = Join-Path $dist $bundle
    $zipPath = Join-Path $dist "Orb-$version-win-x64.zip"
    & $tar --zstd -cf $tarPath -C $exe.DirectoryName orb.exe
    if ($LASTEXITCODE) { throw 'Cannot create update bundle.' }
    Compress-Archive -LiteralPath $exe.FullName -DestinationPath $zipPath -Force

    $manifestPath = Join-Path $dist 'latest.json'
    $url = "https://github.com/$repo/releases/download/v$version/$bundle"
    [ordered]@{
        schema = 1
        version = $version
        platforms = @{
            'windows-x86_64' = [ordered]@{
                url = $url
                sha256 = (Get-FileHash $tarPath).Hash.ToLowerInvariant()
                size = (Get-Item $tarPath).Length
            }
        }
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8NoBOM

    $manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
    $entry = $manifest.platforms.'windows-x86_64'
    if ($manifest.schema -ne 1 -or $manifest.version -cne $version -or
        $entry.url -cne $url -or $entry.size -ne (Get-Item $tarPath).Length -or
        $entry.sha256 -ne (Get-FileHash $tarPath).Hash) { throw 'Invalid latest.json.' }
    $magic = Get-Content $tarPath -AsByteStream -TotalCount 4
    if (($magic -join ',') -ne '40,181,47,253') { throw 'Update bundle is not Zstandard.' }
    & $tar -xf $tarPath -C $work
    if ($LASTEXITCODE) { throw 'Cannot extract update bundle.' }
    Expand-Archive -LiteralPath $zipPath -DestinationPath "$work/zip"
    foreach ($path in "$work/orb.exe","$work/zip/orb.exe") {
        if ((Get-FileHash $path).Hash -ne (Get-FileHash $exe.FullName).Hash) {
            throw "Archive content mismatch at $path"
        }
        Remove-Item -LiteralPath $path
    }
    [IO.Directory]::Delete("$work/zip")
    [IO.Directory]::Delete($work)
    Write-Host "Verified Orb $version, portable ZIP, update bundle and latest.json in $dist"
} finally {
    Pop-Location
}
