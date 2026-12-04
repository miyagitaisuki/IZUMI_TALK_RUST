<#
.SYNOPSIS
Khởi động on-demand stack cho Aoi (Bonsai 2.5 27B @ 128K hoặc 256K context trên RTX 5060 Ti 16 GB).
Tách biệt hoàn toàn với profile 8K low-latency của Izumi Talk.
#>
[CmdletBinding()]
param(
    [ValidateSet("1A", "1B")]
    [string]$Profile = "1A",

    [int]$Port = 8081,
    [string]$BindHost = "127.0.0.1",
    [string]$LlamaExe = "D:\AI\izumi-talk\bin\llama\llama-server.exe",
    [string]$ModelPath = "D:\AI\izumi-talk\models\Ternary-Bonsai-2.5-27B-PTQ1_0-mtp.gguf",
    [int]$Ubatch = 0
)

$ErrorActionPreference = "Stop"

# 1. Mutual Exclusion Guard: chỉ chặn blender.exe thật, ComfyUI hoặc 4_build.py
$conflicts = Get-CimInstance Win32_Process | Where-Object {
    $_.Name -ieq 'blender.exe' -or $_.CommandLine -match 'comfyui|4_build\.py|izumi\.exe\s+build'
}
if ($conflicts) {
    Write-Host "[BLOCKED] PHAT HIEN XUNG DOT GPU! Hay tat cac tien trinh sau truoc khi bat Aoi:" -ForegroundColor Red
    $conflicts | Select-Object ProcessId, Name, CommandLine | Format-Table -AutoSize | Out-Host
    exit 1
}

if (-not (Test-Path $LlamaExe)) { Write-Host "[ERROR] Khong tim thay $LlamaExe" -ForegroundColor Red; exit 1 }
if (-not (Test-Path $ModelPath)) { Write-Host "[ERROR] Khong tim thay $ModelPath" -ForegroundColor Red; exit 1 }

if ($Profile -eq "1A") {
    $Alias = "aoi-bonsai-128k"
    $CtxSize = 131072
    $KvType = "q4_0"
    $EffectiveUb = if ($Ubatch -gt 0) { $Ubatch } else { 128 }
} else {
    $Alias = "aoi-bonsai-256k"
    $CtxSize = 262144
    $KvType = "q4_0"
    $EffectiveUb = if ($Ubatch -gt 0) { $Ubatch } else { 128 }
}

$gpuLine = (& nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits 2>$null | Select-Object -First 1)
Write-Host "[Aoi Preflight] Profile=$Profile ($Alias) | Ctx=$CtxSize | KV=$KvType | ub=$EffectiveUb | Bind=http://${BindHost}:$Port | GPU VRAM (used,total MiB)=$gpuLine" -ForegroundColor Cyan

$llamaArgs = @(
    "-m", $ModelPath,
    "--alias", $Alias,
    "--host", $BindHost, "--port", "$Port",
    "-ngl", "99", "-np", "1", "-fa", "on",
    "-c", "$CtxSize",
    "-ctk", $KvType, "-ctv", $KvType,
    "-b", "512", "-ub", "$EffectiveUb",
    "--spec-type", "draft-mtp", "--spec-draft-n-max", "2", "--spec-draft-p-min", "0.5",
    "-ctkd", $KvType, "-ctvd", $KvType,
    "--jinja",
    "--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0",
    "--presence-penalty", "0.0", "--repeat-penalty", "1.0"
)

Start-Process -FilePath $LlamaExe -ArgumentList $llamaArgs -WindowStyle Minimized
Write-Host "[OK] Dang khoi dong Aoi ($Alias) tai http://${BindHost}:${Port}/v1" -ForegroundColor Green
