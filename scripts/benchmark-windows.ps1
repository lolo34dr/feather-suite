param([string]$BuildDirectory = 'target/x86_64-pc-windows-msvc/release')
$ErrorActionPreference = 'Stop'
# Reuse the Win32 declarations from the GUI smoke harness without running its tests.
$harness = Get-Content -Raw (Join-Path $PSScriptRoot 'smoke-windows.ps1')
$definition = [regex]::Match($harness, "(?s)Add-Type -TypeDefinition @'\r?\n(.*?)\r?\n'@")
if (!$definition.Success) { throw 'Could not load the smoke harness window helpers.' }
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition $definition.Groups[1].Value
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class BenchmarkWindow {
    public delegate bool Callback(IntPtr window, IntPtr extra);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr w, Callback callback, IntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
    public static bool HasText(IntPtr w, string value) {
        bool found = false;
        EnumChildWindows(w, (child, data) => {
            if (FeatherWindow.Text(child).Contains(value)) found = true;
            return !found;
        }, IntPtr.Zero);
        return found;
    }
}
'@
function Has-Blue([IntPtr]$Window) {
    $rect = [FeatherWindow+Rect]::new()
    if (![FeatherWindow]::GetWindowRect($Window,[ref]$rect)) { return $false }
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    if ($width -le 0 -or $height -le 0) { return $false }
    $bitmap = [Drawing.Bitmap]::new($width,$height)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($rect.Left,$rect.Top,0,0,$bitmap.Size)
        $blue = 0
        foreach ($x in 3..7) {
            foreach ($y in 3..7) {
                $color = $bitmap.GetPixel([int]($width*$x/10),[int]($height*$y/10))
                if ($color.B -gt 140 -and $color.R -lt 55 -and $color.G -lt 55) { $blue++ }
            }
        }
        return $blue -ge 5
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
}
function Measure-App($Case) {
    if (!(Test-Path -LiteralPath $Case.Exe)) {
        Write-Host "RESULT $($Case.Name) unavailable"
        return
    }
    for ($i=1; $i -le 5; $i++) {
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $process = Start-Process -FilePath $Case.Exe -ArgumentList "$($Case.Flags) `"$($Case.File)`"" -PassThru
        try {
            $first = $null
            $ready = $null
            while ($watch.ElapsedMilliseconds -lt 3500 -and !$process.HasExited) {
                $process.Refresh()
                $handle = $process.MainWindowHandle
                if ($handle -ne [IntPtr]::Zero) {
                    if ($null -eq $first) {
                        $first = $watch.ElapsedMilliseconds
                        [void][BenchmarkWindow]::SetForegroundWindow($handle)
                    }
                    $detected = if ($Case.Kind -eq 'text') {
                        [BenchmarkWindow]::HasText($handle, 'Feather benchmark sample')
                    } else { Has-Blue $handle }
                    if ($detected) { $ready = $watch.ElapsedMilliseconds; break }
                }
                Start-Sleep -Milliseconds 16
            }
            Start-Sleep -Milliseconds 750
            $process.Refresh()
            $ram = if (!$process.HasExited) { $process.PrivateMemorySize64 } else { $null }
            Write-Host "RESULT $($Case.Name) trial=$i window=$first ready=$ready private=$ram"
        } finally {
            if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
    }
}
$build = (Resolve-Path $BuildDirectory).Path
$root = Join-Path ([IO.Path]::GetTempPath()) "Feather benchmark $([guid]::NewGuid())"
New-Item -ItemType Directory $root | Out-Null
try {
    $os = Get-CimInstance Win32_OperatingSystem
    $revision = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').UBR
    Write-Host "BENCHMARK $($os.Caption) $($os.BuildNumber).$revision $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name)"
    $txt = Join-Path $root 'sample.txt'
    $png = Join-Path $root 'sample.png'
    $mp4 = (Resolve-Path 'tests/fixtures/benchmark-1080p.mp4').Path
    [IO.File]::WriteAllText($txt, "Feather benchmark sample`r`n" * 100)
    $bitmap = [Drawing.Bitmap]::new(1920,1080)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.Clear([Drawing.Color]::Blue)
        $bitmap.Save($png,[Drawing.Imaging.ImageFormat]::Png)
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
    foreach ($case in @(
        @{Name='Feather Text';Exe="$build/feather-text.exe";File=$txt;Kind='text'},
        @{Name='Notepad';Exe="$env:WINDIR/System32/notepad.exe";File=$txt;Kind='text'},
        @{Name='Feather Image';Exe="$build/feather-image.exe";File=$png;Kind='image'},
        @{Name='Paint';Exe="$env:WINDIR/System32/mspaint.exe";File=$png;Kind='image'},
        @{Name='Feather Media';Exe="$build/feather-media.exe";File=$mp4;Kind='video'},
        @{Name='Windows Media Player';Exe="$env:ProgramFiles/Windows Media Player/wmplayer.exe";File=$mp4;Kind='video';Flags='/play'}
    )) { Measure-App $case }
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
