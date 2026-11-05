# Brings the terminal / IDE window of a Claude Code session to the front (run by Claude Buddy on click).
# Input (env): BUDDY_PID   = claude process id from the SessionStart hook (optional)
#              BUDDY_HINTS = names to look for in window titles, '|' separated, best first
# Output: "ok<TAB><window title>" or "none".
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class BuddyWin {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint cmd);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  public class Win { public IntPtr Handle; public int Pid; public string Title; }
  public static List<Win> List() {
    var r = new List<Win>();
    EnumWindows((h, l) => {
      // Visible, titled top-level windows only (GW_OWNER = 4 skips owned popups).
      if (IsWindowVisible(h) && GetWindow(h, 4) == IntPtr.Zero) {
        var sb = new StringBuilder(512);
        GetWindowText(h, sb, 512);
        if (sb.Length > 0) {
          uint p;
          GetWindowThreadProcessId(h, out p);
          r.Add(new Win { Handle = h, Pid = (int)p, Title = sb.ToString() });
        }
      }
      return true;
    }, IntPtr.Zero);
    return r;
  }
  public static void Focus(IntPtr h) {
    if (IsIconic(h)) ShowWindow(h, 9); // SW_RESTORE
    // A synthetic Alt tap lets a background process move another window to the foreground.
    keybd_event(0x12, 0, 0, UIntPtr.Zero);
    keybd_event(0x12, 0, 2, UIntPtr.Zero);
    SetForegroundWindow(h);
  }
}
'@

$wins = [BuddyWin]::List()
$procs = @{}
foreach ($p in Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name) { $procs[[int]$p.ProcessId] = $p }
$hints = @($env:BUDDY_HINTS -split '\|' | Where-Object { $_ })

function Score([string]$title) {
  for ($i = 0; $i -lt $hints.Count; $i++) {
    if ($title.IndexOf($hints[$i], [StringComparison]::OrdinalIgnoreCase) -ge 0) { return 100 - $i }
  }
  return 0
}
function Best($list) { $list | Sort-Object @{ Expression = { Score $_.Title }; Descending = $true } | Select-Object -First 1 }

$target = $null
$start = [int]$env:BUDDY_PID
# Only trust a pid that still is a Claude process: ids are reused once it exits.
if ($start -and $procs.ContainsKey($start) -and $procs[$start].Name -match '^(claude|node|bun)(\.exe)?$') {
  $p = $start
  for ($i = 0; $i -lt 15 -and $p -and $procs.ContainsKey($p); $i++) {
    if ($procs[$p].Name -match '^(explorer|svchost|services|wininit|winlogon)\.exe$') { break }
    # Windows of this ancestor, or of a console host it started (classic console windows belong to conhost).
    $owners = @($p) + @($procs.Values | Where-Object { $_.ParentProcessId -eq $p -and $_.Name -match '^(conhost|OpenConsole)\.exe$' } | ForEach-Object { [int]$_.ProcessId })
    $own = @($wins | Where-Object { $owners -contains $_.Pid })
    if ($own.Count) { $target = Best $own; break }
    $p = [int]$procs[$p].ParentProcessId
  }
}
if (-not $target -and $hints.Count) {
  # No live pid: a terminal or editor window whose title names the session's folder.
  $apps = '^(WindowsTerminal|Code|Code - Insiders|Cursor|Windsurf|idea64|pycharm64|webstorm64|rider64|goland64|devenv|conhost|OpenConsole|wezterm-gui|alacritty|mintty|Tabby|Hyper)\.exe$'
  $cands = @($wins | Where-Object { $procs.ContainsKey($_.Pid) -and $procs[$_.Pid].Name -match $apps -and (Score $_.Title) -gt 0 })
  if ($cands.Count) { $target = Best $cands }
}
if ($target) {
  [BuddyWin]::Focus($target.Handle)
  "ok`t$($target.Title)"
} else {
  "none"
}
