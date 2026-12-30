$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$iexpress = Join-Path $env:WINDIR 'System32\iexpress.exe'
if (-not (Test-Path -LiteralPath $iexpress)) { throw 'Windows IExpress was not found.' }

Push-Location $root
try {
    $buildTarget = Join-Path $root 'target\installer-build'
    & cargo build --release --target-dir $buildTarget
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE." }
    $metadata = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $version = ($metadata.packages | Where-Object { $_.name -eq 'driftglass' } | Select-Object -First 1).version
    if (-not $version) { throw 'Could not read the Driftglass version from Cargo metadata.' }

    $outputDir = Join-Path $root 'dist'
    $payloadDir = Join-Path $outputDir 'payload'
    New-Item -ItemType Directory -Path $payloadDir -Force | Out-Null
    $appExe = Join-Path $buildTarget 'release\driftglass.exe'
    Copy-Item -LiteralPath $appExe -Destination (Join-Path $payloadDir 'driftglass.exe') -Force
    Copy-Item -LiteralPath $appExe -Destination (Join-Path $outputDir 'driftglass.exe') -Force
    Copy-Item -LiteralPath (Join-Path $root 'setup-install.ps1') -Destination (Join-Path $payloadDir 'setup-install.ps1') -Force
    Copy-Item -LiteralPath (Join-Path $root 'uninstall-driftglass.ps1') -Destination (Join-Path $payloadDir 'uninstall-driftglass.ps1') -Force
    Set-Content -LiteralPath (Join-Path $payloadDir 'app-version.txt') -Value $version -NoNewline -Encoding ascii

    $installer = Join-Path $outputDir 'Driftglass-Setup.exe'
    Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
    $process = Start-Process -FilePath $iexpress -ArgumentList @('/N', '/Q', (Join-Path $root 'driftglass-installer.sed')) -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "IExpress failed with exit code $($process.ExitCode)." }
    if (-not (Test-Path -LiteralPath $installer)) { throw "IExpress did not create $installer." }
    Write-Output "Created $installer"
} finally {
    Remove-Item -LiteralPath (Join-Path $root 'dist\payload') -Recurse -Force -ErrorAction SilentlyContinue
    Pop-Location
}
