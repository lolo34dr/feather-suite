use crate::install::{self, Options, COMPONENTS};
use feather_native::*;
use std::cell::{Cell, RefCell};

const INSTALL: u16 = 10;
const UNINSTALL: u16 = 11;
const CLOSE: u16 = 12;
const STATUS: u16 = 13;
const SETTINGS: u16 = 14;

type SetupJob = Job<Result<String, String>>;

#[derive(Default)]
struct Setup {
    heading: Cell<Window>,
    checks: [Cell<Window>; 4],
    desktop: Cell<Window>,
    explorer: Cell<Window>,
    settings: Cell<Window>,
    install: Cell<Window>,
    uninstall: Cell<Window>,
    close: Cell<Window>,
    status: Cell<Window>,
    progress: Cell<Window>,
    job: RefCell<Option<SetupJob>>,
}

impl Setup {
    fn busy(&self, busy: bool) {
        for check in &self.checks {
            check.get().enable(!busy);
        }
        for control in [&self.desktop, &self.explorer, &self.settings] {
            control.get().enable(!busy);
        }
        self.install.get().enable(!busy);
        self.uninstall.get().enable(!busy);
        self.close.get().enable(!busy);
        self.progress.get().show(busy);
        // SAFETY: Progress messages use scalar state and interval parameters.
        unsafe {
            SendMessageW(
                self.progress.get().raw(),
                PBM_SETMARQUEE,
                usize::from(busy),
                45,
            );
        }
    }

    fn begin(&self, window: Window, selected: Option<Options>) {
        if self.job.borrow().is_some() {
            return;
        }
        match Job::start(window, move || install::apply(selected)) {
            Ok(job) => {
                *self.job.borrow_mut() = Some(job);
                self.status.get().set_text("Working...");
                self.busy(true);
            }
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn layout(&self, window: Window) {
        let scale = |value| window.scale(value);
        let rect = window.client();
        let margin = scale(16);
        let width = rect.right - 2 * margin;
        self.heading.get().place(margin, margin, width, scale(38));
        for (index, check) in self.checks.iter().enumerate() {
            check
                .get()
                .place(margin, scale(56 + 26 * index as i32), width, scale(24));
        }
        let buttons = rect.bottom - margin - scale(28);
        self.desktop
            .get()
            .place(margin, scale(170), width, scale(24));
        self.explorer
            .get()
            .place(margin, scale(200), width, scale(24));
        self.status
            .get()
            .place(margin, scale(236), width, buttons - scale(244));
        self.progress
            .get()
            .place(margin, buttons - scale(24), width, scale(12));
        self.settings
            .get()
            .place(margin + scale(216), buttons, scale(146), scale(28));
        self.install
            .get()
            .place(margin, buttons, scale(100), scale(28));
        self.uninstall
            .get()
            .place(margin + scale(108), buttons, scale(100), scale(28));
        self.close.get().place(
            rect.right - margin - scale(90),
            buttons,
            scale(90),
            scale(28),
        );
    }
}

impl App for Setup {
    fn min_size(&self) -> (i32, i32) {
        (480, 390)
    }

    fn message(&self, window: Window, msg: u32, w: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.heading.set(window.child("STATIC", "Choose the Feather apps to install for this Windows account.", 0, 0, 0));
                for (index, (check, app)) in self.checks.iter().zip(&COMPONENTS).enumerate() {
                    let child = window.child("BUTTON", app.name, 20 + index as u16,
                        WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0);
                    // SAFETY: This synchronous button message takes only scalar arguments.
                    unsafe { SendMessageW(child.raw(), BM_SETCHECK, BST_CHECKED as usize, 0) };
                    check.set(child);
                }
                self.install.set(window.child("BUTTON", "Install", INSTALL, WS_TABSTOP, 0));
                self.uninstall.set(window.child("BUTTON", "Uninstall...", UNINSTALL, WS_TABSTOP, 0));
                self.close.set(window.child("BUTTON", "Close", CLOSE, WS_TABSTOP, 0));
                self.status.set(window.child("STATIC", "Setup adds the selected apps to your Start menu.", STATUS, 0, 0));
                self.desktop.set(window.child("BUTTON", "Create desktop shortcuts", 30, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0));
                self.explorer.set(window.child("BUTTON", "Add Windows Explorer integration", 31, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0));
                self.settings.set(window.child("BUTTON", "Default apps settings", SETTINGS, WS_TABSTOP, 0));
                // SAFETY: These synchronous checkbox messages use scalar arguments.
                unsafe {
                    SendMessageW(self.desktop.get().raw(), BM_SETCHECK, BST_CHECKED as usize, 0);
                    SendMessageW(self.explorer.get().raw(), BM_SETCHECK, BST_CHECKED as usize, 0);
                }
                self.progress.set(window.child("msctls_progress32", "", 32, PBS_MARQUEE, 0));
                self.progress.get().show(false);
                self.layout(window);
            }
            WM_SIZE => self.layout(window),
            WM_COMMAND if high(w) == 0 => match low(w) {
                INSTALL if self.job.borrow().is_none() => {
                    let selected = std::array::from_fn(|index| {
                        // SAFETY: BM_GETCHECK takes no pointer arguments on this child button.
                        unsafe { SendMessageW(self.checks[index].get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
                    });
                    if selected.contains(&true) { // SAFETY: The two checkbox messages carry scalar arguments only.
                        let (desktop, explorer) = unsafe {
                            (SendMessageW(self.desktop.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                             SendMessageW(self.explorer.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize)
                        };
                        self.begin(window, Some(Options { apps: selected, desktop, explorer })); }
                    else { window.error("Select at least one Feather app to install."); }
                }
                UNINSTALL if self.job.borrow().is_none() => {
                    if window.message("Remove the Feather apps installed by this setup and their Start menu shortcuts?",
                        "Feather Setup", MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) == IDYES {
                        self.begin(window, None);
                    }
                }
                SETTINGS => default_apps(window, None),
                CLOSE => window.close(),
                _ => {}
            },
            WM_WORK => {
                let result = self.job.borrow().as_ref().and_then(Job::poll);
                if let Some(result) = result {
                    self.job.borrow_mut().take();
                    self.busy(false);
                    match result.map_err(|error| error.to_string()).and_then(|result| result) {
                        Ok(message) => self.status.get().set_text(message),
                        Err(error) => {
                            self.status.get().set_text("Setup could not complete the operation.");
                            window.error(&error);
                        }
                    }
                }
            }
            WM_CLOSE if self.job.borrow().is_some() => {}
            _ => return None,
        }
        Some(0)
    }
}

pub fn run() {
    feather_native::run(
        concat!("Feather Setup v", env!("CARGO_PKG_VERSION")),
        550,
        435,
        Setup::default(),
    );
}
