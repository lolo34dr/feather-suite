use crate::install::{self, Options, COMPONENTS};
use feather_native::*;
use feather_update::{check_latest, Check};
use std::cell::{Cell, RefCell};

const INSTALL: u16 = 10;
const UNINSTALL: u16 = 11;
const CLOSE: u16 = 12;
const STATUS: u16 = 13;
const SETTINGS: u16 = 14;
const UPDATES: u16 = 15;

type SetupJob = Job<Result<String, String>>;

#[derive(Default)]
struct Setup {
    heading: Cell<Window>,
    integration_heading: Cell<Window>,
    update_heading: Cell<Window>,
    version: Cell<Window>,
    checks: [Cell<Window>; 4],
    desktop: Cell<Window>,
    explorer: Cell<Window>,
    automatic: Cell<Window>,
    settings: Cell<Window>,
    updates: Cell<Window>,
    install: Cell<Window>,
    uninstall: Cell<Window>,
    close: Cell<Window>,
    status: Cell<Window>,
    progress: Cell<Window>,
    job: RefCell<Option<SetupJob>>,
}

impl Setup {
    fn refresh_version(&self) {
        let label = match install::installed_version() {
            Ok(Some(version)) => format!(
                "Installed version {version}. Signed automatic installation is unavailable."
            ),
            Ok(None) => "No installed Feather version found.".into(),
            Err(error) => format!("Could not read the installed version: {error}"),
        };
        self.version.get().set_text(label);
    }

