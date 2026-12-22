use feather_native::{wide, Window};
use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use windows::core::{implement, Error, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_ABORT, E_FAIL, HWND};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

pub enum Operation {
    Create(PathBuf),
    Rename(PathBuf, PathBuf),
    Transfer {
        from: PathBuf,
        folder: PathBuf,
        moving: bool,
    },
    Recycle(PathBuf),
    Open(PathBuf, bool),
}

impl Operation {
    pub fn run(self, window: Window) -> Result<(), String> {
        match self {
            Self::Create(path) => fs::create_dir(path).map_err(|error| error.to_string()),
            Self::Rename(from, to) => rename(&from, &to).map_err(|error| error.to_string()),
            Self::Transfer {
                from,
                folder,
                moving,
            } => {
                let name = from.file_name().ok_or("The source has no file name.")?;
                let target = folder.join(name);
                match fs::symlink_metadata(&target) {
                    Ok(_) => {
                        return Err(format!(
                            "An item named {} already exists in this folder.",
                            name.to_string_lossy()
                        ))
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.to_string()),
                }
                let folder_real = fs::canonicalize(&folder).map_err(|error| error.to_string())?;
                let source_real = fs::canonicalize(&from).map_err(|error| error.to_string())?;
                if folder_real.starts_with(source_real) {
                    return Err("Choose a destination outside the source folder.".into());
                }
                shell_operation(window, &from, Some((&folder, moving)))
            }
            Self::Recycle(path) => shell_operation(window, &path, None),
            Self::Open(path, chooser) => {
                let _apartment = Apartment::new().map_err(|error| error.to_string())?;
                let buffer = wide(&path);
                // SAFETY: Both shell operations receive an absolute file path in a live buffer.
                unsafe {
                    if !chooser {
                        let result = ShellExecuteW(
                            HWND(window.raw()),
                            PCWSTR::null(),
                            PCWSTR(buffer.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
                        );
                        let code = result.0 as isize;
                        if code > 32 {
                            return Ok(());
                        }
                        if code != 31 {
                            return Err(format!(
                                "Windows could not open this file (shell error {code})."
                            ));
                        }
                    }
                    let data = OPENASINFO {
                        pcszFile: PCWSTR(buffer.as_ptr()),
                        pcszClass: PCWSTR::null(),
                        oaifInFlags: OAIF_EXEC,
                    };
                    SHOpenWithDialog(HWND(window.raw()), &data).map_err(|error| {
                        format!(
                            "Windows could not open this file.

{error}"
                        )
                    })
                }
            }
        }
    }
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    // SAFETY: Both NUL-terminated strings are valid through the call. A zero flag set
    // prevents replacing an existing destination, including when another process creates it.
    unsafe {
        MoveFileExW(
            PCWSTR(wide(from).as_ptr()),
            PCWSTR(wide(to).as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(Into::into)
}

struct Apartment;
impl Apartment {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: Every operation owns a fresh worker thread. Drop balances success.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Called on the initializing thread after all its COM interfaces drop.
        unsafe { CoUninitialize() };
    }
}

fn shell_operation(
    window: Window,
    from: &Path,
    destination: Option<(&Path, bool)>,
) -> Result<(), String> {
    let _apartment = Apartment::new().map_err(|error| error.to_string())?;
    let result = || -> windows::core::Result<()> {
        // SAFETY: This worker owns the COM apartment, item interfaces, and progress sink.
        // Path buffers are valid throughout the calls, and PerformOperations runs synchronously.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide(from).as_ptr()), None)?;
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            if !window.raw().is_null() {
                operation.SetOwnerWindow(HWND(window.raw()))?;
            }
            let sink = Progress {
                result: Cell::new(None),
            };
            let sink = windows_core::ComObject::new(sink);
            let progress = sink.to_interface::<IFileOperationProgressSink>();

            if let Some((folder, moving)) = destination {
                operation.SetOperationFlags(
                    FOF_RENAMEONCOLLISION
                        | FOF_NOCONFIRMMKDIR
                        | FOF_NOERRORUI
                        | FOFX_EARLYFAILURE
                        | FOF_NORECURSEREPARSE,
                )?;
                let target: IShellItem =
                    SHCreateItemFromParsingName(PCWSTR(wide(folder).as_ptr()), None)?;
                if moving {
                    operation.MoveItem(&item, &target, PCWSTR::null(), &progress)?;
                } else {
                    operation.CopyItem(&item, &target, PCWSTR::null(), &progress)?;
                }
            } else {
                let mut components = from.components();
                let root = match (components.next(), components.next()) {
                    (Some(Component::Prefix(prefix)), Some(Component::RootDir))
                        if matches!(prefix.kind(), std::path::Prefix::Disk(_)) =>
                    {
                        let mut root = prefix.as_os_str().to_os_string();
                        root.push("\\");
                        PathBuf::from(root)
                    }
                    _ => {
                        return Err(Error::new(
                            E_FAIL,
                            "The Recycle Bin is available here only for local fixed drives.",
                        ))
                    }
                };
                if feather_native::drive_type(&root) != 3 {
                    return Err(Error::new(
                        E_FAIL,
                        "This drive does not support recycling in Feather.",
                    ));
                }
                let mut info = SHQUERYRBINFO {
                    cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
                    ..std::mem::zeroed()
                };
                SHQueryRecycleBinW(PCWSTR(wide(&root).as_ptr()), &mut info)?;
                operation.SetOperationFlags(
                    FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NOERRORUI | FOFX_EARLYFAILURE,
                )?;
                operation.DeleteItem(&item, &progress)?;
            }
            operation.PerformOperations()?;
            if operation.GetAnyOperationsAborted()?.as_bool() {
                return Err(Error::new(
                    E_ABORT,
                    "Windows canceled or could not complete the operation.",
                ));
            }
            sink.result
                .get()
                .ok_or_else(|| Error::new(E_FAIL, "Windows did not report completion."))?
                .ok()
        }
    };
    result().map_err(|error| {
        if destination.is_none() {
            format!("Windows could not confirm that the item was sent to the Recycle Bin.\n\n{error}")
        } else {
            format!("Windows could not complete the transfer. Check the source and destination before retrying.\n\n{error}")
        }
    })
}

#[implement(IFileOperationProgressSink)]
struct Progress {
    result: Cell<Option<HRESULT>>,
}

impl Progress {
    fn record_result(&self, hr: HRESULT, output: Option<&IShellItem>) {
        self.result.set(Some(if hr.is_ok() && output.is_none() {
            E_FAIL
        } else {
            hr
        }));
    }
}

impl IFileOperationProgressSink_Impl for Progress_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, hr: HRESULT) -> windows::core::Result<()> {
        hr.ok()
    }
    fn PreRenameItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: Option<&IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: Option<&IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        output: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        self.record_result(hr, output);
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: Option<&IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: Option<&IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        output: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        self.record_result(hr, output);
        Ok(())
    }
    fn PreDeleteItem(&self, flags: u32, _: Option<&IShellItem>) -> windows::core::Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(Error::new(
                E_ABORT,
                "Windows did not offer to recycle the item.",
            ));
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        hr: HRESULT,
        recycled: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        self.record_result(hr, recycled);
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Option<&IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Option<&IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempFolder(PathBuf);
    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn shell_transfers_preserve_conflicting_files() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = TempFolder(std::env::temp_dir().join(format!(
            "Feather file operations {} {stamp}",
            std::process::id()
        )));
        fs::create_dir(&base.0).unwrap();
        let target = base.0.join("café destination");
        let window = Window::default();
        Operation::Create(target.clone()).run(window).unwrap();
        let original = base.0.join("café file.txt");
        fs::write(&original, b"source").unwrap();
        let renamed = base.0.join("café renamed.txt");
        Operation::Rename(original.clone(), renamed.clone())
            .run(window)
            .unwrap();
        assert!(!original.exists());
        let transfer = |moving| {
            Operation::Transfer {
                from: renamed.clone(),
                folder: target.clone(),
                moving,
            }
            .run(window)
        };
        transfer(false).unwrap();
        let copy = target.join(renamed.file_name().unwrap());
        assert_eq!(fs::read(&copy).unwrap(), b"source");
        fs::write(&copy, b"keep this").unwrap();
        assert!(transfer(true).is_err());
        assert_eq!(fs::read(&copy).unwrap(), b"keep this");
        assert_eq!(fs::read(&renamed).unwrap(), b"source");
        fs::remove_file(&copy).unwrap();
        transfer(true).unwrap();
        assert!(!renamed.exists());
        assert_eq!(fs::read(&copy).unwrap(), b"source");
    }
}
