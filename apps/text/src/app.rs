use crate::document::{decode, encode, Format, MAX_BYTES};
use feather_native::*;
use std::cell::{Cell, RefCell};
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const NEW: u16 = 1;
const OPEN: u16 = 2;
const SAVE: u16 = 3;
const SAVE_AS: u16 = 4;
const EXIT: u16 = 5;
const UNDO: u16 = 6;
const CUT: u16 = 7;
const COPY: u16 = 8;
const PASTE: u16 = 9;
const FIND: u16 = 10;
const FIND_NEXT: u16 = 11;
const WRAP: u16 = 12;
const DEFAULT: u16 = 13;
const SELECTED: u32 = WM_APP + 3;
const TOOLS: [(u16, &str, i32, Icon); 5] = [
    (NEW, "New", 70, Icon::New),
    (OPEN, "Open", 76, Icon::Open),
    (SAVE, "Save", 76, Icon::Save),
    (FIND, "Find", 72, Icon::Search),
    (WRAP, "Wrap", 78, Icon::Wrap),
];
const EDIT: u16 = 100;
const QUERY: u16 = 101;
const FILTER: &str = "Text documents\0*.txt;*.log;*.md;*.ini;*.csv;*.json\0All files\0*.*\0\0";

#[derive(Default)]
struct Editor {
    edit: Cell<Window>,
    query: Cell<Window>,
    next: Cell<Window>,
    notice: Cell<Window>,
    path: RefCell<Option<PathBuf>>,
    format: Cell<Format>,
    disk_fingerprint: Cell<Option<u64>>,
    job: RefCell<Option<Job<io::Result<Change>>>>,
    finding: Cell<bool>,
    can_close: Cell<bool>,
    wrap: Cell<bool>,
    status: Cell<Window>,
    tools: [Cell<Window>; TOOLS.len()],
}

enum Action {
    New,
    Open(PathBuf),
    Close,
}

enum Change {
    Opened(PathBuf, String, Format, u64),
    Saved(PathBuf, Option<Action>, u64),
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn read(path: &Path) -> io::Result<(String, Format, u64)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("This file exceeds the 8 MiB limit."));
    }
    let (text, format) = decode(&bytes)?;
    Ok((text, format, fingerprint(&bytes)))
}