    fn busy(&self, busy: bool) {
        for check in &self.checks {
            check.get().enable(!busy);
        }
        for control in [
            &self.desktop,
            &self.explorer,
            &self.automatic,
            &self.settings,
            &self.updates,
        ] {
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

    fn begin(
        &self,
        window: Window,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.job.borrow().is_some() {
            return;
        }
        match Job::start(window, work) {
            Ok(job) => {
                *self.job.borrow_mut() = Some(job);
                self.status.get().set_text("Working...");
                self.busy(true);
            }
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn default_apps_menu(&self, window: Window) {
        const ALL_SETTINGS: u16 = 4;
        const EXPORT: u16 = 5;
        let mut items: Vec<_> = FileApp::DEFAULT_CANDIDATES
            .into_iter()
            .enumerate()
            .map(|(index, app)| ((index + 1) as u16, app.name(), false))
            .collect();
        items.push((ALL_SETTINGS, "All Windows default apps", false));
        items.push((EXPORT, "Export defaults for managed PCs...", false));
        match popup(window, self.settings.get(), &items) {
            Some(EXPORT) => self.export_defaults(window),
            Some(ALL_SETTINGS) => default_apps(window, None),
            Some(choice) => {
                if let Some(app) = FileApp::DEFAULT_CANDIDATES.get(usize::from(choice - 1)) {
                    self.status.get().set_text(
                        "Choose the file types you want to open in Feather in Windows Settings.",
                    );
                    default_apps(window, Some(*app));
                }
            }
            None => {}
        }
    }

    fn export_defaults(&self, window: Window) {
        let filter = wide("Windows default associations (*.xml)\0*.xml\0\0");
        match window.file_dialog(true, &filter, Some("xml"), Some("Feather-default-apps.xml".as_ref())) {
            Ok(Some(path)) => self.begin(window, move || {
                std::fs::write(&path, default_associations_xml()).map_err(|error| {
                    format!("Could not save the Windows defaults file: {error}")
                })?;
                Ok("Exported the defaults file. A Windows administrator can deploy it through policy.".into())
            }),
            Ok(None) => {}
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn layout(&self, window: Window) {
        let scale = |value| window.scale(value);
        let rect = window.client();
        let margin = scale(22);
        let width = rect.right - 2 * margin;
        self.heading
            .get()
            .place(margin, scale(24), width, scale(38));
        self.integration_heading
            .get()
            .place(margin, scale(173), width, scale(24));
        for (index, check) in self.checks.iter().enumerate() {
            check
                .get()
                .place(margin, scale(56 + 26 * index as i32), width, scale(24));
        }
        let buttons = rect.bottom - margin - scale(34);
        self.desktop
            .get()
            .place(margin, scale(200), width, scale(24));
        self.explorer
            .get()
            .place(margin, scale(230), width, scale(24));
        self.update_heading
            .get()
            .place(margin, scale(260), width, scale(24));
        self.version
            .get()
            .place(margin, scale(284), width, scale(24));
        self.automatic
            .get()
            .place(margin, scale(309), width, scale(24));
        self.updates
            .get()
            .place(margin, scale(340), scale(150), scale(28));
        self.status
            .get()
            .place(margin, scale(378), width, buttons - scale(391));
        self.progress
            .get()
            .place(margin, buttons - scale(24), width, scale(12));
        self.settings
            .get()
            .place(margin + scale(216), buttons, scale(146), scale(34));
        self.install
            .get()
            .place(margin, buttons, scale(100), scale(34));
        self.uninstall
            .get()
            .place(margin + scale(108), buttons, scale(100), scale(34));
        self.close.get().place(
            rect.right - margin - scale(90),
            buttons,
            scale(90),
            scale(34),
        );
    }
}

impl App for Setup {
    fn min_size(&self) -> (i32, i32) {
        (505, 480)
    }

    fn message(&self, window: Window, msg: u32, w: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                self.heading.set(window.child("STATIC", "Choose the Feather apps to install for this Windows account.", 0, 0, 0));
                self.integration_heading.set(window.child("STATIC", "Windows integration", 0, 0, 0));
                self.update_heading.set(window.child("STATIC", "Updates", 0, 0, 0));
                self.version.set(window.child("STATIC", "", 0, 0, 0));
                for (index, (check, app)) in self.checks.iter().zip(&COMPONENTS).enumerate() {
                    let child = window.child("BUTTON", app.name, 20 + index as u16,
                        WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0);
                    // SAFETY: This synchronous button message takes only scalar arguments.
                    unsafe { SendMessageW(child.raw(), BM_SETCHECK, BST_CHECKED as usize, 0) };
                    check.set(child);
                }
                self.install.set(window.button("Install", INSTALL, Icon::Install, ButtonStyle::Primary));
                self.uninstall.set(window.child("BUTTON", "Uninstall...", UNINSTALL, WS_TABSTOP, 0));
                self.close.set(window.child("BUTTON", "Close", CLOSE, WS_TABSTOP, 0));
                self.status.set(window.child("STATIC", "Setup adds the selected apps to your Start menu.", STATUS, 0, 0));
                self.desktop.set(window.child("BUTTON", "Create desktop shortcuts", 30, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0));
                self.explorer.set(window.child("BUTTON", "Add Windows Explorer integration", 31, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0));
                self.automatic.set(window.child("BUTTON", "Check for updates at sign-in", 33, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0));
                self.settings.set(window.button("Default apps...", SETTINGS, Icon::Settings, ButtonStyle::Standard));
                self.updates.set(window.button("Check updates", UPDATES, Icon::Settings, ButtonStyle::Standard));
                // SAFETY: These synchronous checkbox messages use scalar arguments.
                unsafe {
                    SendMessageW(self.desktop.get().raw(), BM_SETCHECK, BST_CHECKED as usize, 0);
                    SendMessageW(self.explorer.get().raw(), BM_SETCHECK, BST_CHECKED as usize, 0);
                    SendMessageW(self.automatic.get().raw(), BM_SETCHECK, BST_CHECKED as usize, 0);
                }
                self.progress.set(window.child("msctls_progress32", "", 32, PBS_MARQUEE, 0));
                self.progress.get().show(false);
                match install::existing_options() {
                    Ok(Some(options)) => {
                        for (check, selected) in self.checks.iter().zip(options.apps) {
                            // SAFETY: BM_SETCHECK carries only the checkbox state.
                            unsafe {
                                SendMessageW(check.get().raw(), BM_SETCHECK,
                                    if selected { BST_CHECKED } else { BST_UNCHECKED } as usize, 0);
                            }
                        }
                        // SAFETY: BM_SETCHECK carries only the checkbox state.
                        unsafe {
                            SendMessageW(self.desktop.get().raw(), BM_SETCHECK,
                                if options.desktop { BST_CHECKED } else { BST_UNCHECKED } as usize, 0);
                            SendMessageW(self.explorer.get().raw(), BM_SETCHECK,
                                if options.explorer { BST_CHECKED } else { BST_UNCHECKED } as usize, 0);
                            SendMessageW(self.automatic.get().raw(), BM_SETCHECK,
                                if options.updates { BST_CHECKED } else { BST_UNCHECKED } as usize, 0);
                        }
                    }
                    Ok(None) => self.uninstall.get().show(false),
                    Err(error) => self.status.get().set_text(format!("Could not inspect the existing installation: {error}")),
                }
                self.refresh_version();
                self.layout(window);
            }
            WM_SIZE => self.layout(window),
            WM_COMMAND if low(w) == 33 && high(w) == BN_CLICKED as u16 && self.job.borrow().is_none() => {
                let enabled = unsafe { SendMessageW(self.automatic.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize };
                match install::set_updates(enabled) {
                    Ok(true) => self.status.get().set_text(if enabled {
                        "Update checks will run at sign-in."
                    } else {
                        "Automatic sign-in checks are off."
                    }),
                    Ok(false) => self.status.get().set_text("The update setting will apply when you install Feather."),
                    Err(error) => {
                        unsafe { SendMessageW(self.automatic.get().raw(), BM_SETCHECK,
                            if enabled { BST_UNCHECKED } else { BST_CHECKED } as usize, 0); }
                        window.error(&error.to_string());
                    }
                }
            }
            WM_COMMAND if high(w) == 0 => match low(w) {
                INSTALL if self.job.borrow().is_none() => {
                    let selected = std::array::from_fn(|index| {
                        // SAFETY: BM_GETCHECK takes no pointer arguments on this child button.
                        unsafe { SendMessageW(self.checks[index].get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
                    });
                    if selected.contains(&true) { // SAFETY: The checkbox messages carry scalar arguments only.
                        let (desktop, explorer, updates) = unsafe {
                            (SendMessageW(self.desktop.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                             SendMessageW(self.explorer.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize,
                             SendMessageW(self.automatic.get().raw(), BM_GETCHECK, 0, 0) == BST_CHECKED as isize)
                        };
                        self.begin(window, move || install::apply(Some(Options { apps: selected, desktop, explorer, updates }))); }
                    else { window.error("Select at least one Feather app to install."); }
                }
                UNINSTALL if self.job.borrow().is_none() => {
                    if window.message("Remove the Feather apps installed by this setup and their Start menu shortcuts?",
                        "Feather Setup", MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) == IDYES {
                        self.begin(window, || install::apply(None));
                    }
                }
                SETTINGS if self.job.borrow().is_none() => self.default_apps_menu(window),
                UPDATES if self.job.borrow().is_none() => self.begin(window, || {
                    let installed = match install::installed_version() {
                        Ok(Some(version)) => version,
                        Ok(None) => return Ok("Feather is not installed, or its installed version is unknown.".into()),
                        Err(error) => return Ok(format!("Could not read the installed version: {error}")),
                    };
                    Ok(match check_latest(&installed) {
                        Ok(Check::Current) => format!("Feather {installed} is current."),
                        Ok(Check::Available(version)) => format!(
                            "Feather {version} is available. Automatic installation requires signed release assets."
                        ),
                        Err(error) => format!("Update check failed: {error}"),
                    })
                }),
                CLOSE => window.close(),
                _ => {}
            },
            WM_WORK => {
                let result = self.job.borrow().as_ref().and_then(Job::poll);
                if let Some(result) = result {
                    self.job.borrow_mut().take();
                    self.busy(false);
                    match result.map_err(|error| error.to_string()).and_then(|result| result) {
                        Ok(message) => {
                            self.status.get().set_text(message);
                            self.refresh_version();
                            match install::existing_options() {
                                Ok(options) => self.uninstall.get().show(options.is_some()),
                                Err(error) => window.error(&format!("Could not inspect the installation.\n\n{error}")),
                            }
                        }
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
        Brand::Setup,
        concat!("Feather Setup v", env!("CARGO_PKG_VERSION")),
        570,
        510,
        Setup::default(),
    );
}
