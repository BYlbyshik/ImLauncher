use std::sync::atomic::{AtomicBool, Ordering};

static BACKGROUND_WORK_ENABLED: AtomicBool = AtomicBool::new(true);

pub fn pause_background_work() { BACKGROUND_WORK_ENABLED.store(false, Ordering::Relaxed); }
pub fn resume_background_work() { BACKGROUND_WORK_ENABLED.store(true, Ordering::Relaxed); }
pub fn background_work_enabled() -> bool { BACKGROUND_WORK_ENABLED.load(Ordering::Relaxed) }

#[cfg(windows)]
pub fn lower_launcher_priority() {
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS};
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(windows)]
pub fn restore_launcher_priority() {
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, NORMAL_PRIORITY_CLASS};
        let _ = SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
pub fn lower_launcher_priority() {}
#[cfg(not(windows))]
pub fn restore_launcher_priority() {}
