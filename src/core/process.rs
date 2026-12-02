use std::process::Command;

/// Prevent helper/console-subsystem child processes from flashing a console
/// window when ImLauncher is built as a Windows GUI application.
///
/// stdout/stderr redirection and pipes keep working normally, so callers can
/// still capture installer output, Minecraft logs, and the integrated server
/// console without showing a separate terminal window.
pub fn hide_console_window(command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = command;
    }
}
