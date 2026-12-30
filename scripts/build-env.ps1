# Share the x64 environment used by the app, the Tear host and the release build.
function Initialize-OrbBuild {
    if (Get-Command cl.exe -ErrorAction SilentlyContinue) { return }
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'Install Visual Studio Build Tools with the C++ x64 toolchain.' }
    Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64' | Out-Null
}

function Invoke-OrbCargo {
    & cargo @args
    if ($LASTEXITCODE) { throw "cargo $args failed ($LASTEXITCODE)" }
}

# Use the CLI from Orb's locked Rune checkout without installing a global binary.
function Invoke-OrbRune {
    Initialize-OrbBuild
    $metadata = Invoke-OrbCargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    $rune = @($metadata.packages | Where-Object name -eq 'rune')
    if ($rune.Count -ne 1) { throw 'Expected one locked Rune package.' }
    $crates = Split-Path (Split-Path $rune[0].manifest_path)
    $manifest = Join-Path $crates 'rune-cli/Cargo.toml'
    Invoke-OrbCargo build --locked --manifest-path $manifest --bin rune --target-dir target/rune-cli
    & ./target/rune-cli/debug/rune.exe @args
    if ($LASTEXITCODE) { throw "rune $args failed ($LASTEXITCODE)" }
}
