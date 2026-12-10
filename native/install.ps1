# Installs (or updates) the native Claude Buddy for the current user, replacing Claude Buddy V2 (Tauri) in place.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File native\install.ps1 [-NoStart]
#
# Works from the repo (after cargo build --release) and from a release zip, where claude-buddy.exe and
# characters\ sit next to this script.
#
# - stops the running Buddy (V2 or native) and the upstream claude-buddy-rs, if running;
# - keeps a copy of a V2 (Tauri) exe it replaces, in "%LOCALAPPDATA%\Claude Buddy\backup";
# - installs claude-buddy.exe and the bundled characters to "%LOCALAPPDATA%\Claude Buddy" (same path as V2,
#   so shortcuts keep working);
# - points Claude Code's hooks at the new exe (removes the V2 / upstream ones; settings.json is backed up first);
# - removes the WebView2 caches V2 left in "%APPDATA%\claude-buddy" (config, characters, stats stay);
# - creates or refreshes the Start menu shortcut, so a new logo shows there too;
# - starts with Windows when the config says so (launchAtLogin, default on), then starts Buddy.
param(
    [string]$Exe = "",
    [switch]$NoStart
)
$ErrorActionPreference = "Stop"

# A release zip has the exe and characters next to this script; the repo has them in target\release and ..\characters.
$packed = Test-Path (Join-Path $PSScriptRoot "claude-buddy.exe")
if (-not $Exe) {
    $Exe = if ($packed) { Join-Path $PSScriptRoot "claude-buddy.exe" } else { Join-Path $PSScriptRoot "target\release\claude-buddy.exe" }
}
$dest = Join-Path $env:LOCALAPPDATA "Claude Buddy"
$data = Join-Path $env:APPDATA "claude-buddy"
$repoChars = if ($packed) { Join-Path $PSScriptRoot "characters" } else { Join-Path (Split-Path $PSScriptRoot -Parent) "characters" }
if (-not (Test-Path $Exe)) { throw "Build first: cargo build --release (missing $Exe)" }

Write-Host "1/7 Stopping Buddy..."
Get-Process claude-buddy, claude-buddy-rs -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 800

Write-Host "2/7 Backing up a V2 (Tauri) exe, if that is what is installed..."
$target = Join-Path $dest "claude-buddy.exe"
New-Item -ItemType Directory -Force $dest | Out-Null
if (Test-Path $target) {
    $ver = (Get-Item $target).VersionInfo.ProductVersion
    if ($ver -and ([version]($ver -replace '[^0-9.].*$', '')).Major -lt 3) {
        $backup = Join-Path $dest "backup"
        New-Item -ItemType Directory -Force $backup | Out-Null
        Copy-Item $target (Join-Path $backup "claude-buddy-$ver-tauri.exe") -Force
        Write-Host "   kept V2 $ver in $backup"
    }
}

Write-Host "3/7 Installing the exe and the bundled characters..."
Copy-Item $Exe $target -Force
if (Test-Path $repoChars) {
    # The folder must exist first: on a fresh install, copying several folders into a missing one fails
    # ("Container cannot be copied onto existing leaf item").
    $chars = Join-Path $dest "characters"
    New-Item -ItemType Directory -Force $chars | Out-Null
    Copy-Item (Join-Path $repoChars "*") $chars -Recurse -Force
}

Write-Host "4/7 Pointing Claude Code's hooks at the new exe..."
$p = Start-Process $target -ArgumentList "--install-hooks" -Wait -PassThru -WindowStyle Hidden
if ($p.ExitCode -ne 0) { Write-Warning "   could not update ~/.claude/settings.json (exit $($p.ExitCode)); use Settings > Connect to Claude Code" }

Write-Host "5/7 Removing V2's WebView2 caches..."
$webview = "blob_storage", "Cache", "Code Cache", "DawnGraphiteCache", "DawnWebGPUCache", "GPUCache", "GPUPersistentCache",
    "GrShaderCache", "Local Storage", "Network", "Session Storage", "ShaderCache", "Shared Dictionary", "shared_proto_db",
    "VideoDecodeStats", "declarative_performance_observer.db", "declarative_performance_observer.db-journal", "DIPS",
    "Local State", "Preferences", "EBWebView"
