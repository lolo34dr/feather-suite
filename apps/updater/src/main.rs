#![cfg_attr(windows, windows_subsystem = "windows")]

use feather_update::{check_latest, installed_version, Check};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

fn status_path() -> io::Result<PathBuf> {
    let folder = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Windows LocalAppData is unavailable."))?
        .join("Feather");
    fs::create_dir_all(&folder)?;
    Ok(folder.join("update-status.txt"))
}

fn main() {
    let automatic = std::env::args_os().any(|argument| argument == "--automatic");
    if automatic {
        if let Ok(path) = status_path() {
            if let Ok(age) = fs::metadata(path)
                .and_then(|metadata| metadata.modified())
                .and_then(|modified| modified.elapsed().map_err(io::Error::other))
            {
                if age < Duration::from_secs(24 * 60 * 60) {
                    return;
                }
            }
        }
    }
    let version = std::env::current_exe().and_then(|path| {
        path.parent()
            .map(installed_version)
            .unwrap_or_else(|| Err(io::Error::other("Missing install folder.")))
    });
    let status = match version {
        Ok(Some(version)) => match check_latest(&version) {
            Ok(Check::Current) => format!("Feather {version} is current."),
            Ok(Check::Available(latest)) => format!(
                "Feather {latest} is available. Automatic installation requires signed release assets."
            ),
            Err(error) => format!("Update check failed: {error}"),
        },
        Ok(None) => "Installed Feather version is unknown.".into(),
        Err(error) => format!("Could not read the installed version: {error}"),
    };
    if let Ok(path) = status_path() {
        let _ = fs::write(path, status);
    }
}
