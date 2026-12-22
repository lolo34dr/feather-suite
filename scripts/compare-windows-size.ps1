param(
    [string]$NormalDirectory = 'target/x86_64-pc-windows-msvc/release',
    [string]$OptimizedDirectory = 'target/size/x86_64-pc-windows-msvc/release'
)

$ErrorActionPreference = 'Stop'
$report = @(
    '### MSVC release profile comparison'
    ''
    '| Executable | Normal bytes | Size-optimized bytes |'
    '| --- | ---: | ---: |'
)
foreach ($app in @('feather-text', 'feather-image', 'feather-files', 'feather-media')) {
    $normal = (Get-Item -LiteralPath "$NormalDirectory/$app.exe").Length
    $optimized = (Get-Item -LiteralPath "$OptimizedDirectory/$app.exe").Length
    $report += "| $app | $normal | $optimized |"
}
$report | Write-Output
if ($env:GITHUB_STEP_SUMMARY) {
    $report | Out-File -LiteralPath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
}
