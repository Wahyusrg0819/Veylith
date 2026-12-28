# Verify actual inherited permissions on a fresh, synthetic cache.
param([switch]$Release)
$ErrorActionPreference = 'Stop'
$profileName = if ($Release) { 'release' } else { 'debug' }
$executable = Join-Path $PSScriptRoot "../target/$profileName/veylith.exe"
$previous = $env:LOCALAPPDATA
$base = New-Item -ItemType Directory -Path (Join-Path $PSScriptRoot ("../target/acl-" + [guid]::NewGuid()))
try {
    $env:LOCALAPPDATA = $base.FullName
    $root = (Resolve-Path (Join-Path $PSScriptRoot '../tests/fixtures/small')).Path
    $null = '' | & $executable --root $root 2>$null
    $database = Get-ChildItem -LiteralPath $base -Recurse -Filter '*.redb'
    if ($database.Count -ne 1) { throw 'Expected a single cache database' }
    $parent = Get-Acl -LiteralPath $database.DirectoryName
    $file = Get-Acl -LiteralPath $database.FullName
    if (!$parent.AreAccessRulesProtected -or $parent.Access.Count -ne 1 -or $file.Access.Count -ne 1 -or
        $parent.Sddl -notmatch ';;;OW\)' -or $file.Sddl -notmatch ';;;OW\)') {
        throw 'Expected a protected OWNER RIGHTS rule on the directory and its database'
    }
    'Owner-only DACL verified'
} finally {
    $env:LOCALAPPDATA = $previous
}
