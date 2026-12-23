use feather_native::*;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

const OPEN: u16 = 1;
const PREVIOUS: u16 = 2;
const NEXT: u16 = 3;
const FIT: u16 = 4;
const ACTUAL: u16 = 5;
const ZOOM_IN: u16 = 6;
const ZOOM_OUT: u16 = 7;
const EXIT: u16 = 8;
const ROTATE: u16 = 9;
const FULL: u16 = 10;
const INFO: u16 = 11;
const DEFAULT: u16 = 12;
const FRAME_BACK: u16 = 13;
const FRAME_NEXT: u16 = 14;
const TOOLBAR: [(u16, &str, i32, Icon, ButtonStyle); 9] = [
    (OPEN, "Open", 74, Icon::Open, ButtonStyle::Primary),
    (
        PREVIOUS,
        "Previous image",
        36,
        Icon::Left,
        ButtonStyle::IconOnly,
    ),
    (NEXT, "Next image", 36, Icon::Right, ButtonStyle::IconOnly),
    (ZOOM_OUT, "Zoom out", 36, Icon::Minus, ButtonStyle::IconOnly),
    (ZOOM_IN, "Zoom in", 36, Icon::Plus, ButtonStyle::IconOnly),
    (FIT, "Fit", 60, Icon::Fit, ButtonStyle::Standard),
    (ROTATE, "Rotate", 78, Icon::Rotate, ButtonStyle::Standard),
    (FULL, "Fullscreen", 98, Icon::Full, ButtonStyle::Standard),
    (INFO, "Info", 63, Icon::Info, ButtonStyle::Standard),
];
const PIXEL_BYTES: usize = 96 * 1024 * 1024;
const SOURCE_BYTES: u64 = 128 * 1024 * 1024;

struct Picture {
    path: PathBuf,
    width: i32,
    height: i32,
    pixels: Vec<u8>,
    format: &'static str,
    index: u32,
    frames: u32,
    rotation: u32,
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            association_types(FileApp::Image)
                .iter()
                .chain(&[".webp", ".avif", ".heif", ".heic", ".dds", ".jxl", ".dng"])
                .any(|kind| ext.eq_ignore_ascii_case(&kind[1..]))
        })
}

// The built-in ICO codec does not recognize every PNG-compressed icon. Read the chosen
// directory entry within the original size limit and let WIC decode its embedded PNG.
fn png_icon(path: &Path, index: u32, length: u64) -> io::Result<Option<(Vec<u8>, u32)>> {
    let mut file = fs::File::open(path)?;
    let mut header = [0; 6];
    if length < 6 {
        return Ok(None);
    }
    file.read_exact(&mut header)?;
    if header[..4] != [0, 0, 1, 0] {
        return Ok(None);
    }
    let frames = u32::from(u16::from_le_bytes([header[4], header[5]]));
    let end_directory = 6 + u64::from(frames) * 16;
    if index >= frames || end_directory > length {
        return Err(io::Error::other("The icon directory is invalid."));
    }
    file.seek(SeekFrom::Start(6 + u64::from(index) * 16))?;
    let mut entry = [0; 16];
    file.read_exact(&mut entry)?;
    let count = u64::from(u32::from_le_bytes(entry[8..12].try_into().unwrap()));
    let start = u64::from(u32::from_le_bytes(entry[12..16].try_into().unwrap()));
    if start < end_directory || start + count > length || count < 8 {
        return Err(io::Error::other("The selected icon image is incomplete."));
    }
    file.seek(SeekFrom::Start(start))?;
    let mut signature = [0; 8];
    file.read_exact(&mut signature)?;
    if signature != *b"\x89PNG\r\n\x1a\n" {
        return Ok(None);
    }
    let mut bytes = vec![0; count as usize];
    bytes[..8].copy_from_slice(&signature);
    file.read_exact(&mut bytes[8..])?;
    Ok(Some((bytes, frames)))
}

