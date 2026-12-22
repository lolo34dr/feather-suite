use crate::operations::Operation;
use feather_native::*;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const BACK: u16 = 1;
const FORWARD: u16 = 2;
const UP: u16 = 3;
const GO: u16 = 4;
const OPEN: u16 = 5;
const NEW_FOLDER: u16 = 6;
const RENAME: u16 = 7;
const COPY: u16 = 8;
const CUT: u16 = 9;
const PASTE: u16 = 10;
const RECYCLE: u16 = 11;
const REFRESH: u16 = 12;
const APPLY: u16 = 13;
const CANCEL: u16 = 14;
const EXIT: u16 = 15;

struct Entry {
    name: OsString,
    sort_name: String,
    folder: bool,
    size: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Name,
    Type,
    Size,
}

#[derive(Clone, Copy)]
struct Sort {
    column: Column,
    descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            column: Column::Name,
            descending: false,
        }
    }
}

enum Route {
    Visit,
    Back,
    Forward,
    Refresh,
}

struct Listing {
    folder: PathBuf,
    rows: Vec<Entry>,
    route: Route,
}

fn list(path: &Path, sort: Sort, route: Route, canceled: &AtomicBool) -> io::Result<Listing> {
    let folder = std::path::absolute(path)?;
    let mut rows = Vec::new();
    for entry in fs::read_dir(&folder)? {
        if canceled.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Navigation canceled.",
            ));
        }
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type().ok();
        let is_folder = kind.is_some_and(|kind| kind.is_dir() || kind.is_symlink_dir());
        let size = if is_folder {
            None
        } else {
            entry.metadata().ok().map(|metadata| metadata.len())
        };
        let sort_name = name.to_string_lossy().to_lowercase();
        rows.push(Entry {
            name,
            sort_name,
            folder: is_folder,
            size,
        });
    }
    rows.sort_unstable_by(|a, b| {
        let field = match sort.column {
            Column::Name => a.sort_name.cmp(&b.sort_name),
            Column::Type => Path::new(&a.sort_name)
                .extension()
                .cmp(&Path::new(&b.sort_name).extension()),
            Column::Size => a.size.cmp(&b.size),
        }
        .then_with(|| a.sort_name.cmp(&b.sort_name))
        .then_with(|| a.name.cmp(&b.name));
        b.folder.cmp(&a.folder).then(if sort.descending {
            field.reverse()
        } else {
            field
        })
    });
    Ok(Listing {
        folder,
        rows,
        route,
    })
}

#[derive(Default)]
struct History {
    current: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    fn landed(&mut self, path: PathBuf, route: Route) {
        if self.current == path {
            return;
        }
        let old = std::mem::replace(&mut self.current, path);
        if old.as_os_str().is_empty() {
            return;
        }
        match route {
            Route::Back => {
                self.back.pop();
                self.forward.push(old);
            }
            Route::Forward => {
                self.forward.pop();
                self.back.push(old);
            }
            Route::Visit => {
                self.back.push(old);
                self.forward.clear();
            }
            Route::Refresh => {}
        }
    }
}

enum NameAction {
    Create,
    Rename(PathBuf),
}

#[derive(Default)]
struct Browser {
    list: Cell<Window>,
    address: Cell<Window>,
    status: Cell<Window>,
    back: Cell<Window>,
    forward: Cell<Window>,
    up: Cell<Window>,
    go: Cell<Window>,
    name: Cell<Window>,
    apply: Cell<Window>,
    cancel: Cell<Window>,
    name_action: RefCell<Option<NameAction>>,
    history: RefCell<History>,
    rows: RefCell<Vec<Entry>>,
    sort: Cell<Sort>,
    navigation: RefCell<Option<Job<io::Result<Listing>>>>,
    canceled: RefCell<Option<Arc<AtomicBool>>>,
    queued: RefCell<Option<(PathBuf, Route)>>,
    operation: RefCell<Option<Job<Result<(), String>>>>,
    refresh_after_operation: Cell<bool>,
    clear_cut: Cell<bool>,
    transfer: RefCell<Option<(PathBuf, bool)>>,
}

