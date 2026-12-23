use feather_native::{association_types, wide, FileApp};
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

const CLASSES: &str = r"Software\Classes";
const REGISTERED: &str = r"Software\RegisteredApplications";
const DIRECTORY_VERB: &str = "Feather.OpenFolder";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn updater_entry(folder: &Path) -> Entry {
    let mut command = OsString::from("\"");
    command.push(folder.join("feather-updater.exe"));
    command.push("\" --automatic");
    Entry {
        key: RUN_KEY.into(),
        name: "FeatherUpdater".into(),
        value: wide(&command),
    }
}

struct Entry {
    key: String,
    name: String,
    value: Vec<u16>,
}

fn entries(app: FileApp, folder: &Path) -> Vec<Entry> {
    let mut list = Vec::new();
    let mut add = |key: String, name: &str, value: &std::ffi::OsStr| {
        list.push(Entry {
            key,
            name: name.into(),
            value: wide(value),
        });
    };
    let exe = folder.join(app.exe());
    let mut command = wide("\"");
    command.pop();
    command.extend(wide(&exe).into_iter().take_while(|word| *word != 0));
    use std::os::windows::ffi::OsStringExt;
    let quoted = std::ffi::OsString::from_wide(&command);
    let command = |argument: &str| {
        let mut result = quoted.clone();
        result.push(format!("\" \"{argument}\""));
        result
    };
    if app == FileApp::Files {
        for (folder_class, argument) in [
            (r"Directory\shell", "%1"),
            (r"Directory\Background\shell", "%V"),
        ] {
            let path = format!(r"{CLASSES}\{folder_class}\{DIRECTORY_VERB}");
            add(path.clone(), "MUIVerb", "Open in Feather Files".as_ref());
            add(path.clone(), "Icon", exe.as_os_str());
            add(path.clone(), "NeverDefault", "".as_ref());
            add(
                format!(r"{path}\command"),
                "",
                &command(&format!(r"{argument}\.")),
            );
        }
        return list;
    }
    let id = app.prog_id();
    let description = app.document_type();
    let cap = format!(r"Software\Feather\{}\Capabilities", app.token());
    let prog = format!(r"{CLASSES}\{id}");
    let application = format!(r"{CLASSES}\Applications\{}", app.exe());
    add(prog.clone(), "", description.as_ref());
    add(format!(r"{prog}\DefaultIcon"), "", exe.as_os_str());
    add(format!(r"{prog}\shell\open\command"), "", &command("%1"));
    add(application.clone(), "FriendlyAppName", app.name().as_ref());
    add(
        format!(r"{application}\shell\open\command"),
        "",
        &command("%1"),
    );
    add(cap.clone(), "ApplicationName", app.name().as_ref());
    add(cap.clone(), "ApplicationDescription", description.as_ref());
    add(cap.clone(), "ApplicationIcon", exe.as_os_str());
    for extension in association_types(app) {
        add(
            format!(r"{CLASSES}\{extension}\OpenWithProgids"),
            id,
            "".as_ref(),
        );
        add(
            format!(r"{application}\SupportedTypes"),
            extension,
            "".as_ref(),
        );
        add(format!(r"{cap}\FileAssociations"), extension, id.as_ref());
    }
    add(REGISTERED.into(), app.name(), cap.as_ref());
    list
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Owns this registry handle acquired from an Open or Create call.
        unsafe { RegCloseKey(self.0) };
    }
}

fn result(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

fn open(path: &str, access: REG_SAM_FLAGS) -> io::Result<Option<Key>> {
    let mut key = null_mut();
    // SAFETY: The UTF-16 path and writable output live through the synchronous call.
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, access, &mut key) };
    if status == 2 || status == 3 {
        return Ok(None);
    }
    result(status)?;
    Ok(Some(Key(key)))
}

