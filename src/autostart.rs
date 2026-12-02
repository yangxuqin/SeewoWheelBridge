//! Per-user startup registration under HKCU.

use std::path::Path;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "SeewoWheelBridge";

fn command_for(exe: &Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

pub fn is_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ) {
        Ok(key) => key.get_value::<String, _>(VALUE_NAME).is_ok(),
        Err(_) => false,
    }
}

pub fn set_enabled(enable: bool, exe: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(RUN_KEY)
        .map_err(|err| format!("cannot open HKCU Run key: {err}"))?;

    if enable {
        let command = command_for(exe);
        key.set_value(VALUE_NAME, &command)
            .map_err(|err| format!("cannot write autostart value: {err}"))
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("cannot remove autostart value: {err}")),
        }
    }
}

/// If the user has autostart enabled, refresh the path so moving/copying the
/// executable does not leave a stale registry command.
pub fn refresh_if_enabled(exe: &Path) -> Result<(), String> {
    if is_enabled() {
        set_enabled(true, exe)
    } else {
        Ok(())
    }
}
