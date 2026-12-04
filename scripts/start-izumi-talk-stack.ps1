<#
.SYNOPSIS
Khởi động on-demand cụm GPU AI cho Izumi Talk (Bonsai 2.5 8K + Whisper CUDA + AivisSpeech :10101).
Hỗ trợ 2 chế độ: Local (127.0.0.1) và Tailscale (chỉ bind IP 100.64.0.0/10, CẤM 0.0.0.0).
#>
[CmdletBinding()]
param(
    [ValidateSet("Local", "Tailscale")]
    [string]$Mode = "Local",

    [string]$TailscaleIp = "",
    [string]$LlamaExe = "D:\AI\izumi-talk\bin\llama\llama-server.exe",
    [string]$ModelPath = "D:\AI\izumi-talk\models\Ternary-Bonsai-2.5-27B-PTQ1_0-mtp.gguf",
    [string]$WhisperExe = "D:\AI\izumi-talk\bin\whisper-server.exe",
    [string]$WhisperModel = "D:\AI\izumi-talk\models\ggml-kotoba-whisper-v2.0-q5_0.bin",
    [string]$AivisExe = "",
    [string]$ApiKey = ""
)

$ErrorActionPreference = "Stop"

# 1. Mutual Exclusion Guard: in rõ bảng tiến trình xung đột trước khi dừng script
$conflicts = Get-CimInstance Win32_Process | Where-Object {
    $_.Name -match '^blender(\.exe)?$' -or $_.CommandLine -match 'comfyui|4_build\.py|izumi\.exe\s+build'
}
if ($conflicts) {
    Write-Host "[BLOCKED] PHAT HIEN XUNG DOT GPU! Hay tat cac tien trinh sau truoc khi bat Izumi Talk:" -ForegroundColor Red
    $conflicts | Select-Object ProcessId, Name, CommandLine | Format-Table -AutoSize | Out-Host
    exit 1
}

# 2. Xác định và khóa chặt BindHost (không bao giờ dùng 0.0.0.0, chống null khi thiếu tailscale)
if ($Mode -eq "Local") {
    $BindHost = "127.0.0.1"
} else {
    if ([string]::IsNullOrWhiteSpace($TailscaleIp)) {
        $rawTs = & tailscale ip -4 2>$null | Select-Object -First 1
        $TailscaleIp = if ($null -ne $rawTs) { "$rawTs".Trim() } else { "" }
    }
    if ($TailscaleIp -notmatch '^100\.(6[4-9]|[7-9]\d|1[0-1]\d|12[0-7])\.\d{1,3}\.\d{1,3}$') {
        Write-Host "[ERROR] IP Tailscale khong hop le ('$TailscaleIp'). Kiem tra Tailscale dang chay va thuoc dai 100.64.0.0/10." -ForegroundColor Red
        exit 1
    }
    $BindHost = $TailscaleIp
}

# 3. Kiểm tra nhanh VRAM (RTX 5060 Ti 16GB)
$gpuLine = (& nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits 2>$null | Select-Object -First 1)
Write-Host "[Preflight] BindHost=$BindHost | GPU VRAM (used,total MiB)=$gpuLine" -ForegroundColor Cyan

# 4. Khởi động llama-server (Bonsai 2.5 27B - chế độ 8K realtime)
if (-not (Test-Path $LlamaExe)) { Write-Host "[ERROR] Khong tim thay $LlamaExe" -ForegroundColor Red; exit 1 }
if (-not (Test-Path $ModelPath)) { Write-Host "[ERROR] Khong tim thay $ModelPath" -ForegroundColor Red; exit 1 }

$llamaArgs = @(
    "-m", $ModelPath,
    "--alias", "bonsai-2.5-27b",
    "--jinja", "-ngl", "99", "-fa", "on", "-np", "1",
    "-c", "8192", "-ctk", "q8_0", "-ctv", "q8_0",
    "--spec-type", "draft-mtp",
    "--reasoning", "off",
    "--host", $BindHost, "--port", "8080"
)
if (-not [string]::IsNullOrWhiteSpace($ApiKey)) {
    $llamaArgs += @("--api-key", $ApiKey)
}
Start-Process -FilePath $LlamaExe -ArgumentList $llamaArgs -WindowStyle Minimized
Write-Host "[OK] Dang khoi dong llama-server tai http://${BindHost}:8080/v1 (ctx 8K)" -ForegroundColor Green

# 5. Khởi động Whisper CUDA server
if ((Test-Path $WhisperExe) -and (Test-Path $WhisperModel)) {
    $whisperArgs = @("-m", $WhisperModel, "--host", $BindHost, "--port", "8090", "-l", "auto")
    Start-Process -FilePath $WhisperExe -ArgumentList $whisperArgs -WindowStyle Minimized
    Write-Host "[OK] Dang khoi dong whisper-server tai http://${BindHost}:8090" -ForegroundColor Green
} else {
    Write-Warning "Bo qua whisper-server (chua tim thay binary/model tai $WhisperExe)."
}

# 6. Khởi động AivisSpeech Engine (:10101 --load_all_models)
if ([string]::IsNullOrWhiteSpace($AivisExe)) {
    $aivisCandidates = @(
        "$env:APPDATA\textts-gui\aivis\Windows-x64\run.exe",
        "$env:LOCALAPPDATA\Programs\AivisSpeech\AivisSpeech-Engine\run.exe"
    )
    $AivisExe = ($aivisCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1)
}
if (-not [string]::IsNullOrWhiteSpace($AivisExe) -and (Test-Path $AivisExe)) {
    $aivisArgs = @("--host", $BindHost, "--port", "10101", "--load_all_models")
    Start-Process -FilePath $AivisExe -ArgumentList $aivisArgs -WindowStyle Minimized
    Write-Host "[OK] Dang khoi dong AivisSpeech tai http://${BindHost}:10101 ($AivisExe)" -ForegroundColor Green
} else {
    Write-Warning "Khong tim thay AivisSpeech Engine. Hay mo AivisSpeech thu cong."
}

Write-Host "`nSan sang! Khi day tren lop, chon Profile=$Mode ($BindHost) trong Izumi Talk." -ForegroundColor Yellow
