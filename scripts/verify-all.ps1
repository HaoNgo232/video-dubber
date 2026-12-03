param(
    [switch]$IncludeSmoke
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$Results = [System.Collections.Generic.List[PSCustomObject]]::new()

function Add-Result {
    param([string]$Tier, [string]$Name, [bool]$Passed, [string]$Detail)
    $Results.Add([PSCustomObject]@{
        Tier   = $Tier
        Name   = $Name
        Status = if ($Passed) { "PASS" } else { "FAIL" }
        Detail = $Detail
    })
}

Write-Host "=== Video Dubber Verification Harness ===" -ForegroundColor Cyan

# Tier 1: Rust Clippy & Tests
Push-Location $RepoRoot
try {
    Write-Host "`n[Tier 1] Running cargo clippy & cargo test..." -ForegroundColor Yellow
    & cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed with exit code $LASTEXITCODE" }
    Add-Result "Tier 1" "cargo clippy" $true "0 warnings"

    & cargo test
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed with exit code $LASTEXITCODE" }
    Add-Result "Tier 1" "cargo test" $true "All Rust unit + lifecycle tests passed"
} catch {
    Add-Result "Tier 1" "Rust checks" $false $_.Exception.Message
    Pop-Location
    $Results | Format-Table -AutoSize
    exit 1
}
Pop-Location

# Tier 2: Extension Unit Tests, Build & Playwright Fixture E2E
$ExtDir = Join-Path $RepoRoot "extension"
Push-Location $ExtDir
try {
    Write-Host "`n[Tier 2] Running extension vitest, build:chrome, and Playwright fixture E2E..." -ForegroundColor Yellow
    & npm test
    if ($LASTEXITCODE -ne 0) { throw "npm test failed with exit code $LASTEXITCODE" }
    Add-Result "Tier 2" "extension vitest" $true "Unit tests passed"

    & npm run build:chrome
    if ($LASTEXITCODE -ne 0) { throw "npm run build:chrome failed with exit code $LASTEXITCODE" }
    Add-Result "Tier 2" "extension build:chrome" $true "dist/chrome built"

    & npm run test:e2e
    if ($LASTEXITCODE -ne 0) { throw "Playwright fixture E2E failed with exit code $LASTEXITCODE" }
    Add-Result "Tier 2" "Playwright fixture E2E" $true "Overlay, ducking, OPFS cache, transcribe-url passed"

    if ($IncludeSmoke) {
        Write-Host "`n[Tier 2+] Running real YouTube smoke test..." -ForegroundColor Yellow
        & npm run test:smoke
        if ($LASTEXITCODE -ne 0) { throw "YouTube smoke test failed with exit code $LASTEXITCODE" }
        Add-Result "Tier 2+" "YouTube smoke test" $true "Live captionTracks + screenshots captured"
    }
} catch {
    Add-Result "Tier 2" "Extension checks" $false $_.Exception.Message
    Pop-Location
    $Results | Format-Table -AutoSize
    exit 1
}
Pop-Location

# Tier 3: Real Binary --serve Lifecycle Check
Write-Host "`n[Tier 3] Running real binary --serve lifecycle check..." -ForegroundColor Yellow
$ExePath = Join-Path $RepoRoot "target\debug\video-dubber.exe"
if (-not (Test-Path $ExePath)) {
    Push-Location $RepoRoot
    & cargo build --bin video-dubber
    Pop-Location
}

$Listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
$Listener.Start()
$TestPort = $Listener.LocalEndpoint.Port
$Listener.Stop()

$Proc = Start-Process -FilePath $ExePath -ArgumentList @("--cli", "--serve", "--port", "$TestPort") -PassThru -WindowStyle Hidden
try {
    $HealthUrl = "http://127.0.0.1:$TestPort/health"
    $Health = $null
    $Deadline = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $Deadline) {
        if ($Proc.HasExited) {
            throw "video-dubber.exe exited prematurely with code $($Proc.ExitCode)"
        }
        try {
            $Health = Invoke-RestMethod -Uri $HealthUrl -Method Get -TimeoutSec 2
            if ($Health.status -eq "ok") { break }
        } catch {
            Start-Sleep -Milliseconds 150
        }
    }
    if (-not $Health -or $Health.status -ne "ok") {
        throw "GET $HealthUrl did not return status=ok within 10s"
    }
    Add-Result "Tier 3" "Binary --serve /health" $true "Port $TestPort responded ok (v$($Health.version))"

    $DubBatchUrl = "http://127.0.0.1:$TestPort/api/dub-batch"
    $DubBatchBody = '{"video_id":"verify-all","target_lang":"vi","synthesize":false,"cues":[]}'
    try {
        Invoke-RestMethod -Uri $DubBatchUrl -Method Post -ContentType "application/json" -Body $DubBatchBody -TimeoutSec 5 | Out-Null
        throw "Expected 400 Bad Request for empty cues"
    } catch {
        $Resp = $_.Exception.Response
        if (-not $Resp -or [int]$Resp.StatusCode -ne 400) {
            throw "POST $DubBatchUrl returned unexpected error: $($_.Exception.Message)"
        }
    }
    Add-Result "Tier 3" "Binary --serve /api/dub-batch" $true "Validated JSON error handling (400 on empty cues)"
} finally {
    if ($Proc -and -not $Proc.HasExited) {
        Stop-Process -Id $Proc.Id -Force
        $Proc.WaitForExit(3000) | Out-Null
    }
}

Write-Host "`n=== Verification Summary ===" -ForegroundColor Cyan
$Results | Format-Table -AutoSize

$ArtifactsDir = Join-Path $ExtDir "e2e\artifacts"
Write-Host "Artifacts directory: $ArtifactsDir" -ForegroundColor Gray
if (Test-Path $ArtifactsDir) {
    Get-ChildItem $ArtifactsDir | ForEach-Object {
        Write-Host " - $($_.FullName)" -ForegroundColor Gray
    }
}
