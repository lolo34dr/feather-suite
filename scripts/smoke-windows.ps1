param(
    [string]$BuildDirectory = 'target/x86_64-pc-windows-msvc/release',
    [string]$PackageDirectory = 'dist',
    [switch]$AllowMissingAudioOutput,
    [switch]$SetupOnly,
    [switch]$AppearanceOnly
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
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ShellRequest {
        public int size, mask;
        public IntPtr owner;
        public string verb, file, parameters, directory;
        public int show;
        public IntPtr instance, idList;
        public string className;
        public IntPtr keyClass;
        public uint hotKey;
        public IntPtr icon, process;
    }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool ShellExecuteEx(ref ShellRequest request);
    [DllImport("kernel32.dll")] private static extern uint GetProcessId(IntPtr handle);
    [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
    public static int OpenRegistered(string path, string className, string verb) {
        ShellRequest request = new ShellRequest {
            size = Marshal.SizeOf(typeof(ShellRequest)),
            mask = 0x40 | 0x100 | 0x400 | (String.IsNullOrEmpty(className) ? 0 : 1),
            file = path, verb = verb, show = 1, className = String.IsNullOrEmpty(className) ? null : className
        };
        if (!ShellExecuteEx(ref request))
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        try { return (int)GetProcessId(request.process); }
        finally { if (request.process != IntPtr.Zero) CloseHandle(request.process); }
    }
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    public static extern uint ExtractIconEx(string path, int index, IntPtr large, IntPtr small, uint count);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [StructLayout(LayoutKind.Sequential)] private struct Contrast {
        public uint Size, Flags;
        public IntPtr Scheme;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool SystemParametersInfo(uint action, uint size, ref Contrast data, uint flags);
    public static uint ContrastFlags() {
        Contrast current = new Contrast { Size = (uint)Marshal.SizeOf(typeof(Contrast)) };
        return SystemParametersInfo(0x42, current.Size, ref current, 0) ? current.Flags : uint.MaxValue;
    }
    public static bool SetContrast(uint flags) {
        Contrast current = new Contrast { Size = (uint)Marshal.SizeOf(typeof(Contrast)), Flags = flags };
        return SystemParametersInfo(0x43, current.Size, ref current, 2);
    }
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

function Invoke-Smoke([string]$Exe, [string]$Path, [scriptblock]$Check, [switch]$Measure, [string]$ShellClass, [string]$ShellVerb) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $start = @{ FilePath = $Exe; PassThru = $true }
    if ($Path) { $start.ArgumentList = ('"' + $Path + '"') }
    if ($ShellClass -or $ShellVerb) {
        $class = if ($ShellClass) { $ShellClass } else { $null }
        $verb = if ($ShellVerb) { $ShellVerb } else { 'open' }
        $pidFound = [FeatherWindow]::OpenRegistered($Path, $class, $verb)
        if ($pidFound -le 0) { throw "Windows did not return a process for $Path." }
        $process = [Diagnostics.Process]::GetProcessById($pidFound)
        # Keep a process handle alive so exit-code queries still work after ShellExecute closes its handle.
        $null = $process.Handle
    } else {
        $process = Start-Process @start
    }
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
        if (-not [FeatherWindow]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)) {
            throw "Could not close the window for $Exe."
        }
        if (-not $process.WaitForExit(5000)) { throw "$Exe did not close in five seconds." }
        if ($process.ExitCode -ne 0) { throw "$Exe exited with code $($process.ExitCode)." }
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

if ($AppearanceOnly) {
    $package = (Resolve-Path -LiteralPath $PackageDirectory).Path
    $samples = (New-Item -ItemType Directory -Force -Path 'target/appearance').FullName
    $theme = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    if (-not (Test-Path $theme)) { New-Item -Path $theme -Force | Out-Null }
    $original = (Get-Item -LiteralPath $theme).GetValue('AppsUseLightTheme', $null)
    $contrast = [FeatherWindow]::ContrastFlags()
    $changedContrast = $false
    try {
        foreach ($mode in @('Light', 'Dark', 'HighContrast')) {
            if ($mode -eq 'HighContrast') {
                if ($contrast -eq [uint32]::MaxValue -or -not [FeatherWindow]::SetContrast($contrast -bor 1)) {
                    Write-Host 'The current Windows session could not activate high contrast.'
                    continue
                }
                $changedContrast = $true
                if (([FeatherWindow]::ContrastFlags() -band 1) -eq 0) {
                    Write-Host 'The current Windows session did not enter high contrast.'
                    continue
                }
            } else {
                Set-ItemProperty -LiteralPath $theme -Name AppsUseLightTheme -Type DWord -Value ([int]($mode -eq 'Light'))
            }
            foreach ($exe in @('feather-text.exe', 'feather-image.exe', 'feather-files.exe', 'feather-media.exe', 'Feather-Setup.exe')) {
                $executable = Join-Path $package $exe
                if ([FeatherWindow]::ExtractIconEx($executable, -1, [IntPtr]::Zero, [IntPtr]::Zero, 0) -lt 1) {
                    throw "$exe has no embedded Explorer icon."
                }
                Invoke-Smoke $executable -Check {
                    param($window)
                    $rect = [FeatherWindow+Rect]::new()
                    if (-not [FeatherWindow]::GetWindowRect($window, [ref]$rect)) { throw 'Could not query the window rectangle.' }
                    $dpi = [FeatherWindow]::GetDpiForWindow($window)
                    Write-Host "$mode $exe at $dpi DPI"
                    $bitmap = [Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
                    try {
                        $drawing = [Drawing.Graphics]::FromImage($bitmap)
                        try {
                            $dc = $drawing.GetHdc()
                            try { $captured = [FeatherWindow]::PrintWindow($window, $dc, 2) }
                            finally { $drawing.ReleaseHdc($dc) }
                        } finally { $drawing.Dispose() }
                        if ($captured) {
                            $name = [IO.Path]::GetFileNameWithoutExtension($exe)
                            $bitmap.Save((Join-Path $samples "$name-$mode.png"), [Drawing.Imaging.ImageFormat]::Png)
                        }
                    } finally { $bitmap.Dispose() }
                }
            }
        }
    } finally {
        if ($changedContrast) { [void][FeatherWindow]::SetContrast($contrast) }
        if ($null -eq $original) { Remove-ItemProperty -LiteralPath $theme -Name AppsUseLightTheme }
        else { Set-ItemProperty -LiteralPath $theme -Name AppsUseLightTheme -Type DWord -Value $original }
    }
    return
}

function Registered-Value([string]$Key, [string]$Name) {
    $item = Get-Item -LiteralPath "Registry::HKEY_CURRENT_USER\$Key" -ErrorAction SilentlyContinue
    if ($item) {
        try { return $item.GetValue($Name, $null) }
        finally { $item.Dispose() }
    }
    return $null
}

if ($SetupOnly) {
    $package = (Resolve-Path -LiteralPath $PackageDirectory).Path
    $programs = [Environment]::GetFolderPath('Programs')
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    $install = Join-Path $local 'Programs/Feather'
    $menu = Join-Path $programs 'Feather'
    $desktop = [Environment]::GetFolderPath('DesktopDirectory')
    $desktopLinks = @(@('Text', 'Image', 'Files', 'Media') | ForEach-Object { Join-Path $desktop "Feather $_.lnk" })
    if ((Test-Path -LiteralPath $install) -or (Test-Path -LiteralPath $menu) -or @($desktopLinks | Where-Object { Test-Path -LiteralPath $_ }).Count -ne 0) {
        throw 'Setup smoke tests require a Windows account without an existing Feather installation.'
    }

    $isolated = Join-Path ([IO.Path]::GetTempPath()) "Feather setup $([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $isolated | Out-Null
    try {
        $exe = Join-Path $isolated 'Feather-Setup.exe'
        Copy-Item -LiteralPath "$package/Feather-Setup.exe" -Destination $exe
        $choice = 'Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.txt\UserChoice'
        $defaultBefore = Registered-Value $choice 'ProgId'
        $hashBefore = Registered-Value $choice 'Hash'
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
                foreach ($folder in @($menu, $desktop)) {
                    $link = Join-Path $folder "Feather $app.lnk"
                    if (-not (Test-Path -LiteralPath $link -PathType Leaf)) { throw "Missing $link." }
                    $shortcut = $wsh.CreateShortcut($link)
                    if ($shortcut.TargetPath -ne $installed) { throw "Shortcut target differs for Feather $app." }
                }
            }
            if (-not (Test-Path -LiteralPath (Join-Path $install 'feather-updater.exe') -PathType Leaf)) {
                throw 'Setup did not bundle the Feather updater.'
            }
            $updaterCommand = ('"' + (Join-Path $install 'feather-updater.exe') + '" --automatic')
            if ((Registered-Value 'Software\Microsoft\Windows\CurrentVersion\Run' 'FeatherUpdater') -cne $updaterCommand) {
                throw 'Setup did not register the updater for sign-in.'
            }
            $updateStatus = Join-Path $local 'Feather/update-status.txt'
            New-Item -ItemType Directory -Path (Split-Path -Parent $updateStatus) -Force | Out-Null
            [IO.File]::WriteAllText($updateStatus, 'Checked today')
            $updater = Start-Process -FilePath (Join-Path $install 'feather-updater.exe') -ArgumentList '--automatic' -Wait -PassThru
            if ($updater.ExitCode -ne 0 -or (Get-Content -LiteralPath $updateStatus -Raw) -cne 'Checked today') {
                throw 'The sign-in updater repeated a recent check.'
            }
            if ((Get-Content -LiteralPath (Join-Path $install 'version.txt') -Raw) -ne '0.0.2') {
                throw 'Setup did not record the installed version.'
            }

            $associations = @(
                @('Text', '.txt', 'Feather.Text.Document'),
                @('Image', '.png', 'Feather.Image.Picture'),
                @('Media', '.mp4', 'Feather.Media.File')
            )
            foreach ($row in $associations) {
                $app, $extension, $id = $row
                $capability = "Software\Feather\$app\Capabilities"
                if ((Registered-Value 'Software\RegisteredApplications' "Feather $app") -ne $capability -or
                    (Registered-Value "$capability\FileAssociations" $extension) -ne $id -or
                    $null -eq (Registered-Value "Software\Classes\$extension\OpenWithProgids" $id)) {
                    throw "Missing Windows registration for Feather $app."
                }
                $target = Join-Path $install "feather-$($app.ToLowerInvariant()).exe"
                $expectedCommand = ('"' + $target + '" "%1"')
                if ((Registered-Value "Software\Classes\$id\shell\open\command" '') -cne $expectedCommand) {
                    throw "Incorrect registered command for Feather $app."
                }
            }
            $folderCommand = ('"' + (Join-Path $install 'feather-files.exe') + '"')
            foreach ($location in @(@('Directory', '%1'), @('Directory\Background', '%V'))) {
                $class, $argument = $location
                if ((Registered-Value "Software\Classes\$class\shell\Feather.OpenFolder\command" '') -cne "$folderCommand `"$argument\.`"") {
                    throw "Incorrect folder context menu registration for $class."
                }
            }
            $folderPath = Join-Path $isolated 'café folder'
            New-Item -ItemType Directory -Path $folderPath | Out-Null
            Invoke-Smoke 'feather-files.exe' $folderPath -ShellClass 'Directory' -ShellVerb 'Feather.OpenFolder' -Check {
                param($opened)
                Wait-For 'registered folder shell verb' {
                    [FeatherWindow]::Text([FeatherWindow]::GetDlgItem($opened, 101)) -ceq $folderPath
                } | Out-Null
            }
            $file = Join-Path $isolated 'café sample.txt'
            [IO.File]::WriteAllText($file, 'Opened through the Windows shell.')
            Invoke-Smoke 'feather-text.exe' $file -ShellClass 'Feather.Text.Document' -Check {
                param($opened)
                Wait-For 'registered Text shell launch' {
                    [FeatherWindow]::Text([FeatherWindow]::GetDlgItem($opened, 100)) -eq 'Opened through the Windows shell.'
                } | Out-Null
            }

            # Reinstall over the managed directories and check that registration remains stable.
            $upgradedExe = Join-Path $install 'feather-text.exe'
            [IO.File]::SetLastWriteTimeUtc($upgradedExe, [DateTime]::new(2000, 1, 1))
            Command $window 10
            Wait-For 'Setup upgrade' {
                $message = [FeatherWindow]::Text($status)
                if ($message -like 'Setup could not*') { throw $message }
                $message -like 'Installed the selected apps*' -and
                    [IO.File]::GetLastWriteTimeUtc($upgradedExe).Year -gt 2000 -and
                    @($desktopLinks | Where-Object { Test-Path -LiteralPath $_ }).Count -eq 4
            } | Out-Null
            if ((Registered-Value $choice 'ProgId') -ne $defaultBefore -or (Registered-Value $choice 'Hash') -ne $hashBefore) {
                throw 'Installing or upgrading changed the previous Windows default.'
            }
            $automatic = [FeatherWindow]::GetDlgItem($window, 33)
            if (-not [FeatherWindow]::PostMessage($automatic, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero)) {
                throw 'Could not turn off sign-in update checks.'
            }
            Wait-For 'immediate update opt-out' {
                $null -eq (Registered-Value 'Software\Microsoft\Windows\CurrentVersion\Run' 'FeatherUpdater')
            } | Out-Null
            if (-not [FeatherWindow]::PostMessage($automatic, 0xF5, [IntPtr]::Zero, [IntPtr]::Zero)) {
                throw 'Could not restore sign-in update checks.'
            }
            Wait-For 'restored update sign-in entry' {
                (Registered-Value 'Software\Microsoft\Windows\CurrentVersion\Run' 'FeatherUpdater') -cne $null
            } | Out-Null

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
                    -not (Test-Path -LiteralPath $install) -and -not (Test-Path -LiteralPath $menu) -and @($desktopLinks | Where-Object { Test-Path -LiteralPath $_ }).Count -eq 0
            } | Out-Null
            foreach ($row in $associations) {
                $app, $extension, $id = $row
                if ($null -ne (Registered-Value 'Software\RegisteredApplications' "Feather $app") -or
                    $null -ne (Registered-Value "Software\Classes\$extension\OpenWithProgids" $id)) {
                    throw "Setup left a Windows association for Feather $app."
                }
            }
            if ($null -ne (Registered-Value 'Software\Classes\Directory\shell\Feather.OpenFolder\command' '') -or
                $null -ne (Registered-Value 'Software\Classes\Directory\Background\shell\Feather.OpenFolder\command' '')) {
                throw 'Setup left a folder context-menu command.'
            }
            if ($null -ne (Registered-Value 'Software\Microsoft\Windows\CurrentVersion\Run' 'FeatherUpdater')) {
                throw 'Setup left an updater sign-in entry.'
            }
        }
        Invoke-Smoke $exe -Check {
            param($window)
            foreach ($id in @(21, 30, 31, 33)) {
                $check = [FeatherWindow]::GetDlgItem($window, $id)
                if (-not [FeatherWindow]::PostMessage($check, 0xF1, [IntPtr]::Zero, [IntPtr]::Zero)) {
                    throw "Could not clear Setup option $id."
                }
            }
            $status = [FeatherWindow]::GetDlgItem($window, 13)
            Command $window 10
            Wait-For 'partial Setup installation' {
                [FeatherWindow]::Text($status) -like 'Installed the selected apps*' -and
                    (Test-Path -LiteralPath (Join-Path $install 'feather-text.exe')) -and
                    -not (Test-Path -LiteralPath (Join-Path $install 'feather-image.exe')) -and
                    $null -eq (Registered-Value 'Software\Microsoft\Windows\CurrentVersion\Run' 'FeatherUpdater')
            } | Out-Null
        }
        Invoke-Smoke $exe -Check {
            param($window, $process)
            Wait-For 'preserved Setup selections after restart' {
                [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 20), 0xF0) -eq 1 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 21), 0xF0) -eq 0 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 22), 0xF0) -eq 1 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 23), 0xF0) -eq 1 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 30), 0xF0) -eq 0 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 31), 0xF0) -eq 0 -and
                    [FeatherWindow]::Value([FeatherWindow]::GetDlgItem($window, 33), 0xF0) -eq 0
            } | Out-Null
            Command $window 11
            $confirm = Wait-For 'partial-install uninstall confirmation' {
                $handle = [FeatherWindow]::Find($process.Id, '#32770')
                if ($handle -ne [IntPtr]::Zero) { $handle }
            }
            Command $confirm 6
            Wait-For 'partial-install uninstall' {
                -not (Test-Path -LiteralPath $install)
            } | Out-Null
        }
        'Offline Setup installed all four exact executables, verified Shell launch, created Start menu and desktop shortcuts, upgraded, preserved defaults and an unrelated file, and uninstalled its registrations.'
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
        Expand-Archive -LiteralPath "$packages/$app-windows-x64.zip" -DestinationPath (Join-Path $single $app)
    }

    $os = Get-CimInstance Win32_OperatingSystem
    $cpu = @(Get-CimInstance Win32_Processor)[0]
    $revision = (Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').UBR
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $admin = ([Security.Principal.WindowsPrincipal]::new($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    Write-Host "Runner token has administrator rights: $admin"
    $machineReport = @(
        '### First launch and idle private memory'
        ''
        "$($os.Caption), version $($os.Version), build $($os.BuildNumber).$revision; $($cpu.Name); $($os.TotalVisibleMemorySize) KiB visible RAM."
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
        $exes = @{}
        foreach ($app in @('feather-text', 'feather-image', 'feather-files', 'feather-media')) {
            $exes[$app] = if ($directory -eq $single) { "$directory/$app/$app.exe" } else { "$directory/$app.exe" }
        }
        Write-Host "Smoking executables in $directory"
        [IO.File]::WriteAllText($text, "café`nsecond`n", [Text.UTF8Encoding]::new($true))
        Invoke-Smoke $exes['feather-text'] $text {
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
        Invoke-Smoke $exes['feather-text'] "$fixtures/missing.txt" ${function:Check-Error}

        foreach ($image in $images) {
            Invoke-Smoke $exes['feather-image'] $image {
                param($window)
                Wait-For 'decoded image title' {
                    [FeatherWindow]::Text($window) -ceq "$([IO.Path]::GetFileName($image)) - Feather Image"
                } | Out-Null
            }
        }
        Invoke-Smoke $exes['feather-image'] $corrupt ${function:Check-Error}

        Invoke-Smoke $exes['feather-files'] $fixtures {
            param($window)
            $address = [FeatherWindow]::GetDlgItem($window, 101)
            $list = [FeatherWindow]::GetDlgItem($window, 103)
            $fileCount = @(Get-ChildItem -LiteralPath $fixtures).Count
            Wait-For 'virtual file list' {
                [FeatherWindow]::Text($address) -ceq $fixtures -and
                    [FeatherWindow]::Value($list, 0x1004) -eq $fileCount
            } | Out-Null
            $filter = [FeatherWindow]::GetDlgItem($window, 106)
            [FeatherWindow]::SetText($filter, 'café notes')
            Wait-For 'filtered file list' {
                [FeatherWindow]::Value($list, 0x1004) -eq 1
            } | Out-Null
            Command $window 18
            Wait-For 'cleared filename filter' {
                [FeatherWindow]::Text($filter) -ceq '' -and
                    [FeatherWindow]::Value($list, 0x1004) -eq $fileCount
            } | Out-Null
            Command $window 19
            $favorite = [FeatherWindow]::GetDlgItem($window, 60)
            Wait-For 'pinned folder button' {
                [FeatherWindow]::Text($favorite) -ceq [IO.Path]::GetFileName($fixtures)
            } | Out-Null
            Command $window 40
            Wait-For 'navigated away from favorite' {
                [FeatherWindow]::Text($address) -cne $fixtures
            } | Out-Null
            Command $window 60
            Wait-For 'returned to pinned folder' {
                [FeatherWindow]::Text($address) -ceq $fixtures
            } | Out-Null
            Command $window 20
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
        Invoke-Smoke $exes['feather-files'] "$fixtures/missing folder" ${function:Check-Error}

        foreach ($media in @($silent, $mp3, $mp4)) {
            Invoke-Smoke $exes['feather-media'] $media {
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
        Invoke-Smoke $exes['feather-media'] $text ${function:Check-Error}
    }
    'Windows GUI smoke checks completed on local builds and all four extracted single-app ZIPs.'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
