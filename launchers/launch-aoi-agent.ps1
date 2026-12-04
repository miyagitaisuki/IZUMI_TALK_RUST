$ErrorActionPreference = "Stop"
$Host.UI.RawUI.WindowTitle = "Aoi - Hermes Agent (Bonsai 2.5)"

$llamaExe = "D:\AI\izumi-talk\bin\llama\llama-server.exe"
$modelPath = "D:\AI\izumi-talk\models\Ternary-Bonsai-2.5-27B-PTQ1_0-mtp.gguf"
$hermesExe = "D:\AI\hermes-agent\.venv\Scripts\hermes.exe"
$startedLlama = $null

try {
    $listening = Get-NetTCPConnection -LocalPort 8080 -State Listen -ErrorAction SilentlyContinue
    if (-not $listening) {
        Write-Host "[Aoi] Dang khoi dong Bonsai 2.5 (64K context) tai http://127.0.0.1:8080/v1..." -ForegroundColor Cyan
        $llamaArgs = @(
            "-m", $modelPath,
            "--alias", "bonsai-2.5-27b",
            "--jinja", "-ngl", "99", "-fa", "on", "-np", "1",
            "-c", "65536", "-ctk", "q8_0", "-ctv", "q8_0",
            "--spec-type", "draft-mtp",
            "--host", "127.0.0.1", "--port", "8080"
        )
        $startedLlama = Start-Process -FilePath $llamaExe -ArgumentList $llamaArgs -WindowStyle Minimized -PassThru
        for ($i = 0; $i -lt 45; $i++) {
            try {
                $res = Invoke-WebRequest -Uri "http://127.0.0.1:8080/health" -TimeoutSec 2 -UseBasicParsing -ErrorAction Stop
                if ($res.StatusCode -eq 200) { break }
            } catch {}
            Start-Sleep -Seconds 1
        }
    }

    Write-Host "[Aoi] San sang! Dang mo giao dien chat Aoi (Hermes TUI)..." -ForegroundColor Green
    & $hermesExe --tui
} finally {
    if ($null -ne $startedLlama -and -not $startedLlama.HasExited) {
        Write-Host "[Aoi] Dang tat Bonsai 2.5 de tra lai VRAM..." -ForegroundColor Yellow
        Stop-Process -Id $startedLlama.Id -Force -ErrorAction SilentlyContinue
    }
}
