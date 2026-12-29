$ErrorActionPreference = 'Stop'

$node = Get-Command node -ErrorAction SilentlyContinue
if (-not $node) {
    Write-Output 'Install Node.js 18 or newer, then run “usage” again from the Start menu.'
    exit 1
}

$folder = Join-Path $env:APPDATA 'Driftglass'
$statePath = Join-Path $folder 'widgets.json'
$widgetPath = Join-Path $PSScriptRoot 'widget.html'
$serverPath = Join-Path $PSScriptRoot 'server.mjs'
$widgetId = 'claude-codex-usage'

$state = if (Test-Path -LiteralPath $statePath) {
    Get-Content -LiteralPath $statePath -Raw | ConvertFrom-Json
} else {
    $null
}

if (-not $state) {
    $state = [pscustomobject]@{
        version = 1
        widgets = @(
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'weather'; size = 'wide'; data = @{} },
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'calendar'; size = 'large'; data = @{} },
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'todo'; size = 'small'; data = @{} },
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'timer'; size = 'small'; data = @{} },
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'system'; size = 'wide'; data = @{} },
            [pscustomobject]@{ id = [guid]::NewGuid().ToString(); type = 'notes'; size = 'wide'; data = @{} }
        )
        custom = @()
    }
}
if ($null -eq $state.widgets) { $state | Add-Member -NotePropertyName widgets -NotePropertyValue @() -Force }
if ($null -eq $state.custom) { $state | Add-Member -NotePropertyName custom -NotePropertyValue @() -Force }

$existing = @($state.custom | Where-Object { $_.id -eq $widgetId }) | Select-Object -First 1
$html = Get-Content -LiteralPath $widgetPath -Raw
if ($existing) {
    $existing.name = 'Claude & Codex usage'
    $existing.size = 'wide'
    $existing.kind = 'code'
    $existing.html = $html
} else {
    $state.custom = @($state.custom) + @([pscustomobject]@{
        id = $widgetId
        name = 'Claude & Codex usage'
        size = 'wide'
        kind = 'code'
        html = $html
    })
}

if (-not (@($state.widgets | Where-Object { $_.type -eq "custom:$widgetId" }).Count)) {
    $state.widgets = @($state.widgets) + @([pscustomobject]@{
        id = [guid]::NewGuid().ToString()
        type = "custom:$widgetId"
        size = 'wide'
        data = @{}
    })
}

New-Item -ItemType Directory -Path $folder -Force | Out-Null
$temporary = "$statePath.new.json"
[System.IO.File]::WriteAllText($temporary, ($state | ConvertTo-Json -Depth 100), [System.Text.UTF8Encoding]::new($false))
Move-Item -LiteralPath $temporary -Destination $statePath -Force

$client = [System.Net.Sockets.TcpClient]::new()
try { $client.Connect('127.0.0.1', 48733) } catch {
    Start-Process -FilePath $node.Source -ArgumentList @('"' + $serverPath + '"') -WindowStyle Hidden
} finally { $client.Dispose() }

$app = Get-Process -Name driftglass -ErrorAction SilentlyContinue | Select-Object -First 1
if ($app -and $app.Path) {
    Start-Process -FilePath $app.Path -ArgumentList @('--panel', 'widgets')
} else {
    Write-Output 'The widget is installed. Open Driftglass to see it. Start the local reader with node server.mjs from the extension folder if the cards show as offline.'
}
