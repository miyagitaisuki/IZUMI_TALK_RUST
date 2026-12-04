$ErrorActionPreference = "Stop"
$Host.UI.RawUI.WindowTitle = "Izumi Talk Launcher"
$repoDir = "D:\AI\Izumi-talk"
$exePath = Join-Path $repoDir "src-tauri\target\release\izumi-talk-app.exe"

if (-not (Test-Path $exePath)) {
    Write-Host "[ERROR] Chua tim thay $exePath" -ForegroundColor Red
    Read-Host "Nhan Enter de dong"
    exit 1
}

Push-Location $repoDir
try {
    $listening = Get-NetTCPConnection -LocalPort 8080 -State Listen -ErrorAction SilentlyContinue
    if (-not $listening) {
        Write-Host "[Izumi Talk] Dang bat cum AI cuc bo (Bonsai + Whisper + AivisSpeech)..." -ForegroundColor Cyan
        & ".\scripts\start-izumi-talk-stack.ps1" -Mode Local
        if ($LASTEXITCODE -ne 0) {
            Read-Host "Khong the bat cum AI. Nhan Enter de dong"
            exit 1
        }
        Write-Host "[Izumi Talk] Dang cho Bonsai 2.5 nap model len VRAM..." -ForegroundColor Yellow
        for ($i = 0; $i -lt 45; $i++) {
            try {
                $res = Invoke-WebRequest -Uri "http://127.0.0.1:8080/health" -TimeoutSec 2 -UseBasicParsing -ErrorAction Stop
                if ($res.StatusCode -eq 200) { break }
            } catch {}
            Start-Sleep -Seconds 1
        }
    }

    Write-Host "[Izumi Talk] Dang mo ung dung..." -ForegroundColor Green
    $proc = Start-Process -FilePath $exePath -WorkingDirectory $repoDir -PassThru
    $proc.WaitForExit()
} finally {
    Write-Host "[Izumi Talk] Dang tat cum AI de tra lai 16 GB VRAM..." -ForegroundColor Yellow
    & ".\scripts\stop-izumi-talk-stack.ps1" -IncludeAivis
    Pop-Location
}
