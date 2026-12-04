<#
.SYNOPSIS
Dừng sạch cụm GPU AI của Izumi Talk để trả trọn 16 GB VRAM trước khi chạy ComfyUI / Blender / 4_build.py.
Chỉ dừng chính xác tiến trình AivisSpeech (lọc theo ExecutablePath), không kill nhầm run.exe khác.
#>
[CmdletBinding()]
param(
    [switch]$IncludeAivis
)

$ErrorActionPreference = "SilentlyContinue"

foreach ($procName in @("llama-server", "whisper-server")) {
    $procs = Get-Process -Name $procName -ErrorAction SilentlyContinue
    if ($procs) {
        $procs | Stop-Process -Force
        Write-Host "[STOPPED] $procName ($($procs.Count) tien trinh)" -ForegroundColor Yellow
    } else {
        Write-Host "[IDLE] $procName khong dang chay" -ForegroundColor DarkGray
    }
}

if ($IncludeAivis) {
    $aivisProcs = Get-CimInstance Win32_Process -Filter "Name = 'run.exe'" | Where-Object {
        $_.ExecutablePath -match 'AivisSpeech'
    }
    if ($aivisProcs) {
        foreach ($p in $aivisProcs) {
            Stop-Process -Id $p.ProcessId -Force
            Write-Host "[STOPPED] AivisSpeech Engine (PID $($p.ProcessId))" -ForegroundColor Yellow
        }
    } else {
        Write-Host "[IDLE] AivisSpeech Engine khong dang chay" -ForegroundColor DarkGray
    }
}

Start-Sleep -Seconds 1
$gpuLine = (& nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits 2>$null | Select-Object -First 1)
Write-Host "[VRAM sau khi don] used,total (MiB) = $gpuLine" -ForegroundColor Green
