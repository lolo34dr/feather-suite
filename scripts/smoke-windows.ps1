param(
    [string]$BuildDirectory = 'target/x86_64-pc-windows-msvc/release',
    [string]$PackageDirectory = 'dist',
    [switch]$AllowMissingAudioOutput,
    [switch]$SetupOnly
)

$ErrorActionPreference = 'Stop'
if (-not [Environment]::UserInteractive) {
    throw 'The GUI smoke test requires an interactive Windows session.'
}
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class FeatherWindow {
    private delegate bool EnumProc(IntPtr window, IntPtr param);
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr param);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("winmm.dll")] public static extern uint waveOutGetNumDevs();
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, StringBuilder text, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, string text, uint flags, uint timeout, out IntPtr result);
    public static IntPtr Find(int process, string className) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((window, ignored) => {
            int id;
            GetWindowThreadProcessId(window, out id);
            if (id != process || !IsWindowVisible(window)) return true;
            StringBuilder name = new StringBuilder(128);
            GetClassName(window, name, name.Capacity);
            if (name.ToString() != className) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }
    public static string Text(IntPtr window) {
        if (window == IntPtr.Zero) return "";
        StringBuilder text = new StringBuilder(4096);
        IntPtr ignored;
        SendMessageTimeout(window, 0xD, (IntPtr)text.Capacity, text, 2, 800, out ignored);
        return text.ToString();
    }
    public static void SetText(IntPtr window, string text) {
        IntPtr result;
        if (SendMessageTimeout(window, 0xC, IntPtr.Zero, text, 2, 800, out result) == IntPtr.Zero || result == IntPtr.Zero)
            throw new InvalidOperationException("Could not set the control text.");
    }
    public static long Value(IntPtr window, uint message) {
        IntPtr result;
        SendMessageTimeout(window, message, IntPtr.Zero, IntPtr.Zero, 2, 800, out result);
        return result.ToInt64();
    }
}
'@

function Wait-For([string]$Description, [scriptblock]$Condition, [int]$Interval = 100) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $value = & $Condition
        if ($value) { return $value }
        Start-Sleep -Milliseconds $Interval
    } while ($clock.Elapsed.TotalSeconds -lt 12)
    throw "Timed out waiting for $Description."
}

function Command([IntPtr]$Window, [int]$Id) {
    if (-not [FeatherWindow]::PostMessage($Window, 0x111, [IntPtr]$Id, [IntPtr]::Zero)) {
        throw "Could not invoke command $Id."
    }
}

function Invoke-Smoke([string]$Exe, [string]$Path, [scriptblock]$Check, [switch]$Measure) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $start = @{ FilePath = $Exe; PassThru = $true }
    if ($Path) { $start.ArgumentList = ('"' + $Path + '"') }
    $process = Start-Process @start
    try {
        $window = Wait-For "$([IO.Path]::GetFileName($Exe)) window" {
            if ($process.HasExited) { throw "The process exited with code $($process.ExitCode)." }
            $handle = [FeatherWindow]::Find($process.Id, 'FeatherMainWindow')
            if ($handle -ne [IntPtr]::Zero) { $handle }
        } -Interval $(if ($Measure) { 10 } else { 100 })
        if ($Measure) {
            $launchMs = [math]::Round($clock.Elapsed.TotalMilliseconds)
            Start-Sleep -Seconds 2
            $process.Refresh()
            if ($process.HasExited) { throw 'The process exited before the idle memory sample.' }
            "| $([IO.Path]::GetFileName($Exe)) | $launchMs | $($process.PrivateMemorySize64) |"
        } else {
            & $Check $window $process
        }
        [void][FeatherWindow]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
        if (-not $process.WaitForExit(5000) -or $process.ExitCode -ne 0) {
            throw "$Exe did not exit cleanly."
        }
    } catch {
        $dialog = [FeatherWindow]::Find($process.Id, '#32770')
        if ($dialog -ne [IntPtr]::Zero) {
            # The standard message box uses 0xFFFF for its message text control.
            $detail = [FeatherWindow]::Text([FeatherWindow]::GetDlgItem($dialog, 0xFFFF))
            if ($detail) { Write-Host "Application message: $detail" }
        }
        throw
    } finally {
        if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
        $process.Dispose()
    }
}