impl Entry {
    fn read(&self) -> io::Result<Option<Vec<u16>>> {
        let Some(key) = open(&self.key, KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let mut data = vec![0u16; 32768];
        let mut len = (data.len() * 2) as u32;
        // SAFETY: The buffer is aligned and has len bytes available. Only strings are requested.
        let status = unsafe {
            RegGetValueW(
                key.0,
                null(),
                wide(&self.name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if status == 2 {
            return Ok(None);
        }
        result(status)?;
        data.truncate(len as usize / 2);
        Ok(Some(data))
    }

    fn set(&self) -> io::Result<()> {
        let mut key = null_mut();
        // SAFETY: Creates a key in the current user's registry only. All arguments remain live.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(&self.key).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            )
        };
        result(status)?;
        let key = Key(key);
        // SAFETY: Writes the NUL-terminated UTF-16 buffer with its exact byte length.
        result(unsafe {
            RegSetValueExW(
                key.0,
                wide(&self.name).as_ptr(),
                0,
                REG_SZ,
                self.value.as_ptr().cast(),
                (self.value.len() * 2) as u32,
            )
        })
    }

    fn remove(&self) -> io::Result<()> {
        let Some(key) = open(&self.key, KEY_SET_VALUE)? else {
            return Ok(());
        };
        // SAFETY: Deletes a single named value in an open current-user key.
        let status = unsafe { RegDeleteValueW(key.0, wide(&self.name).as_ptr()) };
        if status == 2 {
            return Ok(());
        }
        result(status)
    }
}

pub fn apply(folder: &Path, selected: [bool; 4], updates: bool) -> io::Result<()> {
    let mut changes = Vec::<(Entry, bool)>::new();
    let update = (|| {
        for (app, install) in FileApp::ALL.into_iter().zip(selected) {
            for entry in entries(app, folder) {
                let current = match entry.read() {
                    // A non-string or oversized value belongs to a different registration.
                    Err(error) if !install && matches!(error.raw_os_error(), Some(234 | 1630)) => {
                        continue
                    }
                    result => result?,
                };
                if install {
                    match current {
                        None => {
                            entry.set()?;
                            changes.push((entry, true));
                        }
                        Some(value) if value == entry.value => {}
                        Some(_) => {
                            return Err(io::Error::other(format!(
                                "Another registration already uses {} in {}.",
                                entry.name, entry.key
                            )))
                        }
                    }
                } else if current.as_ref() == Some(&entry.value) {
                    entry.remove()?;
                    changes.push((entry, false));
                }
            }
        }
        let entry = updater_entry(folder);
        let current = entry.read()?;
        if updates {
            match current {
                None => {
                    entry.set()?;
                    changes.push((entry, true));
                }
                Some(value) if value == entry.value => {}
                Some(_) => {
                    return Err(io::Error::other(
                        "Another application owns the FeatherUpdater sign-in entry.",
                    ))
                }
            }
        } else if current.as_ref() == Some(&entry.value) {
            entry.remove()?;
            changes.push((entry, false));
        }
        Ok(())
    })();
    if let Err(error) = &update {
        let mut rollback_error = None;
        for (entry, was_added) in changes.into_iter().rev() {
            let result = entry.read().and_then(|current| {
                if was_added && current.as_ref() == Some(&entry.value) {
                    entry.remove()
                } else if !was_added && current.is_none() {
                    entry.set()
                } else {
                    Ok(())
                }
            });
            if let Err(error) = result {
                rollback_error = Some(error);
            }
        }
        notify();
        if let Some(restore) = rollback_error {
            return Err(io::Error::other(format!(
                "{error}\n\nCould not restore a previous Explorer registration: {restore}"
            )));
        }
        return update;
    }
    // Remove empty keys in Feather's private trees. Shared extension/registration keys stay.
    for (app, install) in FileApp::ALL.into_iter().zip(selected) {
        if install {
            continue;
        }
        let roots = if app == FileApp::Files {
            vec![
                format!(r"{CLASSES}\Directory\shell\{DIRECTORY_VERB}"),
                format!(r"{CLASSES}\Directory\Background\shell\{DIRECTORY_VERB}"),
            ]
        } else {
            vec![
                format!(r"{CLASSES}\{}", app.prog_id()),
                format!(r"{CLASSES}\Applications\{}", app.exe()),
                format!(r"Software\Feather\{}", app.token()),
            ]
        };
        for root in roots {
            let mut keys = std::collections::BTreeSet::new();
            for entry in entries(app, folder) {
                let mut key = entry.key.as_str();
                while key == root
                    || key
                        .strip_prefix(&root)
                        .is_some_and(|tail| tail.starts_with('\\'))
                {
                    keys.insert(key.to_owned());
                    let Some((parent, _)) = key.rsplit_once('\\') else {
                        break;
                    };
                    key = parent;
                }
            }
            for key in keys.into_iter().rev() {
                prune_empty(&key);
            }
        }
    }
    notify();
    Ok(())
}

pub fn updater_enabled(folder: &Path) -> io::Result<bool> {
    let entry = updater_entry(folder);
    Ok(entry.read()? == Some(entry.value))
}

pub fn set_updater(folder: &Path, enabled: bool) -> io::Result<()> {
    let entry = updater_entry(folder);
    match (enabled, entry.read()?) {
        (true, None) => entry.set(),
        (true, Some(value)) if value == entry.value => Ok(()),
        (true, Some(_)) => Err(io::Error::other(
            "Another application owns the FeatherUpdater sign-in entry.",
        )),
        (false, Some(value)) if value == entry.value => entry.remove(),
        (false, _) => Ok(()),
    }
}

pub fn is_registered(app: FileApp, folder: &Path) -> io::Result<bool> {
    entries(app, folder)
        .iter()
        .map(|entry| entry.read().map(|value| value == Some(entry.value.clone())))
        .try_fold(true, |all, entry| entry.map(|matches| all && matches))
}

fn prune_empty(path: &str) {
    let Ok(Some(key)) = open(path, KEY_QUERY_VALUE) else {
        return;
    };
    let (mut children, mut values) = (0, 0);
    // SAFETY: Requests only child and value counts. DeleteKey cannot remove subkeys.
    let status = unsafe {
        RegQueryInfoKeyW(
            key.0,
            null_mut(),
            null_mut(),
            null(),
            &mut children,
            null_mut(),
            null_mut(),
            &mut values,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    drop(key);
    if status == 0 && children == 0 && values == 0 {
        // SAFETY: The path is scoped to a private tree and is NUL-terminated.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(path).as_ptr()) };
    }
}

fn notify() {
    // SAFETY: SHCNE_ASSOCCHANGED takes no item pointers.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
}
