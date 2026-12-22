<h1 align="center">Feather</h1>

<p align="center">
  Small Windows utilities for everyday files.<br>
  Open the app you need and work locally, even on an older PC.
</p>

<p align="center">
  <a href="https://github.com/lolo34dr/feather-suite/releases">Downloads</a>
  &nbsp;·&nbsp;
  <a href="#quick-start">Quick start</a>
  &nbsp;·&nbsp;
  <a href="https://github.com/lolo34dr/feather-suite/issues">Issues</a>
</p>

## Why I made it

I wanted a few small Windows apps I could open on a slower PC to edit a note, look through photos, move files, or play a local clip. I can carry the individual apps in a folder and use them alongside the tools that come with Windows.

## Quick start

1. Download **Feather-Setup.exe**, an individual app ZIP, or the complete portable bundle from [GitHub Releases](https://github.com/lolo34dr/feather-suite/releases).
2. For installation, run **Feather-Setup.exe**. All four apps are selected by default. Setup installs the selected apps for your Windows account and adds a **Feather** folder to the Start menu. An existing Setup-managed installation is updated to match your selection.
3. For portable use, extract the ZIP and open the executable, or run the standalone executable directly. The apps also accept a file or folder path on the command line.

To remove an installation, open **Feather-Setup.exe** again and choose **Uninstall**. Setup removes the apps and shortcuts it manages and stops if it encounters unrelated files in those folders.

| App | What it does | Portable ZIP |
| --- | --- | --- |
| Feather Text | Edit plain text, find text, and save in the original supported encoding. | `feather-text-windows-x64.zip` |
| Feather Image | Open JPEG, PNG, and BMP images, zoom, and browse the current folder. | `feather-image-windows-x64.zip` |
| Feather Files | Browse folders and open, create, rename, copy, move, or recycle items. | `feather-files-windows-x64.zip` |
| Feather Media | Play local media with pause, seeking, and volume. | `feather-media-windows-x64.zip` |
| Feather suite | The same four executables in one ZIP. | `feather-suite-windows-x64.zip` |

### A few things to know

- **Text:** Open UTF-8 with or without a byte-order mark, or UTF-16 LE/BE with a byte-order mark. New documents use UTF-8 and CRLF. A save uses the first line-ending style detected in the source throughout the document. The editor supports files up to 8 MiB and uses case-sensitive Find.
- **Image:** Drop an image onto the window, use Left and Right to browse, or drag a zoomed image to pan. Limits are 128 MiB on disk, 96 MiB of decoded pixels, and 32,768 pixels per side. The viewer keeps the current image and decodes each new one on demand.
- **Files:** Click a column header to sort. Cut and Copy remember an item within the current Feather Files window. Paste copies or moves it into the displayed folder. Windows may give a transfer a new name if a destination item appears during the operation. The Recycle Bin command is limited to fixed local drives and reports when Windows cannot recycle the item.
- **Media:** Playback depends on Windows Media Foundation and the codecs installed with Windows. If you have a Windows N edition, install **Media Feature Pack** under **Settings > Apps > Optional features** and restart Windows. An unsupported codec or damaged file shows an error in the player.

## Windows requirements

Feather targets 64-bit Windows 10 and Windows 11. The portable builds use native Windows components and statically link the Visual C++ runtime. Extracted executables run without installing Rust or using administrator privileges for normal use. Desktop verification on Windows 10 and 11 is pending.

## Build from source

Install stable Rust with Cargo, plus Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK. Run these commands in PowerShell from the checkout.

```powershell
rustup target add x86_64-pc-windows-msvc
$env:CARGO_BUILD_TARGET = 'x86_64-pc-windows-msvc'
cargo build --workspace --release --locked
& .\target\x86_64-pc-windows-msvc\release\feather-text.exe 'C:\Users\Me\Documents\My note.txt'
.\scripts\package-windows.ps1
```

Replace `feather-text.exe` with `feather-image.exe`, `feather-files.exe`, or `feather-media.exe` to run a different app. Build a single app with `cargo build -p feather-text --release --locked`. The packaging script writes the five ZIPs to `dist`. Run `.\scripts\build-windows-setup.ps1` after the release build to copy the standalone executables and build the offline installer. The installer embeds the four Windows x64 executables directly.

### Verify a build

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
.\scripts\smoke-windows.ps1
```

Run the smoke script after packaging, in an interactive Windows session. It checks executable launches, Unicode paths, file errors, and basic operations on both local and extracted builds. The synthetic media fixtures stay outside the downloads. Windows tests verify decoding separately from playback, which needs working audio and video outputs.

The [Windows build workflow](https://github.com/lolo34dr/feather-suite/actions/workflows/windows.yml) packages build artifacts and reports executable and ZIP sizes. It compares default release binaries against size optimization, LTO, and symbol stripping on the same runner. The GUI checks record first launch time and idle private memory on the runner. Filesystem caches are uncontrolled.

To prepare a release, run **Prepare Feather release** with a version tag that already exists and matches the Cargo package versions. The workflow checks the tagged build and creates a draft GitHub Release. Publish the draft from GitHub after reviewing it.

## Contributors

- [lolo34dr](https://github.com/lolo34dr) ([louis.marley.nono@gmail.com](mailto:louis.marley.nono@gmail.com))
