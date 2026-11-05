# Claude Code SessionStart hook -> Claude Buddy (run in exec form by Claude Code, so our parent is claude.exe).
# SessionStart cannot use an http hook, and its stdout would be added to Claude's context:
# this prints nothing, always exits 0, and gives up quickly when Buddy isn't running.
$ErrorActionPreference = 'SilentlyContinue'
try {
  $j = [Console]::In.ReadToEnd() | ConvertFrom-Json
  if (-not $j.session_id) { exit 0 }
  $port = if ($args[0]) { $args[0] } elseif ($env:CLAUDE_BUDDY_PORT) { $env:CLAUDE_BUDDY_PORT } else { "47321" }
  $claude = (Get-CimInstance Win32_Process -Filter "ProcessId=$PID").ParentProcessId
  $ev = @{ session_id = $j.session_id; event = 'SessionStart'; cwd = $j.cwd; pid = [int]$claude }
  if ($env:CLAUDE_BUDDY_SOURCE) { $ev.source = $env:CLAUDE_BUDDY_SOURCE }
  if ($env:CLAUDE_BUDDY_LABEL) { $ev.label = $env:CLAUDE_BUDDY_LABEL }
  if ($env:CLAUDE_BUDDY_URL) { $ev.url = $env:CLAUDE_BUDDY_URL }
  if ($j.session_title) { $ev.title = $j.session_title }
  $body = [Text.Encoding]::UTF8.GetBytes(($ev | ConvertTo-Json -Compress))
  Invoke-WebRequest -UseBasicParsing -Uri "http://127.0.0.1:$port/event" -Method Post -ContentType 'application/json' -Body $body -TimeoutSec 1 | Out-Null
} catch {}
exit 0
