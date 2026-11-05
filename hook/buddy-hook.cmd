@echo off
rem Claude Code hook -> Claude Buddy, no Node.js needed (curl ships with Windows 10+).
rem Forwards the hook JSON from stdin to Buddy. Prints nothing and always exits 0, so Claude Code never
rem shows a hook error, even when Buddy isn't running. Usage: cmd /d /c buddy-hook.cmd <port>
curl.exe -s -m 2 -o NUL -X POST --data-binary @- -H "Content-Type: application/json" -H "X-Buddy-Source: %CLAUDE_BUDDY_SOURCE%" -H "X-Buddy-Label: %CLAUDE_BUDDY_LABEL%" -H "X-Buddy-Url: %CLAUDE_BUDDY_URL%" "http://127.0.0.1:%~1/hook" >NUL 2>&1
exit /b 0
