# Run with pwsh -NoProfile -File scripts/test-rune.ps1 in a separate process.
# A loopback-only test peer selects tool calls. No model or user profile is used.
param(
    [string]$Rune = "$HOME\AppData\Local\Programs\ai.opencode.desktop\opencode-cli.exe",
    [switch]$WithoutSkill,
    [ValidateSet('matching','different','unresolved')][string]$Variant='matching',
    [ValidateSet('auto','manual')][string]$Refresh,
    [switch]$BuildReports,
    [switch]$SwitchWorkspace,
    [switch]$Restart,
    [switch]$Release
)
$ErrorActionPreference = 'Stop'
if ($BuildReports -and ($Refresh -or $Restart -or $Variant -ne 'matching')) {
    throw 'Run the isolated build report check separately.'
}
if ($SwitchWorkspace -and ($BuildReports -or $Refresh -or $Restart -or $Variant -ne 'matching')) {
    throw 'Run the workspace switch check separately.'
}
$repo = Split-Path -Parent $PSScriptRoot
$flavor = if ($Release) { 'release' } else { 'debug' }
$binary = (Get-Item -LiteralPath "$repo\target\$flavor\veylith.exe").FullName
# Rune can inherit parent .agents skills even with an empty .git directory.
$profileRoot = Join-Path ([IO.Path]::GetTempPath()) ('veylith-rune-' + [guid]::NewGuid().ToString('N'))
$work = Join-Path $profileRoot 'workspace'
$config = Join-Path $profileRoot 'config\opencode'
$env:HOME = $env:USERPROFILE = $profileRoot
$env:APPDATA = "$profileRoot\roaming"
$env:LOCALAPPDATA = "$profileRoot\local"
$env:XDG_DATA_HOME = "$profileRoot\data"
$env:XDG_STATE_HOME = "$profileRoot\state"
$env:XDG_CONFIG_HOME = "$profileRoot\config"
$env:XDG_CACHE_HOME = "$profileRoot\cache"
$env:OPENCODE_TEST_HOME = $profileRoot
$env:OPENCODE_CONFIG_DIR = $config
$env:OPENCODE_DISABLE_AUTOUPDATE = 'true'
$env:OPENCODE_DISABLE_MODELS_FETCH = 'true'
$env:OPENCODE_DISABLE_DEFAULT_PLUGINS = 'true'
$env:OPENCODE_DISABLE_LSP_DOWNLOAD = 'true'
$env:VEYLITH_LOCAL_TEST = 'synthetic'
Remove-Item Env:OPENCODE_CONFIG, Env:OPENCODE_CONFIG_CONTENT, Env:OPENCODE_SERVER_URL -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $work,$config,$env:LOCALAPPDATA | Out-Null
# Keep a stable executable path, as in a global installation. Each run has a private data directory.
Copy-Item -Path "$repo\tests\fixtures\small\*" -Destination $work
if ($BuildReports) {
    [IO.File]::WriteAllText("$work\vite-manifest.json",'{"app":{"file":"app.js","dynamicImports":["lazy"]},"lazy":{"file":"lazy.js"}}')
    [IO.File]::WriteAllText("$work\webpack-stats.json",'{"chunks":[{"id":0,"files":["main.js"],"children":[1]},{"id":1,"files":["detail.js"]}],"modules":[{"id":7,"chunks":[0]},{"id":8,"chunks":[1],"reasons":[{"type":"import()","moduleId":7}]}]}')
}
if ($Variant -ne 'matching') {
    Copy-Item -LiteralPath "$repo\tests\fixtures\review\$Variant.js" -Destination "$work\profile.js" -Force
}
$privateMarker = 'SYNTHETIC_DATA_298514'
[IO.File]::AppendAllText("$work\profile.js", "`r`n/* $privateMarker */")
$original = "# Existing workspace guidance`r`nKeep local formatting."
$guidance = "$repo\integrations\rune\AGENTS.md"
$skillFile = "$repo\integrations\rune\skills\veylith\SKILL.md"
$hasGuidance = Test-Path -LiteralPath $guidance
if (!(Test-Path -LiteralPath $skillFile)) { $WithoutSkill = $true }
if ($hasGuidance) { $block = [IO.File]::ReadAllText($guidance) }
$marker = '<!-- veylith:start -->'
$agents = Join-Path $work 'AGENTS.md'
[IO.File]::WriteAllText($agents,$original)
if ($hasGuidance) {
foreach ($attempt in 1..2) {
    $current = [IO.File]::ReadAllText($agents)
    if (!$current.Contains($marker)) {
        [IO.File]::AppendAllText($agents,"`r`n`r`n" + $block)
    } elseif (!$current.EndsWith($block)) { throw 'Guidance conflict' }
}
if ([IO.File]::ReadAllText($agents) -cne ($original + "`r`n`r`n" + $block)) {throw 'Duplicate guidance'}
}
if (!$WithoutSkill) {
    New-Item -ItemType Directory -Path "$work\.opencode\skills" | Out-Null
    $skillDest = "$work\.opencode\skills\veylith\SKILL.md"
    function Install-TestSkill {
        if (!(Test-Path -LiteralPath $skillDest)) {
            Copy-Item -LiteralPath "$repo\integrations\rune\skills\veylith" -Destination "$work\.opencode\skills" -Recurse
        } elseif ((Get-FileHash $skillDest).Hash -ne (Get-FileHash $skillFile).Hash) {
            return 'conflict'
        }
        return 'installed'
    }
    if ((Install-TestSkill) -ne 'installed' -or (Install-TestSkill) -ne 'installed') {throw 'Skill installation failed'}
}

