param([int]$Id, [string]$Name)

Get-Process -Id $Id -ErrorAction SilentlyContinue |
    Where-Object { $_.ProcessName -eq $Name } |
    Stop-Process -Force
