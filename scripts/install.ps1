$ErrorActionPreference = "Stop"

function Add-ToUserPath {
    param([Parameter(Mandatory = $true)][string]$Dir)

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $entries = @()
    if ($userPath) {
        $entries = $userPath -split ";" | Where-Object { $_ -and $_.Trim() -ne "" }
    }
    $alreadyInPath = $entries | Where-Object { $_.TrimEnd("\") -ieq $Dir.TrimEnd("\") }
    if (-not $alreadyInPath) {
        $newPath = (@($entries) + $Dir) -join ";"
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Host "Added '$Dir' to User PATH." -ForegroundColor Green
    }
    if (-not (($env:Path -split ";") | Where-Object { $_.TrimEnd("\") -ieq $Dir.TrimEnd("\") })) {
        $env:Path = "$env:Path;$Dir"
    }
}

function Install-FfmpegIfMissing {
    param([Parameter(Mandatory = $true)][string]$InstallDir)

    $hasFfmpeg = (Get-Command ffmpeg -ErrorAction SilentlyContinue) -or (Test-Path (Join-Path $InstallDir "ffmpeg.exe"))
    $hasFfprobe = (Get-Command ffprobe -ErrorAction SilentlyContinue) -or (Test-Path (Join-Path $InstallDir "ffprobe.exe"))
    if ($hasFfmpeg -and $hasFfprobe) {
        Write-Host "FFmpeg and FFprobe already available." -ForegroundColor DarkGray
        return
    }

    $ffmpegUrl = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip"
    $tempZip = Join-Path ([System.IO.Path]::GetTempPath()) ("ffmpeg-" + [System.Guid]::NewGuid().ToString("N") + ".zip")
    $tempExtract = Join-Path ([System.IO.Path]::GetTempPath()) ("ffmpeg-" + [System.Guid]::NewGuid().ToString("N"))

    try {
        Write-Host "Downloading FFmpeg & FFprobe..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri $ffmpegUrl -OutFile $tempZip -UseBasicParsing
        Expand-Archive -Path $tempZip -DestinationPath $tempExtract -Force

        $ffmpegExe = Get-ChildItem -Path $tempExtract -Filter "ffmpeg.exe" -Recurse | Select-Object -First 1
        $ffprobeExe = Get-ChildItem -Path $tempExtract -Filter "ffprobe.exe" -Recurse | Select-Object -First 1
        if (-not $ffmpegExe -or -not $ffprobeExe) {
            throw "Could not find ffmpeg.exe and ffprobe.exe inside downloaded archive."
        }

        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Copy-Item -Path $ffmpegExe.FullName -Destination (Join-Path $InstallDir "ffmpeg.exe") -Force
        Copy-Item -Path $ffprobeExe.FullName -Destination (Join-Path $InstallDir "ffprobe.exe") -Force
        Write-Host "Installed ffmpeg.exe and ffprobe.exe to '$InstallDir'." -ForegroundColor Green
    } finally {
        Remove-Item -Force $tempZip -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $tempExtract -ErrorAction SilentlyContinue
    }
}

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
        Remove-Item -Force $tempZip -ErrorAction SilentlyContinue
    }

    $exePath = Join-Path $InstallDir "video-dubber.exe"
    if (-not (Test-Path $exePath)) {
        throw "Installation failed: '$exePath' was not found after extraction."
    }

    Install-FfmpegIfMissing -InstallDir $InstallDir
    Add-ToUserPath -Dir $InstallDir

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

if ($env:VIDEO_DUBBER_INSTALL_SKIP_RUN -ne "1") {
    Install-VideoDubber
}
