param(
    [string]$BuildDirectory = 'target/x86_64-pc-windows-msvc/release',
    [string]$OutputDirectory = 'dist'
)

$ErrorActionPreference = 'Stop'
$apps = @('feather-text', 'feather-image', 'feather-files', 'feather-media')
$build = (Resolve-Path -LiteralPath $BuildDirectory).Path
$out = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$suite = "$out/feather-suite-windows-x64.zip"
$executables = @($apps | ForEach-Object { Get-Item -LiteralPath "$build/$_.exe" })

function Test-Archive([string]$Path, [System.IO.FileInfo[]]$Expected) {
    $archive = [System.IO.Compression.ZipFile]::OpenRead($Path)
    try {
        if ($archive.Entries.Count -ne $Expected.Count) {
            throw "Unexpected number of files in $Path."
        }
        foreach ($file in $Expected) {
            $entry = $archive.GetEntry($file.Name)
            if ($null -eq $entry -or $entry.Length -ne $file.Length) {
                throw "$Path does not contain the expected $($file.Name)."
            }
            $stream = $entry.Open()
            try {
                if ((Get-FileHash -InputStream $stream).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
                    throw "$Path contains different bytes for $($file.Name)."
                }
            } finally {
                $stream.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
}

$report = @(
    '| Download | Executable bytes | ZIP bytes |'
    '| --- | ---: | ---: |'
)
foreach ($file in $executables) {
    $zip = "$out/$($file.BaseName)-windows-x64.zip"
    Compress-Archive -LiteralPath $file.FullName -DestinationPath $zip -CompressionLevel Optimal -Force
    Test-Archive $zip @($file)
    $report += "| $($file.BaseName) | $($file.Length) | $((Get-Item -LiteralPath $zip).Length) |"
}
Compress-Archive -LiteralPath @($executables.FullName) -DestinationPath $suite -CompressionLevel Optimal -Force
Test-Archive $suite $executables
$total = ($executables | Measure-Object -Property Length -Sum).Sum
$report += "| feather-suite | $total (combined) | $((Get-Item -LiteralPath $suite).Length) |"
$report | Write-Output
if ($env:GITHUB_STEP_SUMMARY) {
    $report | Out-File -LiteralPath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
}
