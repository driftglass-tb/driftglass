$ErrorActionPreference = 'Stop'
$installDir = $PSScriptRoot
$exePath = Join-Path $installDir 'driftglass.exe'

# Restore the Windows taskbar before stopping the installed app and its watchdog.
if (Test-Path -LiteralPath $exePath) {
    try { Start-Process -FilePath $exePath -ArgumentList '--restore' -Wait } catch { }
}

$processes = Get-CimInstance Win32_Process -Filter "Name = 'driftglass.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.ExecutablePath -and $_.ExecutablePath.Equals($exePath, [System.StringComparison]::OrdinalIgnoreCase) }
foreach ($process in $processes) {
    Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
}

$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startup = (Get-ItemProperty -LiteralPath $runKey -Name Driftglass -ErrorAction SilentlyContinue).Driftglass
if ($startup -and $startup.Trim('"').Equals($exePath, [System.StringComparison]::OrdinalIgnoreCase)) {
    Remove-ItemProperty -LiteralPath $runKey -Name Driftglass -ErrorAction SilentlyContinue
}

$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Driftglass'
Remove-Item -LiteralPath $startMenu -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftglass' -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $installDir -Recurse -Force