fn decode_webp(
    reader: std::io::BufReader<fs::File>,
    path: PathBuf,
    index: u32,
    rotation: u32,
) -> Result<Picture, String> {
    let bad_image = |error| {
        format!(
            "Could not decode this WebP image.

{error}"
        )
    };
    let mut decoder = image_webp::WebPDecoder::new(reader).map_err(bad_image)?;
    decoder.set_memory_limit(PIXEL_BYTES);
    let (width, height) = decoder.dimensions();
    let pixel_count = checked_pixels(width, height)?;
    let stride = if decoder.has_alpha() { 4 } else { 3 };
    let mut source = vec![0; pixel_count * stride];
    // Browsing is intentionally bounded. Accessing a later WebP frame requires composing
    // earlier frames, while the decoder keeps only the current canvas.
    let frames = decoder.num_frames().clamp(1, 256);
    if index >= frames {
        return Err("The requested WebP frame does not exist.".into());
    }
    if decoder.is_animated() {
        for _ in 0..=index {
            decoder.read_frame(&mut source).map_err(bad_image)?;
        }
    } else {
        decoder.read_image(&mut source).map_err(bad_image)?;
    }
    let (width, height) = (width as usize, height as usize);
    let (dest_width, dest_height) = if rotation.is_multiple_of(2) {
        (width, height)
    } else {
        (height, width)
    };
    let mut pixels = vec![0; pixel_count * 4];
    for (offset, rgb) in source.chunks_exact(stride).enumerate() {
        let (x, y) = (offset % width, offset / width);
        let (x, y) = match rotation {
            1 => (height - 1 - y, x),
            2 => (width - 1 - x, height - 1 - y),
            3 => (y, width - 1 - x),
            _ => (x, y),
        };
        let position = (y * dest_width + x) * 4;
        let alpha = u16::from(*rgb.get(3).unwrap_or(&255));
        let white =
            |channel: u8| ((u16::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        pixels[position..position + 4].copy_from_slice(&[
            white(rgb[2]),
            white(rgb[1]),
            white(rgb[0]),
            255,
        ]);
    }
    Ok(Picture {
        path,
        width: dest_width as i32,
        height: dest_height as i32,
        pixels,
        format: "WebP",
        index,
        frames,
        rotation,
    })
}

fn checked_pixels(width: u32, height: u32) -> Result<usize, String> {
    let count = u64::from(width) * u64::from(height);
    if count == 0 || count > PIXEL_BYTES as u64 / 4 || width > 32768 || height > 32768 {
        return Err(
            "The image exceeds the viewer's 96 MiB decoded pixel limit or 32,768-pixel side limit."
                .into(),
        );
    }
    Ok(count as usize)
}

fn open(path: PathBuf) -> Result<Picture, String> {
    decode(path, 0, 0)
}

fn decode(path: PathBuf, index: u32, rotation: u32) -> Result<Picture, String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let metadata = fs::metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > SOURCE_BYTES {
        return Err("Choose a regular image file no larger than 128 MiB.".into());
    }

    if metadata.len() >= 12 {
        let mut reader =
            std::io::BufReader::new(fs::File::open(&path).map_err(|error| error.to_string())?);
        let mut header = [0; 12];
        reader
            .read_exact(&mut header)
            .map_err(|error| error.to_string())?;
        if &header[..4] == b"RIFF" && &header[8..] == b"WEBP" {
            reader.rewind().map_err(|error| error.to_string())?;
            return decode_webp(reader, path, index, rotation);
        }
    }

    let embedded = png_icon(&path, index, metadata.len()).map_err(|error| error.to_string())?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Pairs with successful initialization on this worker thread.
            unsafe { CoUninitialize() };
        }
    }

    // SAFETY: This worker owns the COM apartment and all WIC interfaces. Path and pixel
    // buffers remain valid through each synchronous call. The checked byte count bounds CopyPixels.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(|error| error.to_string())?;
        let _apartment = Apartment;
        let decode_error = |error| {
            format!("Windows could not decode this image. The file may be corrupt or unsupported.\n\n{error}")
        };
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|error| format!("Windows Imaging Component is unavailable.\n\n{error}"))?;
        let (decoder, container, frames, frame_index) = if let Some((bytes, frames)) = &embedded {
            let stream = factory.CreateStream().map_err(decode_error)?;
            stream.InitializeFromMemory(bytes).map_err(decode_error)?;
            let decoder = factory
                .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)
                .map_err(decode_error)?;
            (decoder, GUID_ContainerFormatIco, *frames, 0)
        } else {
            let decoder = factory
                .CreateDecoderFromFilename(
                    PCWSTR(wide(&path).as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .map_err(decode_error)?;
            let container = decoder.GetContainerFormat().map_err(decode_error)?;
            let frames = decoder.GetFrameCount().map_err(decode_error)?;
            (decoder, container, frames, index)
        };
        let format = [
            (GUID_ContainerFormatJpeg, "JPEG"),
            (GUID_ContainerFormatPng, "PNG"),
            (GUID_ContainerFormatBmp, "BMP"),
            (GUID_ContainerFormatGif, "GIF"),
            (GUID_ContainerFormatTiff, "TIFF"),
            (GUID_ContainerFormatIco, "ICO"),
            (GUID_ContainerFormatWebp, "WebP"),
            (GUID_ContainerFormatHeif, "HEIF / AVIF"),
            (GUID_ContainerFormatDds, "DDS"),
            (GUID_ContainerFormatRaw, "Camera RAW"),
        ]
        .into_iter()
        .find(|(format, _)| *format == container)
        .map_or("Windows image codec", |(_, label)| label);
        let frame = decoder.GetFrame(frame_index).map_err(decode_error)?;
        let source: IWICBitmapSource = if rotation == 0 {
            frame.cast().map_err(decode_error)?
        } else {
            let rotate = factory.CreateBitmapFlipRotator().map_err(decode_error)?;
            rotate
                .Initialize(&frame, WICBitmapTransformOptions(rotation as i32))
                .map_err(decode_error)?;
            rotate.cast().map_err(decode_error)?
        };
        let (mut width, mut height) = (0, 0);
        source
            .GetSize(&mut width, &mut height)
            .map_err(decode_error)?;
        let size = checked_pixels(width, height)? * 4;
        let converter = factory.CreateFormatConverter().map_err(decode_error)?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(decode_error)?;
        let mut pixels = vec![0; size];
        converter
            .CopyPixels(null(), width * 4, &mut pixels)
            .map_err(decode_error)?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let background = 255 - pixel[3];
            for channel in &mut pixel[..3] {
                *channel = channel.saturating_add(background);
            }
        }
        Ok(Picture {
            path,
            width: width as i32,
            height: height as i32,
            pixels,
            format,
            index,
            frames,
            rotation,
        })
    }
}

