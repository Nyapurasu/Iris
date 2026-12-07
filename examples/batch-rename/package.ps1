param(
    [string]$Destination = (Join-Path $PSScriptRoot 'target/Arke-Batch-Rename.zip')
)

$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
try {
    $manifest = Get-Content -Raw -LiteralPath 'plugin.json' | ConvertFrom-Json
    $build = Join-Path $PSScriptRoot 'target'
    cargo build --locked --release --target wasm32-unknown-unknown --target-dir $build
    if ($LASTEXITCODE -ne 0) {
        throw "Wasm build failed with exit code $LASTEXITCODE"
    }
    $entry = Join-Path $build "wasm32-unknown-unknown/release/$($manifest.library)"
    Compress-Archive -LiteralPath (Join-Path $PSScriptRoot 'plugin.json'), $entry -DestinationPath $Destination -Force
    Get-Item -LiteralPath $Destination
} finally {
    Pop-Location
}