$freed = 0
foreach ($name in $webview) {
    $path = Join-Path $data $name
    # Windows paths ignore case: "Cache" would also match this app's own "cache" (prepared animations).
    # WebView2's has a Cache_Data folder inside; anything else is left alone.
    if ($name -eq "Cache" -and -not (Test-Path -LiteralPath (Join-Path $path "Cache_Data"))) { continue }
    if (Test-Path -LiteralPath $path) {
        $freed += (Get-ChildItem -LiteralPath $path -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
        $freed += (Get-Item -LiteralPath $path -Force).Length * [int](-not (Get-Item -LiteralPath $path -Force).PSIsContainer)
        Remove-Item -LiteralPath $path -Recurse -Force -ErrorAction SilentlyContinue
    }
}
Write-Host ("   freed {0:N1} MB" -f ($freed / 1MB))

Write-Host "6/7 Start with Windows..."
$cfg = Join-Path $data "config.json"
$launch = $true
if (Test-Path $cfg) {
    $j = Get-Content $cfg -Raw | ConvertFrom-Json
    if ($null -ne $j.launchAtLogin) { $launch = [bool]$j.launchAtLogin }
}
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if ($launch) { Set-ItemProperty $run -Name "ClaudeBuddy" -Value "`"$target`"" } else { Remove-ItemProperty $run -Name "ClaudeBuddy" -ErrorAction SilentlyContinue }
Write-Host "   $(if ($launch) { 'on' } else { 'off' })"
$uninstall = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Claude Buddy"
if (Test-Path $uninstall) {
    Set-ItemProperty $uninstall -Name "DisplayVersion" -Value (Get-Item $target).VersionInfo.ProductVersion
}
# Start menu shortcut: Windows caches its icon, so a new logo in the exe wouldn't show until the shortcut changes.
# Re-saving it and refreshing the icon cache picks up the exe's current icon.
# WScript.Shell goes through the ANSI code page, so a user name with accents ("NhiĐinh") breaks both the .lnk
# path and its target. It only makes an empty shortcut in an ASCII temp path; Shell.Application, which is
# Unicode, then fills in the target and icon. A shortcut that can't be made is not worth failing the install.
try {
    $programs = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
    New-Item -ItemType Directory -Force $programs | Out-Null
    $lnk = Join-Path $programs "Claude Buddy.lnk"
    # %TEMP% as given is often the 8.3 (ASCII) form; .NET's GetTempPath() would expand it back to the accents.
    $ascii = @($env:TEMP, (Join-Path $env:SystemRoot "Temp"), $env:PUBLIC) |
        Where-Object { $_ -and $_ -match '^[\x20-\x7E]+$' -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
    if (-not $ascii) { throw "no folder without accents to prepare it in" }
    $blank = Join-Path $ascii ("claude-buddy-" + [guid]::NewGuid().ToString("N") + ".lnk")
    $w = (New-Object -ComObject WScript.Shell).CreateShortcut($blank)
    $w.TargetPath = $env:WINDIR
    $w.Save()
    Move-Item -LiteralPath $blank -Destination $lnk -Force
    $link = (New-Object -ComObject Shell.Application).NameSpace($programs).ParseName("Claude Buddy.lnk").GetLink
    $link.Path = $target
    $link.WorkingDirectory = $dest
    $link.SetIconLocation($target, 0)
    $link.Save()
} catch {
    Write-Warning "   Start menu shortcut not created: $($_.Exception.Message)"
}
& (Join-Path $env:WINDIR "System32\ie4uinit.exe") -show
# The taskbar shows the exe's icon from the shell's cache, keyed by path: tell the shell this exe changed
# (SHCNE_UPDATEITEM), then that icons may have changed (SHCNE_ASSOCCHANGED), so a new logo shows there too.
Add-Type -Namespace BuddyInstall -Name Shell -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)] public static extern void SHChangeNotify(int e, uint f, string a, IntPtr b);
'@
[BuddyInstall.Shell]::SHChangeNotify(0x2000, 0x0005, $target, [IntPtr]::Zero)
[BuddyInstall.Shell]::SHChangeNotify(0x08000000, 0, $null, [IntPtr]::Zero)

if (-not $NoStart) {
    Write-Host "7/7 Starting Buddy..."
    Remove-Item Env:CLAUDE_BUDDY_HOME, Env:CLAUDE_BUDDY_BUILTIN -ErrorAction SilentlyContinue
    Start-Process $target
} else {
    Write-Host "7/7 (not started: -NoStart)"
}
Write-Host "Done: $target"
