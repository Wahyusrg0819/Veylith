# Read-only checks. Uses the running Rune service only with -Live.
param([switch]$Live,[string]$Rune="$HOME\AppData\Local\Programs\ai.opencode.desktop\opencode-cli.exe")
$ErrorActionPreference='Stop'
$repo=Split-Path -Parent $PSScriptRoot
$bin=Join-Path $repo '.veylith\bin\veylith.exe'
$dir=Join-Path $HOME '.config\opencode'
$tests=[ordered]@{}
function Test-SameFile([string]$First,[string]$Second) {
    return (Test-Path -LiteralPath $First -PathType Leaf) -and (Test-Path -LiteralPath $Second -PathType Leaf) -and
        ((Get-FileHash -LiteralPath $First).Hash -eq (Get-FileHash -LiteralPath $Second).Hash)
}
$tests.Binary=Test-Path -LiteralPath $bin -PathType Leaf
if (Test-Path -LiteralPath "$repo\target\release\veylith.exe") {
    $tests.ReleaseMatches=Test-SameFile $bin "$repo\target\release\veylith.exe"
}
$tests.Rune=Test-Path -LiteralPath $Rune -PathType Leaf
if ($tests.Binary -and $tests.ReleaseMatches) {
    $version=& $bin --version
    $tests.Version=$version -eq 'veylith 0.3.0'
}
$tests.Skill=Test-SameFile "$dir\skills\veylith\SKILL.md" "$repo\integrations\rune\global\skills\veylith\SKILL.md.in"
$tests.Plugin=Test-SameFile "$dir\plugins\veylith.js" "$repo\integrations\rune\global\plugins\veylith.js"
$tests.Guidance=$false
if (Test-Path -LiteralPath "$dir\AGENTS.md") {
    $guidance=[IO.File]::ReadAllText("$dir\AGENTS.md").Replace([Environment]::NewLine,[string][char]10)
    $block=[IO.File]::ReadAllText("$repo\integrations\rune\global\AGENTS.md.in").Trim()
    $tests.Guidance=($guidance.Contains($block) -and [regex]::Matches($guidance,'<!-- veylith:start -->').Count -eq 1)
}
$tests.Server=$false
try {
    $server=([IO.File]::ReadAllText("$dir\opencode.json")|ConvertFrom-Json -AsHashtable).mcp.servers.veylith
    $tests.Server=($server.type -eq 'local' -and !$server.disabled -and $server.command.Count -eq 2 -and
        $server.command[0] -eq $bin -and $server.command[1] -eq '--workspace' -and $server.cwd -eq '.' -and
        $server.pool -eq $false -and $server.codemode -eq $false)
} catch { $tests.Server=$false }
if ($Live -and $tests.Rune) {
    $location=(Get-Location).Path
    foreach ($kind in 'plugin','skill','mcp') {
        $tests["Live_$kind"]=$false
        foreach ($attempt in 1..2) {
            $reply=& $Rune api "$kind.list" --param "location[directory]=$location" --log-level error 2>&1
            if ($LASTEXITCODE -ne 0) {break}
            $line=@($reply | Where-Object { ([string]$_).StartsWith('{"location":') })
            if ($line.Count -ne 1) {break}
            $result=([string]$line[0] | ConvertFrom-Json -AsHashtable)
            if ($result.location.directory -ne $location) {break}
            if ($result.data.Count -eq 0 -and $attempt -eq 1) {
                Start-Sleep -Milliseconds 2500
                continue
            }
            $found=@($result.data | Where-Object { if ($kind -eq 'mcp') {$_.name -eq 'veylith'} else {$_.id -eq 'veylith'} })
            if ($found.Count -ne 1) {break}
            $entry=$found[0]
            $tests["Live_$kind"]=switch ($kind) {
                'plugin' { $entry.state.status -eq 'active' -and $entry.features.server }
                'skill' { $entry.autoinvoke -ne $false -and $entry.content.Contains('Veylith 0.3') }
                'mcp' { $entry.status.status -eq 'connected' }
            }
            break
        }
    }
}
$failed=@($tests.Keys | Where-Object { !$tests[$_] })
[pscustomobject]@{healthy=($failed.Count -eq 0);checks=$tests;failed=$failed} | ConvertTo-Json -Depth 4
if ($failed.Count) {exit 1}
