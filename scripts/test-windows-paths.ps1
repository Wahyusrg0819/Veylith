# Run in a separate native PowerShell process. All link targets are synthetic.
param([switch]$Release)
$ErrorActionPreference = 'Stop'
$profileName = if ($Release) { 'release' } else { 'debug' }
$binary = (Get-Item -LiteralPath "$PSScriptRoot/../target/$profileName/veylith.exe").FullName
$base = New-Item -ItemType Directory -Path (Join-Path $PSScriptRoot ("../target/paths-" + [guid]::NewGuid()))
$source = New-Item -ItemType Directory -Path "$base/source"
$outside = New-Item -ItemType Directory -Path "$base/other"
$external = "$outside/external.js"
Set-Content -LiteralPath $external -Value 'function outsideScope(){}'
Set-Content -LiteralPath "$source/local.js" -Value 'function localOnly(){}'
Set-Content -LiteralPath "$source/page.html" -Value '<script src="remote.js"></script>'
$null = New-Item -ItemType Junction -Path "$source/junction" -Target $outside.FullName
$null = New-Item -ItemType SymbolicLink -Path "$source/link.js" -Target $external
$env:LOCALAPPDATA = $base.FullName
$start = [Diagnostics.ProcessStartInfo]::new($binary)
$start.ArgumentList.Add('--root')
$start.ArgumentList.Add($source.FullName)
$start.RedirectStandardInput = $start.RedirectStandardOutput = $start.RedirectStandardError = $true
$start.UseShellExecute = $false
$p = [Diagnostics.Process]::Start($start)
function Invoke-VeylithRequest([int]$n, [string]$method, [hashtable]$parameters) {
    $p.StandardInput.WriteLine((@{jsonrpc='2.0';id=$n;method=$method;params=$parameters} | ConvertTo-Json -Depth 12 -Compress))
    $line = $p.StandardOutput.ReadLineAsync().WaitAsync([timespan]::FromSeconds(10)).GetAwaiter().GetResult()
    if (!$line -or $line.Contains('outsideScope')) { throw 'Unexpected source or missing response' }
    $response = $line | ConvertFrom-Json -AsHashtable
    if ($response.error -or $response.id -ne $n) { throw 'Protocol failure' }
    $response.result.structuredContent
}
try {
    $null = Invoke-VeylithRequest 1 'initialize' @{protocolVersion='2025-11-25';capabilities=@{};clientInfo=@{name='paths';version='1'}}
    $p.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $initial = Invoke-VeylithRequest 2 'tools/call' @{name='index_project';arguments=@{}}
    if ($initial.data.processed -ne 2) { throw 'Discovery followed a link' }
    $found = Invoke-VeylithRequest 3 'tools/call' @{name='search';arguments=@{kind='function';query='localOnly'}}
    if ($found.data.total -ne 1) { throw 'Expected original local function' }
    $n = 4
    foreach ($path in 'junction/external.js','link.js','local.js:stream.js','//example.invalid/share/file.js') {
        $response = Invoke-VeylithRequest $n 'tools/call' @{name='index_project';arguments=@{files=@('page.html',$path);mappings=@(@{page='page.html';src='remote.js';file=$path})}}
        if ($response.data.code -ne 'ROOT_DENIED') { throw 'Mapping was not rejected' }
        $n++
    }
    Rename-Item -LiteralPath "$source/local.js" -NewName 'original.txt'
    $null = New-Item -ItemType SymbolicLink -Path "$source/local.js" -Target $external
    $response = Invoke-VeylithRequest $n 'tools/call' @{name='inspect';arguments=@{node_id=$found.data.matches[0].node_id;revision=$found.revision;include_snippet=$true}}
    if ($response.data.code -notin 'STALE_REVISION','STALE_SOURCE','ROOT_DENIED' -or $response.data.snippet) { throw 'Source replacement was not rejected' }
    $p.StandardInput.Close()
    if (!$p.WaitForExit(10000) -or $p.ExitCode -ne 0 -or $p.StandardError.ReadToEnd()) { throw 'Unclean shutdown' }
    'Junction, symlink, alternate stream, network path, mapping and source replacement verified'
} finally {
    if (!$p.HasExited) { $p.Kill() }
    $p.Dispose()
}
