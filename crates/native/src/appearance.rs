use crate::*;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass,
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub surface: u32,
    pub canvas: u32,
    pub text: u32,
    pub border: u32,
    pub hover: u32,
    pub accent: u32,
}

const fn rgb(red: u8, green: u8, blue: u8) -> u32 {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

fn mix(color: u32, background: u32) -> u32 {
    let a = color.to_le_bytes();
    let b = background.to_le_bytes();
    let channel = |index: usize| ((u16::from(a[index]) * 7 + u16::from(b[index])) / 8) as u8;
    rgb(channel(0), channel(1), channel(2))
}

const LIGHT: Palette = Palette {
    surface: rgb(243, 246, 245),
    canvas: rgb(255, 255, 255),
    text: rgb(23, 45, 50),
    border: rgb(174, 193, 189),
    hover: rgb(220, 241, 235),
    accent: rgb(0, 100, 84),
};
const DARK: Palette = Palette {
    surface: rgb(26, 34, 36),
    canvas: rgb(19, 26, 28),
    text: rgb(235, 244, 241),
    border: rgb(94, 123, 122),
    hover: rgb(38, 65, 64),
    accent: rgb(116, 221, 193),
};
static THEME: AtomicU8 = AtomicU8::new(0);

pub fn palette() -> Palette {
    let theme = THEME.load(Ordering::Relaxed);
    let mut result = match theme {
        1 => DARK,
        2 => {
            // SAFETY: These are standard system color indices.
            unsafe {
                Palette {
                    surface: GetSysColor(COLOR_BTNFACE),
                    canvas: GetSysColor(COLOR_WINDOW),
                    text: GetSysColor(COLOR_BTNTEXT),
                    border: GetSysColor(COLOR_WINDOWTEXT),
                    hover: GetSysColor(COLOR_BTNFACE),
                    accent: GetSysColor(COLOR_HIGHLIGHT),
                }
            }
        }
        _ => LIGHT,
    };
    if theme != 2 {
        let colors = [
            (
                rgb(49, 89, 190),
                rgb(154, 185, 255),
                rgb(226, 236, 255),
                rgb(44, 58, 89),
            ),
            (
                rgb(0, 111, 97),
                rgb(113, 225, 199),
                rgb(220, 244, 238),
                rgb(36, 67, 64),
            ),
            (
                rgb(131, 77, 12),
                rgb(250, 198, 117),
                rgb(253, 239, 213),
                rgb(76, 57, 34),
            ),
            (
                rgb(104, 68, 185),
                rgb(198, 172, 253),
                rgb(239, 231, 254),
                rgb(62, 49, 88),
            ),
            (
                rgb(20, 108, 94),
                rgb(125, 222, 194),
                rgb(222, 246, 235),
                rgb(42, 67, 62),
            ),
        ];
        let (light, dark, light_hover, dark_hover) =
            colors[usize::from(BRAND.load(Ordering::Relaxed))];
        (result.accent, result.hover) = if theme == 1 {
            (dark, dark_hover)
        } else {
            (light, light_hover)
        };
    }
    result
}

fn brush(canvas: bool) -> HBRUSH {
    static BRUSHES: [OnceLock<usize>; 4] = [const { OnceLock::new() }; 4];
    let theme = THEME.load(Ordering::Relaxed);
    // SAFETY: System brushes are borrowed and fixed-color brushes live for the process.
    unsafe {
        if theme == 2 {
            return GetSysColorBrush(if canvas { COLOR_WINDOW } else { COLOR_BTNFACE });
        }
        let colors = palette();
        *BRUSHES[usize::from(theme) * 2 + usize::from(canvas)].get_or_init(|| {
            CreateSolidBrush(if canvas {
                colors.canvas
            } else {
                colors.surface
            }) as usize
        }) as _
    }
}

pub fn refresh_theme(window: Window) {
    // SAFETY: The Windows settings APIs write only to their typed, writable output storage.
    unsafe {
        let mut contrast = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            dwFlags: 0,
            lpszDefaultScheme: null_mut(),
        };
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&mut contrast as *mut HIGHCONTRASTW).cast(),
            0,
        );
        let mut light = 1u32;
        let mut bytes = 4;
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(),
            wide("AppsUseLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut bytes,
        );
        let high_contrast = contrast.dwFlags & HCF_HIGHCONTRASTON != 0;
        THEME.store(
            if high_contrast {
                2
            } else {
                u8::from(light == 0)
            },
            Ordering::Relaxed,
        );
        if !window.raw().is_null() {
            let dark_frame = i32::from(!high_contrast && light == 0);
            DwmSetWindowAttribute(window.raw(), 20, (&dark_frame as *const i32).cast(), 4);
            RedrawWindow(
                window.raw(),
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
        }
    }
}