fn name_order(left: &Path, right: &Path) -> Ordering {
    let left = left.file_name().unwrap_or_default();
    let right = right.file_name().unwrap_or_default();
    left.to_string_lossy()
        .to_lowercase()
        .cmp(&right.to_string_lossy().to_lowercase())
        .then_with(|| left.cmp(right))
}

fn neighbor(path: &Path, forward: bool) -> io::Result<PathBuf> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other("This image has no parent folder."))?;
    let (mut closest, mut wrap): (Option<PathBuf>, Option<PathBuf>) = (None, None);
    let preferred = if forward {
        Ordering::Less
    } else {
        Ordering::Greater
    };
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let candidate = entry.path();
        if candidate == path || !supported(&candidate) || entry.file_type()?.is_dir() {
            continue;
        }
        if name_order(path, &candidate) == preferred
            && closest
                .as_ref()
                .is_none_or(|current| name_order(&candidate, current) == preferred)
        {
            closest = Some(candidate.clone());
        }
        if wrap
            .as_ref()
            .is_none_or(|current| name_order(&candidate, current) == preferred)
        {
            wrap = Some(candidate);
        }
    }
    closest
        .or(wrap)
        .ok_or_else(|| io::Error::other("There are no other supported images in this folder."))
}

type ImageJob = Job<Result<Picture, String>>;

#[derive(Default)]
struct Viewer {
    picture: RefCell<Option<Picture>>,
    job: RefCell<Option<ImageJob>>,
    status: Cell<Window>,
    tools: [Cell<Window>; TOOLBAR.len()],
    info_panel: Cell<bool>,
    full: Fullscreen,
    zoom: Cell<Option<f64>>,
    pan: Cell<(i32, i32)>,
    drag: Cell<Option<(i32, i32)>>,
}

