$ErrorActionPreference = 'Stop'
$settingsPath = Join-Path $env:USERPROFILE '.claude\settings.json'
if (-not (Test-Path -LiteralPath $settingsPath)) { return }
$settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
$scriptPath = Join-Path $PSScriptRoot 'claude-statusline.mjs'
if (-not $settings.statusLine -or $settings.statusLine.command -notlike "*$scriptPath*") {
    throw 'The active statusLine is not this widget collector; leaving Claude settings unchanged.'
}
$backupPath = "$settingsPath.usage-widget.bak"
if (Test-Path -LiteralPath $backupPath) {
    Copy-Item -LiteralPath $backupPath -Destination $settingsPath -Force
} else {
    $settings.PSObject.Properties.Remove('statusLine')
    [System.IO.File]::WriteAllText($settingsPath, ($settings | ConvertTo-Json -Depth 100), [System.Text.UTF8Encoding]::new($false))
}
Write-Output 'Claude Code status-line collector removed.'