pub(crate) fn system_font(dpi: u32) -> HFONT {
    static FONTS: OnceLock<Mutex<std::collections::BTreeMap<u32, usize>>> = OnceLock::new();
    let mut fonts = FONTS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: NONCLIENTMETRICSW is filled by SPI, and message fonts live for the process.
    unsafe {
        *fonts.entry(dpi).or_insert_with(|| {
            let mut metric: NONCLIENTMETRICSW = std::mem::zeroed();
            metric.cbSize = std::mem::size_of_val(&metric) as u32;
            if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metric.cbSize,
                (&mut metric as *mut NONCLIENTMETRICSW).cast(),
                0,
                dpi,
            ) != 0
            {
                let font = CreateFontIndirectW(&metric.lfMessageFont);
                if !font.is_null() {
                    return font as usize;
                }
            }
            GetStockObject(DEFAULT_GUI_FONT) as usize
        }) as _
    }
}

#[derive(Clone, Copy)]
pub enum Brand {
    Text,
    Image,
    Files,
    Media,
    Setup,
}

static BRAND: AtomicU8 = AtomicU8::new(4);

impl Brand {
    pub(crate) fn activate(self) -> HICON {
        BRAND.store(self as u8, Ordering::Relaxed);
        match self {
            Self::Text => Icon::AppText,
            Self::Image => Icon::AppImage,
            Self::Files => Icon::AppFiles,
            Self::Media => Icon::AppMedia,
            Self::Setup => Icon::AppSetup,
        }
        .handle(None)
    }
}

pub(crate) unsafe extern "system" fn scale_child(hwnd: HWND, dpi: LPARAM) -> i32 {
    // SAFETY: EnumChildWindows passes a live child and the new parent's DPI as scalar data.
    unsafe { SendMessageW(hwnd, WM_SETFONT, system_font(dpi as u32) as usize, 1) };
    1
}

pub(crate) fn watch_button(button: Window, art: usize) {
    // SAFETY: Both subclass callbacks and button messages run on this UI thread.
    unsafe { SetWindowSubclass(button.raw(), Some(button_proc), 1, art) };
}

