$ErrorActionPreference = "Stop"

function Install-VideoDubber {
    param(
        [string]$Version = $(if ($env:VIDEO_DUBBER_VERSION) { $env:VIDEO_DUBBER_VERSION } else { "latest" }),
        [string]$InstallDir = $(if ($env:VIDEO_DUBBER_INSTALL_DIR) { $env:VIDEO_DUBBER_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "VideoDubber" })
    )

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

    $repo = "HaoNgo232/video-dubber"
    $apiUrl = if ($Version -eq "latest") {
        "https://api.github.com/repos/$repo/releases/latest"
    } else {
        "https://api.github.com/repos/$repo/releases/tags/$Version"
    }

    Write-Host "Fetching release metadata ($Version)..." -ForegroundColor Cyan
    $headers = @{ "User-Agent" = "video-dubber-installer" }
    $release = Invoke-RestMethod -Uri $apiUrl -Headers $headers

    $asset = $release.assets | Where-Object { $_.name -eq "video-dubber-windows-x64.zip" } | Select-Object -First 1
    if (-not $asset) {
        throw "Asset 'video-dubber-windows-x64.zip' not found in release $($release.tag_name)."
    }

    $tempZip = Join-Path ([System.IO.Path]::GetTempPath()) ("video-dubber-" + [System.Guid]::NewGuid().ToString("N") + ".zip")
    try {
        Write-Host "Downloading $($asset.name) ($($release.tag_name))..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $tempZip -UseBasicParsing

        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Expand-Archive -Path $tempZip -DestinationPath $InstallDir -Force
    } finally {
        if (Test-Path $tempZip) {
            Remove-Item -Force $tempZip -ErrorAction SilentlyContinue
        }
    }

    $exePath = Join-Path $InstallDir "video-dubber.exe"
    if (-not (Test-Path $exePath)) {
        throw "Installation failed: '$exePath' was not found after extraction."
    }

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $entries = @()
    if ($userPath) {
        $entries = $userPath -split ";" | Where-Object { $_ -and $_.Trim() -ne "" }
    }
    $alreadyInPath = $entries | Where-Object { $_.TrimEnd("\") -ieq $InstallDir.TrimEnd("\") }
    if (-not $alreadyInPath) {
        $newPath = (@($entries) + $InstallDir) -join ";"
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        $env:Path = "$env:Path;$InstallDir"
        Write-Host "Added '$InstallDir' to User PATH." -ForegroundColor Green
    }

    $startMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
    if (Test-Path $startMenuDir) {
        $shortcutPath = Join-Path $startMenuDir "Video Dubber.lnk"
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($shortcutPath)
        $shortcut.TargetPath = $exePath
        $shortcut.WorkingDirectory = $InstallDir
        $shortcut.Description = "Video Dubber"
        $shortcut.Save()
    }

    Write-Host "Installed Video Dubber ($($release.tag_name)) to '$InstallDir'." -ForegroundColor Green
    Write-Host "Run 'video-dubber --help' in a new terminal, or launch Video Dubber from the Start Menu." -ForegroundColor Cyan
}

Install-VideoDubber
