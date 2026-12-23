use crate::operations::Operation;
use feather_native::*;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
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
const OPEN_WITH: u16 = 16;
const PREVIEW: u16 = 17;
const CLEAR_FILTER: u16 = 18;
const FILTER_EDIT: u16 = 106;
const PIN_FOLDER: u16 = 19;
const UNPIN_FOLDER: u16 = 20;
const PLACES: u16 = 40;
const CRUMBS: u16 = 50;
const FAVORITES: u16 = 60;
const FAVORITE_LIMIT: usize = 3;
const PLACE_NAMES: [&str; 5] = ["Home", "Desktop", "Documents", "Downloads", "Pictures"];

fn favorites_path() -> io::Result<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

    // SAFETY: Copy the Known Folder path before releasing the COM allocation.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None)
            .map_err(io::Error::other)?;
        let folder = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(folder.join("Feather").join("files-favorites.bin"))
    }
}

fn load_favorites(path: &Path) -> io::Result<Vec<PathBuf>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    if bytes.len() > 256 * 1024 || bytes.len() % 2 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid favorites data.",
        ));
    }
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    Ok(words
        .split(|word| *word == 0)
        .filter(|item| !item.is_empty())
        .take(FAVORITE_LIMIT)
        .map(|item| PathBuf::from(OsString::from_wide(item)))
        .collect())
}

fn save_favorites(path: &Path, favorites: &[PathBuf]) -> io::Result<()> {
    let mut bytes = Vec::new();
    for favorite in favorites {
        for word in favorite.as_os_str().encode_wide().chain(std::iter::once(0)) {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing settings folder."))?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!("files-favorites-{}.tmp", std::process::id()));
    fs::write(&temporary, bytes)?;
    let result = replace_file(&temporary, path);
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn places() -> [Option<PathBuf>; 5] {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::*;
    [
        FOLDERID_Profile,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Pictures,
    ]
    .map(|id| {
        // SAFETY: Copy the Known Folder path while live and free the COM allocation once.
        unsafe {
            let path = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
            let path_buf = PathBuf::from(OsString::from_wide(path.as_wide()));
            CoTaskMemFree(Some(path.0.cast()));
            Some(path_buf)
        }
    })
}

fn preview(path: &Path) -> io::Result<String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut result = name.into_owned();
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Ok(format!("{result}\r\n\r\nFolder"));
    }
    result.push_str(&format!("\r\n\r\n{} bytes", metadata.len()));
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if extension.is_empty()
        || association_types(FileApp::Text)
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(&kind[1..]))
    {
        let mut bytes = Vec::new();
        fs::File::open(path)?.take(8192).read_to_end(&mut bytes)?;
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
            {
                result.push_str("\r\n\r\n");
                result.push_str(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
            }
        }
    }
    Ok(result)
}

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
    filter: Cell<Window>,
    clear_filter: Cell<Window>,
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
    rows: RefCell<Vec<Arc<Entry>>>,
    all_rows: RefCell<Vec<Arc<Entry>>>,
    sort: Cell<Sort>,
    navigation: RefCell<Option<Job<io::Result<Listing>>>>,
    canceled: RefCell<Option<Arc<AtomicBool>>>,
    queued: RefCell<Option<(PathBuf, Route)>>,
    operation: RefCell<Option<Job<Result<(), String>>>>,
    refresh_after_operation: Cell<bool>,
    clear_cut: Cell<bool>,
    transfer: RefCell<Option<(PathBuf, bool)>>,
    sidebar: [Cell<Window>; 5],
    favorite_label: Cell<Window>,
    favorite_buttons: [Cell<Window>; FAVORITE_LIMIT],
    favorites: RefCell<Vec<PathBuf>>,
    locations: RefCell<[Option<PathBuf>; 5]>,
    breadcrumbs: [Cell<Window>; 5],
    trail: RefCell<Vec<PathBuf>>,
    detail: Cell<Window>,
    detail_open: Cell<bool>,
    preview_job: RefCell<Option<Job<io::Result<String>>>>,
}

impl Browser {
    fn refresh_favorites(&self) {
        let favorites = self.favorites.borrow();
        for (index, button) in self.favorite_buttons.iter().enumerate() {
            if let Some(path) = favorites.get(index) {
                button
                    .get()
                    .set_text(path.file_name().unwrap_or(path.as_os_str()));
                button.get().show(true);
            } else {
                button.get().show(false);
            }
        }
    }

