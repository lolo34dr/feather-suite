use feather_native::wide;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Storage::FileSystem::{
    SetFileAttributesW, DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_DELETE_ON_CLOSE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath,
    ShellLink, KF_FLAG_CREATE,
};

const MARKER: &str = ".feather-setup";
const MARKER_BYTES: &[u8] = b"lolo34dr/feather-suite offline setup v1\n";

pub struct Component {
    pub name: &'static str,
    exe: &'static str,
    shortcut: &'static str,
    bytes: &'static [u8],
}

macro_rules! component {
    ($name:literal, $exe:literal) => {
        Component {
            name: $name,
            exe: concat!($exe, ".exe"),
            shortcut: concat!($name, ".lnk"),
            bytes: include_bytes!(concat!(env!("FEATHER_SETUP_PAYLOAD"), "/", $exe, ".exe")),
        }
    };
}

pub const COMPONENTS: [Component; 4] = [
    component!("Feather Text", "feather-text"),
    component!("Feather Image", "feather-image"),
    component!("Feather Files", "feather-files"),
    component!("Feather Media", "feather-media"),
];

pub struct Options {
    pub apps: [bool; 4],
    pub desktop: bool,
    pub explorer: bool,
}
pub fn apply(selection: Option<Options>) -> Result<String, String> {
    apply_inner(selection).map_err(|error| error.to_string())
}

fn apply_inner(selection: Option<Options>) -> io::Result<String> {
    let _apartment = Apartment::new()?;
    let install_parent = known_folder(&FOLDERID_LocalAppData)?.join("Programs");
    let menu_parent = known_folder(&FOLDERID_Programs)?;
    fs::create_dir_all(&install_parent)?;

    // The exclusive handle serializes setup operations for this Windows account. Windows
    // deletes the lock file when the process releases the handle, including on process exit.
    let _lock = OpenOptions::new().write(true).access_mode(GENERIC_WRITE.0 | DELETE.0).create_new(true).share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(install_parent.join(".feather-setup.lock"))
        .map_err(|error| io::Error::other(format!("Could not lock the Feather install folder. Close other copies of Feather Setup and try again.\n\n{error}")))?;

    let mut binaries = ManagedDirectory::new(&install_parent, Content::Executables)?;
    let mut shortcuts = ManagedDirectory::new(&menu_parent, Content::Shortcuts)?;
    let desktop = known_folder(&FOLDERID_Desktop)?;
    let desktop_enabled = selection.as_ref().is_some_and(|options| options.desktop);
    // Inspect an existing desktop folder only if installing shortcuts there or it carries
    // Feather's marker. An unrelated folder with this name does not prevent uninstall.
    let mut desktop_shortcuts = if desktop_enabled || desktop.join("Feather").join(MARKER).is_file()
    {
        Some(ManagedDirectory::new(&desktop, Content::Shortcuts)?)
    } else {
        None
    };
    if let Some(options) = &selection {
        binaries.prepare()?;
        shortcuts.prepare()?;
        if desktop_enabled {
            if let Some(directory) = &desktop_shortcuts {
                directory.prepare()?;
            }
        }
        for (component, selected) in COMPONENTS.iter().zip(options.apps) {
            if selected {
                let staged_file = binaries.stage.join(component.exe);
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(staged_file)?;
                file.write_all(component.bytes)?;
                file.sync_all()?;
                let executable = binaries.live.join(component.exe);
                create_shortcut(
                    &shortcuts.stage.join(component.shortcut),
                    &executable,
                    &binaries.live,
                )?;
                if desktop_enabled {
                    if let Some(directory) = &desktop_shortcuts {
                        create_shortcut(
                            &directory.stage.join(component.shortcut),
                            &executable,
                            &binaries.live,
                        )?;
                    }
                }
            }
        }
    }

    let registrations = selection
        .as_ref()
        .filter(|options| options.explorer)
        .map_or([false; 4], |options| options.apps);
    let operation = (|| {
        binaries.replace(selection.is_some())?;
        shortcuts.replace(selection.is_some())?;
        if let Some(directory) = &mut desktop_shortcuts {
            directory.replace(desktop_enabled)?;
        }
        crate::registration::apply(&binaries.live, registrations)
    })();
    if let Err(error) = operation {
        let desktop_restore = desktop_shortcuts
            .as_mut()
            .map_or(Ok(()), ManagedDirectory::restore);
        let shortcut_restore = shortcuts.restore();
        let binary_restore = binaries.restore();
        return match (shortcut_restore, binary_restore, desktop_restore) {
            (Ok(()), Ok(()), Ok(())) => Err(error),
            (shortcuts_error, binaries_error, desktop_error) => Err(io::Error::other(format!(
                "{error}\n\nSetup could not restore all previous files. Check {} and {}.\n\n{}",
                binaries.backup.display(),
                shortcuts.backup.display(),
                [
                    shortcuts_error.err(),
                    binaries_error.err(),
                    desktop_error.err()
                ]
                .into_iter()
                .flatten()
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
                .join("\n")
            ))),
        };
    }

    let binary_cleanup = binaries.clean_backup();
    let shortcut_cleanup = shortcuts.clean_backup();
    let desktop_cleanup = desktop_shortcuts
        .as_mut()
        .map_or(Ok(()), ManagedDirectory::clean_backup);
    let message = if selection.is_some() {
        format!(
            "Installed the selected apps in {}.",
            binaries.live.display()
        )
    } else {
        "The Feather installation and its Start menu shortcuts were removed.".into()
    };
    match (binary_cleanup, shortcut_cleanup, desktop_cleanup) {
        (Ok(()), Ok(()), Ok(())) => Ok(message),
        _ => Ok(format!(
            "{message}\n\nSome old files remain in {} or {}.",
            binaries.backup.display(),
            shortcuts.backup.display()
        )),
    }
}

