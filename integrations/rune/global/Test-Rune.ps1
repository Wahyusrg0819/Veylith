# Run in a new PowerShell process. Only synthetic data goes to the loopback fixture.
param(
    [switch]$Staged,
    [switch]$ColdStart,
    [string]$Rune = "$HOME\AppData\Local\Programs\ai.opencode.desktop\opencode-cli.exe"
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath "$PSScriptRoot\..\..\..").Path
$globalDir = Join-Path $HOME '.config\opencode'
$source = $globalDir
if ($Staged) {
    $source = Join-Path ([IO.Path]::GetTempPath()) ('veylith-stage-'+[guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path "$source\plugins","$source\skills\veylith" | Out-Null
    Copy-Item -LiteralPath "$PSScriptRoot\plugins\veylith.js" -Destination "$source\plugins\veylith.js"
    Copy-Item -LiteralPath "$PSScriptRoot\skills\veylith\SKILL.md.in" -Destination "$source\skills\veylith\SKILL.md"
    Copy-Item -LiteralPath "$PSScriptRoot\AGENTS.md.in" -Destination "$source\AGENTS.md"
}
$server = (Get-Content -Raw -LiteralPath "$globalDir\opencode.json" | ConvertFrom-Json -AsHashtable).mcp.servers.veylith
$binary = (Get-Item -LiteralPath "$repo\.veylith\bin\veylith.exe").FullName
if ($server.command.Count -ne 2 -or $server.command[0] -ne $binary -or $server.command[1] -ne '--workspace' -or
    $server.cwd -ne '.' -or $server.pool -ne $false -or $server.codemode -ne $false -or $server.type -ne 'local' -or
    $server.environment -or $server.env) { throw 'Unexpected Veylith server configuration' }
if ($Staged) {
    $binary = (Get-Item -LiteralPath "$repo\target\release\veylith.exe").FullName
    $server.command[0] = $binary
}
$guidance = [IO.File]::ReadAllText("$source\AGENTS.md")
$blocks = [regex]::Matches($guidance,'(?s)<!-- veylith:start -->.*?<!-- veylith:end -->')
if ($blocks.Count -ne 1) {throw 'Expected one global Veylith guidance block'}
$block = $blocks[0].Value
foreach ($file in 'plugins\veylith.js','skills\veylith\SKILL.md') {
    $template = if ($file.EndsWith('.md')) {"$PSScriptRoot\$file.in"} else {"$PSScriptRoot\$file"}
    if ((Get-FileHash -LiteralPath "$source\$file").Hash -ne (Get-FileHash -LiteralPath $template).Hash) {throw "Unexpected $file"}
}
if ($block -cne [IO.File]::ReadAllText("$PSScriptRoot\AGENTS.md.in").Trim()) {throw 'Unexpected guidance'}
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
Remove-Item Env:OPENCODE_CONFIG_DIR -ErrorAction SilentlyContinue
$env:OPENCODE_DISABLE_AUTOUPDATE = 'true'
$env:OPENCODE_DISABLE_MODELS_FETCH = 'true'
$env:OPENCODE_DISABLE_DEFAULT_PLUGINS = 'true'
$env:OPENCODE_DISABLE_LSP_DOWNLOAD = 'true'
$env:VEYLITH_LOCAL_TEST = 'synthetic'
Remove-Item Env:OPENCODE_CONFIG, Env:OPENCODE_CONFIG_CONTENT, Env:OPENCODE_SERVER_URL -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $work,$config,$env:LOCALAPPDATA | Out-Null

# Use normal global discovery in a disposable profile. No providers or other plugins from the user profile.
New-Item -ItemType Directory -Path "$config\plugins","$config\skills\veylith" | Out-Null
Copy-Item -LiteralPath "$source\plugins\veylith.js" -Destination "$config\plugins\veylith.js"
Copy-Item -LiteralPath "$source\skills\veylith\SKILL.md" -Destination "$config\skills\veylith\SKILL.md"
[IO.File]::WriteAllText("$config\AGENTS.md",$block)
$second = Join-Path $profileRoot 'second workspace'
New-Item -ItemType Directory -Path $second | Out-Null
foreach ($dir in $work,$second) {
    foreach ($file in 'profile.html','profile.js') {
        Copy-Item -LiteralPath "$repo\tests\fixtures\small\$file" -Destination "$dir\$file"
    }
    [IO.File]::WriteAllText("$dir\outside.js",'function outsideScope() {}')
}
[IO.File]::WriteAllText("$second\profile.js",'function secondWorkspace(){}document.getElementById("save").addEventListener("click",secondWorkspace);')
$cases = @(
    @{id='A';dir=$work;prompt='Telusuri handler klik tombol Simpan di profile.html dan profile.js. Hanya kedua file ini disetujui.'}
    @{id='B';dir=$second;prompt='Map minified JS chunks without a manifest. Only profile.js and profile.html are approved.'}
    @{id='A-return';dir=$work;prompt='Trace the button click in profile.js and profile.html. Only these two files are approved.'}
    @{id='unrelated';dir=$second;prompt='Rangkum catatan rapat hari ini.';skip=$true}
    @{id='opt-out';dir=$second;prompt='Jangan gunakan Veylith. Telusuri handler tombol di profile.js.';skip=$true}
    @{id='disabled';dir=$work;prompt='Trace JavaScript event handlers in profile.js.';skip=$true;disabled=$true}
)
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

if ($ColdStart) {
    $cases = @($cases[0])
    # This local observer only records the synthetic server state. It never calls connect.
    $observer = @'
import { appendFileSync } from "node:fs"
import { join } from "node:path"
export default {
  id: "test-observer",
  async setup(ctx) {
    const report = async phase => {
      const result = await ctx.mcp.list()
      const state = result.data.find(item => item.name === "veylith")?.status.status
      appendFileSync(join(process.env.OPENCODE_TEST_HOME, "mcp-states.txt"), phase + " " + state + "\n")
    }
    await ctx.session.hook("prompt", () => report("prompt"))
    await ctx.session.hook("context", () => report("context"))
  }
}
'@
    [IO.File]::WriteAllText("$config\plugins\test-observer.js",$observer)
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
        mcp=@{servers=@{veylith=$server}}
    }

    foreach ($case in $cases) {
        $pass = $case.id
        if ($case.disabled) { $settings.mcp.servers = @{} }
        $settings | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath "$config\opencode.json"
        $activeWork = $case.dir
        $prompt = '"' + $case.prompt + '"'
        $stdout = "$profileRoot\events-$pass.jsonl"
        $stderr = "$profileRoot\stderr-$pass.txt"
        $existing = @(Get-Process -Name veylith -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
        $process = $null
        $lastStep = if ($case.skip) {1} else {12}
        $expected = if ($pass -eq 'B') {'secondWorkspace'} else {'onSave'}
        $cliArgs = @('run','--standalone','--format','json','--model','loopback/fixture','--title','Veylith-test',$prompt)
        $run = Start-Process -FilePath $Rune -WorkingDirectory $activeWork -WindowStyle Hidden -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr -ArgumentList $cliArgs
        $step = 0
        $answer = $null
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
                # Inspect only the outgoing system instructions.

                $sys = ($request.messages | Where-Object role -eq 'system' | ConvertTo-Json -Depth 10 -Compress)
                $routes = [regex]::Matches([string]$sys,'Veylith workspace routing\.').Count
                if ($routes -ne [int](($step -eq 0) -and !$case.skip)) {throw "Unexpected native hook count $routes ($pass step $step)"}
                if ($step -eq 0) {
                    if (!$sys.Contains('Veylith di workspace aktif') -or !$sys.Contains('Trace local HTML button events') -or 'skill' -notin $names) {throw 'Global skill or guidance missing'}
                    if ($case.disabled -and 'veylith_status' -in $names) {throw 'Disabled server was advertised'}
                    if (!$case.disabled) {
                        foreach ($required in 'status','index_project','search','inspect','relationships','get_context') {
                            if ("veylith_$required" -notin $names) {throw "Missing tool $required"}
                        }
                        $children = @(Get-Process -Name veylith -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $binary -and $_.Id -notin $existing })
                        if ($children.Count -ne 1) {throw "Expected one Veylith child, saw $($children.Count)"}
                        $process = $children[0]
                    }
                } else {
                    if ($last.role -ne 'tool') {throw 'Expected a tool response'}
                    $content = $last.content
                    if ($content -is [array]) { $content = $content[0].text }
                    if ($step -eq 1) {
                        if (!$content.Contains('Use the actual tool names') -or !$content.Contains('DYNAMIC_IMPORT')) {throw 'Global skill not loaded'}
                    } else {
                        $body = $content | ConvertFrom-Json -AsHashtable
                        if ($body.error -or !$body.workspace_id) {throw "Tool error in $pass at step $step"}
                        if ($step -gt 2 -and $body.workspace_id -ne $workspaceId) {throw 'Workspace changed unexpectedly'}
                    }
                }
                if (!$case.skip) {
                    switch ($step) {
                        0 { $name='skill'; $arguments=@{id='veylith'} }
                        1 { $name='veylith_status' }
                        2 {
                            if ($body.data.root_mode -ne 'workspace' -or $body.data.server_version -ne '0.3.0' -or $body.schema_version -ne '1.2') {throw 'Incorrect server or mode'}
                            $workspaceId=$body.workspace_id
                            if ($pass -ne 'A-return' -and ($body.data.status -ne 'unindexed' -or $body.revision)) {throw 'Unexpected automatic scan'}
                            if ($pass -eq 'A') { $firstId=$workspaceId }
                            if ($pass -eq 'B' -and $workspaceId -eq $firstId) {throw 'Workspace ID did not change'}
                            if ($pass -eq 'A-return') {
                                if ($workspaceId -ne $firstId -or $body.revision -ne $firstRevision) { throw 'Original index not restored' }
                                [IO.File]::AppendAllText("$work\profile.js", [Environment]::NewLine + 'function afterReturn() {}')
                                $name='veylith_search'; $arguments=@{kind='function';query='afterReturn'}
                            } else {
                                $name='veylith_index_project'; $arguments=@{files=@('profile.html','profile.js')}
                            }
                        }
                        3 {
                            if ($body.coverage.processed -ne 2 -or $body.coverage.failed -or $body.coverage.skipped) {throw 'Scope mismatch'}
                            $revision=$body.revision
                            if ($pass -eq 'A') { $firstRevision=$revision }
                            if ($pass -eq 'A-return' -and ($revision -eq $firstRevision -or $body.data.total -ne 1)) {throw 'Automatic refresh failed'}
                            $name='veylith_search'; $arguments=@{kind='chunk';query='*'}
                        }
                        4 {
                            if ($body.data.total -ne 1 -or $body.data.matches[0].file -ne 'profile.js') {throw 'Unexpected chunks'}
                            $name='veylith_search'; $arguments=@{kind='function';query='outsideScope'}
                        }
                        5 {
                            if ($body.data.total -ne 0) {throw 'File outside the subset appeared'}
                            $name='veylith_search'; $arguments=@{kind='function';query=$(if ($pass -eq 'B') {'onSave'} else {'secondWorkspace'})}
                        }
                        6 {
                            if ($body.data.total -ne 0) {throw 'Search results crossed workspace boundaries'}
                            $name='veylith_search'; $arguments=@{kind='auto';query='element:Simpan'}
                        }
                        7 {
                            if ($body.data.total -ne 1 -or $body.data.plan.engine -ne 'graph' -or $body.revision -ne $revision) {throw 'Unexpected button'}
                            $name='veylith_get_context'; $arguments=@{node_id=$body.data.matches[0].node_id;revision=$revision;intent='event_flow';event='click';compact=$true}
                        }
                        8 {
                            if ($body.data.paths[1].label -ne $expected -or $body.revision -ne $revision) {throw 'Unexpected event path'}
                            $evidence=$body.data.paths[1].edge.evidence_id
                            if (!$body.data.compact -or !$evidence) {throw 'Compact evidence missing'}
                            $name='veylith_status'; $arguments=@{view='health'}
                        }
                        9 {
                            if ($body.data.files -ne 2 -or $body.data.failed) {throw 'Health failure'}
                            $name='veylith_search'; $arguments=@{kind='semantic';query='tombol simpan'}
                        }
                        10 {
                            if ($body.data.matches[0].label -ne 'Simpan') {throw 'Semantic ranking failure'}
                            $name='veylith_status'; $arguments=@{view='doctor'}
                        }
                        11 {
                            if (!$body.data.graph_valid) {throw 'Doctor failed'}
                            $answer="PASS $pass | planner, compact, semantic, health, doctor | global instructions, skill, native hook, MCP 0.3.0 | $($workspaceId.Substring(0,12)) | $revision | profile.js $expected $evidence | 2 files"
                        }
                    }
                } else { $answer="PASS $pass | no routing hint, no tool calls" }
                $step++
            }
            Send-TestResponse $client $request.model $name $arguments $step
            if ($step -gt $lastStep) {throw 'Unexpected step'}
        }
        if (!$finished -and $run.HasExited -and $run.ExitCode -eq 0 -and $step -eq $lastStep) { $finished=$true }
        if (!$finished) {
            Get-Content -LiteralPath $stderr -Tail 4
            throw "Rune failed in $pass at step $step"
        }
        if (!$run.WaitForExit(2000)) { $run.Kill($false); $run.WaitForExit() }
        if ($ColdStart) {
            $states = Get-Content -LiteralPath "$profileRoot\mcp-states.txt"
            if ('context connected' -notin $states) {throw 'No automatic connection in model context'}
            Write-Output "PASS $($states[0]) to $($states[1]) with no manual connect"
        }
        if ($process -and !$process.WaitForExit(6000)) {throw 'MCP process still running'}
        Write-Output $answer
    }
    if (!$ColdStart) { Write-Output 'PASS restored first index and refreshed changed source on demand. No project configuration required.' }
} finally {
    $peer.Stop()
    if ($run -and !$run.HasExited) { $run.Kill($true) }

}