    fn change_favorites(&self, window: Window, pin: bool) {
        let current = self.history.borrow().current.clone();
        if current.as_os_str().is_empty() {
            return;
        }
        let mut favorites = self.favorites.borrow().clone();
        if pin {
            if favorites.contains(&current) {
                return;
            }
            if favorites.len() == FAVORITE_LIMIT {
                window.error("Favorites is full. Unpin a folder before adding another.");
                return;
            }
            favorites.push(current);
        } else {
            favorites.retain(|path| path != &current);
        }
        let result = favorites_path().and_then(|path| save_favorites(&path, &favorites));
        match result {
            Ok(()) => {
                *self.favorites.borrow_mut() = favorites;
                self.refresh_favorites();
            }
            Err(error) => window.error(&format!("Could not save Favorites.\n\n{error}")),
        }
    }

    fn layout(&self, window: Window) {
        let width = window.client().right;
        let height = window.client().bottom;
        let unit = |n| window.scale(n);
        let margin = unit(8);
        let button = unit(68);
        let line = unit(31);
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
        let row = line + 2 * margin;
        let sidebar = unit(132);
        let details = if self.detail_open.get() {
            (width / 3).min(unit(270))
        } else {
            0
        };
        let trail_count = self.trail.borrow().len().max(1) as i32;
        let crumb_width = ((width - sidebar - margin * 2) / trail_count).min(unit(159));
        for (index, control) in self.breadcrumbs.iter().enumerate() {
            control.get().place(
                sidebar + margin + index as i32 * crumb_width,
                row,
                crumb_width - unit(4),
                line,
            );
        }
        self.filter.get().place(
            sidebar + margin,
            row * 2,
            (width - sidebar - button - 3 * margin).max(unit(80)),
            line,
        );
        self.clear_filter
            .get()
            .place(width - button - margin, row * 2, button, line);
        let naming = self.name_action.borrow().is_some();
        if naming {
            self.name.get().place(
                sidebar + margin,
                row * 3,
                width - sidebar - 2 * button - 4 * margin,
                line,
            );
            self.apply
                .get()
                .place(width - 2 * button - 2 * margin, row * 3, button, line);
            self.cancel
                .get()
                .place(width - button - margin, row * 3, button, line);
        }
        let top = if naming { row * 4 } else { row * 3 };
        for (index, control) in self.sidebar.iter().enumerate() {
            control.get().place(
                margin,
                row + index as i32 * (line + unit(5)),
                sidebar - margin * 2,
                line,
            );
        }
        let favorites_top = row + self.sidebar.len() as i32 * (line + unit(5)) + unit(10);
        self.favorite_label
            .get()
            .place(margin, favorites_top, sidebar - margin * 2, line);
        for (index, button) in self.favorite_buttons.iter().enumerate() {
            button.get().place(
                margin,
                favorites_top + line + index as i32 * (line + unit(5)),
                sidebar - margin * 2,
                line,
            );
        }
        self.list.get().place(
            sidebar,
            top,
            width - sidebar - details - margin,
            height - top - line,
        );
        self.detail
            .get()
            .place(width - details, top, details - margin, height - top - line);
        self.status.get().place(
            sidebar + margin,
            height - line + margin / 2,
            width - sidebar - margin * 2,
            line,
        );
        // SAFETY: Sends scalar column indices and widths to the UI-owned list view.
        unsafe {
            SendMessageW(
                self.list.get().raw(),
                LVM_SETCOLUMNWIDTH,
                0,
                (width - sidebar - details - unit(245)).max(unit(155)) as isize,
            )
        };
    }

    fn set_breadcrumbs(&self, window: Window, folder: &Path) {
        let mut trail: Vec<_> = folder
            .ancestors()
            .filter(|path| !path.as_os_str().is_empty())
            .take(self.breadcrumbs.len())
            .map(Path::to_owned)
            .collect();
        trail.reverse();
        for (index, control) in self.breadcrumbs.iter().enumerate() {
            if let Some(path) = trail.get(index) {
                let mut label = path.file_name().unwrap_or(path.as_os_str()).to_os_string();
                if index + 1 < trail.len() {
                    label.push("  ›");
                }
                control.get().set_text(label);
                control.get().show(true);
            } else {
                control.get().show(false);
            }
        }
        *self.trail.borrow_mut() = trail;
        self.layout(window);
    }

