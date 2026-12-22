param(
    [string]$BuildDirectory = 'target/x86_64-pc-windows-msvc/release',
    [string]$OutputDirectory = 'dist'
)

$ErrorActionPreference = 'Stop'
$payload = (Resolve-Path -LiteralPath $BuildDirectory).Path
$out = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$target = Split-Path -Parent (Split-Path -Parent $payload)
$previous = $env:FEATHER_SETUP_PAYLOAD
try {
    $env:FEATHER_SETUP_PAYLOAD = $payload
    cargo clippy -p feather-setup --features offline --locked --target x86_64-pc-windows-msvc --target-dir $target -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Clippy failed for Feather Setup.' }
    cargo build -p feather-setup --features offline --release --locked --target x86_64-pc-windows-msvc --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw 'Could not build Feather Setup.' }
} finally {
    $env:FEATHER_SETUP_PAYLOAD = $previous
}
Copy-Item -LiteralPath "$payload/feather-setup.exe" -Destination "$out/Feather-Setup.exe" -Force
foreach ($app in @('feather-text', 'feather-image', 'feather-files', 'feather-media')) {
    Copy-Item -LiteralPath "$payload/$app.exe" -Destination "$out/$app.exe" -Force
}
