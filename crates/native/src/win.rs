use crate::FileApp;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
pub use windows_sys::Win32::System::SystemServices::{SS_BLACKRECT, SS_CENTER};

pub use windows_sys::Win32::Foundation::{LPARAM, LRESULT, RECT, WPARAM};
pub use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::*;
pub use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus};
pub use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
};
pub use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, RemoveWindowSubclass,
    SetWindowSubclass,
};
pub use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_WORK: u32 = WM_APP + 1;
pub const TBM_GETPOS: u32 = WM_USER;

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub fn low(value: usize) -> u16 {
    value as u16
}

pub fn high(value: usize) -> u16 {
    (value >> 16) as u16
}

pub fn key_down(key: u16) -> bool {
    // SAFETY: GetKeyState accepts any virtual-key code and does not dereference pointers.
    unsafe { GetKeyState(i32::from(key)) < 0 }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Window(isize);

impl Window {
    pub fn raw(self) -> *mut std::ffi::c_void {
        self.0 as _
    }

    pub fn focus(self) {
        // SAFETY: Win32 validates the handle. Focus changes only on the owning UI thread.
        unsafe { SetFocus(self.raw()) };
    }

    pub fn capture_mouse(self, capture: bool) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
        // SAFETY: Called by the window's UI thread in response to its own mouse messages.
        unsafe {
            if capture {
                SetCapture(self.raw());
            } else {
                ReleaseCapture();
            }
        }
    }

    pub fn has_focus(self) -> bool {
        // SAFETY: GetFocus reads the current thread's focus.
        unsafe { GetFocus() == self.raw() }
    }

    pub fn child(self, class: &str, title: &str, id: u16, style: u32, ex_style: u32) -> Self {
        // SAFETY: Strings are NUL-terminated and live through creation. The parent owns the child.
        unsafe {
            let push = class == "BUTTON" && style & BS_TYPEMASK as u32 == BS_PUSHBUTTON as u32;
            let style = if push {
                style | BS_OWNERDRAW as u32
            } else {
                style
            };
            let child = Self(CreateWindowExW(
                ex_style,
                wide(class).as_ptr(),
                wide(title).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                0,
                0,
                0,
                0,
                self.raw(),
                usize::from(id) as _,
                GetModuleHandleW(null()),
                null(),
            ) as isize);
            child.send(
                WM_SETFONT,
                crate::appearance::system_font(self.dpi()) as usize,
                1,
            );
            if class == "BUTTON" && style & BS_TYPEMASK as u32 == BS_AUTOCHECKBOX as u32 {
                SetWindowTheme(child.raw(), wide("").as_ptr(), wide("").as_ptr());
            }
            if push {
                crate::appearance::watch_button(child, 0);
            }
            child
        }
    }

    pub fn button(
        self,
        title: &str,
        id: u16,
        icon: crate::Icon,
        style: crate::ButtonStyle,
    ) -> Self {
        let child = self.child("BUTTON", title, id, WS_TABSTOP, 0);
        child.set_button_art(icon, style);
        child
    }

    pub fn set_button_art(self, icon: crate::Icon, style: crate::ButtonStyle) {
        crate::appearance::watch_button(self, (icon as usize + 1) | ((style as usize) << 8));
        self.invalidate();
    }

    pub fn send(self, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: The safe interface is only for messages carrying scalar arguments, enforced below.
        assert!(matches!(
            message,
            WM_SETFONT
                | EM_SETLIMITTEXT
                | EM_SETSEL
                | EM_SCROLLCARET
                | EM_SETMODIFY
                | WM_UNDO
                | WM_CUT
                | WM_COPY
                | WM_PASTE
                | LB_RESETCONTENT
                | LB_GETCURSEL
                | LB_SETCURSEL
                | LB_SETCOUNT
                | WM_SETREDRAW
                | TBM_SETPOS
                | TBM_GETPOS
                | TBM_SETLINESIZE
                | TBM_SETPAGESIZE
                | TBM_SETRANGEMAX
                | TBM_SETRANGEMIN
                | EM_GETMODIFY
                | EM_GETLINECOUNT
                | EM_LINEFROMCHAR
                | EM_LINEINDEX
                | EM_SETMARGINS
                | EM_SETREADONLY
        ));
        // SAFETY: These synchronous messages use integers or OS-managed handles.
        unsafe { SendMessageW(self.raw(), message, w, l) }
    }

    pub fn text(self) -> Vec<u16> {
        // SAFETY: The allocated buffer is writable, and both calls run on the window thread.
        unsafe {
            let mut value = vec![0; GetWindowTextLengthW(self.raw()) as usize + 1];
            let length = GetWindowTextW(self.raw(), value.as_mut_ptr(), value.len() as i32);
            value.truncate(length as usize);
            value
        }
    }

    pub fn set_text(self, text: impl AsRef<OsStr>) {
        // SAFETY: Win32 copies the string before returning.
        unsafe { SetWindowTextW(self.raw(), wide(text).as_ptr()) };
    }

    pub fn selection(self) -> (usize, usize) {
        let (mut start, mut end) = (0u32, 0u32);
        // SAFETY: EM_GETSEL writes to two live u32 values.
        unsafe {
            SendMessageW(
                self.raw(),
                EM_GETSEL,
                (&mut start as *mut u32) as _,
                (&mut end as *mut u32) as _,
            )
        };
        (start as usize, end as usize)
    }

    pub fn enable(self, enabled: bool) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
        // SAFETY: The handle identifies a control owned by the UI thread.
        unsafe { EnableWindow(self.raw(), enabled.into()) };
    }

    pub fn place(self, x: i32, y: i32, width: i32, height: i32) {
        // SAFETY: Win32 validates the handle and sizes, and the window is on this UI thread.
        unsafe { MoveWindow(self.raw(), x, y, width.max(0), height.max(0), 1) };
    }

    pub fn client(self) -> RECT {
        // SAFETY: GetClientRect receives valid writable RECT storage.
        unsafe {
            let mut rect = std::mem::zeroed();
            GetClientRect(self.raw(), &mut rect);
            rect
        }
    }

    pub(crate) fn dpi(self) -> u32 {
        // SAFETY: GetDpiForWindow returns zero for invalid window handles.
        unsafe { GetDpiForWindow(self.raw()) }.max(96)
    }

    pub fn scale(self, units: i32) -> i32 {
        (units * self.dpi() as i32 + 48) / 96
    }

    pub fn invalidate(self) {
        // SAFETY: Passing no RECT invalidates the entire client area.
        unsafe { InvalidateRect(self.raw(), null(), 1) };
    }

    pub fn close(self) {
        self.post(WM_CLOSE);
    }

    pub fn post(self, message: u32) {
        assert!(matches!(message, WM_CLOSE | WM_WORK));
        // SAFETY: The posted messages carry no pointers and may be sent from worker threads.
        unsafe { PostMessageW(self.raw(), message, 0, 0) };
    }

    pub fn error(self, text: &str) {
        self.message(text, "Feather", MB_OK | MB_ICONERROR);
    }

    pub fn message(self, text: &str, caption: &str, flags: u32) -> i32 {
        // SAFETY: The strings live for the duration of the modal dialog.
        unsafe {
            MessageBoxW(
                self.raw(),
                wide(text).as_ptr(),
                wide(caption).as_ptr(),
                flags,
            )
        }
    }

    pub fn file_dialog(
        self,
        save: bool,
        filter: &[u16],
        extension: Option<&str>,
        suggested: Option<&OsStr>,
    ) -> io::Result<Option<PathBuf>> {
        let mut buffer = vec![0u16; 32768];
        if let Some(name) = suggested {
            let name = wide(name);
            if name.len() < buffer.len() {
                buffer[..name.len()].copy_from_slice(&name);
            }
        }
        let extension = extension.map(wide);
        // SAFETY: OPENFILENAMEW contains live buffers. The filter must end in two NULs.
        assert!(filter.ends_with(&[0, 0]));
        unsafe {
            let mut dialog = OPENFILENAMEW {
                lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
                hwndOwner: self.raw(),
                lpstrFilter: filter.as_ptr(),
                lpstrFile: buffer.as_mut_ptr(),
                nMaxFile: buffer.len() as u32,
                lpstrDefExt: extension.as_ref().map_or(null(), |value| value.as_ptr()),
                Flags: OFN_EXPLORER
                    | OFN_NOCHANGEDIR
                    | OFN_PATHMUSTEXIST
                    | if save {
                        OFN_OVERWRITEPROMPT
                    } else {
                        OFN_FILEMUSTEXIST
                    },
                ..std::mem::zeroed()
            };
            let ok = if save {
                GetSaveFileNameW(&mut dialog)
            } else {
                GetOpenFileNameW(&mut dialog)
            };
            if ok != 0 {
                let end = buffer
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(buffer.len());
                Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..end]))))
            } else {
                let error = CommDlgExtendedError();
                if error == 0 {
                    Ok(None)
                } else {
                    Err(io::Error::other(format!(
                        "Windows file dialog error 0x{error:04X}"
                    )))
                }
            }
        }
    }
}

