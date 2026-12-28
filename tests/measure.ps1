# Synthetic corpus only. No inputs from the operator's source tree.
param([switch]$Load,[switch]$Smoke,[int]$LimitMiB=768)
$ErrorActionPreference='Stop'
$binary=(Get-Item -LiteralPath "$PSScriptRoot/../target/release/veylith.exe").FullName
$base=New-Item -ItemType Directory -Path (Join-Path $PSScriptRoot ("../target/measure-"+[guid]::NewGuid()))
$env:LOCALAPPDATA=$base.FullName
$root=New-Item -ItemType Directory -Path "$base/source"
$size=if($Load){100MB}else{10MB}
$largest=if($Load){25MB}else{5MB}
$chunk=if($Load){16384}else{4096}
$labels=[Collections.Generic.List[string]]::new()
function Write-CorpusFile([string]$Name,[string]$Text,[int]$Bytes){
    if($Text.Length -gt $Bytes){throw 'Corpus length mismatch'}
    $data=[Text.Encoding]::ASCII.GetBytes($Text.PadRight($Bytes))
    [IO.File]::WriteAllBytes("$root/$Name",$data)
    $hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($data))
    $labels.Add("$Name $Bytes $hash")
}
for($i=0;$i -lt 10;$i++){
    $page="<button id='save'>Save</button><script src='$i.js'></script>"
    Write-CorpusFile "$i.html" $page 1024
}
$left=$size-10240
for($i=0;$i -lt 20;$i++){
    $bytes=if(!$i){$largest}else{[math]::Floor($left/(20-$i))}
    $left-=$bytes
    $body=[Text.StringBuilder]::new("function handle$i(){save$i()}function save$i(){}document.getElementById('save').addEventListener('click',handle$i);")
    $block="(function(){function run(f){if(active)f()}function render(){return '"+('X'*($chunk-96))+"'}run(render)})();"
    while($body.Length+$block.Length -le $bytes){$null=$body.Append($block)}
    Write-CorpusFile "$i.js" $body.ToString() $bytes
}
if($left){throw 'Wrong corpus size'}
$manifest=$labels -join [char]10
[IO.File]::WriteAllText("$base/manifest.txt",$manifest)
$hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::ASCII.GetBytes($manifest)))
$script:seq=0
$script:peak=0
function Invoke-BenchRequest([string]$Method,[hashtable]$Params,[switch]$Monitor){
    $script:seq++
    $request=@{jsonrpc='2.0';id=$script:seq;method=$Method;params=$Params}|ConvertTo-Json -Depth 12 -Compress
    $watch=[Diagnostics.Stopwatch]::StartNew()
    $p.StandardInput.WriteLine($request)
    $pending=$p.StandardOutput.ReadLineAsync()
    if($Monitor){
        do{
            $p.Refresh()
            $script:peak=[Math]::Max([long]$script:peak,$p.PrivateMemorySize64)
            if($script:peak -gt ($LimitMiB*1MB) -and !$cancelled){
                $p.StandardInput.WriteLine((@{jsonrpc='2.0';method='notifications/cancelled';params=@{requestId=$script:seq;reason='Memory budget'}}|ConvertTo-Json -Compress))
                $cancelled=$true
            }
            if($watch.Elapsed.TotalSeconds -gt 180 -or ($cancelled -and $watch.Elapsed.TotalSeconds -gt 30)){throw "Indexing stopped, cancelled=$cancelled peak=$script:peak"}
        }while(!$pending.Wait(10))
    }
    $line=$pending.WaitAsync([timespan]::FromSeconds(180)).GetAwaiter().GetResult()
    $watch.Stop()
    $script:duration=$watch.Elapsed.TotalMilliseconds
    if(!$line){throw 'Unexpected EOF'}
    $result=$line|ConvertFrom-Json -AsHashtable -Depth 70
    if($result.error -or $result.id -ne $script:seq -or $result.result.isError){throw "MCP error $($result.result.structuredContent.data.code)"}
    $result.result.structuredContent
}
function Start-BenchServer {
    $start=[Diagnostics.ProcessStartInfo]::new($binary)
    $start.ArgumentList.Add('--root')
    $start.ArgumentList.Add($root.FullName)
    $start.RedirectStandardInput=$start.RedirectStandardOutput=$start.RedirectStandardError=$true
    $start.UseShellExecute=$false
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $script:p=[Diagnostics.Process]::Start($start)
    $null=Invoke-BenchRequest 'initialize' @{protocolVersion='2025-11-25';capabilities=@{};clientInfo=@{name='measure';version='1'}}
    $p.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $state=Invoke-BenchRequest 'tools/call' @{name='status';arguments=@{}}
    $script:startupMs=$timer.Elapsed.TotalMilliseconds
    $state.data.status
}
function Stop-BenchServer {
    $p.StandardInput.Close()
    if(!$p.WaitForExit(10000) -or $p.ExitCode -ne 0 -or $p.StandardError.ReadToEnd()){throw 'Unclean exit'}
    $p.Dispose()
    $script:p=$null
}
function Get-IdleBytes {
    Start-Sleep -Seconds 30
    $counter=Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter "IDProcess=$($p.Id)"
    if(!$counter.WorkingSetPrivate){throw 'Private working set unavailable'}
    [long]$counter.WorkingSetPrivate
}
$stats=[ordered]@{profile=if($Load){'load'}else{'reference'};bytes=$size;sha256=$hash;exe_sha256=(Get-FileHash -LiteralPath $binary).Hash}
try{
    if((Start-BenchServer) -ne 'unindexed'){throw 'Expected a fresh profile'}
    $stats.cold_ms=$startupMs
    $indexed=Invoke-BenchRequest 'tools/call' @{name='index_project';arguments=@{}} -Monitor
    if($indexed.data.processed -ne 30 -or $indexed.data.failed){throw 'Partial index'}
    $stats.index_ms=$duration
    $stats.peak_private_bytes=$peak
    $stats.index_bytes=(Get-ChildItem -LiteralPath $base -Recurse -Filter '*.redb').Length
    $probe=@{name='search';arguments=@{kind='function';query='handle0'}}
    $found=Invoke-BenchRequest 'tools/call' $probe
    if($found.data.total -ne 1){throw 'Missing function'}
    [IO.File]::AppendAllText("$root/1.js","/*edit*/")
    $change=Invoke-BenchRequest 'tools/call' @{name='index_project';arguments=@{}}
    $stats.change_ms=$duration
    $stats.recalculated=$change.data.recalculated
    if($stats.recalculated -ne 2){throw 'Expected one unit and its consuming page'}
    if(!$Smoke) {
        $stats.idle_private_bytes=Get-IdleBytes
        $script:peak=0
        $rebuilt=Invoke-BenchRequest 'tools/call' @{name='index_project';arguments=@{mode='rebuild'}} -Monitor
        $stats.rebuild_ms=$duration
        $stats.rebuild_peak_private_bytes=$peak
        $stats.rebuild_idle_private_bytes=Get-IdleBytes
        Stop-BenchServer
        $starts=for($i=0;$i -lt 30;$i++){
            if((Start-BenchServer) -ne 'ready'){throw 'Expected persisted revision'}
            $startupMs
            if($i -lt 29){Stop-BenchServer}
        }
        $stats.start_p95_ms=($starts|Sort-Object)[28]
        $stats.warm_idle_private_bytes=Get-IdleBytes
        $samples=for($i=0;$i -lt 110;$i++){
            $found=Invoke-BenchRequest 'tools/call' $probe
            if($found.data.total -ne 1){throw 'Search failed'}
            if($i -ge 10){$duration}
        }
        $stats.query_p95_ms=($samples|Sort-Object)[94]
        $stats.starts_ms=$starts
        $stats.queries_ms=$samples
    }
    Stop-BenchServer
    $stats|ConvertTo-Json -Depth 4|Set-Content -LiteralPath "$base/result.json"
    $stats.Remove('starts_ms')
    $stats.Remove('queries_ms')
    $stats|ConvertTo-Json
} finally {
    if($p -and !$p.HasExited){$p.Kill()}
}
