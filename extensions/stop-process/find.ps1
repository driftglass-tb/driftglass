# Lists processes of this user's session, those that use the most memory first.
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$session = (Get-Process -Id $PID).SessionId
$query = [WildcardPattern]::Escape($env:DRIFTGLASS_QUERY)
$found = Get-Process |
    Where-Object { $_.SessionId -eq $session -and $_.Id -ne $PID -and
        ($_.ProcessName -like "*$query*" -or $_.MainWindowTitle -like "*$query*") } |
    Sort-Object WorkingSet64 -Descending |
    Select-Object -First 50 |
    ForEach-Object {
        $title = if ($_.MainWindowTitle) { "$($_.ProcessName): $($_.MainWindowTitle)" } else { $_.ProcessName }
        @{
            title     = "Stop $title"
            detail    = '{0:N0} MB, {1}' -f ($_.WorkingSet64 / 1MB), $_.Id
            icon      = 'E711'
            run       = 'stop.ps1'
            # The name too, because Windows can give the number to another process.
            arguments = @("$($_.Id)", $_.ProcessName)
        }
    }
ConvertTo-Json @{ results = @($found) } -Depth 4