function Check-Error([IntPtr]$Window, [Diagnostics.Process]$Process) {
    $dialog = Wait-For 'a file error dialog' {
        $handle = [FeatherWindow]::Find($Process.Id, '#32770')
        if ($handle -ne [IntPtr]::Zero) { $handle }
    }
    if ([FeatherWindow]::Text($dialog) -ne 'Feather') { throw 'Expected a Feather error message.' }
    Command $dialog 1
}

if ($SetupOnly) {
    $package = (Resolve-Path -LiteralPath $PackageDirectory).Path
    $programs = [Environment]::GetFolderPath('Programs')
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $install = Join-Path $local 'Programs/Feather'
    $menu = Join-Path $programs 'Feather'
    if ((Test-Path -LiteralPath $install) -or (Test-Path -LiteralPath $menu)) {
        throw 'Setup smoke tests require a Windows account without an existing Feather installation.'
    }

    $isolated = Join-Path ([IO.Path]::GetTempPath()) "Feather setup $([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $isolated | Out-Null
    try {
        $exe = Join-Path $isolated 'Feather-Setup.exe'
        Copy-Item -LiteralPath "$package/Feather-Setup.exe" -Destination $exe
        Invoke-Smoke $exe -Check {
            param($window, $process)
            $status = [FeatherWindow]::GetDlgItem($window, 13)
            Command $window 10
            Wait-For 'Setup to install all four apps' {
                $message = [FeatherWindow]::Text($status)
                if ($message -like 'Setup could not*') { throw $message }
                $message -like 'Installed the selected apps*'
            } | Out-Null

            $wsh = New-Object -ComObject WScript.Shell
            foreach ($app in @('Text', 'Image', 'Files', 'Media')) {
                $filename = "feather-$($app.ToLowerInvariant()).exe"
                $installed = Join-Path $install $filename
                $expected = (Get-FileHash -LiteralPath "$package/$filename").Hash
                if ((Get-FileHash -LiteralPath $installed).Hash -ne $expected) {
                    throw "Installer payload differs for $filename."
                }
                $shortcut = $wsh.CreateShortcut((Join-Path $menu "Feather $app.lnk"))
                if ($shortcut.TargetPath -ne $installed) { throw "Shortcut target differs for Feather $app." }
            }

            # Reject removal of an installation directory with a user-created file.
            $extra = Join-Path $install 'keep my file.txt'
            [IO.File]::WriteAllText($extra, 'keep')
            Command $window 11
            $confirm = Wait-For 'uninstall confirmation' {
                $handle = [FeatherWindow]::Find($process.Id, '#32770')
                if ($handle -ne [IntPtr]::Zero) { $handle }
            }
            Command $confirm 6
            Wait-For 'the unmanaged-file rejection' {
                $handle = [FeatherWindow]::Find($process.Id, '#32770')
                if ($handle -ne [IntPtr]::Zero -and [FeatherWindow]::Text($handle) -eq 'Feather') { $handle }
            } | Out-Null
            Check-Error $window $process
            if ((Get-Content -LiteralPath $extra -Raw) -ne 'keep') { throw 'Setup changed an unrelated file.' }
            Remove-Item -LiteralPath $extra

            Command $window 11
            $confirm = Wait-For 'uninstall confirmation' {
                $handle = [FeatherWindow]::Find($process.Id, '#32770')
                if ($handle -ne [IntPtr]::Zero -and [FeatherWindow]::Text($handle) -eq 'Feather Setup') { $handle }
            }
            Command $confirm 6
            Wait-For 'Setup to remove only its apps and shortcuts' {
                [FeatherWindow]::Text($status) -like 'The Feather installation and its Start menu shortcuts were removed.*' -and
                    -not (Test-Path -LiteralPath $install) -and -not (Test-Path -LiteralPath $menu)
            } | Out-Null
        }
        'Offline Setup installed all four exact executables, created the expected Start menu shortcuts, preserved an unrelated file, and uninstalled its files.'
    } finally {
        Remove-Item -LiteralPath $isolated -Recurse -Force
    }
    return
}