struct Apartment;

impl Apartment {
    fn new() -> io::Result<Self> {
        // SAFETY: Setup owns this worker thread. Drop balances successful COM initialization.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Called on the initializing thread after the shortcut interfaces have dropped.
        unsafe { CoUninitialize() };
    }
}

fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: The shell returns an owned NUL-terminated UTF-16 string. Copy its contents
    // before freeing the original allocation with the matching COM allocator.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None)?;
        let result = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(result)
    }
}

fn create_shortcut(shortcut: &Path, exe: &Path, working_dir: &Path) -> io::Result<()> {
    // SAFETY: COM is initialized on this thread. All path buffers live through their calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(wide(exe).as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(wide(working_dir).as_ptr()))?;
        link.cast::<IPersistFile>()?
            .Save(PCWSTR(wide(shortcut).as_ptr()), true)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Content {
    Executables,
    Shortcuts,
}

impl Content {
    fn names(self) -> impl Iterator<Item = &'static str> {
        COMPONENTS
            .iter()
            .map(move |component| match self {
                Self::Executables => component.exe,
                Self::Shortcuts => component.shortcut,
            })
            .chain([MARKER])
    }
}

struct ManagedDirectory {
    live: PathBuf,
    work: PathBuf,
    stage: PathBuf,
    backup: PathBuf,
    content: Content,
    moved_previous: bool,
    activated: bool,
}

impl ManagedDirectory {
    fn new(parent: &Path, content: Content) -> io::Result<Self> {
        let live = parent.join("Feather");
        validate(&live, content)?;
        for n in 0..100 {
            let work = parent.join(format!(".feather-setup-{}-{n}", std::process::id()));
            match fs::create_dir(&work) {
                Ok(()) => {
                    return Ok(Self {
                        live,
                        stage: work.join("new"),
                        backup: work.join("previous"),
                        work,
                        content,
                        moved_previous: false,
                        activated: false,
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::other(
            "Could not reserve a temporary setup folder.",
        ))
    }

    fn prepare(&self) -> io::Result<()> {
        fs::create_dir(&self.stage)?;
        let marker = self.stage.join(MARKER);
        fs::write(&marker, MARKER_BYTES)?;
        // SAFETY: The path is NUL-terminated and lives through this call.
        unsafe { SetFileAttributesW(PCWSTR(wide(&marker).as_ptr()), FILE_ATTRIBUTE_HIDDEN)? };
        Ok(())
    }

    fn replace(&mut self, installing: bool) -> io::Result<()> {
        if validate(&self.live, self.content)? {
            fs::rename(&self.live, &self.backup)?;
            self.moved_previous = true;
        }
        if installing {
            fs::rename(&self.stage, &self.live)?;
            self.activated = true;
        }
        Ok(())
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.activated {
            fs::rename(&self.live, &self.stage)?;
            self.activated = false;
        }
        if self.moved_previous {
            fs::rename(&self.backup, &self.live)?;
            self.moved_previous = false;
        }
        Ok(())
    }

    fn clean_backup(&mut self) -> io::Result<()> {
        if self.moved_previous {
            validate(&self.backup, self.content)?;
            remove_known_files(&self.backup, self.content)?;
            self.moved_previous = false;
        }
        Ok(())
    }
}

impl Drop for ManagedDirectory {
    fn drop(&mut self) {
        let _ = remove_known_files(&self.stage, self.content);
        let _ = fs::remove_dir(&self.work);
    }
}

fn validate(path: &Path, content: Content) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let unowned = || {
        io::Error::other(format!(
        "{} contains files or links that Feather Setup does not manage. Move them elsewhere before proceeding.", path.display()
    ))
    };
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(unowned());
    }
    let mut has_marker = false;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let metadata = fs::symlink_metadata(entry.path())?;
        if !content.names().any(|known| name == known)
            || !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return Err(unowned());
        }
        if name == MARKER {
            has_marker = metadata.len() == MARKER_BYTES.len() as u64
                && fs::read(entry.path())? == MARKER_BYTES;
        }
    }
    if !has_marker {
        return Err(unowned());
    }
    Ok(true)
}

fn remove_known_files(path: &Path, content: Content) -> io::Result<()> {
    for name in content.names() {
        match fs::remove_file(path.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    match fs::remove_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