pub fn replace_file(source: &Path, target: &Path) -> io::Result<()> {
    // SAFETY: Both NUL-terminated paths live through the synchronous rename.
    let result = unsafe {
        MoveFileExW(
            wide(source).as_ptr(),
            wide(target).as_ptr(),
            MOVEFILE_REPLACE_EXISTING,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn menus(window: Window, groups: &[(&str, &[(u16, &str)])]) {
    // SAFETY: Each menu is attached to one parent, which owns it. Win32 copies menu strings.
    unsafe {
        let bar = CreateMenu();
        if bar.is_null() {
            return;
        }
        for (label, items) in groups {
            let popup = CreatePopupMenu();
            if popup.is_null() {
                continue;
            }
            for &(id, label) in *items {
                if id == 0 {
                    AppendMenuW(popup, MF_SEPARATOR, 0, null());
                } else {
                    AppendMenuW(popup, MF_STRING, usize::from(id), wide(label).as_ptr());
                }
            }
            if AppendMenuW(bar, MF_POPUP, popup as usize, wide(label).as_ptr()) == 0 {
                DestroyMenu(popup);
            }
        }
        if SetMenu(window.raw(), bar) == 0 {
            DestroyMenu(bar);
        }
    }
}

pub trait App {
    fn min_size(&self) -> (i32, i32) {
        (440, 280)
    }

    fn message(&self, window: Window, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT>;

    fn key(&self, _window: Window, _key: u16) -> bool {
        false
    }
}

pub fn run<A: App>(brand: crate::Brand, title: &str, width: i32, height: i32, app: A) {
    // SAFETY: The UI lives on this thread. App stays at a stable address until the message loop
    // and window destruction finish. The procedure borrows App immutably, including on reentry.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        }
        let icon = brand.activate();
        crate::appearance::refresh_theme(Window::default());
        let controls = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES
                | ICC_BAR_CLASSES
                | ICC_STANDARD_CLASSES
                | ICC_PROGRESS_CLASS,
        };
        InitCommonControlsEx(&controls);
        let instance = GetModuleHandleW(null());
        let class_name = wide("FeatherMainWindow");
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure::<A>),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: icon,
            hbrBackground: (COLOR_WINDOW + 1) as _,
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&class) == 0 {
            Window::default().error("Could not register the application window.");
            return;
        }
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForSystem().max(96) as i32;
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            wide(title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width * dpi / 96,
            height * dpi / 96,
            null_mut(),
            null_mut(),
            instance,
            (&app as *const A).cast(),
        );
        if hwnd.is_null() {
            Window::default().error("Could not open the application window.");
            return;
        }
        crate::appearance::refresh_theme(Window(hwnd as isize));
        ShowWindow(hwnd, SW_SHOWNORMAL);
        let mut message = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if message.message == WM_KEYDOWN
                && app.key(Window(hwnd as isize), message.wParam as u16)
            {
                continue;
            }
            if message.message == WM_KEYDOWN
                && message.wParam == usize::from(VK_TAB)
                && IsDialogMessageW(hwnd, &message) != 0
            {
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn procedure<A: App>(
    hwnd: *mut std::ffi::c_void,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    // SAFETY: WM_NCCREATE supplies a live CREATESTRUCTW. GWLP_USERDATA holds App for the
    // synchronous window lifetime. WM_GETMINMAXINFO supplies writable MINMAXINFO
    // storage and can arrive before WM_NCCREATE.
    unsafe {
        if msg == WM_DPICHANGED {
            // The suggested rectangle and DPI are valid for this synchronous notification.
            let rect = &*(l as *const RECT);
            EnumChildWindows(hwnd, Some(crate::appearance::scale_child), low(w) as isize);
            SetWindowPos(
                hwnd,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SendMessageW(hwnd, WM_SIZE, 0, 0);
            return 0;
        }
        if msg == WM_GETMINMAXINFO {
            let limits = &mut *(l as *mut MINMAXINFO);
            let scale = Window(hwnd as isize);
            let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const A;
            let (width, height) = app.as_ref().map_or_else(|| (440, 280), App::min_size);
            limits.ptMinTrackSize.x = scale.scale(width);
            limits.ptMinTrackSize.y = scale.scale(height);
            return 0;
        }
        if msg == WM_NCCREATE {
            let create = &*(l as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let window = Window(hwnd as isize);
        if let Some(result) = crate::appearance::theme_message(window, msg, w, l) {
            return result;
        }
        let app = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const A;
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        if msg == WM_DESTROY {
            PostQuitMessage(0);
        }
        if let Some(app) = app.as_ref() {
            if let Some(result) = app.message(Window(hwnd as isize), msg, w, l) {
                return result;
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

pub struct Job<T> {
    result: mpsc::Receiver<T>,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(window: Window, work: impl FnOnce() -> T + Send + 'static) -> io::Result<Self> {
        let (sender, result) = mpsc::channel();
        thread::Builder::new().spawn(move || {
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            if let Ok(value) = value {
                let _ = sender.send(value);
            }
            drop(sender);
            window.post(WM_WORK);
        })?;
        Ok(Self { result })
    }

    pub fn poll(&self) -> Option<io::Result<T>> {
        match self.result.try_recv() {
            Ok(value) => Some(Ok(value)),
            Err(TryRecvError::Disconnected) => Some(Err(io::Error::other(
                "The background task ended unexpectedly.",
            ))),
            Err(TryRecvError::Empty) => None,
        }
    }
}

pub fn drive_type(root: &Path) -> u32 {
    // SAFETY: The NUL-terminated root path lives through the call.
    unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide(root).as_ptr()) }
}

pub fn default_apps(window: Window, app: Option<FileApp>) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let uri = app.map(|app| {
        format!(
            "ms-settings:defaultapps?registeredAppUser={}",
            app.name().replace(' ', "%20")
        )
    });
    // SAFETY: ShellExecute receives a fixed Settings URI, with no user-controlled argument.
    let open = |uri: &str| unsafe {
        ShellExecuteW(
            window.raw(),
            null(),
            wide(uri).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    };
    if uri.as_deref().is_none_or(|uri| !open(uri)) && !open("ms-settings:defaultapps") {
        window.error("Open Windows Settings, then choose Apps and Default apps.");
    }
}

impl Window {
    pub fn show(self, visible: bool) {
        // SAFETY: This changes visibility of a control on the current UI thread.
        unsafe {
            ShowWindow(self.raw(), if visible { SW_SHOWNA } else { SW_HIDE });
        }
    }

    pub fn accept_drops(self) {
        // SAFETY: Win32 sends WM_DROPFILES to this window after registering it.
        unsafe { DragAcceptFiles(self.raw(), 1) };
    }
}

/// # Safety
/// Call only for a WM_DROPFILES message. The function consumes its HDROP handle.
pub unsafe fn dropped_file(value: WPARAM) -> Option<PathBuf> {
    // SAFETY: The shell transfers ownership of HDROP, which is released once after the query.
    unsafe {
        let data = value as _;
        let len = DragQueryFileW(data, 0, null_mut(), 0);
        let mut name = vec![0; len as usize + 1];
        let copied = DragQueryFileW(data, 0, name.as_mut_ptr(), name.len() as u32);
        DragFinish(data);
        (copied != 0).then(|| PathBuf::from(OsString::from_wide(&name[..copied as usize])))
    }
}
