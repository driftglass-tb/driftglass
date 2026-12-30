$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms

$appName = 'Driftglass'
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Driftglass'
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Driftglass'
$exePath = Join-Path $installDir 'driftglass.exe'
$appVersion = (Get-Content -LiteralPath (Join-Path $PSScriptRoot 'app-version.txt') -Raw).Trim()

try {
    if (Test-Path -LiteralPath $exePath) {
        # The running executable cannot be overwritten. Restore the Windows taskbar,
        # then close this installed copy and its helper processes before replacing it.
        try { Start-Process -FilePath $exePath -ArgumentList '--restore' -Wait } catch { }
        $running = Get-CimInstance Win32_Process -Filter "Name = 'driftglass.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.ExecutablePath -and $_.ExecutablePath.Equals($exePath, [System.StringComparison]::OrdinalIgnoreCase) }
        foreach ($process in $running) {
            Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
        }
    }

    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'driftglass.exe') -Destination $exePath -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'uninstall-driftglass.ps1') -Destination (Join-Path $installDir 'uninstall-driftglass.ps1') -Force

    New-Item -ItemType Directory -Path $startMenu -Force | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut((Join-Path $startMenu 'Driftglass.lnk'))
    $shortcut.TargetPath = $exePath
    $shortcut.WorkingDirectory = $installDir
    $shortcut.Description = 'Driftglass desktop for Windows'
    $shortcut.Save()

    $shortcut = $shell.CreateShortcut((Join-Path $startMenu 'Get updates.lnk'))
    $shortcut.TargetPath = 'https://github.com/driftglass-tb/driftglass/releases/latest'
    $shortcut.Description = 'Open the latest Driftglass release and installer'
    $shortcut.Save()

    $shortcut = $shell.CreateShortcut((Join-Path $startMenu 'Restore Windows Taskbar.lnk'))
    $shortcut.TargetPath = $exePath
    $shortcut.Arguments = '--restore'
    $shortcut.WorkingDirectory = $installDir
    $shortcut.Description = 'Bring the Windows taskbar back'
    $shortcut.Save()

    $uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftglass'
    New-Item -Path $uninstallKey -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name DisplayName -Value $appName -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name DisplayVersion -Value $appVersion -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name DisplayIcon -Value $exePath -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name Publisher -Value 'Driftglass' -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name InstallLocation -Value $installDir -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name NoModify -Value 1 -PropertyType DWord -Force | Out-Null
    New-ItemProperty -Path $uninstallKey -Name NoRepair -Value 1 -PropertyType DWord -Force | Out-Null

    $powerShell = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $uninstallCommand = "`"$powerShell`" -NoProfile -ExecutionPolicy Bypass -File `"$installDir\uninstall-driftglass.ps1`""
    New-ItemProperty -Path $uninstallKey -Name UninstallString -Value $uninstallCommand -PropertyType String -Force | Out-Null

    [System.Windows.Forms.MessageBox]::Show(
        'Installation complete. Start Driftglass from the Start Menu. You can also keep using the standalone driftglass.exe.',
        'Driftglass setup',
        [System.Windows.Forms.MessageBoxButtons]::OK,
        [System.Windows.Forms.MessageBoxIcon]::Information
    ) | Out-Null
} catch {
    [System.Windows.Forms.MessageBox]::Show($_.Exception.Message, 'Driftglass setup failed', 'OK', 'Error') | Out-Null
    exit 1
}
