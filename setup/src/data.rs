//! The pinned items that the app keeps for each user.

use crate::{known_folder, registry, remove_file};
use std::{fs, io, path::Path};
use windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData;

const PROFILES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";
/// Everything `app/src/store.rs` writes.
const FILES: [&str; 3] = ["pins.dat", "pins.tmp", "pins.unreadable"];

/// Deletes the data of every user of this PC.
pub fn delete_all() -> io::Result<()> {
    let mut result = Ok(());
    // The folder of whoever runs setup may have been moved, so ask Windows for that one.
    if let Ok(roaming) = known_folder(&FOLDERID_RoamingAppData) {
        result = delete_in(&roaming);
    }
    for id in registry::subkeys(PROFILES)? {
        let profile = registry::get_string(&format!(r"{PROFILES}\{id}"), "ProfileImagePath");
        if let Some(profile) = profile {
            result = result.and(delete_in(&Path::new(&profile).join(r"AppData\Roaming")));
        }
    }
    result
}

/// Users control these folders, so this deletes only the app's own files, by name.
fn delete_in(roaming: &Path) -> io::Result<()> {
    let dir = roaming.join("SimpleClipboardManager");
    if !dir.exists() {
        return Ok(());
    }
    for file in FILES {
        remove_file(&dir.join(file))?;
    }
    let _ = fs::remove_dir(&dir);
    Ok(())
}
