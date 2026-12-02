use std::{fs::{self, File}, io, path::Path, process::{Child, Command, Stdio}};

use crate::core::{config::RuntimeSettings, process::hide_console_window};
use super::power;

pub struct GameProcess {
    child: Child,
    background_paused: bool,
    priority_lowered: bool,
}

impl GameProcess {
    pub fn spawn(
        java: &Path,
        working_dir: &Path,
        args: &[String],
        log_file: &Path,
        runtime: &RuntimeSettings,
    ) -> io::Result<Self> {
        if let Some(parent) = log_file.parent() { fs::create_dir_all(parent)?; }
        let stdout = File::create(log_file)?;
        let stderr = stdout.try_clone()?;
        if runtime.pause_background_scans { power::pause_background_work(); }
        let mut command = Command::new(java);
        command
            .current_dir(working_dir)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        hide_console_window(&mut command);
        let child = command.spawn();
        let child = match child {
            Ok(child) => child,
            Err(err) => {
                if runtime.pause_background_scans { power::resume_background_work(); }
                return Err(err);
            }
        };
        // Lower only the launcher after the game exists, otherwise Windows can
        // inherit the launcher's BELOW_NORMAL priority into Minecraft.
        if runtime.lower_launcher_priority { power::lower_launcher_priority(); }
        Ok(Self {
            child,
            background_paused: runtime.pause_background_scans,
            priority_lowered: runtime.lower_launcher_priority,
        })
    }

    pub fn wait(mut self) -> io::Result<std::process::ExitStatus> {
        let status = self.child.wait();
        if self.background_paused { power::resume_background_work(); }
        if self.priority_lowered { power::restore_launcher_priority(); }
        status
    }
}
