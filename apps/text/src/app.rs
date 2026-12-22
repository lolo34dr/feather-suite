use crate::document::{decode, encode, Format, MAX_BYTES};
use feather_native::*;
use std::cell::{Cell, RefCell};
use std::fs::{self, File, OpenOptions};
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
const EDIT: u16 = 100;
const QUERY: u16 = 101;
const FILTER: &str = "Text documents\0*.txt\0All files\0*.*\0\0";

#[derive(Default)]
struct Editor {
    edit: Cell<Window>,
    query: Cell<Window>,
    next: Cell<Window>,
    notice: Cell<Window>,
    path: RefCell<Option<PathBuf>>,
    format: Cell<Format>,
    job: RefCell<Option<Job<io::Result<Change>>>>,
    finding: Cell<bool>,
    can_close: Cell<bool>,
}

enum Action {
    New,
    Open(PathBuf),
    Close,
}

enum Change {
    Opened(PathBuf, String, Format),
    Saved(PathBuf, Option<Action>),
}

fn read(path: &Path) -> io::Result<(String, Format)> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("This file exceeds the 8 MiB limit."));
    }
    decode(&bytes)
}

fn save(path: &Path, text: &[u16], format: Format) -> io::Result<()> {
    let bytes = encode(text, format)?;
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
                return result;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "Could not create a temporary file next to the destination.",
    ))
}

impl Editor {
    fn layout(&self, window: Window) {
        let r = window.client();
        let row = if self.finding.get() {
            window.scale(35)
        } else {
            0
        };
        let margin = window.scale(6);
        let button = window.scale(84);
        self.query.get().place(
            margin,
            margin,
            (r.right - 4 * margin - button * 3).max(button),
            if row > 0 { row - 2 * margin } else { 0 },
        );
        self.next.get().place(
            r.right - button * 3 - 2 * margin,
            margin,
            button,
            row.saturating_sub(2 * margin),
        );
        self.notice.get().place(
            r.right - button * 2 - margin,
            margin,
            button * 2,
            row.saturating_sub(2 * margin),
        );
        self.edit.get().place(0, row, r.right, r.bottom - row);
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

    fn set_document(&self, window: Window, path: Option<PathBuf>, text: String, format: Format) {
        *self.path.borrow_mut() = path;
        self.format.set(format);
        self.edit.get().set_text(text);
        self.edit.get().send(EM_SETMODIFY, 0, 0);
        self.title(window);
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
            Ok(Change::Opened(path, text, format)) => {
                self.set_document(window, Some(path), text, format)
            }
            Ok(Change::Saved(path, after)) => {
                *self.path.borrow_mut() = Some(path);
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
            Action::New => self.set_document(window, None, String::new(), Format::default()),
            Action::Open(path) => self.begin(window, move || {
                let (text, format) = read(&path).map_err(|e| {
                    io::Error::other(format!("Could not open {}.\n\n{e}", path.display()))
                })?;
                Ok(Change::Opened(path, text, format))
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
        self.begin(window, move || {
            save(&path, &text, format).map_err(|e| {
                io::Error::other(format!("Could not save {}.\n\n{e}", path.display()))
            })?;
            Ok(Change::Saved(path, after))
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
                            ],
                        ),
                    ],
                );
                self.edit.set(window.child(
                    "EDIT",
                    "",
                    EDIT,
                    WS_TABSTOP
                        | WS_VSCROLL
                        | WS_HSCROLL
                        | (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_NOHIDESEL) as u32,
                    WS_EX_CLIENTEDGE,
                ));
                self.edit.get().send(EM_SETLIMITTEXT, MAX_BYTES * 2, 0);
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

pub fn run() {
    feather_native::run("Untitled - Feather Text", 820, 600, Editor::default());
}
