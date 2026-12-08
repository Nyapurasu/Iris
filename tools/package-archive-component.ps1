param(
    [ValidateSet('x86_64', 'aarch64')]
    [string] $Architecture = 'x86_64',
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string] $Version = '1.4.0',
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string] $IrisMin = '0.1.3',
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string] $IrisMaxExclusive = '0.2.0',
    [string] $Prebuilt,
    [switch] $Sign
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$target = "$Architecture-pc-windows-msvc"
$build = Join-Path $repo 'target/archive-component-build'
$flavor = if ($Sign) { 'signed' } else { 'unsigned' }
$out = Join-Path $repo "target/components/archive-tools/$Version/$Architecture/$flavor"

Push-Location -LiteralPath $repo
try {
    if (!$Prebuilt) {
        # Resolve the engine features independently of iris-app.
        cargo build --locked --release --target $target --target-dir $build -p iris-archive-component
        if ($LASTEXITCODE -ne 0) { throw 'Archive component build failed' }
        $Prebuilt = Join-Path $build "$target/release/iris_archive_component.dll"
    }

    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Prebuilt))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        $machine = if ($Architecture -eq 'x86_64') { 0x8664 } else { 0xaa64 }
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
            throw "Expected a Windows $Architecture DLL, got $Prebuilt"
        }
    } finally {
        $reader.Dispose()
    }

    New-Item -ItemType Directory -Path $out -Force | Out-Null
    $asset = "iris-component-archive-tools-$Architecture"
    $payload = Join-Path $out "$asset-$Version.dll"
    Copy-Item -LiteralPath $Prebuilt -Destination $payload

    $manifest = Join-Path $out "$asset.json"
    $release = [ordered]@{
        component = 'archive-tools'
        arch = $Architecture
        abi = 2
        version = @($Version.Split('.') | ForEach-Object { [uint32] $_ })
        iris_min = $IrisMin
        iris_max_exclusive = $IrisMaxExclusive
        size = (Get-Item -LiteralPath $payload).Length
        sha256 = (Get-FileHash -LiteralPath $payload -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    [IO.File]::WriteAllText($manifest, ($release | ConvertTo-Json -Compress))

    if ($Sign) {
        # Publish the DLL, manifest and signature as assets of the iris-components-v2 release.
        cargo xtask sign-file $manifest "$asset.json" 1 "$manifest.minisig"
        if ($LASTEXITCODE -ne 0) { throw 'Archive component signing failed' }
    }
    Write-Output $out
} finally {
    Pop-Location
}