    fn set_list_colors(&self) {
        let colors = palette();
        // SAFETY: List color messages accept integer COLORREF values.
        unsafe {
            let list = self.list.get().raw();
            SendMessageW(list, LVM_SETBKCOLOR, 0, colors.canvas as isize);
            SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, colors.canvas as isize);
            SendMessageW(list, LVM_SETTEXTCOLOR, 0, colors.text as isize);
        }
    }

    fn toggle_preview(&self, window: Window) {
        if self.detail_open.replace(!self.detail_open.get()) {
            self.detail.get().show(false);
            self.preview_job.borrow_mut().take();
        } else {
            self.detail.get().show(true);
            if let Some((path, _)) = self.selected() {
                self.detail.get().set_text("Reading preview...");
                match Job::start(window, move || preview(&path)) {
                    Ok(job) => *self.preview_job.borrow_mut() = Some(job),
                    Err(error) => self.detail.get().set_text(error.to_string()),
                }
            } else {
                self.detail
                    .get()
                    .set_text("Select a file, then open Preview again.");
            }
        }
        self.layout(window);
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
        let count = self.rows.borrow().len();
        let total = self.all_rows.borrow().len();
        if self.filter.get().text().is_empty() {
            self.status.get().set_text(format!("{count} items"));
        } else {
            self.status
                .get()
                .set_text(format!("Filter active · {count} of {total} items"));
        }
    }

    fn apply_filter(&self) {
        let query = String::from_utf16_lossy(&self.filter.get().text()).to_lowercase();
        // SAFETY: The owner-data list reads rows only on this UI thread.
        unsafe {
            SendMessageW(self.list.get().raw(), LVM_SETITEMCOUNT, 0, 0);
            *self.rows.borrow_mut() = self
                .all_rows
                .borrow()
                .iter()
                .filter(|entry| entry.sort_name.contains(&query))
                .cloned()
                .collect();
            let count = self.rows.borrow().len();
            SendMessageW(self.list.get().raw(), LVM_SETITEMCOUNT, count, 0);
        }
        self.list.get().invalidate();
        self.count_status();
    }

    fn finish(&self, window: Window) {
        let preview = self.preview_job.borrow().as_ref().and_then(Job::poll);
        if let Some(preview) = preview {
            self.preview_job.borrow_mut().take();
            self.detail.get().set_text(
                preview
                    .and_then(|result| result)
                    .unwrap_or_else(|error| format!("Preview unavailable.\r\n\r\n{error}")),
            );
        }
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
                self.set_breadcrumbs(window, &listing.folder);
                if self.detail_open.get() {
                    self.toggle_preview(window);
                }
                self.history
                    .borrow_mut()
                    .landed(listing.folder, listing.route);
                *self.all_rows.borrow_mut() = listing.rows.into_iter().map(Arc::new).collect();
                self.apply_filter();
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
            PLACES..=44 => self.locations.borrow()[usize::from(id - PLACES)]
                .clone()
                .map(|path| (path, Route::Visit)),
            FAVORITES..=62 => self
                .favorites
                .borrow()
                .get(usize::from(id - FAVORITES))
                .cloned()
                .map(|path| (path, Route::Visit)),
            CRUMBS..=54 => self
                .trail
                .borrow()
                .get(usize::from(id - CRUMBS))
                .cloned()
                .map(|path| (path, Route::Visit)),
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
        if id == CLEAR_FILTER {
            self.filter.get().set_text("");
            self.filter.get().focus();
            return;
        }
        if self.navigation.borrow().is_some() {
            return;
        }
        if matches!(id, PIN_FOLDER | UNPIN_FOLDER) {
            self.change_favorites(window, id == PIN_FOLDER);
            return;
        }
        match (id, self.selected()) {
            (OPEN, Some((path, true))) => self.navigate(window, path, Route::Visit),
            (OPEN, Some((path, false))) => {
                self.start_operation(window, Operation::Open(path, false), false, false)
            }
            (OPEN_WITH, Some((path, false))) => {
                self.start_operation(window, Operation::Open(path, true), false, false)
            }
            (PREVIEW, _) => self.toggle_preview(window),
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
                                (OPEN_WITH, "Open &with..."),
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
                        (
                            "&View",
                            &[
                                (REFRESH, "&Refresh\tF5"),
                                (PREVIEW, "&Preview selected file"),
                            ],
                        ),
                        (
                            "F&avorites",
                            &[
                                (PIN_FOLDER, "&Pin current folder"),
                                (UNPIN_FOLDER, "&Unpin current folder"),
                            ],
                        ),
                    ],
                );
                self.back
                    .set(window.button("Back", BACK, Icon::Left, ButtonStyle::Standard));
                self.forward.set(window.button(
                    "Forward",
                    FORWARD,
                    Icon::Right,
                    ButtonStyle::IconOnly,
                ));
                self.up
                    .set(window.button("Up", UP, Icon::Up, ButtonStyle::Standard));
                self.address.set(window.child(
                    "EDIT",
                    "",
                    101,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.filter.set(window.child(
                    "EDIT",
                    "",
                    FILTER_EDIT,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                // SAFETY: The edit control copies the cue banner during this synchronous call.
                unsafe {
                    SendMessageW(
                        self.filter.get().raw(),
                        0x1501,
                        0,
                        wide("Filter filenames").as_ptr() as isize,
                    );
                }
                self.clear_filter.set(window.button(
                    "Clear",
                    CLEAR_FILTER,
                    Icon::Search,
                    ButtonStyle::Standard,
                ));
                self.go
                    .set(window.button("Go", GO, Icon::Right, ButtonStyle::Primary));
                self.name.set(window.child(
                    "EDIT",
                    "",
                    102,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.apply
                    .set(window.button("Apply", APPLY, Icon::Check, ButtonStyle::Primary));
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
                *self.locations.borrow_mut() = places();
                for (index, (button, label)) in self.sidebar.iter().zip(PLACE_NAMES).enumerate() {
                    let control = window.button(
                        label,
                        PLACES + index as u16,
                        [
                            Icon::Home,
                            Icon::Desktop,
                            Icon::Text,
                            Icon::Install,
                            Icon::Image,
                        ][index],
                        ButtonStyle::Standard,
                    );
                    control.enable(self.locations.borrow()[index].is_some());
                    button.set(control);
                }
                self.favorite_label
                    .set(window.child("STATIC", "Favorites", 0, 0, 0));
                for (index, button) in self.favorite_buttons.iter().enumerate() {
                    button.set(window.button(
                        "",
                        FAVORITES + index as u16,
                        Icon::Files,
                        ButtonStyle::Standard,
                    ));
                }
                match favorites_path().and_then(|path| load_favorites(&path)) {
                    Ok(favorites) => *self.favorites.borrow_mut() = favorites,
                    Err(error) => window.error(&format!("Could not load Favorites.\n\n{error}")),
                }
                self.refresh_favorites();
                for (index, button) in self.breadcrumbs.iter().enumerate() {
                    let control = window.child("BUTTON", "", CRUMBS + index as u16, WS_TABSTOP, 0);
                    control.show(false);
                    button.set(control);
                }
                self.detail.set(window.child(
                    "EDIT",
                    "",
                    105,
                    WS_TABSTOP | WS_VSCROLL | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.detail.get().show(false);
                self.set_list_colors();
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
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => self.set_list_colors(),
            WM_COMMAND if low(w) == FILTER_EDIT && high(w) == EN_CHANGE as u16 => {
                self.apply_filter();
            }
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
        let in_text = self.address.get().has_focus()
            || self.name.get().has_focus()
            || self.filter.get().has_focus();
        let id = match key {
            VK_RETURN if self.name.get().has_focus() => APPLY,
            VK_RETURN if self.address.get().has_focus() => GO,
            VK_RETURN if self.filter.get().has_focus() => {
                self.list.get().focus();
                return true;
            }
            VK_RETURN if self.list.get().has_focus() => OPEN,
            VK_ESCAPE if self.name_action.borrow().is_some() => CANCEL,
            VK_ESCAPE if self.filter.get().has_focus() => CLEAR_FILTER,
            VK_DELETE if !in_text => RECYCLE,
            0x71 if !in_text => RENAME,
            0x74 => REFRESH,
            0x4C if key_down(VK_CONTROL) => {
                self.address.get().focus();
                self.address.get().send(EM_SETSEL, 0, -1);
                return true;
            }
            0x46 if key_down(VK_CONTROL) => {
                self.filter.get().focus();
                self.filter.get().send(EM_SETSEL, 0, -1);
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
    feather_native::run(Brand::Files, "Feather Files", 900, 650, Browser::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_round_trip_unicode_paths() {
        let path =
            std::env::temp_dir().join(format!("feather-favorites-test-{}.bin", std::process::id()));
        let favorites = vec![
            PathBuf::from(r"C:\Users\café\Images"),
            PathBuf::from(r"D:\写真"),
        ];
        save_favorites(&path, &favorites).unwrap();
        assert_eq!(load_favorites(&path).unwrap(), favorites);
        fs::remove_file(path).unwrap();
    }
}