impl Viewer {
    fn begin(
        &self,
        window: Window,
        work: impl FnOnce() -> Result<Picture, String> + Send + 'static,
    ) {
        if self.job.borrow().is_some() {
            return;
        }
        match Job::start(window, work) {
            Ok(job) => {
                *self.job.borrow_mut() = Some(job);
                self.status.get().set_text("Opening image...");
            }
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn finish(&self, window: Window) {
        let result = self.job.borrow().as_ref().and_then(Job::poll);
        let Some(result) = result else { return };
        self.job.borrow_mut().take();
        match result
            .map_err(|error| error.to_string())
            .and_then(|result| result)
        {
            Ok(picture) => {
                let mut title = picture.path.file_name().unwrap_or_default().to_os_string();
                title.push(" - Feather Image");
                *self.picture.borrow_mut() = Some(picture);
                window.set_text(title);
                self.set_zoom(window, None);
            }
            Err(error) => {
                self.status(window);
                window.error(&error);
            }
        }
    }

    fn view_height(&self, window: Window) -> i32 {
        (window.client().bottom
            - self.view_top(window)
            - if self.full.active() {
                0
            } else {
                window.scale(26)
            })
        .max(0)
    }

    fn view_top(&self, window: Window) -> i32 {
        if self.full.active() {
            0
        } else {
            window.scale(49)
        }
    }

    fn layout(&self, window: Window) {
        let r = window.client();
        let visible = !self.full.active();
        let mut x = window.scale(8);
        let unit = (r.right - window.scale(58)).min(window.scale(517)).max(0);
        for (button, (_, _, width, _, _)) in self.tools.iter().zip(TOOLBAR) {
            button.get().show(visible);
            let width = width * unit / 517;
            button
                .get()
                .place(x, window.scale(8), width, window.scale(32));
            x += width + window.scale(4);
        }
        self.status.get().show(visible);
        self.status.get().place(
            window.scale(10),
            r.bottom - window.scale(22),
            r.right - window.scale(20),
            window.scale(22),
        );
        window.invalidate();
        self.status(window);
    }

    fn scale(&self, window: Window, picture: &Picture) -> f64 {
        self.zoom.get().unwrap_or_else(|| {
            (f64::from(window.client().right) / f64::from(picture.width))
                .min(f64::from(self.view_height(window)) / f64::from(picture.height))
                .clamp(0.001, 1.0)
        })
    }

    fn status(&self, window: Window) {
        let value = self.picture.borrow().as_ref().map_or_else(
            || "Open an image or drop one here.".to_string(),
            |picture| {
                let zoom = self.scale(window, picture) * 100.0;
                let frame = if picture.frames > 1 {
                    format!("    Frame {} / {}", picture.index + 1, picture.frames)
                } else {
                    String::new()
                };
                if self.info_panel.get() {
                    format!(
                        "{}    {} × {} px    {:.0}%{frame}",
                        picture.format, picture.width, picture.height, zoom
                    )
                } else if self.zoom.get().is_none() {
                    format!("Fit to window    {:.0}%{frame}", zoom)
                } else {
                    format!("{:.0}%    Drag to pan{frame}", zoom)
                }
            },
        );
        self.status.get().set_text(value);
    }

    fn set_zoom(&self, window: Window, zoom: Option<f64>) {
        self.zoom.set(zoom);
        self.pan.set((0, 0));
        window.invalidate();
        self.status(window);
    }

    fn change_zoom(&self, window: Window, factor: f64) {
        let zoom = self
            .picture
            .borrow()
            .as_ref()
            .map(|pic| (self.scale(window, pic) * factor).clamp(0.001, 8.0));
        if zoom.is_some() {
            self.set_zoom(window, zoom);
        }
    }

    fn paint(&self, window: Window) {
        // SAFETY: BeginPaint/EndPaint are paired during WM_PAINT. The DIB header and pixel
        // buffer describe the same checked 32-bit image. The DC never escapes this message.
        unsafe {
            let mut paint = std::mem::zeroed();
            let dc = BeginPaint(window.raw(), &mut paint);
            let area = self.view_height(window);
            let top = self.view_top(window);
            IntersectClipRect(dc, 0, top, window.client().right, top + area);
            paint_canvas(dc, &paint.rcPaint);
            if let Some(pic) = self.picture.borrow().as_ref() {
                let scale = self.scale(window, pic);
                let width = ((f64::from(pic.width) * scale).round() as i32).max(1);
                let height = ((f64::from(pic.height) * scale).round() as i32).max(1);
                let (x, y) = self.pan.get();
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: pic.width,
                        biHeight: -pic.height,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..std::mem::zeroed()
                    },
                    ..std::mem::zeroed()
                };
                SetStretchBltMode(dc, HALFTONE);
                SetBrushOrgEx(dc, 0, 0, null_mut());
                StretchDIBits(
                    dc,
                    (window.client().right - width) / 2 + x,
                    top + (area - height) / 2 + y,
                    width,
                    height,
                    0,
                    0,
                    pic.width,
                    pic.height,
                    pic.pixels.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
            EndPaint(window.raw(), &paint);
        }
    }

    fn command(&self, window: Window, id: u16) {
        match id {
            OPEN if self.job.borrow().is_none() => {
                let filter = wide("Images\0*.jpg;*.jpeg;*.png;*.gif;*.bmp;*.tif;*.tiff;*.ico;*.webp;*.avif;*.heif;*.heic\0All files\0*.*\0\0");
                match window.file_dialog(false, &filter, None, None) {
                    Ok(Some(path)) => self.begin(window, move || open(path)),
                    Ok(None) => {}
                    Err(error) => window.error(&error.to_string()),
                }
            }
            PREVIOUS | NEXT => {
                let path = self
                    .picture
                    .borrow()
                    .as_ref()
                    .map(|picture| picture.path.clone());
                if let Some(path) = path {
                    self.begin(window, move || {
                        neighbor(&path, id == NEXT)
                            .map_err(|error| error.to_string())
                            .and_then(open)
                    });
                }
            }
            FIT => self.set_zoom(window, None),
            ACTUAL => self.set_zoom(window, Some(1.0)),
            ZOOM_IN => self.change_zoom(window, 1.25),
            ZOOM_OUT => self.change_zoom(window, 0.8),
            ROTATE | FRAME_BACK | FRAME_NEXT => {
                let request = self.picture.borrow().as_ref().map(|picture| {
                    let index = match id {
                        FRAME_BACK => picture.index.checked_sub(1).unwrap_or(picture.frames - 1),
                        FRAME_NEXT => (picture.index + 1) % picture.frames,
                        _ => picture.index,
                    };
                    (
                        picture.path.clone(),
                        index,
                        (picture.rotation + u32::from(id == ROTATE)) % 4,
                    )
                });
                if let Some((path, index, rotation)) = request {
                    self.begin(window, move || decode(path, index, rotation));
                }
            }
            INFO => {
                self.info_panel.set(!self.info_panel.get());
                self.status(window);
            }
            FULL => {
                self.full.toggle(window);
                self.layout(window);
            }
            DEFAULT => default_apps(window, Some(FileApp::Image)),
            EXIT => window.close(),
            _ => {}
        }
    }
}

impl App for Viewer {
    fn min_size(&self) -> (i32, i32) {
        (590, 300)
    }

    fn message(&self, window: Window, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                menus(
                    window,
                    &[
                        (
                            "&File",
                            &[
                                (OPEN, "&Open...\tCtrl+O"),
                                (DEFAULT, "Set as &default..."),
                                (EXIT, "E&xit"),
                            ],
                        ),
                        (
                            "&View",
                            &[
                                (FIT, "&Fit to Window\t0"),
                                (ACTUAL, "&Actual Size\t1"),
                                (ZOOM_IN, "Zoom &In\t+"),
                                (ZOOM_OUT, "Zoom &Out\t-"),
                                (ROTATE, "&Rotate right\tR"),
                                (INFO, "Image &info\tI"),
                                (FULL, "&Fullscreen\tF11"),
                            ],
                        ),
                        (
                            "&Go",
                            &[
                                (PREVIOUS, "&Previous Image\tLeft"),
                                (NEXT, "&Next Image\tRight"),
                                (FRAME_BACK, "Previous frame\tPage Up"),
                                (FRAME_NEXT, "Next frame\tPage Down"),
                            ],
                        ),
                    ],
                );
                self.status
                    .set(window.child("STATIC", "Open an image or drop one here.", 0, 0, 0));
                for (button, (id, label, _, icon, style)) in self.tools.iter().zip(TOOLBAR) {
                    button.set(window.button(label, id, icon, style));
                }
                window.accept_drops();
                if let Some(path) = std::env::args_os().nth(1) {
                    self.begin(window, move || open(path.into()));
                }
            }
            WM_SIZE => self.layout(window),
            WM_COMMAND => self.command(window, low(w)),
            WM_WORK => self.finish(window),
            WM_PAINT => self.paint(window),
            WM_DROPFILES => {
                // SAFETY: WM_DROPFILES supplies an owned HDROP handle.
                if let Some(path) = unsafe { dropped_file(w) } {
                    self.begin(window, move || open(path));
                }
            }
            WM_MOUSEWHEEL => self.change_zoom(window, if high(w) as i16 > 0 { 1.25 } else { 0.8 }),
            WM_LBUTTONDOWN => {
                if self.picture.borrow().is_some() {
                    self.drag.set(Some((
                        i32::from(low(l as usize) as i16),
                        i32::from(high(l as usize) as i16),
                    )));
                    window.capture_mouse(true);
                }
            }
            WM_MOUSEMOVE => {
                if let Some((old_x, old_y)) = self.drag.get() {
                    let x = i32::from(low(l as usize) as i16);
                    let y = i32::from(high(l as usize) as i16);
                    self.drag.set(Some((x, y)));
                    let (pan_x, pan_y) = self.pan.get();
                    self.pan.set((
                        (pan_x + x - old_x).clamp(-262144, 262144),
                        (pan_y + y - old_y).clamp(-262144, 262144),
                    ));
                    window.invalidate();
                }
            }
            WM_LBUTTONUP => {
                if self.drag.take().is_some() {
                    window.capture_mouse(false);
                }
            }
            WM_CAPTURECHANGED => self.drag.set(None),
            _ => return None,
        }
        Some(0)
    }

