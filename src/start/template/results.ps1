# Runs while you type after the keyword. What was typed is in $env:DRIFTGLASS_QUERY.
# Print the results as JSON: a list with a title, and what each one does.
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$found = Get-Process |
    Where-Object { $_.ProcessName -like "*$env:DRIFTGLASS_QUERY*" } |
    Sort-Object WorkingSet64 -Descending |
    Select-Object -First 20 |
    ForEach-Object {
        @{
            title  = $_.ProcessName
            detail = '{0:N0} MB' -f ($_.WorkingSet64 / 1MB)
            copy   = "$($_.Id)"
        }
    }
ConvertTo-Json @{ results = @($found) } -Depth 4
