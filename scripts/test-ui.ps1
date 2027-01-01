#requires -Version 7.0
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/build-env.ps1"

function Test-OrbScene {
    param([string]$Scene, [string[]]$Keys, [string]$Without, [string]$Script, [int]$Scale = 1)
    $name = if ($Script) { $Script } else { $Scene }
    $size = if ($Scale -eq 1) { '1200x680' } else { '1280x800' }
    $base = "$out/$name-$size-$Scale"
    $options = @('--scene',$Scene,'--scale',$Scale,'--size',$size,'--settle','--tree',"$base.json",'--snap',"$base.png")
    if ($Script) { $options += @('--script',"$PSScriptRoot/ui/$Script.json",'--at','1.5') }
    & ./target/debug/orb.exe @options
    if ($LASTEXITCODE -or !(Test-Path "$base.png")) { throw "Rune failed to render $name" }
    Write-Host "$base.png"
    $tree = Get-Content "$base.json" -Raw | ConvertFrom-Json
    if (($tree.viewport -join 'x') -ne $size -or $tree.scale -ne $Scale) { throw "Unexpected viewport for $name" }
    foreach ($key in $Keys) {
        $node = @($tree.elements | Where-Object key -CEQ $key)
        if ($node.Count -ne 1) { throw "$name should contain one '$key'." }
        $x, $y, $w, $h = $node[0].rect
        if ($node[0].opacity -le 0 -or $node[0].layerOpacity -le 0 -or $w -le 0 -or $h -le 0 -or
            $x -lt -1 -or $y -lt -1 -or ($x+$w) -gt ($tree.viewport[0]+1) -or ($y+$h) -gt ($tree.viewport[1]+1)) {
            throw "$key is hidden or outside $name at $($node[0].rect)"
        }
    }
    if ($Without -and ($tree.elements.text -match $Without -or $tree.elements.key -match $Without)) {
        throw "$name contains unexpected content matching $Without"
    }
    if ($Scene -eq 'pregame' -and !$Script -and $tree.elements.text -notcontains '?') {
        throw 'Agent select should show a question mark for an unselected agent.'
    }
    if ($Scene -in 'match_history_detail','ingame_names' -and !$Script -and !($tree.elements.text -match 'HiddenPro')) {
        throw 'Expected the known Riot ID in the unmasked scene.'
    }
    # Completed matches may suggest previously Incognito teammates by Riot ID.
    if ($Script -eq 'history' -and ($tree.elements | Where-Object {
        $_.text -match 'HiddenPro' -and $_.path -notlike '*/history-suggestions/*'
    })) {
        throw 'Unexpected player name outside completed-match suggestions.'
    }
    if ($Script -eq 'history' -and (!($tree.elements.key -like 'rec-match-*') -or
        $tree.elements.text -notcontains 'Win' -or $tree.elements.text -notcontains 'Competitive')) {
        throw 'Expected ranked wins to produce two filters and a non-empty history.'
    }
    if ($Script -eq 'autostart' -and $tree.elements.text -notcontains 'Windows autostart is disabled in Orb Dev.') {
        throw 'A dev scene must refuse the Windows autostart toggle.'
    }
    if ($Scene -eq 'whisper_long_name') {
        $tag = $tree.elements | Where-Object { $_.path -like '*/whisper-panel/*' -and $_.text -eq '#WWW99' }
        $action = $tree.elements | Where-Object key -eq 'whisper-encounters'
        if (!$tag -or $tag.rect[2] -le 0 -or ($tag.rect[0]+$tag.rect[2]) -gt $action.rect[0]) {
            throw 'Long whisper name hides the tag or overlaps the header actions.'
        }
    }
}

Push-Location "$PSScriptRoot/.."
$previous = $env:ORB_DEV
try {
    Initialize-OrbBuild
    Invoke-OrbCargo build --locked --bin orb --features tooling --target-dir target
    $env:ORB_DEV = 'scene'
    $out = (New-Item -ItemType Directory "artifacts/ui/$([guid]::NewGuid())").FullName
    Test-OrbScene ingame @('orb-sidebar','roster-p-2','roster-self-1') -Without 'HiddenPro'
    Test-OrbScene ingame_names @('orb-sidebar','roster-p-2')
    Test-OrbScene chat_no_query @('orb-sidebar')
    Test-OrbScene ingame_blocked @('roster-unblock-p-2','roster-block-p-3') -Without 'HiddenPro|roster-(un)?block-self-1'
    Test-OrbScene ingame_blocked @('confirm-block-p-2','cancel-block-p-2') -Script roster-unblock -Without 'HiddenPro'
    Test-OrbScene pregame @('roster-p-4') -Without 'HiddenPro'
    Test-OrbScene pregame @('confirm-block-p-2','cancel-block-p-2') -Script roster-block -Without 'HiddenPro'
    Test-OrbScene riot_client_only @('self-summary-card') -Without 'party-card|Party unavailable|404'
    Test-OrbScene menu_party @('party-card','party-access-seg')
    Test-OrbScene whisper_long_name @('whisper-panel','whisper-encounters')
    Test-OrbScene settings_features @('setting-Friends','setting-Blocklist','nav-Players','nav-Shop','nav-Friends','nav-Blocklist') -Without 'Match History Depth'
    Test-OrbScene settings_features @('setting-Friends','setting-Blocklist','nav-Shop','nav-Match History') -Script features -Without '^nav-(Friends|Blocklist|Players)$'
    Test-OrbScene settings_general @('setting-Windows Autostart','toast-bar') -Script autostart
    Test-OrbScene sync_failure @('whisper-panel') -Without '^Refresh$'
    Test-OrbScene match_history @('history-value-0','search-history-picker') -Script history-edit
    Test-OrbScene match_history @('load-view-0','sort-Kd') -Script history-views
    Test-OrbScene match_history_detail @('orb-sidebar')
    Test-OrbScene match_history_detail @('search-history','filter-chip-0','filter-chip-1') -Script history
    Test-OrbScene ingame @('orb-sidebar','roster-p-2','roster-self-1') -Without 'HiddenPro' -Scale 2
} finally {
    $env:ORB_DEV = $previous
    Pop-Location
}