impl Browser {
    fn layout(&self, window: Window) {
        let width = window.client().right;
        let height = window.client().bottom;
        let unit = |n| window.scale(n);
        let margin = unit(6);
        let button = unit(68);
        let line = unit(26);
        for (index, control) in [self.back.get(), self.forward.get(), self.up.get()]
            .into_iter()
            .enumerate()
        {
            control.place(
                margin + index as i32 * (button + margin),
                margin,
                button,
                line,
            );
        }
        let left = margin + 3 * (button + margin);
        self.address
            .get()
            .place(left, margin, width - left - button - 2 * margin, line);
        self.go
            .get()
            .place(width - button - margin, margin, button, line);
        let naming = self.name_action.borrow().is_some();
        let row = line + 2 * margin;
        if naming {
            self.name
                .get()
                .place(margin, row, width - 2 * button - 4 * margin, line);
            self.apply
                .get()
                .place(width - 2 * button - 2 * margin, row, button, line);
            self.cancel
                .get()
                .place(width - button - margin, row, button, line);
        }
        let top = if naming { row * 2 } else { row };
        self.list.get().place(0, top, width, height - top - line);
        self.status
            .get()
            .place(margin, height - line + margin / 2, width - margin * 2, line);
        // SAFETY: Sends scalar column indices and widths to the UI-owned list view.
        unsafe {
            SendMessageW(
                self.list.get().raw(),
                LVM_SETCOLUMNWIDTH,
                0,
                (width - unit(260)).max(unit(180)) as isize,
            )
        };
    }

    fn set_name(&self, window: Window, action: Option<NameAction>, value: OsString) {
        let showing = action.is_some();
        *self.name_action.borrow_mut() = action;
        // SAFETY: Each handle is a child of the current UI thread's top-level window.
        unsafe {
            for control in [self.name.get(), self.apply.get(), self.cancel.get()] {
                ShowWindow(control.raw(), if showing { SW_SHOW } else { SW_HIDE });
            }
        }
        self.layout(window);
        if showing {
            self.name.get().set_text(value);
            self.name.get().focus();
            self.name.get().send(EM_SETSEL, 0, -1);
        } else {
            self.list.get().focus();
        }
    }

    fn refresh_buttons(&self) {
        let (back, forward, up) = {
            let history = self.history.borrow();
            (
                !history.back.is_empty(),
                !history.forward.is_empty(),
                history.current.parent().is_some(),
            )
        };
        let operating = self.operation.borrow().is_some();
        self.back.get().enable(back && !operating);
        self.forward.get().enable(forward && !operating);
        self.up.get().enable(up && !operating);
        self.go.get().enable(!operating);
    }