unsafe extern "system" fn button_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: The subclass is installed on the owning thread and removed during destruction.
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tracking);
                InvalidateRect(hwnd, null(), 0);
            }
            WM_MOUSELEAVE => {
                InvalidateRect(hwnd, null(), 0);
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(button_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(crate) unsafe fn theme_message(
    window: Window,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> Option<LRESULT> {
    // SAFETY: Invoked only from the main window procedure. Windows supplies the DC,
    // DRAWITEMSTRUCT and buffers for their respective messages.
    unsafe {
        match msg {
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                refresh_theme(window);
                None
            }
            WM_ERASEBKGND => {
                FillRect(w as _, &window.client(), brush(false));
                Some(1)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let canvas = !matches!(msg, WM_CTLCOLORSTATIC | WM_CTLCOLORBTN);
                let colors = palette();
                let disabled = msg == WM_CTLCOLORBTN
                    && GetWindowLongPtrW(l as _, GWL_STYLE) as u32 & WS_DISABLED != 0;
                let text = if disabled {
                    if THEME.load(Ordering::Relaxed) == 2 {
                        GetSysColor(COLOR_GRAYTEXT)
                    } else {
                        colors.border
                    }
                } else {
                    colors.text
                };
                SetTextColor(w as _, text);
                SetBkColor(
                    w as _,
                    if canvas {
                        colors.canvas
                    } else {
                        colors.surface
                    },
                );
                Some(brush(canvas) as isize)
            }
            WM_DRAWITEM if w != 0 && l != 0 => {
                let item = &*(l as *const DRAWITEMSTRUCT);
                if item.CtlType != ODT_BUTTON {
                    return None;
                }
                let colors = palette();
                let mut cursor = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cursor);
                ScreenToClient(item.hwndItem, &mut cursor);
                let focused = item.itemState & ODS_FOCUS != 0;
                let pressed = item.itemState & ODS_SELECTED != 0;
                let disabled = item.itemState & ODS_DISABLED != 0;
                let hovered = !disabled && PtInRect(&item.rcItem, cursor) != 0;
                let dpi = GetDpiForWindow(item.hwndItem).max(96);
                let scale = |units: i32| (units * dpi as i32 + 48) / 96;
                let mut art = 0;
                GetWindowSubclass(item.hwndItem, Some(button_proc), 1, &mut art);
                let icon = (art & 255)
                    .checked_sub(1)
                    .and_then(|index| Icon::ALL.get(index));
                let style = art >> 8;
                let theme = THEME.load(Ordering::Relaxed);
                let primary = style == ButtonStyle::Primary as usize && !disabled && theme != 2;
                let fill = if primary {
                    if pressed || hovered {
                        mix(colors.accent, colors.surface)
                    } else {
                        colors.accent
                    }
                } else if pressed || hovered {
                    colors.hover
                } else {
                    colors.canvas
                };
                let ink = if disabled {
                    GetSysColor(COLOR_GRAYTEXT)
                } else if primary {
                    if theme == 1 {
                        DARK.canvas
                    } else {
                        LIGHT.canvas
                    }
                } else {
                    colors.text
                };
                FillRect(item.hDC, &item.rcItem, brush(false));
                let surface = CreateSolidBrush(fill);
                let border = CreatePen(
                    PS_SOLID,
                    1,
                    if primary || pressed || focused || hovered {
                        colors.accent
                    } else {
                        colors.border
                    },
                );
                let old_brush = SelectObject(item.hDC, surface);
                let old_pen = SelectObject(item.hDC, border);
                let mut rect = item.rcItem;
                let radius = if theme == 2 { 0 } else { scale(12) };
                RoundRect(
                    item.hDC,
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    radius,
                    radius,
                );
                SelectObject(item.hDC, old_brush);
                SelectObject(item.hDC, old_pen);
                DeleteObject(surface);
                DeleteObject(border);
                let mut title = [0u16; 512];
                let length = GetWindowTextW(item.hwndItem, title.as_mut_ptr(), title.len() as i32);
                SetBkMode(item.hDC, TRANSPARENT as i32);
                SetTextColor(item.hDC, ink);
                let old = SelectObject(item.hDC, system_font(dpi));
                let size = scale(16);
                let gap = scale(6);
                if let Some(icon) = icon {
                    let width = rect.right - rect.left;
                    let center = style == ButtonStyle::IconOnly as usize;
                    let mut text = std::mem::zeroed();
                    GetTextExtentPoint32W(item.hDC, title.as_ptr(), length, &mut text);
                    let left = rect.left
                        + if center {
                            (width - size) / 2
                        } else {
                            ((width - size - gap - text.cx) / 2).max(scale(6))
                        };
                    DrawIconEx(
                        item.hDC,
                        left,
                        rect.top + (rect.bottom - rect.top - size) / 2,
                        icon.handle(Some(ink)),
                        size,
                        size,
                        0,
                        null_mut(),
                        DI_NORMAL,
                    );
                    rect.left = left + size + gap;
                    rect.right -= scale(5);
                }
                if style != ButtonStyle::IconOnly as usize {
                    DrawTextW(
                        item.hDC,
                        title.as_mut_ptr(),
                        length,
                        &mut rect,
                        (if icon.is_some() { DT_LEFT } else { DT_CENTER })
                            | DT_VCENTER
                            | DT_SINGLELINE
                            | DT_END_ELLIPSIS
                            | DT_NOPREFIX,
                    );
                }
                SelectObject(item.hDC, old);
                if focused {
                    rect = item.rcItem;
                    InflateRect(&mut rect, -3, -3);
                    DrawFocusRect(item.hDC, &rect);
                }
                Some(1)
            }
            _ => None,
        }
    }
}

/// # Safety
/// The caller must pass a live device context for the current thread.
pub unsafe fn paint_canvas(dc: HDC, area: &RECT) {
    // SAFETY: Callers pass the paint DC obtained for their client area.
    unsafe { FillRect(dc, area, brush(true)) };
}

#[derive(Default)]
pub struct Fullscreen(std::cell::Cell<Option<(RECT, i32, HMENU)>>);

impl Fullscreen {
    pub fn active(&self) -> bool {
        self.0.get().is_some()
    }

    pub fn toggle(&self, window: Window) {
        // SAFETY: A fullscreen transition changes only this UI thread's top-level window.
        unsafe {
            let hwnd = window.raw();
            let (rect, style) = if let Some((rect, style, menu)) = self.0.take() {
                SetMenu(hwnd, menu);
                (rect, style)
            } else {
                let mut previous: RECT = std::mem::zeroed();
                let mut monitor: MONITORINFO = std::mem::zeroed();
                monitor.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                let display = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                if GetWindowRect(hwnd, &mut previous) == 0
                    || GetMonitorInfoW(display, &mut monitor) == 0
                {
                    return;
                }
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                let menu = GetMenu(hwnd);
                SetMenu(hwnd, null_mut());
                self.0.set(Some((previous, style, menu)));
                (
                    monitor.rcMonitor,
                    (style as u32 & !WS_OVERLAPPEDWINDOW) as i32,
                )
            };
            SetWindowLongW(hwnd, GWL_STYLE, style);
            SetWindowPos(
                hwnd,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }
}

impl Drop for Fullscreen {
    fn drop(&mut self) {
        if let Some((_, _, menu)) = self.0.take() {
            // SAFETY: The detached menu is owned by Fullscreen until it is reattached.
            unsafe {
                DestroyMenu(menu);
            }
        }
    }
}

pub fn popup(window: Window, anchor: Window, items: &[(u16, &str, bool)]) -> Option<u16> {
    // SAFETY: The popup owns copied labels and is destroyed after the synchronous UI selection.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for &(id, label, selected) in items {
            AppendMenuW(
                menu,
                MF_STRING | if selected { MF_CHECKED } else { 0 },
                id.into(),
                wide(label).as_ptr(),
            );
        }
        let mut rect = std::mem::zeroed();
        let selection = if GetWindowRect(anchor.raw(), &mut rect) != 0 {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN,
                rect.left,
                rect.bottom,
                0,
                window.raw(),
                null(),
            ) as u16
        } else {
            0
        };
        DestroyMenu(menu);
        (selection != 0).then_some(selection)
    }
}