$build = (Resolve-Path -LiteralPath $BuildDirectory).Path
$packages = (Resolve-Path -LiteralPath $PackageDirectory).Path
$root = Join-Path ([IO.Path]::GetTempPath()) "Feather smoke $([guid]::NewGuid().ToString('N'))"
$fixtures = Join-Path $root 'café files'
New-Item -ItemType Directory -Path $fixtures | Out-Null
try {
    $text = Join-Path $fixtures 'café notes.txt'
    $images = @(@('jpg', 'png', 'bmp') | ForEach-Object { Join-Path $fixtures "café photo.$_" })
    $bitmap = [Drawing.Bitmap]::new(32, 24)
    try {
        $bitmap.SetPixel(0, 0, [Drawing.Color]::Blue)
        $bitmap.Save($images[0], [Drawing.Imaging.ImageFormat]::Jpeg)
        $bitmap.Save($images[1], [Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Save($images[2], [Drawing.Imaging.ImageFormat]::Bmp)
    } finally {
        $bitmap.Dispose()
    }
    $corrupt = Join-Path $fixtures 'bad photo.png'
    [IO.File]::WriteAllText($corrupt, 'Invalid PNG')
    $mp3 = Join-Path $fixtures 'café tone.mp3'
    $mp4 = Join-Path $fixtures 'café clip.mp4'
    Copy-Item -LiteralPath "$PSScriptRoot/../tests/fixtures/tone.mp3" -Destination $mp3
    Copy-Item -LiteralPath "$PSScriptRoot/../tests/fixtures/clip.mp4" -Destination $mp4
    $silent = Join-Path $fixtures 'café silent clip.mp4'
    Copy-Item -LiteralPath "$PSScriptRoot/../tests/fixtures/silent-clip.mp4" -Destination $silent
    $hasAudioOutput = [FeatherWindow]::waveOutGetNumDevs() -gt 0
    Write-Host "Windows playback device available: $hasAudioOutput"


    $single = Join-Path $root 'Portable apps'
    foreach ($app in @('feather-text', 'feather-image', 'feather-files', 'feather-media')) {
        Expand-Archive -LiteralPath "$packages/$app-windows-x64.zip" -DestinationPath $single
    }

    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = @(Get-CimInstance Win32_Processor)[0]
    $machineReport = @(
        '### First launch and idle private memory'
        ''
        "$($os.Caption), build $($os.BuildNumber); $($cpu.Name); $($os.TotalVisibleMemorySize) KiB visible RAM."
        ''
        'One fresh process per app with no launch argument. Time from Start-Process to visible window, sampled at 10 ms intervals. OS file cache was uncontrolled. Private bytes sampled after two seconds.'
        ''
        '| Executable | First launch (ms) | Idle private bytes |'
        '| --- | ---: | ---: |'
    )
    foreach ($app in @('feather-text', 'feather-image', 'feather-files', 'feather-media')) {
        $machineReport += Invoke-Smoke "$build/$app.exe" -Measure
    }
    $machineReport | Write-Output
    if ($env:GITHUB_STEP_SUMMARY) {
        $machineReport | Out-File -LiteralPath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
    }

    foreach ($directory in @($build, $single)) {
        Write-Host "Smoking executables in $directory"
        [IO.File]::WriteAllText($text, "café`nsecond`n", [Text.UTF8Encoding]::new($true))
        Invoke-Smoke "$directory/feather-text.exe" $text {
            param($window)
            $edit = [FeatherWindow]::GetDlgItem($window, 100)
            Wait-For 'decoded text and document title' {
                [FeatherWindow]::Text($edit) -ceq "café`r`nsecond`r`n" -and
                    [FeatherWindow]::Text($window) -ceq 'café notes.txt - Feather Text'
            } | Out-Null
            [FeatherWindow]::SetText($edit, "updated`r`ntext`r`n")
            Command $window 3
            Wait-For 'save preserving UTF-8 BOM and LF' {
                $bytes = [IO.File]::ReadAllBytes($text)
                $bytes.Length -eq 16 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and
                    $bytes[2] -eq 0xBF -and [Text.Encoding]::UTF8.GetString($bytes, 3, 13) -ceq "updated`ntext`n" -and
                    [FeatherWindow]::Text($window) -ceq 'café notes.txt - Feather Text'
            } | Out-Null
        }
        Invoke-Smoke "$directory/feather-text.exe" "$fixtures/missing.txt" ${function:Check-Error}

        foreach ($image in $images) {
            Invoke-Smoke "$directory/feather-image.exe" $image {
                param($window)
                Wait-For 'decoded image title' {
                    [FeatherWindow]::Text($window) -ceq "$([IO.Path]::GetFileName($image)) - Feather Image"
                } | Out-Null
            }
        }
        Invoke-Smoke "$directory/feather-image.exe" $corrupt ${function:Check-Error}

        Invoke-Smoke "$directory/feather-files.exe" $fixtures {
            param($window)
            $address = [FeatherWindow]::GetDlgItem($window, 101)
            $list = [FeatherWindow]::GetDlgItem($window, 103)
            $fileCount = @(Get-ChildItem -LiteralPath $fixtures).Count
            Wait-For 'virtual file list' {
                [FeatherWindow]::Text($address) -ceq $fixtures -and
                    [FeatherWindow]::Value($list, 0x1004) -eq $fileCount
            } | Out-Null
            Command $window 6
            $name = [FeatherWindow]::GetDlgItem($window, 102)
            Wait-For 'new folder name field' { [FeatherWindow]::Text($name) -ceq 'New folder' } | Out-Null
            [FeatherWindow]::SetText($name, 'café folder')
            Command $window 13
            Wait-For 'created folder and refreshed list' {
                (Test-Path -LiteralPath "$fixtures/café folder" -PathType Container) -and
                    [FeatherWindow]::Value($list, 0x1004) -eq ($fileCount + 1)
            } | Out-Null
        }
        Remove-Item -LiteralPath "$fixtures/café folder"
        Invoke-Smoke "$directory/feather-files.exe" "$fixtures/missing folder" ${function:Check-Error}

        foreach ($media in @($silent, $mp3, $mp4)) {
            Invoke-Smoke "$directory/feather-media.exe" $media {
                param($window, $process)
                $play = [FeatherWindow]::GetDlgItem($window, 2)
                $status = [FeatherWindow]::GetDlgItem($window, 12)
                $playback = Wait-For 'media clock to advance during playback' {
                    $dialog = [FeatherWindow]::Find($process.Id, '#32770')
                    if ($dialog -ne [IntPtr]::Zero) {
                        $message = [FeatherWindow]::Text([FeatherWindow]::GetDlgItem($dialog, 0xFFFF))
                        if ($AllowMissingAudioOutput -and -not $hasAudioOutput -and $media -ne $silent -and
                            $message -match '0xC00D36FA') {
                            Command $dialog 1
                            return 'Missing audio output'
                        }
                        throw "Playback failed for $media. $message"
                    }
                    if ([FeatherWindow]::Text($window) -ceq "$([IO.Path]::GetFileName($media)) - Feather Media" -and
                        [FeatherWindow]::Text($play) -ceq 'Pause' -and
                        [FeatherWindow]::Text($status) -match '^0:0[1-4] / 0:0[45]$') { return 'Playing' }
                }
                if ($playback -eq 'Missing audio output') {
                    Write-Host "Checked the missing playback device error for $([IO.Path]::GetFileName($media)). Audio playback remains unverified."
                    return
                }
                Write-Host "Verified playback for $([IO.Path]::GetFileName($media))."
                Command $window 2
                Wait-For 'media pause' { [FeatherWindow]::Text($play) -ceq 'Play' } | Out-Null
                $seek = [FeatherWindow]::GetDlgItem($window, 10)
                # TBM_SETPOS at 60%, followed by WM_HSCROLL / TB_THUMBPOSITION.
                [void][FeatherWindow]::PostMessage($seek, 0x405, [IntPtr]1, [IntPtr]6000)
                [void][FeatherWindow]::PostMessage($window, 0x114, [IntPtr]4, $seek)
                Wait-For 'paused media to seek to 60 percent' {
                    [FeatherWindow]::Text($status) -match '^0:0[23] / 0:0[45]$'
                } | Out-Null
            }
        }
        Invoke-Smoke "$directory/feather-media.exe" $text ${function:Check-Error}
    }
    'Windows GUI smoke checks completed on local builds and all four extracted single-app ZIPs.'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
