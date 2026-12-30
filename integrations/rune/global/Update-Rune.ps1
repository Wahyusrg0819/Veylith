# Upgrade an existing global Rune integration at the stable .veylith/bin path.
# Only the previously managed files and the matching AGENTS block are replaced.
param([ValidatePattern('^[a-fA-F0-9]{64}$')][string]$PreviousBinaryHash='FDBF2C263A172E4A0964C7C174BF879CD11BACD518740E44BA01420D464C2493')
$ErrorActionPreference='Stop'
$repo=(Resolve-Path -LiteralPath "$PSScriptRoot\..\..\..").Path
$dir=Join-Path $HOME '.config\opencode'
$config=Join-Path $dir 'opencode.json'
$before=(Get-FileHash -LiteralPath $config).Hash
$binary="$repo\.veylith\bin\veylith.exe"
$release="$repo\target\release\veylith.exe"
$server=([IO.File]::ReadAllText($config) | ConvertFrom-Json -AsHashtable).mcp.servers.veylith
if ($server.command[0] -ne $binary -or $server.command[1] -ne '--workspace' -or $server.cwd -ne '.' -or $server.disabled) {
    throw 'Expected an existing Veylith workspace server at the stable binary path'
}
$stamp=Get-Date -Format 'yyyyMMdd-HHmmssfff'
$backup="$dir\backups\veylith\$stamp"
$utf8=[Text.UTF8Encoding]::new($false,$true)
$agents="$dir\AGENTS.md"
$guidance=$utf8.GetString([IO.File]::ReadAllBytes($agents))
$blocks=[regex]::Matches($guidance,'(?s)<!-- veylith:start -->.*?<!-- veylith:end -->')
if ($blocks.Count -ne 1 -or [regex]::Matches($guidance,'<!-- veylith:(start|end) -->').Count -ne 2) {
    throw 'Expected one managed AGENTS.md block'
}
$block=$blocks[0].Value
$next=[IO.File]::ReadAllText("$PSScriptRoot\AGENTS.md.in").Trim()
function Get-BlockHash([string]$Body) {
    $normalized=$Body.Replace([Environment]::NewLine,[string][char]10).Trim()
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($utf8.GetBytes($normalized)))
}
if ((Get-BlockHash $block) -notin @('1B7273C520FE64E20925F92676EBA23EDFA539467AE8D584216A4B205D958F8B',(Get-BlockHash $next))) {
    throw 'Veylith guidance has local edits'
}
$files=@(
    @{path=$binary;src=$release;previous=$PreviousBinaryHash;backup="$binary.$stamp.backup"},
    @{path="$dir\skills\veylith\SKILL.md";src="$PSScriptRoot\skills\veylith\SKILL.md.in";previous='CA29E06126C2E09D2C36321035189EC6D0DCDC4DD012927EB3F758844EAD2D05';backup="$backup\SKILL.md.bak"},
    @{path="$dir\plugins\veylith.js";src="$PSScriptRoot\plugins\veylith.js";previous='73D188627774A24044B067FE3C8EA7E4F40FEE6950DAE6B406311B986C586096';backup="$backup\veylith.js.bak"}
)
foreach ($item in $files) {
    $item.current=(Get-FileHash -LiteralPath $item.path).Hash
    $item.wanted=(Get-FileHash -LiteralPath $item.src).Hash
    if ($item.current -notin @($item.wanted,$item.previous)) {throw "Local edits preserved at $($item.path)"}
}
foreach ($target in @($dir,"$dir\skills","$dir\skills\veylith","$dir\plugins","$dir\backups","$dir\backups\veylith",$agents,"$repo\.veylith","$repo\.veylith\bin") + $files.path) {
    if ((Test-Path -LiteralPath $target) -and ((Get-Item -LiteralPath $target).Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw "Unexpected link $target"}
}
if ((& $release --version) -ne 'veylith 0.3.0') {throw 'Build the 0.3.0 release first'}
if ($block -ceq $next -and !($files | Where-Object {$_.current -ne $_.wanted})) {
    Write-Output 'Veylith 0.3.0 already current'
    return
}
if ($block -cne $next -or ($files | Where-Object {$_.path -ne $binary -and $_.current -ne $_.wanted})) {
    [IO.Directory]::CreateDirectory($backup) | Out-Null
}
$updated=[Collections.Generic.List[object]]::new()
try {
    foreach ($item in $files) {
        if ($item.current -eq $item.wanted) {continue}
        $tmp="$($item.path).$stamp.tmp"
        [IO.File]::Copy($item.src,$tmp,$false)
        if ((Get-FileHash -LiteralPath $item.path).Hash -ne $item.current -or (Get-FileHash -LiteralPath $tmp).Hash -ne $item.wanted) {throw 'Files changed while staging'}
        if ($item.path -eq $binary) {
            [IO.File]::Move($binary,$item.backup)
            try { [IO.File]::Move($tmp,$binary) } catch { [IO.File]::Move($item.backup,$binary); throw }
        } else {
            [IO.File]::Replace($tmp,$item.path,$item.backup)
        }
        $updated.Add($item)
        if ((Get-FileHash -LiteralPath $item.path).Hash -ne $item.wanted) {throw 'Verification failed'}
    }
    if ($block -cne $next) {
        if ($utf8.GetString([IO.File]::ReadAllBytes($agents)) -cne $guidance) {throw 'AGENTS.md changed during upgrade'}
        $newText=$guidance.Replace($block,$next)
        $tmp="$agents.$stamp.tmp"
        [IO.File]::WriteAllBytes($tmp,$utf8.GetBytes($newText))
        [IO.File]::Replace($tmp,$agents,"$backup\AGENTS.md.bak")
        $updated.Add(@{path=$agents;backup="$backup\AGENTS.md.bak"})
        if ($utf8.GetString([IO.File]::ReadAllBytes($agents)) -cne $newText) {throw 'Guidance verification failed'}
    }
    if ((Get-FileHash -LiteralPath $config).Hash -ne $before) {throw 'Rune configuration changed'}
    Write-Output "Verified stable executable and Rune integration"
    foreach ($item in $updated) {Write-Output "Backup $($item.backup)"}
} catch {
    foreach ($item in $updated) {
        [IO.File]::Move($item.path,"$($item.path).$stamp.unapplied")
        [IO.File]::Move($item.backup,$item.path)
    }
    throw
}
