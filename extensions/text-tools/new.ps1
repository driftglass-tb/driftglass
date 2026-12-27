[Console]::OutputEncoding = [Text.Encoding]::UTF8

# Without letters that look alike. There are 64, so that every one is as likely.
$letters = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!#%+=?@'
$bytes = New-Object byte[] 20
[Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
$password = -join ($bytes | ForEach-Object { $letters[$_ % $letters.Length] })
ConvertTo-Json @{ results = @(
    @{ title = [guid]::NewGuid().ToString(); detail = 'UUID' }
    @{ title = $password; detail = 'Password' }
) } -Depth 4