    fn navigate(&self, window: Window, path: PathBuf, route: Route) {
        if self.operation.borrow().is_some() {
            return;
        }
        if let Some(canceled) = self.canceled.borrow().as_ref() {
            canceled.store(true, Ordering::Relaxed);
            *self.queued.borrow_mut() = Some((path, route));
            return;
        }
        let canceled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&canceled);
        let sort = self.sort.get();
        let result = Job::start(window, move || {
            list(&path, sort, route, &flag).map_err(|error| {
                io::Error::other(format!("Could not read {}.\n\n{error}", path.display()))
            })
        });
        match result {
            Ok(job) => {
                *self.canceled.borrow_mut() = Some(canceled);
                *self.navigation.borrow_mut() = Some(job);
                self.status.get().set_text("Reading folder...");
            }
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn count_status(&self) {
        self.status
            .get()
            .set_text(format!("{} items", self.rows.borrow().len()));
    }

    fn finish(&self, window: Window) {
        let operation = self.operation.borrow().as_ref().and_then(Job::poll);
        if let Some(operation) = operation {
            self.operation.borrow_mut().take();
            self.refresh_buttons();
            self.count_status();
            let result = operation
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            if self.clear_cut.replace(false) && result.is_ok() {
                self.transfer.borrow_mut().take();
            }
            if self.refresh_after_operation.replace(false) {
                let folder = self.history.borrow().current.clone();
                self.navigate(window, folder, Route::Refresh);
            }
            if let Err(error) = result {
                window.error(&error);
            }
        }
        let navigation = self.navigation.borrow().as_ref().and_then(Job::poll);
        let Some(navigation) = navigation else { return };
        self.navigation.borrow_mut().take();
        self.canceled.borrow_mut().take();
        let queued = self.queued.borrow_mut().take();
        if let Some((path, route)) = queued {
            self.navigate(window, path, route);
            return;
        }
        match navigation.and_then(|result| result) {
            Ok(listing) => {
                self.address.get().set_text(&listing.folder);
                self.history
                    .borrow_mut()
                    .landed(listing.folder, listing.route);
                // SAFETY: Sends scalar list lengths on the UI thread, after publishing its backing rows.
                unsafe {
                    SendMessageW(self.list.get().raw(), LVM_SETITEMCOUNT, 0, 0);
                    *self.rows.borrow_mut() = listing.rows;
                    let count = self.rows.borrow().len();
                    SendMessageW(self.list.get().raw(), LVM_SETITEMCOUNT, count, 0);
                }
                self.list.get().invalidate();
                self.count_status();
                self.refresh_buttons();
            }
            Err(error) => {
                self.count_status();
                window.error(&error.to_string());
            }
        }
    }

    fn selected(&self) -> Option<(PathBuf, bool)> {
        // SAFETY: LVM_GETNEXTITEM accepts a scalar start index and a selection flag.
        let index = unsafe {
            SendMessageW(
                self.list.get().raw(),
                LVM_GETNEXTITEM,
                usize::MAX,
                LVNI_SELECTED as isize,
            )
        };
        let rows = self.rows.borrow();
        let row = rows.get(usize::try_from(index).ok()?)?;
        Some((self.history.borrow().current.join(&row.name), row.folder))
    }

    fn start_operation(
        &self,
        window: Window,
        operation: Operation,
        refresh: bool,
        clear_cut: bool,
    ) {
        match Job::start(window, move || operation.run(window)) {
            Ok(job) => {
                *self.operation.borrow_mut() = Some(job);
                self.refresh_after_operation.set(refresh);
                self.clear_cut.set(clear_cut);
                self.refresh_buttons();
                self.status.get().set_text("Working...");
            }
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn address(&self, window: Window) {
        let input = String::from_utf16_lossy(&self.address.get().text());
        let input = input.trim().trim_matches('"');
        if input.is_empty() {
            return;
        }
        let path = PathBuf::from(input);
        let path = if path.is_absolute() {
            path
        } else {
            self.history.borrow().current.join(path)
        };
        self.navigate(window, path, Route::Visit);
    }

    fn apply_name(&self, window: Window, current: PathBuf) {
        use std::os::windows::ffi::OsStringExt;
        let name = OsString::from_wide(&self.name.get().text());
        let display = name.to_string_lossy();
        if display.is_empty()
            || display == "."
            || display == ".."
            || display.ends_with(['.', ' '])
            || display.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        {
            window.error("Enter a single Windows file or folder name.");
            return;
        }
        let action = self.name_action.borrow_mut().take();
        let destination = current.join(name);
        let operation = match action {
            Some(NameAction::Create) => Operation::Create(destination),
            Some(NameAction::Rename(from)) => Operation::Rename(from, destination),
            None => return,
        };
        self.set_name(window, None, OsString::new());
        self.start_operation(window, operation, true, false);
    }

    fn command(&self, window: Window, id: u16) {
        if id == EXIT {
            window.close();
            return;
        }
        if self.operation.borrow().is_some() {
            return;
        }
        let current = self.history.borrow().current.clone();
        let path = match id {
            BACK => self
                .history
                .borrow()
                .back
                .last()
                .cloned()
                .map(|path| (path, Route::Back)),
            FORWARD => self
                .history
                .borrow()
                .forward
                .last()
                .cloned()
                .map(|path| (path, Route::Forward)),
            UP => current
                .parent()
                .map(|path| (path.to_path_buf(), Route::Visit)),
            REFRESH if !current.as_os_str().is_empty() => Some((current.clone(), Route::Refresh)),
            _ => None,
        };
        if let Some((path, route)) = path {
            self.set_name(window, None, OsString::new());
            self.navigate(window, path, route);
            return;
        }
        if id == GO {
            self.address(window);
            return;
        }
        if self.navigation.borrow().is_some() {
            return;
        }
        match (id, self.selected()) {
            (OPEN, Some((path, true))) => self.navigate(window, path, Route::Visit),
            (OPEN, Some((path, false))) => {
                self.start_operation(window, Operation::Open(path), false, false)
            }
            (NEW_FOLDER, _) if !current.as_os_str().is_empty() => {
                self.set_name(window, Some(NameAction::Create), "New folder".into());
            }
            (RENAME, Some((path, _))) => {
                let name = path.file_name().unwrap_or_default().into();
                self.set_name(window, Some(NameAction::Rename(path)), name);
            }
            (APPLY, _) => self.apply_name(window, current),
            (CANCEL, _) => self.set_name(window, None, OsString::new()),
            (COPY | CUT, Some((path, _))) => {
                self.status.get().set_text(format!(
                    "{} ready to {} in Feather Files.",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    if id == CUT { "move" } else { "copy" }
                ));
                *self.transfer.borrow_mut() = Some((path, id == CUT));
            }
            (PASTE, _) if !current.as_os_str().is_empty() => {
                let transfer = self.transfer.borrow().clone();
                if let Some((from, moving)) = transfer {
                    self.start_operation(
                        window,
                        Operation::Transfer {
                            from,
                            folder: current,
                            moving,
                        },
                        true,
                        moving,
                    );
                }
            }
            (RECYCLE, Some((path, _))) => {
                let prompt = format!(
                    "Send {} to the Recycle Bin?",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
                if window.message(
                    &prompt,
                    "Feather Files",
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                ) == IDYES
                {
                    self.start_operation(window, Operation::Recycle(path), true, false);
                }
            }
            _ => {}
        }
    }

    fn notify(&self, window: Window, l: LPARAM) -> Option<LRESULT> {
        // SAFETY: WM_NOTIFY provides a valid NMHDR; inspect the sender and code before
        // accessing the compatible list-view payload for that notification.
        unsafe {
            let hdr = &*(l as *const NMHDR);
            if hdr.hwndFrom != self.list.get().raw() {
                return None;
            }
            match hdr.code {
                LVN_GETDISPINFOW => {
                    let info = &mut *(l as *mut NMLVDISPINFOW);
                    let item = &mut info.item;
                    let rows = self.rows.borrow();
                    if item.mask & LVIF_TEXT != 0 && !item.pszText.is_null() && item.cchTextMax > 0
                    {
                        let value = rows
                            .get(item.iItem as usize)
                            .map(|row| match item.iSubItem {
                                0 => wide(&row.name),
                                1 if row.folder => wide("Folder"),
                                1 => wide(Path::new(&row.name).extension().map_or_else(
                                    || "File".to_string(),
                                    |extension| {
                                        format!(
                                            "{} file",
                                            extension.to_string_lossy().to_uppercase()
                                        )
                                    },
                                )),
                                2 => wide(
                                    row.size
                                        .map_or_else(String::new, |size| format!("{size} B")),
                                ),
                                _ => vec![0],
                            })
                            .unwrap_or_else(|| vec![0]);
                        let length = (value.len() - 1).min(item.cchTextMax as usize - 1);
                        std::ptr::copy_nonoverlapping(value.as_ptr(), item.pszText, length);
                        *item.pszText.add(length) = 0;
                    }
                }
                LVN_COLUMNCLICK => {
                    let clicked = &*(l as *const NMLISTVIEW);
                    let column = match clicked.iSubItem {
                        1 => Column::Type,
                        2 => Column::Size,
                        _ => Column::Name,
                    };
                    let previous = self.sort.get();
                    self.sort.set(Sort {
                        column,
                        descending: previous.column == column && !previous.descending,
                    });
                    self.command(window, REFRESH);
                }
                NM_DBLCLK => self.command(window, OPEN),
                _ => return None,
            }
        }
        Some(0)
    }
}

impl App for Browser {
    fn message(&self, window: Window, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                menus(
                    window,
                    &[
                        (
                            "&File",
                            &[
                                (OPEN, "&Open\tEnter"),
                                (NEW_FOLDER, "New &Folder\tCtrl+Shift+N"),
                                (RENAME, "&Rename\tF2"),
                                (RECYCLE, "Send to Recycle &Bin\tDelete"),
                                (0, ""),
                                (EXIT, "E&xit"),
                            ],
                        ),
                        (
                            "&Edit",
                            &[
                                (CUT, "Cu&t\tCtrl+X"),
                                (COPY, "&Copy\tCtrl+C"),
                                (PASTE, "&Paste\tCtrl+V"),
                            ],
                        ),
                        ("&View", &[(REFRESH, "&Refresh\tF5")]),
                    ],
                );
                self.back
                    .set(window.child("BUTTON", "Back", BACK, WS_TABSTOP, 0));
                self.forward
                    .set(window.child("BUTTON", "Forward", FORWARD, WS_TABSTOP, 0));
                self.up.set(window.child("BUTTON", "Up", UP, WS_TABSTOP, 0));
                self.address.set(window.child(
                    "EDIT",
                    "",
                    101,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.go.set(window.child("BUTTON", "Go", GO, WS_TABSTOP, 0));
                self.name.set(window.child(
                    "EDIT",
                    "",
                    102,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.apply
                    .set(window.child("BUTTON", "Apply", APPLY, WS_TABSTOP, 0));
                self.cancel
                    .set(window.child("BUTTON", "Cancel", CANCEL, WS_TABSTOP, 0));
                self.list.set(window.child(
                    "SysListView32",
                    "",
                    103,
                    WS_TABSTOP | LVS_REPORT | LVS_OWNERDATA | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
                    WS_EX_CLIENTEDGE,
                ));
                self.status.set(window.child("STATIC", "", 0, 0, 0));
                // SAFETY: Column descriptions and strings are live for synchronous insertion.
                unsafe {
                    let list = self.list.get().raw();
                    SendMessageW(
                        list,
                        LVM_SETEXTENDEDLISTVIEWSTYLE,
                        0,
                        (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
                    );
                    SendMessageW(list, LVM_SETUNICODEFORMAT, 1, 0);
                    for (index, (label, width)) in [("Name", 400), ("Type", 100), ("Size", 130)]
                        .into_iter()
                        .enumerate()
                    {
                        let mut label = wide(label);
                        let mut column = LVCOLUMNW {
                            mask: LVCF_TEXT | LVCF_WIDTH,
                            cx: window.scale(width),
                            pszText: label.as_mut_ptr(),
                            ..std::mem::zeroed()
                        };
                        SendMessageW(
                            list,
                            LVM_INSERTCOLUMNW,
                            index,
                            (&mut column as *mut LVCOLUMNW) as isize,
                        );
                    }
                }
                self.set_name(window, None, OsString::new());
                self.refresh_buttons();
                match std::env::args_os()
                    .nth(1)
                    .map(PathBuf::from)
                    .map(Ok)
                    .unwrap_or_else(|| {
                        std::env::var_os("USERPROFILE")
                            .map(PathBuf::from)
                            .map(Ok)
                            .unwrap_or_else(std::env::current_dir)
                    }) {
                    Ok(path) => self.navigate(window, path, Route::Visit),
                    Err(error) => window.error(&error.to_string()),
                }
            }
            WM_SIZE => self.layout(window),
            WM_COMMAND if high(w) == 0 => self.command(window, low(w)),
            WM_WORK => self.finish(window),
            WM_NOTIFY => return self.notify(window, l),
            WM_CLOSE if self.operation.borrow().is_some() => return Some(0),
            WM_DESTROY => {
                if let Some(canceled) = self.canceled.borrow().as_ref() {
                    canceled.store(true, Ordering::Relaxed);
                }
                return None;
            }
            _ => return None,
        }
        Some(0)
    }

    fn key(&self, window: Window, key: u16) -> bool {
        let in_text = self.address.get().has_focus() || self.name.get().has_focus();
        let id = match key {
            VK_RETURN if self.name.get().has_focus() => APPLY,
            VK_RETURN if self.address.get().has_focus() => GO,
            VK_RETURN if self.list.get().has_focus() => OPEN,
            VK_ESCAPE if self.name_action.borrow().is_some() => CANCEL,
            VK_DELETE if !in_text => RECYCLE,
            0x71 if !in_text => RENAME,
            0x74 => REFRESH,
            0x4C if key_down(VK_CONTROL) => {
                self.address.get().focus();
                self.address.get().send(EM_SETSEL, 0, -1);
                return true;
            }
            0x4E if key_down(VK_CONTROL) && key_down(VK_SHIFT) => NEW_FOLDER,
            0x43 if !in_text && key_down(VK_CONTROL) => COPY,
            0x58 if !in_text && key_down(VK_CONTROL) => CUT,
            0x56 if !in_text && key_down(VK_CONTROL) => PASTE,
            _ => return false,
        };
        self.command(window, id);
        true
    }
}

pub fn run() {
    feather_native::run("Feather Files", 900, 650, Browser::default());
}
