use feather_native::*;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows::core::PCWSTR;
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
const PIXEL_BYTES: usize = 96 * 1024 * 1024;
const SOURCE_BYTES: u64 = 128 * 1024 * 1024;

struct Picture {
    path: PathBuf,
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["jpg", "jpeg", "png", "bmp"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        })
}

fn open(path: PathBuf) -> Result<Picture, String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    if !supported(&path) {
        return Err("Choose a JPEG, PNG, or BMP image.".into());
    }
    let metadata = fs::metadata(&path).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > SOURCE_BYTES {
        return Err("Choose a regular image file no larger than 128 MiB.".into());
    }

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
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide(&path).as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(decode_error)?;
        let container = decoder.GetContainerFormat().map_err(decode_error)?;
        if ![
            GUID_ContainerFormatJpeg,
            GUID_ContainerFormatPng,
            GUID_ContainerFormatBmp,
        ]
        .contains(&container)
        {
            return Err("Choose an image encoded as JPEG, PNG, or BMP.".into());
        }
        let frame = decoder.GetFrame(0).map_err(decode_error)?;
        let (mut width, mut height) = (0, 0);
        frame
            .GetSize(&mut width, &mut height)
            .map_err(decode_error)?;
        let size = u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(4);
        if size == 0 || size > PIXEL_BYTES as u64 || width > 32768 || height > 32768 {
            return Err("The image exceeds the viewer's 96 MiB decoded pixel limit or 32,768-pixel side limit.".into());
        }
        let converter = factory.CreateFormatConverter().map_err(decode_error)?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(decode_error)?;
        let mut pixels = vec![0; size as usize];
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
        (window.client().bottom - window.scale(24)).max(0)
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
                format!(
                    "{} × {} px    {:.0}%{}",
                    picture.width,
                    picture.height,
                    self.scale(window, picture) * 100.0,
                    if self.zoom.get().is_none() {
                        "    Fit to window"
                    } else {
                        "    Drag to pan"
                    }
                )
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
            IntersectClipRect(dc, 0, 0, window.client().right, area);
            FillRect(dc, &paint.rcPaint, GetSysColorBrush(COLOR_WINDOW));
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
                    (area - height) / 2 + y,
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
                let filter = wide("Images\0*.jpg;*.jpeg;*.png;*.bmp\0All files\0*.*\0\0");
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
            EXIT => window.close(),
            _ => {}
        }
    }
}

impl App for Viewer {
    fn message(&self, window: Window, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                menus(
                    window,
                    &[
                        ("&File", &[(OPEN, "&Open...\tCtrl+O"), (EXIT, "E&xit")]),
                        (
                            "&View",
                            &[
                                (FIT, "&Fit to Window\t0"),
                                (ACTUAL, "&Actual Size\t1"),
                                (ZOOM_IN, "Zoom &In\t+"),
                                (ZOOM_OUT, "Zoom &Out\t-"),
                            ],
                        ),
                        (
                            "&Go",
                            &[
                                (PREVIOUS, "&Previous Image\tLeft"),
                                (NEXT, "&Next Image\tRight"),
                            ],
                        ),
                    ],
                );
                self.status
                    .set(window.child("STATIC", "Open an image or drop one here.", 0, 0, 0));
                // SAFETY: The live main window accepts shell drop messages.
                unsafe { DragAcceptFiles(window.raw(), 1) };
                if let Some(path) = std::env::args_os().nth(1) {
                    self.begin(window, move || open(path.into()));
                }
            }
            WM_SIZE => {
                self.status.get().place(
                    window.scale(8),
                    self.view_height(window),
                    window.client().right,
                    window.scale(24),
                );
                window.invalidate();
                self.status(window);
            }
            WM_COMMAND => self.command(window, low(w)),
            WM_WORK => self.finish(window),
            WM_PAINT => self.paint(window),
            WM_DROPFILES => {
                // SAFETY: WM_DROPFILES transfers ownership of HDROP. The buffer includes a NUL
                // slot and DragFinish releases the handle once on every path.
                let path = unsafe {
                    let drop = w as _;
                    let len = DragQueryFileW(drop, 0, null_mut(), 0);
                    let mut name = vec![0; len as usize + 1];
                    let copied = DragQueryFileW(drop, 0, name.as_mut_ptr(), name.len() as u32);
                    DragFinish(drop);
                    use std::os::windows::ffi::OsStringExt;
                    (copied != 0).then(|| {
                        PathBuf::from(std::ffi::OsString::from_wide(&name[..copied as usize]))
                    })
                };
                if let Some(path) = path {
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
            0x6B | 0xBB => ZOOM_IN,
            0x6D | 0xBD => ZOOM_OUT,
            _ => return false,
        };
        self.command(window, id);
        true
    }
}

pub fn run() {
    feather_native::run("Feather Image", 900, 650, Viewer::default());
}