function Read-TestRequest([Net.Sockets.TcpClient]$Client) {
    $stream = $Client.GetStream()
    $stream.ReadTimeout = 10000
    $header = ''
    while (!$header.EndsWith("`r`n`r`n")) {
        $byte = $stream.ReadByte()
        if ($byte -lt 0 -or $header.Length -gt 8192) { throw 'Missing HTTP headers' }
        $header += [char]$byte
    }
    if ($header -notmatch '(?im)^content-length:\s*(\d+)' -or [int]$Matches[1] -gt 4194304) { throw 'Bad length' }
    $bytes = [byte[]]::new([int]$Matches[1])
    $stream.ReadExactly($bytes,0,$bytes.Length)
    return ([Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json -AsHashtable)
}

function Send-TestResponse($Client,$Model,$Name,$Arguments,$Step) {
    $delta = @{role='assistant'}
    $reason = 'stop'
    if ($Name) {
        $reason = 'tool_calls'
        $delta.tool_calls = @(@{index=0; id="call_$Step"; type='function';function=@{
            name=$Name; arguments=($Arguments | ConvertTo-Json -Compress -Depth 10)
        }})
    } else {
        $delta.content = if ($answer) { $answer } else { 'Synthetic transport test completed.' }
    }
    $lines = foreach ($item in @(@{index=0;delta=$delta;finish_reason=$null},@{index=0;delta=@{};finish_reason=$reason})) {
        $chunk = @{id="chatcmpl_$Step";object='chat.completion.chunk';created=1;model=$Model;choices=@($item)}
        'data: ' + ($chunk | ConvertTo-Json -Compress -Depth 15)
    }
    $crlf = [string][char]13 + [char]10
    $body = ($lines -join ($crlf*2)) + ($crlf*2) + 'data: [DONE]' + ($crlf*2)
    $headers = "HTTP/1.1 200 OK" + $crlf + "Content-Type: text/event-stream" + $crlf + "Connection: close" + ($crlf*2)
    $bytes = [Text.Encoding]::UTF8.GetBytes($headers + $body)
    $Client.GetStream().Write($bytes,0,$bytes.Length)
    $Client.Close()
}

$peer = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$peer.Start()
try {
    $port = $peer.LocalEndpoint.Port
    $settings = @{
        model='loopback/fixture'
        providers=@{loopback=@{name='Local transport test';env=@('VEYLITH_LOCAL_TEST')
            package='@opencode/ai/providers/openai-compatible'
            settings=@{baseURL="http://127.0.0.1:$port/v1"}
            models=@{fixture=@{name='Synthetic test'}}
        }}
        mcp=@{servers=@{veylith=@{type='local';cwd='.';codemode=$false;pool=$false;timeout=@{execution=15000};command=@($binary,'--workspace')}}}
    }
    if ($Refresh) {
        [IO.File]::WriteAllText("$work\outside.js",'function outside() {}')
        if ($Refresh -eq 'manual') { $settings.mcp.servers.veylith.command+='--manual' }
    }
    $settings | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath "$config\opencode.json"
    if ($SwitchWorkspace) {
        $second=Join-Path $profileRoot 'second workspace'
        Copy-Item -LiteralPath $work -Destination $second -Recurse
        [IO.File]::WriteAllText("$second\profile.js",'function secondWorkspace(){}')
    }
    $passes=if($SwitchWorkspace){3}elseif($Restart -or $Refresh){2}else{1}
    foreach ($pass in 1..$passes) {
    $activeWork=if($SwitchWorkspace -and $pass -eq 2){$second}else{$work}
    $lastStep=if($SwitchWorkspace){5}elseif($BuildReports){7}elseif(!$Refresh){10}elseif($pass -eq 1){5}else{9}
    if ($Refresh -and $pass -eq 2) {
        [IO.File]::WriteAllText("$work\profile.js",'function afterRestart() {}')
        [IO.File]::WriteAllText("$work\outside.js",'function outsideChanged() {}')
    }
    $stdout = "$profileRoot\events-$pass.jsonl"
    $stderr = "$profileRoot\stderr-$pass.txt"
    $existing = @(Get-Process -Name veylith -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    Write-Output "Test directory $profileRoot"
    $prompt=if($SwitchWorkspace){
        '"Check status before indexing. Only profile.js in the active workspace is approved."'
    }elseif($BuildReports){
        '"Check status first. Only vite-manifest.json and webpack-stats.json are approved. Report dynamic build dependencies."'
    }elseif($Refresh){
        '"Check status first. Only profile.js is approved for indexing and explicit refresh."'
    }else{
        '"Index this synthetic workspace with permission and trace the Simpan button."'
    }
    $run = Start-Process -FilePath $Rune -WorkingDirectory $activeWork -WindowStyle Hidden -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr -ArgumentList @(
        'run','--standalone','--format','json','--model','loopback/fixture','--title','Veylith-test',$prompt)
    $step = 0
    $answer = $null
    $loaded = $false
    $finished = $false
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (!$run.HasExited -and $timer.Elapsed.TotalSeconds -lt 75) {
        if (!$peer.Pending()) {
            if ($step -eq $lastStep -and (Select-String -LiteralPath $stdout -Pattern '"reason":"stop"' -Quiet)) {
                $finished = $true
                break
            }
            Start-Sleep -Milliseconds 100
            continue
        }
        $client = $peer.AcceptTcpClient()
        $request = Read-TestRequest $client
        $names = @($request.tools | ForEach-Object { $_.function.name })
        $last = $request.messages[-1]
        $name = $null
        $arguments = @{}
        if ($names.Count -gt 0 -and $names[0]) {
            $all = $request.messages | ConvertTo-Json -Depth 16 -Compress
            if ($step -eq 0) {
                foreach ($required in 'status','index_project','search','inspect','relationships','get_context') {
                    if ("veylith_$required" -notin $names) {throw "Missing tool $required"}
                }
                Write-Output ('Tools ' + ($names -join ','))
                Write-Output ('AGENTS ' + $all.Contains('Prefer Veylith') + ' Skill ' + $all.Contains('Trace local HTML button events'))
                if (($all.Contains('Prefer Veylith') -ne $hasGuidance) -or ($all.Contains('Trace local HTML button events') -eq [bool]$WithoutSkill)) { throw 'Unexpected guidance discovery' }
                $process = @(Get-Process -Name veylith -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $binary -and $_.Id -notin $existing })
                if ($process.Count -ne 1) {throw 'Expected one new Veylith child'}
                $process = $process[0]
                if (!$WithoutSkill -and !$loaded) {
                    $spec = ($request.tools | Where-Object { $_.function.name -eq 'skill' }).function.parameters
                    Write-Output ($spec | ConvertTo-Json -Depth 6 -Compress)
                    Send-TestResponse $client $request.model 'skill' @{id='veylith'} 'skill'
                    $loaded=$true
                    continue
                }
            }
            if ($last.role -eq 'tool') {
                $content = $last.content
                if ($content -is [array]) { $content = $content[0].text }
                if ($content.Contains($privateMarker) -or ($step -gt 0 -and $content.Contains($activeWork))) {throw 'Unexpected disclosure'}
                if (($Refresh -or $step -ne 6) -and $content.Contains('tersimpan.')) {throw 'Unrequested source literal'}
                if ($step -eq 0) {
                    if (!$content.Contains('Use the actual tool names')) {throw 'Skill body not loaded'}
                } elseif ($step -ne 9) { $body = $content | ConvertFrom-Json -AsHashtable }
            }
            if ($SwitchWorkspace) {
                $action = switch ($step) {
                    0 { 'status' }
                    1 {
                        if ($body.data.root_mode -ne 'workspace' -or !$body.workspace_id) {throw 'Host workspace mode is inactive'}
                        if ($pass -le 2 -and ($body.data.status -ne 'unindexed' -or $body.revision)) {throw 'New workspace inherited a prior index'}
                        if ($pass -eq 1) { $firstId=$body.workspace_id }
                        if ($pass -eq 2 -and $body.workspace_id -eq $firstId) {throw 'Workspace did not change'}
                        if ($pass -eq 3 -and ($body.workspace_id -ne $firstId -or $body.revision -ne $firstRevision)) {throw 'Original index was not restored'}
                        $arguments=@{files=@('profile.js')}; 'index_project'
                    }
                    2 {
                        if ($body.coverage.processed -ne 1 -or $body.coverage.failed) {throw 'Wrong file scope'}
                        if ($pass -eq 1) { $firstRevision=$body.revision }
                        $arguments=@{kind='function';query='onSave'}; 'search'
                    }
                    3 {
                        if ($body.data.total -ne [int]($pass -ne 2)) {throw 'First project result mismatch'}
                        $arguments=@{kind='function';query='secondWorkspace'}; 'search'
                    }
                    4 {
                        if ($body.data.total -ne [int]($pass -eq 2)) {throw 'Second project result mismatch'}
                        $answer="PASS workspace $pass $($body.workspace_id.Substring(0,12)) revision $($body.revision)"
                        Write-Host $answer
                    }
                }
            } elseif ($BuildReports) {
                $action = switch ($step) {
                    0 { 'status' }
                    1 {
                        if ($body.data.status -ne 'unindexed') {throw 'Unexpected initial scan'}
                        $arguments=@{files=@('vite-manifest.json','webpack-stats.json')}; 'index_project'
                    }
                    2 {
                        if ($body.coverage.processed -ne 2 -or $body.coverage.failed -or $body.coverage.skipped) {throw 'Invalid build report coverage'}
                        $revision=$body.revision
                        $arguments=@{kind='chunk';query='app.js'}; 'search'
                    }
                    {$_ -in 3,5} {
                        if ($body.revision -ne $revision -or $body.data.total -ne 1) {throw 'Expected one matching chunk'}
                        $arguments=@{node_id=$body.data.matches[0].node_id;revision=$revision;direction='outgoing';types=@('DYNAMIC_IMPORT')}; 'relationships'
                    }
                    {$_ -in 4,6} {
                        $expected=if ($step -eq 4) {'lazy.js'}else{'detail.js'}
                        $paths=$body.data.paths
                        if ($body.revision -ne $revision -or $paths.Count -ne 1 -or $paths[0].label -ne $expected -or
                            $paths[0].edge.relation -ne 'DYNAMIC_IMPORT' -or !$paths[0].edge.locator.pointer) {throw 'Missing dynamic import evidence'}
                        if ($step -eq 4) {
                            $arguments=@{kind='chunk';query='main.js'}; 'search'
                        } else {
                            $answer="PASS Vite and Webpack via Rune $revision"
                            Write-Host $answer
                        }
                    }
                }
            } elseif ($Refresh) {
                # Only the first pass has permission to create a fresh subset.
                $files=@{files=@('profile.js')}
                $query=@{kind='function';query='afterRestart'}
                $action = switch ("$pass.$step") {
                    '1.0' { 'status' }
                    '1.1' {
                        if ($body.data.status -ne 'unindexed' -or $body.revision -or $body.data.job) {throw 'Unexpected initial scan'}
                        $arguments=$files; 'index_project'
                    }
                    '1.2' {
                        if ($body.data.recalculated -ne 1) {throw 'Wrong initial scope'}
                        $revision=$body.revision
                        $arguments=@{kind='function';query='onSave'}; 'search'
                    }
                    '1.3' {
                        $oldNode=$body.data.matches[0].node_id
                        if (!$oldNode -or $body.revision -ne $revision) {throw 'Missing first node'}
                        $arguments=@{kind='function';query='outside'}; 'search'
                    }
                    '1.4' {
                        if ($body.data.total -ne 0 -or $body.coverage.processed -ne 1) {throw 'Scope widened'}
                        $answer="PASS $Refresh initial subset $revision"
                        Write-Host $answer
                    }
                    '2.0' { 'status' }
                    '2.1' {
                        if ($body.revision -ne $revision -or $body.data.scope -ne 'files') {throw 'Passive status refreshed'}
                        $arguments=$query; 'search'
                    }
                    '2.2' {
                        if ($Refresh -eq 'manual') {
                            if (!$content.Contains('STALE_SOURCE')) {throw 'Manual mode auto-published'}
                            'status'
                        } else {
                            if ($body.data.total -ne 1 -or $body.revision -eq $revision) {throw 'No automatic update'}
                            $updated=$body.revision
                            $arguments=$query; 'search'
                        }
                    }
                    '2.3' {
                        if ($Refresh -eq 'manual') {
                            if ($body.data.status -ne 'stale' -or $body.revision -ne $revision) {throw 'Manual revision lost'}
                            $arguments=$files; 'index_project'
                        } else {
                            if ($body.revision -ne $updated -or $body.data.total -ne 1) {throw 'Revision drift'}
                            'status'
                        }
                    }
                    '2.4' {
                        if ($Refresh -eq 'manual') { $updated=$body.revision }
                        if ($updated -eq $revision -or $body.revision -ne $updated) {throw 'Wrong refreshed revision'}
                        $arguments=$query; 'search'
                    }
                    '2.5' {
                        if ($body.data.total -ne 1 -or $body.revision -ne $updated) {throw 'Offline edit not found'}
                        $arguments=@{kind='function';query='outsideChanged'}; 'search'
                    }
                    '2.6' {
                        if ($body.data.total -ne 0 -or $body.coverage.processed -ne 1) {throw 'Unapproved file indexed'}
                        $arguments=@{node_id=$oldNode;revision=$revision}; 'inspect'
                    }
                    '2.7' {
                        if (!$content.Contains('STALE_REVISION')) {throw 'Old evidence accepted'}
                        'status'
                    }
                    '2.8' {
                        if ($body.data.scope -ne 'files' -or $body.revision -ne $updated) {throw 'Final state mismatch'}
                        $answer="PASS $Refresh refreshed subset $updated"
                        Write-Host $answer
                    }
                }
            } else {
            $action = switch ($step) {
                0 { 'status' }
                1 {
                    if ($pass -eq 2 -and ($body.revision -ne $revision -or $body.data.status -ne 'ready')) {throw 'Restart lost published revision'}
                    'index_project'
                }
                2 {
                    if ($pass -eq 2 -and ($body.revision -ne $revision -or $body.data.recalculated -ne 0)) {throw 'Unexpected rebuild'}
                    $revision=$body.revision
                    $arguments=@{kind='element';query='Simpan'}; 'search'
                }
                3 {
                    $save=$body.data.matches[0].node_id
                    $arguments=@{node_id=$save;revision=$revision;intent='event_flow';event='click'}; 'get_context'
                }
                4 {
                    $paths=$body.data.paths
                    if ($paths[1].label -ne 'onSave' -or $body.revision -ne $revision) {throw 'Missing handler'}
                    $handler=$paths[1].node_id
                    if ($Variant -eq 'unresolved') {
                        if ($paths.Count -ne 2 -or 'UNRESOLVED_CALL' -notin $body.data.limitations) {throw 'Unresolved evidence was lost'}
                    } elseif ($paths[2].label -ne 'showConfirmation' -or $paths[2].edge.resolution -ne 'resolved') {throw 'Unexpected static target'}
                    $arguments=@{node_id=$handler;revision=$revision;direction='incoming';event='click'}; 'relationships'
                }
                5 {
                    if ($body.data.paths[1].node_id -ne $save) {throw 'Missing reverse reference'}
                    $arguments=@{node_id=$handler;revision=$revision;include_snippet=$true}; 'inspect'
                }
                6 {
                    if ($body.revision -ne $revision) {throw 'Mixed revisions'}
                    $classification=switch($Variant){
                        'matching' { if (!$body.data.snippet.Contains('showConfirmation("Profil tersimpan.")')){throw 'Missing expected call'}; 'supported' }
                        'different' { if (!$body.data.snippet.Contains('showConfirmation("Draf tersimpan.")')){throw 'Expected different argument'}; 'contradicted' }
                        'unresolved' { if ('UNRESOLVED_CALL' -notin $body.data.diagnostics.reason){throw 'Expected diagnostic'}; 'insufficient' }
                    }
                    $refs=@($paths | ForEach-Object { "$($_.edge.evidence_id)@$($_.edge.file)[$($_.edge.locator.start),$($_.edge.locator.end))" }) -join ', '
                    $answer="Synthetic REV-01 $revision. Static K1 $classification. Simpan click to onSave. Evidence $refs. K2 unverified, a display test is required."
                    Write-Host $answer
                    $arguments=@{kind='element';query='Batal'}; 'search'
                }
                7 { $arguments=@{node_id=$body.data.matches[0].node_id;revision=$revision}; 'inspect' }
                8 {
                    if ($body.data.node.label -ne 'Batal' -or $body.data.edges.Count -ne 0) {throw 'Unexpected second button'}
                    if ($pass -eq $passes) {
                        [IO.File]::AppendAllText("$work\profile.js","/* revision change */")
                        $arguments=@{node_id=$handler;revision=$revision;include_snippet=$true}; 'inspect'
                    } else { 'status' }
                }
                9 {
                    if ($pass -eq $passes -and !$content.Contains('STALE_REVISION')) {throw 'Expected stale evidence rejection'}
                    if ($pass -eq $passes) { $answer += ' Subsequent edit invalidated this review. Search again before using evidence.' }
                }
            }
            }
            if ($action) {
                $name = $names | Where-Object { $_ -match "veylith.*$action$" } | Select-Object -First 1
                if (!$name) {throw "Missing tool $action"}
            }
            $step++
        }
        Send-TestResponse $client $request.model $name $arguments $step
        if ($step -gt $lastStep) {throw 'Unexpected step'}
    }
    if (!$finished -and $run.HasExited -and $run.ExitCode -eq 0 -and $step -eq $lastStep) { $finished=$true }
    if (!$finished) {
        Get-Content -LiteralPath $stderr -Tail 4
        Get-Content -LiteralPath $stdout -Tail 3 | ForEach-Object { $_.Substring(0,[Math]::Min($_.Length,400)) }
        throw "Rune did not complete the scripted sequence ($step)"
    }
    if ($pass -eq $passes) { $settings.mcp.servers=@{} }
    $settings | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath "$config\opencode.json"
    if (!$process.WaitForExit(10000)) {
        Write-Output 'Closing the private CLI after its final event to deliver stdin EOF.'
        if (!$run.HasExited) { $run.Kill($false) }
        if (!$process.WaitForExit(5000)) {throw 'Veylith still running'}
    }
    if ((Get-Content -LiteralPath $stderr -Raw) -match $privateMarker) {throw 'Unexpected log disclosure'}
    if (!$run.HasExited) { $run.Kill($false); $run.WaitForExit() }
    }
    $current = [IO.File]::ReadAllText($agents)
    if ($hasGuidance) {
    if (!$current.EndsWith($block)) {throw 'Guidance changed during test'}
    [IO.File]::WriteAllText($agents,$current.Substring(0,$current.Length-$block.Length-4))
    }
    if ([IO.File]::ReadAllText($agents) -cne $original) {throw 'Existing guidance changed'}
    if (!$WithoutSkill) {
        [IO.File]::AppendAllText($skillDest,[char]10 + 'User customization')
        $custom=(Get-FileHash $skillDest).Hash
        if ((Install-TestSkill) -ne 'conflict') {throw 'Missing skill conflict'}
        if ((Get-FileHash $skillDest).Hash -ne $custom) {throw 'Edited skill overwritten'}
        Write-Output 'PASS skill conflict reported, edited file retained'
    }
    Write-Output 'PASS detached Veylith process and restored original guidance'
    Write-Output 'PASS Rune transport with synthetic provider'
} finally {
    $peer.Stop()
    if ($run -and !$run.HasExited) { $run.Kill($true) }
}
