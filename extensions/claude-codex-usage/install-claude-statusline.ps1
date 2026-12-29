$ErrorActionPreference = 'Stop'
$settingsPath = Join-Path $env:USERPROFILE '.claude\settings.json'
$scriptPath = Join-Path $PSScriptRoot 'claude-statusline.mjs'
$node = Get-Command node -ErrorAction SilentlyContinue
if (-not $node) { throw 'Node.js is required. Install Node.js 18 or newer, then run this script again.' }

$settings = [pscustomobject]@{}
if (Test-Path -LiteralPath $settingsPath) {
    $settings = Get-Content -LiteralPath $settingsPath -Raw | ConvertFrom-Json
}
if ($settings.statusLine) {
    throw "Claude Code already has a statusLine setting. Keep it and merge the usage collector manually; this script will not replace it."
}

$command = '"' + $node.Source + '" "' + $scriptPath + '"'
$settings | Add-Member -NotePropertyName statusLine -NotePropertyValue ([pscustomobject]@{ type = 'command'; command = $command }) -Force
$directory = Split-Path -Parent $settingsPath
New-Item -ItemType Directory -Path $directory -Force | Out-Null
if (Test-Path -LiteralPath $settingsPath) {
    $backupPath = "$settingsPath.usage-widget.bak"
    Copy-Item -LiteralPath $settingsPath -Destination $backupPath -Force
}
[System.IO.File]::WriteAllText($settingsPath, ($settings | ConvertTo-Json -Depth 100), [System.Text.UTF8Encoding]::new($false))
Write-Output 'Claude Code status-line collector installed. Restart Claude Code and run a prompt to refresh usage data.'
