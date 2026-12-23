<h1 align="center">Feather</h1>

<p align="center">
  Small Windows utilities for everyday files.<br>
  Open the app you need and work locally.
</p>

<p align="center">
  <a href="https://github.com/lolo34dr/feather-suite/releases">Downloads</a>
  &nbsp;·&nbsp;
  <a href="#quick-start">Quick start</a>
  &nbsp;·&nbsp;
  <a href="https://github.com/lolo34dr/feather-suite/issues">Issues</a>
</p>

## Why I made it

I wanted a few small Windows apps I could open on a slower PC to edit a note, look through photos, move files, or play a local clip. I can take an individual app with me or install the suite and open my files from Windows Explorer.

## Quick start

1. Download **Feather-Setup.exe** to install for your Windows account. The installer contains all four apps, runs offline, and creates a **Feather** folder in the Start menu.
2. All apps, desktop shortcuts, and Windows Explorer integration are selected by default. Change the selection if needed, then choose **Install**. Re-running Setup upgrades the installed apps and updates their shortcuts and registrations.
3. For portable use, run a standalone executable or extract an individual ZIP or the complete bundle. The portable builds include their required app code in the executables. They use Windows' own imaging and media components.

Download Feather v0.0.2 from the [GitHub releases page](https://github.com/lolo34dr/feather-suite/releases). Development packages are available from the [Windows build workflow](https://github.com/lolo34dr/feather-suite/actions/workflows/windows.yml).

| App | Main controls | Portable ZIP |
| --- | --- | --- |
| Feather Text | Edit plain text, find text, toggle word wrap, and check line, column, encoding, and line endings. | `feather-text-windows-x64.zip` |
| Feather Image | Browse images, fit, zoom, rotate, view frames, or use fullscreen. **Info** shows dimensions and format. | `feather-image-windows-x64.zip` |
| Feather Files | Navigate with breadcrumbs, Quick Access, and three saved Favorites. Filter filenames in the current folder, preview text on demand, and open files through Windows. | `feather-files-windows-x64.zip` |
| Feather Media | Seek with the keyboard or mouse, adjust volume, enter fullscreen, and select available audio tracks or load subtitles. | `feather-media-windows-x64.zip` |
| Feather suite | The four standalone executables together. | `feather-suite-windows-x64.zip` |

To remove an installation, open **Feather-Setup.exe** again and choose **Uninstall**. Setup removes the apps, shortcuts, and per-user registrations it manages. It leaves other apps' entries and unrelated files alone.

Setup includes a **Check updates** action and bundles the Feather updater. New installations enable **Check for updates at sign-in** by default. The checkbox changes the sign-in setting immediately for an installed suite. The checker reads the latest stable public release from the official GitHub repository and compares semantic versions. Automatic installation is inactive until release assets have a trusted signing identity and signature verification is implemented.

## Open files in Feather

With **Add Windows Explorer integration** enabled in Setup:

- Right-click a supported document, picture, audio file, or video in File Explorer and choose **Open with**. Feather Text, Image, and Media register supported extensions and appear as candidates in **Settings > Apps > Default apps**.
- To make an app the default, choose **File > Set as default** inside Feather, or open Default apps from Setup. Choose each extension in Windows Settings. In Setup, **Default apps...** opens the page for Feather Text, Image, or Media directly. Setup leaves existing Windows defaults in place.
- Right-click a filesystem folder or the empty background of an open filesystem folder. On Windows 11 choose **Show more options > Open in Feather Files**. On Windows 10 the entry is in the classic context menu. Folder shortcuts, File Explorer's normal folder opens, and **Win+E** continue to use Windows Explorer.

For managed Windows PCs, choose **Default apps... > Export defaults for managed PCs...** in Setup. The XML maps every registered Feather Text, Image, and Media extension to its Feather ProgID. An administrator can deploy it using Windows' default association policy after installing Feather with Explorer integration for the affected users. Exporting the file leaves the active defaults in place. [Microsoft's default associations policy](https://learn.microsoft.com/windows/client-management/mdm/policy-csp-applicationdefaults#defaultassociationsconfiguration)

The Windows 11 main menu route uses a package identity and a trusted signed package for a clean installation. Feather uses Microsoft's documented registry-based menu route for its current offline installer. Windows' file-type defaults do not provide a documented option for replacing Explorer for ordinary folders or **Win+E**. [Microsoft's File Explorer integration guide](https://learn.microsoft.com/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer) · [Microsoft's package identity guide](https://learn.microsoft.com/windows/apps/desktop/modernize/grant-identity-to-nonpackaged-apps) · [Microsoft's Default Apps guide](https://learn.microsoft.com/windows/apps/develop/launch/launch-default-apps-settings)

Text, Image, and Media accept filenames with spaces and Unicode through Open, drag and drop, and command-line paths. Feather Files can open any regular file through its Windows default handler or **Open with**. It previews file details and up to 8 KiB of eligible UTF-8 text when requested.

## Formats and limits

- **Text:** TXT, LOG, MD, INI, CSV, and JSON are registered. **Open** also accepts plain text with other extensions or with no extension. UTF-8 with or without a BOM and UTF-16 LE/BE with a BOM are supported. The editor rejects invalid Unicode and binary control characters. New files use UTF-8 and CRLF. Saves use the first line-ending style detected in the source. The limit is 8 MiB. Word wrap uses display-line coordinates and switching wrap resets the native Undo history.
- **Image:** JPEG, PNG, GIF, BMP, TIFF, ICO, and WebP are registered. Windows Imaging Component also tries installed codecs for other image contents. Use **Go > Next frame** or **Previous frame** for TIFF pages, GIF frames, ICO sizes, or up to the first 256 composited WebP frames. Frames are browsed manually. The GIF viewer shows the frames WIC exposes. The limits are 128 MiB on disk, 96 MiB of decoded pixels, and 32,768 pixels per side. Feather includes a small WebP decoder. WIC decoded BC1 DDS on the test runner. The AVIF, HEIC, JPEG XL, TGA, uncompressed DDS, and SVG samples did not decode there. Camera RAW remains untested and depends on installed Windows codecs.
- **Media:** The player uses Windows Media Foundation and accepts any filename in its Open dialog. Its success depends on both the container and its codecs. The Windows decoder probes produced video frames for H.264 in MP4, MKV, MOV, TS, M2TS, and 3GP, MJPEG in AVI, and WMV2 in WMV. They produced audio samples for MP3, AAC, ALAC in M4A, FLAC, PCM WAV, and WMA. The runner did not decode its sample VP8/VP9 WebM, AV1 MP4, MPEG-1, FLV, AIFF, WavPack, or Ogg Vorbis/Opus files. APE remains untested. Load external UTF-8 SRT, WebVTT, and ASS files from **Subtitles**. ASS styles and embedded subtitle streams are outside this viewer's coverage. Audio tracks are selectable when Windows exposes them. The playback device must provide audio output. On Windows N install **Media Feature Pack** under **Settings > Apps > Optional features** if Media Foundation is missing.

## Windows requirements and verification

Windows 11 x64 is the primary integration target. The build remains native Win32 and uses Windows APIs also available on supported Windows 10 x64 installations. Microsoft documents Windows 10 and Windows 11 in the platform reference. No Windows 12 support is claimed. [Microsoft Windows version reference](https://learn.microsoft.com/windows/win32/sysinfo/operating-system-version)

The Windows workflow verifies MSVC builds, package contents, installed shortcuts and per-user registrations, application launches, and format probes on Windows Server 2022 Datacenter x64, version 10.0.20348, OS build 20348.6019. A console or Desktop Windows 11 session is needed to verify the visual **Open with** picker, choosing a default and double-clicking a file, drag and drop from Explorer, the folder background menu, and scaling at 150% and 200%.

## Build from source

Install stable Rust with Cargo, plus Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK. Run these commands in PowerShell from the checkout.

```powershell
rustup target add x86_64-pc-windows-msvc
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-msvc'
cargo build --workspace --release --locked
& .\target\x86_64-pc-windows-msvc\release\feather-text.exe 'C:\Users\Me\Documents\My note.txt'
.\scripts\package-windows.ps1
.\scripts\build-windows-setup.ps1
```

Build one app with `cargo build -p feather-text --release --locked`. The two packaging scripts write the standalone executables, portable ZIPs, and `Feather-Setup.exe` to `dist`.

### Verify a build

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked -- --nocapture
.\scripts\smoke-windows.ps1
.\scripts\smoke-windows.ps1 -SetupOnly
```

Run the smoke scripts after packaging in an interactive Windows session. Setup smoke checks need an account without an existing Feather installation. The synthetic media and image fixtures stay outside the downloads.

To prepare a release, run **Prepare Feather release** with a version tag that already exists and matches the Cargo package versions. The workflow checks the tagged build and creates a draft GitHub Release.

## Contributors

- [lolo34dr](https://github.com/lolo34dr) ([louis.marley.nono@gmail.com](mailto:louis.marley.nono@gmail.com))