    fn key(&self, window: Window, key: u16) -> bool {
        let id = match key {
            0x4F if key_down(VK_CONTROL) => OPEN,
            VK_LEFT => PREVIOUS,
            VK_RIGHT => NEXT,
            0x30 => FIT,
            0x31 => ACTUAL,
            0x52 => ROTATE,
            0x49 => INFO,
            0x7A => FULL,
            VK_ESCAPE if self.full.active() => FULL,
            0x21 => FRAME_BACK,
            0x22 => FRAME_NEXT,
            0x6B | 0xBB => ZOOM_IN,
            0x6D | 0xBD => ZOOM_OUT,
            _ => return false,
        };
        self.command(window, id);
        true
    }
}

pub fn run() {
    feather_native::run(Brand::Image, "Feather Image", 900, 650, Viewer::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wic_baseline_and_multi_frame_decode() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/formats");
        for (filename, frame_count) in [
            ("picture.png", 1),
            ("picture.ico", 1),
            ("picture.webp", 1),
            ("animated.webp", 2),
            ("pages.gif", 2),
            ("pages.tiff", 2),
        ] {
            let picture =
                open(root.join(filename)).unwrap_or_else(|error| panic!("{filename}: {error}"));
            assert!(picture.width > 0 && picture.height > 0);
            if frame_count == 2 {
                assert_eq!(picture.frames, frame_count);
                let later = decode(root.join(filename), 1, 1).unwrap();
                assert_ne!(picture.pixels, later.pixels);
            }
            println!(
                "WIC required {filename}: {} frames, {}",
                picture.frames, picture.format
            );
        }
        for filename in [
            "picture.avif",
            "picture.heic",
            "picture.jxl",
            "picture.tga",
            "picture.dds",
            "picture-bc1.dds",
            "picture.svg",
        ] {
            match open(root.join(filename)) {
                Ok(picture) => println!(
                    "WIC optional {filename}: decoded {} × {} ({})",
                    picture.width, picture.height, picture.format
                ),
                Err(error) => println!(
                    "WIC optional {filename}: unavailable ({})",
                    error.lines().next().unwrap_or_default()
                ),
            }
        }
    }
}