fn save(path: &Path, text: &[u16], format: Format, expected: Option<u64>) -> io::Result<u64> {
    let bytes = encode(text, format)?;
    if let Some(expected) = expected {
        if fingerprint(&fs::read(path)?) != expected {
            return Err(io::Error::other(
                "The file changed on disk. Save As to keep both versions, or reopen it before saving.",
            ));
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Choose a destination folder."))?;
    for index in 0..100 {
        let temp = parent.join(format!(".feather-text-{}-{index}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(mut file) => {
                let written = file.write_all(&bytes).and_then(|()| file.sync_all());
                drop(file);
                let result = written.and_then(|()| replace_file(&temp, path));
                if result.is_err() {
                    let _ = fs::remove_file(&temp);
                }
                return result.map(|()| fingerprint(&bytes));
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "Could not create a temporary file next to the destination.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_edit_is_preserved() {
        let path =
            std::env::temp_dir().join(format!("feather-text-conflict-{}.txt", std::process::id()));
        fs::write(&path, b"original").unwrap();
        let (_, _, original) = read(&path).unwrap();
        fs::write(&path, b"external change").unwrap();

        let attempted = "my edit".encode_utf16().collect::<Vec<_>>();
        assert!(save(&path, &attempted, Format::default(), Some(original)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external change");
        fs::remove_file(path).unwrap();
    }
}

impl Editor {
    fn make_edit(&self, window: Window) -> Window {
        let horizontal = if self.wrap.get() {
            0
        } else {
            WS_HSCROLL | ES_AUTOHSCROLL as u32
        };
        let edit = window.child(
            "EDIT",
            "",
            EDIT,
            WS_TABSTOP
                | WS_VSCROLL
                | horizontal
                | (ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32,
            WS_EX_CLIENTEDGE,
        );
        edit.send(EM_SETLIMITTEXT, MAX_BYTES * 2, 0);
        let padding = window.scale(12);
        edit.send(EM_SETMARGINS, 3, (padding << 16 | padding) as isize);
        // SAFETY: Subclasses only this live editor on its UI thread.
        unsafe { SetWindowSubclass(edit.raw(), Some(edit_proc), 1, window.raw() as usize) };
        edit
    }

    fn status(&self) {
        let editor = self.edit.get();
        let (_, end) = editor.selection();
        let line = editor.send(EM_LINEFROMCHAR, end, 0).max(0);
        let start = editor.send(EM_LINEINDEX, line as usize, 0).max(0) as usize;
        let (encoding, endings) = self.format.get().label();
        self.status.get().set_text(format!(
            "Ln {}   Col {}     {}     {}     Wrap {}",
            line + 1,
            end.saturating_sub(start) + 1,
            encoding,
            endings,
            if self.wrap.get() { "on" } else { "off" }
        ));
    }

    fn toggle_wrap(&self, window: Window) {
        use std::os::windows::ffi::OsStringExt;
        let old = self.edit.get();
        let text = std::ffi::OsString::from_wide(&old.text());
        let (start, end) = old.selection();
        let modified = old.send(EM_GETMODIFY, 0, 0);
        self.wrap.set(!self.wrap.get());
        let edit = self.make_edit(window);
        self.edit.set(edit);
        edit.set_text(text);
        edit.send(EM_SETSEL, start, end as isize);
        edit.send(EM_SETMODIFY, modified as usize, 0);
        // SAFETY: The previous edit control is owned by this UI thread.
        unsafe {
            DestroyWindow(old.raw());
        }
        self.layout(window);
        edit.focus();
        edit.send(EM_SCROLLCARET, 0, 0);
        self.status();
        self.title(window);
    }

    fn layout(&self, window: Window) {
        let r = window.client();
        let toolbar = window.scale(50);
        let row = if self.finding.get() {
            window.scale(36)
        } else {
            0
        };
        let margin = window.scale(8);
        let mut x = margin;
        for (button, (_, _, width, _)) in self.tools.iter().zip(TOOLS) {
            button
                .get()
                .place(x, margin, window.scale(width), toolbar - 2 * margin);
            x += window.scale(width + 5);
        }
        let button = window.scale(82);
        self.query.get().place(
            margin,
            toolbar,
            (r.right - 4 * margin - button * 3).max(button),
            row.saturating_sub(margin),
        );
        self.next.get().place(
            r.right - button * 3 - 2 * margin,
            toolbar,
            button,
            row.saturating_sub(margin),
        );
        self.notice.get().place(
            r.right - button * 2 - margin,
            toolbar + window.scale(4),
            button * 2,
            row.saturating_sub(margin),
        );
        self.edit.get().place(
            margin,
            toolbar + row,
            r.right - 2 * margin,
            r.bottom - toolbar - row - window.scale(30),
        );
        self.status.get().place(
            margin + window.scale(4),
            r.bottom - window.scale(22),
            r.right - 2 * margin,
            window.scale(22),
        );
    }

    fn set_find(&self, window: Window, visible: bool) {
        self.finding.set(visible);
        // SAFETY: These three controls are children owned by the UI thread.
        unsafe {
            for control in [self.query.get(), self.next.get(), self.notice.get()] {
                ShowWindow(control.raw(), if visible { SW_SHOW } else { SW_HIDE });
            }
        }
        self.layout(window);
        if visible {
            self.query.get().focus();
            self.query.get().send(EM_SETSEL, 0, -1);
        } else {
            self.edit.get().focus();
        }
    }

    fn find(&self) {
        let needle = self.query.get().text();
        if needle.is_empty() {
            return;
        }
        let edit = self.edit.get();
        let text = edit.text();
        let (_, end) = edit.selection();
        let start = end.min(text.len());
        let index = text[start..]
            .windows(needle.len())
            .position(|part| part == needle)
            .map(|offset| start + offset)
            .or_else(|| text.windows(needle.len()).position(|part| part == needle));
        if let Some(index) = index {
            edit.send(EM_SETSEL, index, (index + needle.len()) as isize);
            edit.send(EM_SCROLLCARET, 0, 0);
            self.notice.get().set_text("");
            self.status();
        } else {
            self.notice.get().set_text("Text not found");
        }
    }

    fn title(&self, window: Window) {
        let path = self.path.borrow();
        let mut title = path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "Untitled".into(), std::ffi::OsStr::to_os_string);
        if self.edit.get().send(EM_GETMODIFY, 0, 0) != 0 {
            title.push(" *");
        }
        title.push(" - Feather Text");
        drop(path);
        window.set_text(title);
    }

    fn set_document(
        &self,
        window: Window,
        path: Option<PathBuf>,
        text: String,
        format: Format,
        disk_fingerprint: Option<u64>,
    ) {
        *self.path.borrow_mut() = path;
        self.format.set(format);
        self.disk_fingerprint.set(disk_fingerprint);
        self.edit.get().set_text(text);
        self.edit.get().send(EM_SETMODIFY, 0, 0);
        self.title(window);
        self.status();
    }

    fn begin(&self, window: Window, work: impl FnOnce() -> io::Result<Change> + Send + 'static) {
        match Job::start(window, work) {
            Ok(job) => {
                *self.job.borrow_mut() = Some(job);
                self.edit.get().send(EM_SETREADONLY, 1, 0);
                window.set_text("Working - Feather Text");
            }
            Err(error) => window.error(&format!("Could not start the file operation.\n\n{error}")),
        }
    }

    fn finish(&self, window: Window) {
        let result = self.job.borrow().as_ref().and_then(Job::poll);
        let Some(result) = result else { return };
        self.job.borrow_mut().take();
        self.edit.get().send(EM_SETREADONLY, 0, 0);
        match result.and_then(|result| result) {
            Ok(Change::Opened(path, text, format, fingerprint)) => {
                self.set_document(window, Some(path), text, format, Some(fingerprint))
            }
            Ok(Change::Saved(path, after, fingerprint)) => {
                *self.path.borrow_mut() = Some(path);
                self.disk_fingerprint.set(Some(fingerprint));
                self.edit.get().send(EM_SETMODIFY, 0, 0);
                self.title(window);
                if let Some(action) = after {
                    self.perform(window, action);
                }
            }
            Err(error) => {
                self.title(window);
                window.error(&error.to_string());
            }
        }
    }

    fn perform(&self, window: Window, action: Action) {
        match action {
            Action::New => self.set_document(window, None, String::new(), Format::default(), None),
            Action::Open(path) => self.begin(window, move || {
                let (text, format, fingerprint) = read(&path).map_err(|e| {
                    io::Error::other(format!("Could not open {}.\n\n{e}", path.display()))
                })?;
                Ok(Change::Opened(path, text, format, fingerprint))
            }),
            Action::Close => {
                self.can_close.set(true);
                window.close();
            }
        }
    }

    fn replace(&self, window: Window, action: Action) {
        if self.edit.get().send(EM_GETMODIFY, 0, 0) == 0 {
            self.perform(window, action);
            return;
        }
        match window.message(
            "Save changes to this document?",
            "Feather Text",
            MB_YESNOCANCEL | MB_ICONQUESTION,
        ) {
            IDYES => self.save(window, false, Some(action)),
            IDNO => self.perform(window, action),
            _ => {}
        }
    }

    fn save(&self, window: Window, save_as: bool, after: Option<Action>) {
        let current = self.path.borrow().clone();
        let path = match (current, save_as) {
            (Some(path), false) => path,
            (current, _) => match window.file_dialog(
                true,
                &wide(FILTER),
                Some("txt"),
                current.as_deref().and_then(Path::file_name),
            ) {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(error) => {
                    window.error(&error.to_string());
                    return;
                }
            },
        };
        let text = self.edit.get().text();
        let format = self.format.get();
        let expected = if !save_as && self.path.borrow().as_ref() == Some(&path) {
            self.disk_fingerprint.get()
        } else {
            None
        };
        self.begin(window, move || {
            let fingerprint = save(&path, &text, format, expected).map_err(|e| {
                io::Error::other(format!("Could not save {}.\n\n{e}", path.display()))
            })?;
            Ok(Change::Saved(path, after, fingerprint))
        });
    }

    fn command(&self, window: Window, command: u16) {
        if self.job.borrow().is_some() {
            return;
        }
        let edit = self.edit.get();
        match command {
            NEW => self.replace(window, Action::New),
            OPEN => match window.file_dialog(false, &wide(FILTER), None, None) {
                Ok(Some(path)) => self.replace(window, Action::Open(path)),
                Ok(None) => {}
                Err(error) => window.error(&error.to_string()),
            },
            SAVE => self.save(window, false, None),
            SAVE_AS => self.save(window, true, None),
            EXIT => window.close(),
            UNDO => {
                edit.send(WM_UNDO, 0, 0);
            }
            CUT => {
                edit.send(WM_CUT, 0, 0);
            }
            COPY => {
                edit.send(WM_COPY, 0, 0);
            }
            PASTE => {
                edit.send(WM_PASTE, 0, 0);
            }
            FIND => self.set_find(window, true),
            FIND_NEXT => self.find(),
            WRAP => self.toggle_wrap(window),
            DEFAULT => default_apps(window, Some(FileApp::Text)),
            _ => {}
        }
    }
}

impl App for Editor {
    fn message(&self, window: Window, msg: u32, w: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                menus(
                    window,
                    &[
                        (
                            "&File",
                            &[
                                (NEW, "&New\tCtrl+N"),
                                (OPEN, "&Open...\tCtrl+O"),
                                (SAVE, "&Save\tCtrl+S"),
                                (SAVE_AS, "Save &As...\tCtrl+Shift+S"),
                                (0, ""),
                                (DEFAULT, "Set as &default..."),
                                (EXIT, "E&xit"),
                            ],
                        ),
                        (
                            "&Edit",
                            &[
                                (UNDO, "&Undo\tCtrl+Z"),
                                (0, ""),
                                (CUT, "Cu&t\tCtrl+X"),
                                (COPY, "&Copy\tCtrl+C"),
                                (PASTE, "&Paste\tCtrl+V"),
                                (0, ""),
                                (FIND, "&Find...\tCtrl+F"),
                                (FIND_NEXT, "Find &Next\tF3"),
                                (WRAP, "&Word wrap\tCtrl+W"),
                            ],
                        ),
                    ],
                );
                self.edit.set(self.make_edit(window));
                self.status.set(window.child("STATIC", "", 104, 0, 0));
                for (button, (id, label, _, icon)) in self.tools.iter().zip(TOOLS) {
                    button.set(window.button(
                        label,
                        id,
                        icon,
                        if id == SAVE {
                            ButtonStyle::Primary
                        } else {
                            ButtonStyle::Standard
                        },
                    ));
                }
                self.status();
                window.accept_drops();
                self.query.set(window.child(
                    "EDIT",
                    "",
                    QUERY,
                    WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.query.get().send(EM_SETLIMITTEXT, 1024, 0);
                self.next
                    .set(window.child("BUTTON", "Find next", FIND_NEXT, WS_TABSTOP, 0));
                self.notice.set(window.child("STATIC", "", 0, 0, 0));
                self.set_find(window, false);
                if let Some(path) = std::env::args_os().nth(1) {
                    self.perform(window, Action::Open(path.into()));
                }
            }
            WM_SIZE => self.layout(window),
            WM_SETFOCUS => self.edit.get().focus(),
            WM_COMMAND if low(w) == EDIT && high(w) == EN_CHANGE as u16 => {
                if self.job.borrow().is_none() {
                    self.title(window);
                    self.status();
                }
            }
            SELECTED => self.status(),
            WM_DROPFILES => {
                // SAFETY: WM_DROPFILES transfers ownership of the drop handle.
                let path = unsafe { dropped_file(w) };
                if let Some(path) = path.filter(|_| self.job.borrow().is_none()) {
                    self.replace(window, Action::Open(path));
                }
            }
            WM_COMMAND if high(w) == 0 => self.command(window, low(w)),
            WM_WORK => self.finish(window),
            WM_CLOSE => {
                if self.can_close.get() {
                    return None;
                }
                if self.job.borrow().is_none() {
                    self.replace(window, Action::Close);
                }
                return Some(0);
            }
            _ => return None,
        }
        Some(0)
    }

    fn key(&self, window: Window, key: u16) -> bool {
        if key == VK_ESCAPE && self.finding.get() {
            self.set_find(window, false);
            return true;
        }
        let command = if key_down(VK_CONTROL) {
            match key as u8 {
                b'N' => NEW,
                b'O' => OPEN,
                b'S' if key_down(VK_SHIFT) => SAVE_AS,
                b'S' => SAVE,
                b'F' => FIND,
                b'W' => WRAP,
                _ => return false,
            }
        } else if key == 0x72 || (key == VK_RETURN && self.query.get().has_focus()) {
            FIND_NEXT
        } else {
            return false;
        };
        if command == FIND_NEXT && !self.finding.get() {
            self.set_find(window, true);
        } else {
            self.command(window, command);
        }
        true
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: *mut std::ffi::c_void,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    parent: usize,
) -> LRESULT {
    // SAFETY: The edit subclass runs on the UI thread and removes itself upon destruction.
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(edit_proc), id);
        }
        let result = DefSubclassProc(hwnd, msg, w, l);
        if matches!(msg, WM_KEYUP | WM_LBUTTONUP | WM_SETFOCUS) {
            PostMessageW(parent as _, SELECTED, 0, 0);
        }
        result
    }
}

pub fn run() {
    feather_native::run(
        Brand::Text,
        "Untitled - Feather Text",
        820,
        600,
        Editor::default(),
    );
}
