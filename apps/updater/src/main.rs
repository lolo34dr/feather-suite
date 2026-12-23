#![cfg_attr(windows, windows_subsystem = "windows")]

use feather_update::{check_latest, current_version, Check};
use std::fs;
use std::io;
use std::path::PathBuf;

fn status_path() -> io::Result<PathBuf> {
    let folder = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Windows LocalAppData is unavailable."))?
        .join("Feather");
    fs::create_dir_all(&folder)?;
    Ok(folder.join("update-status.txt"))
}

fn main() {
    let installed = current_version();
    let status = match check_latest(&installed) {
        Ok(Check::Current) => format!("Feather {installed} is current."),
        Ok(Check::Available(version)) => format!(
            "Feather {version} is available. Automatic installation requires signed release assets."
        ),
        Err(error) => format!("Update check failed: {error}"),
    };
    if let Ok(path) = status_path() {
        let _ = fs::write(path, status);
    }
}
