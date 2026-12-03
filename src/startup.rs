use std::path::Path;

pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const STARTUP_VALUE_NAME: &str = "VideoDubber";

/// Abstraction over a Windows Registry Run key store so startup registration
/// can be unit-tested without mutating the host registry.
pub trait RegistryStore {
    fn get_value(&self, name: &str) -> Result<Option<String>, String>;
    fn set_value(&mut self, name: &str, value: &str) -> Result<(), String>;
    fn delete_value(&mut self, name: &str) -> Result<(), String>;
}

/// Formats the command written to `HKCU\...\Run` to launch Video Dubber silently in the tray.
pub fn build_startup_command(exe_path: &Path) -> String {
    format!("\"{}\" --serve --tray", exe_path.display())
}

/// Checks whether the startup entry is currently registered in `store`.
pub fn is_startup_enabled(store: &dyn RegistryStore) -> Result<bool, String> {
    match store.get_value(STARTUP_VALUE_NAME)? {
        Some(val) => Ok(!val.trim().is_empty()),
        None => Ok(false),
    }
}

/// Enables or disables the Windows startup entry in `store`.
pub fn set_startup_enabled(
    store: &mut dyn RegistryStore,
    enabled: bool,
    exe_path: &Path,
) -> Result<(), String> {
    if enabled {
        let cmd = build_startup_command(exe_path);
        store.set_value(STARTUP_VALUE_NAME, &cmd)
    } else {
        store.delete_value(STARTUP_VALUE_NAME)
    }
}

#[cfg(windows)]
pub struct WindowsRunRegistry;

#[cfg(windows)]
impl RegistryStore for WindowsRunRegistry {
    fn get_value(&self, name: &str) -> Result<Option<String>, String> {
        use std::io::ErrorKind;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(RUN_SUBKEY, KEY_READ) {
            Ok(k) => k,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Failed to open HKCU\\{}: {}", RUN_SUBKEY, e)),
        };

        match key.get_value::<String, _>(name) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("Failed to read registry value '{}': {}", name, e)),
        }
    }

    fn set_value(&mut self, name: &str, value: &str) -> Result<(), String> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(RUN_SUBKEY)
            .map_err(|e| format!("Failed to open/create HKCU\\{}: {}", RUN_SUBKEY, e))?;

        key.set_value(name, &value)
            .map_err(|e| format!("Failed to write registry value '{}': {}", name, e))
    }

    fn delete_value(&mut self, name: &str) -> Result<(), String> {
        use std::io::ErrorKind;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(RUN_SUBKEY, KEY_SET_VALUE) {
            Ok(k) => k,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Failed to open HKCU\\{}: {}", RUN_SUBKEY, e)),
        };

        match key.delete_value(name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Failed to delete registry value '{}': {}", name, e)),
        }
    }
}

#[cfg(not(windows))]
pub struct WindowsRunRegistry;

#[cfg(not(windows))]
impl RegistryStore for WindowsRunRegistry {
    fn get_value(&self, _name: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn set_value(&mut self, _name: &str, _value: &str) -> Result<(), String> {
        Err("Windows startup registration is only supported on Windows".to_string())
    }

    fn delete_value(&mut self, _name: &str) -> Result<(), String> {
        Ok(())
    }
}
