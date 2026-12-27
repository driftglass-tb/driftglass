# Everything happens on this PC.
[Console]::OutputEncoding = [Text.Encoding]::UTF8

$text = $env:DRIFTGLASS_QUERY
if (-not $text) { '[]'; exit }

$utf8 = New-Object Text.UTF8Encoding $false, $true
$bytes = $utf8.GetBytes($text)
$hash = [Security.Cryptography.SHA256]::Create().ComputeHash($bytes)
$found = @(
    @{ title = $text.ToUpper(); detail = 'Upper case' }
    @{ title = $text.ToLower(); detail = 'Lower case' }
    @{ title = [Convert]::ToBase64String($bytes); detail = 'Base64' }
    @{ title = [Uri]::EscapeDataString($text); detail = 'For a web address' }
    @{ title = -join ($hash | ForEach-Object { $_.ToString('x2') }); detail = 'SHA-256' }
    @{ title = "$($text.Length) characters, $(@($text -split '\s+').Count) words"; detail = 'Length' }
)
# Only if it is Base64 of some text.
try { $found = @(@{ title = $utf8.GetString([Convert]::FromBase64String($text)); detail = 'From Base64' }) + $found } catch {}
ConvertTo-Json @{ results = $found } -Depth 4
