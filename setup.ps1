# One-line install of the latest Noti-Buddy release for the current user:
#
#   irm https://raw.githubusercontent.com/AnhHong2316/Noti-Buddy/master/setup.ps1 | iex
#
# Downloads the release zip (claude-buddy.exe, the bundled characters and install.ps1) to a temporary folder, then runs
# install.ps1 from it. Running it again updates to the latest release; your settings and characters are kept.
& {
    $ErrorActionPreference = "Stop"
    $ProgressPreference = "SilentlyContinue" # Windows PowerShell 5 downloads far slower with a progress bar
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = "AnhHong2316/Noti-Buddy"
    Write-Host "Looking up the latest Noti-Buddy release..."
    $release = Invoke-RestMethod "https://api.github.com/repos/$repo/releases/latest" -Headers @{ "User-Agent" = "noti-buddy-setup" }
    $asset = $release.assets | Where-Object { $_.name -like "*.zip" } | Select-Object -First 1
    if (-not $asset) { throw "The latest release ($($release.tag_name)) has no zip to install." }

    # %TEMP% is often an 8.3 short path (C:\Users\NHIINH~1\...), which some PowerShell commands fail to resolve,
    # notably for user names with accents. %LOCALAPPDATA%\Temp is the same folder under its full name. A fresh
    # folder per run means nothing has to be removed first.
    $tempRoot = Join-Path $env:LOCALAPPDATA "Temp"
    if (-not (Test-Path -LiteralPath $tempRoot)) { $tempRoot = $env:LOCALAPPDATA }
    $work = Join-Path $tempRoot ("noti-buddy-setup-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
    [void][IO.Directory]::CreateDirectory($work)
    $zip = Join-Path $work $asset.name
    Write-Host "Downloading $($asset.name) ($([math]::Round($asset.size / 1MB, 1)) MB)..."
    Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing
    Expand-Archive $zip -DestinationPath $work -Force

    $installer = Get-ChildItem $work -Recurse -Filter install.ps1 | Select-Object -First 1
    if (-not $installer) { throw "install.ps1 is missing from $($asset.name)." }
    & powershell -NoProfile -ExecutionPolicy Bypass -File $installer.FullName
    if ($LASTEXITCODE -ne 0) { throw "install.ps1 failed (exit $LASTEXITCODE)." }
    try { [IO.Directory]::Delete($work, $true) } catch { } # leftovers in Temp are harmless
    Write-Host "Noti-Buddy $($release.tag_name) is installed and running."
}
