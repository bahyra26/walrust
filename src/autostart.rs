//! Starting together with Windows, for this user only.
use windows_registry::CURRENT_USER;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Walrust";
/// Start in the tray, without a window.
pub const HIDDEN: &str = "--hidden";

pub fn is_on() -> bool {
    CURRENT_USER
        .open(RUN)
        .and_then(|k| k.get_string(NAME))
        .is_ok()
}

pub fn set(on: bool) -> Result<(), Box<dyn std::error::Error>> {
    let key = CURRENT_USER.create(RUN)?;
    if on {
        let exe = std::env::current_exe()?;
        key.set_string(NAME, format!("\"{}\" {HIDDEN}", exe.display()))?;
    } else {
        key.remove_value(NAME)?;
    }
    Ok(())
}
