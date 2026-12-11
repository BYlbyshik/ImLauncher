use std::{
    collections::HashSet,
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

use crate::core::process::hide_console_window;

use super::installer::ServerLaunchSpec;

#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessMetrics {
    pub memory_bytes: u64,
    pub cpu_percent: f32,
}

#[derive(Clone)]
pub struct ManagedServer {
    pub child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    pub log_path: PathBuf,
    pid: u32,
    started_at: Instant,
    ready: Arc<AtomicBool>,
    players: Arc<Mutex<HashSet<String>>>,
    cpu_sample: Arc<Mutex<Option<(Instant, u64)>>>,
}

impl ManagedServer {
    pub fn start_spec(spec: &ServerLaunchSpec) -> io::Result<Self> {
        let log_dir = spec.working_dir.join("logs");
        fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join("server-live.log");
        let mut command = Command::new(&spec.program);
        command
            .current_dir(&spec.working_dir)
            .args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        let mut child = command.spawn()?;
        let pid = child.id();
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let child = Arc::new(Mutex::new(child));
        let ready = Arc::new(AtomicBool::new(false));
        let players = Arc::new(Mutex::new(HashSet::new()));
        if let Some(stdout) = child.lock().ok().and_then(|mut c| c.stdout.take()) {
            pipe_reader(stdout, log_path.clone(), Arc::clone(&ready), Arc::clone(&players));
        }
        if let Some(stderr) = child.lock().ok().and_then(|mut c| c.stderr.take()) {
            pipe_reader(stderr, log_path.clone(), Arc::clone(&ready), Arc::clone(&players));
        }
        Ok(Self {
            child,
            stdin,
            log_path,
            pid,
            started_at: Instant::now(),
            ready,
            players,
            cpu_sample: Arc::new(Mutex::new(None)),
        })
    }

    pub fn is_running(&self) -> bool {
        let running=self.child.lock().ok().is_some_and(|mut child| matches!(child.try_wait(),Ok(None)));
        if !running { self.ready.store(false,Ordering::Relaxed);if let Ok(mut players)=self.players.lock(){players.clear();} }
        running
    }

    pub fn start(java: &Path, server_dir: &Path, max_memory_mb: u32, jar_name: &str) -> io::Result<Self> {
        let log_dir = server_dir.join("logs");
        fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join("server-live.log");
        let mut command = Command::new(java);
        command
            .current_dir(server_dir)
            .arg(format!("-Xms{}M", 1024u32.min(max_memory_mb.max(1024))))
            .arg(format!("-Xmx{}M", max_memory_mb.max(1024)))
            .args(["-jar", jar_name, "nogui"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        let mut child = command.spawn()?;
        let pid = child.id();
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let child = Arc::new(Mutex::new(child));
        let ready = Arc::new(AtomicBool::new(false));
        let players = Arc::new(Mutex::new(HashSet::new()));

        if let Some(stdout) = child.lock().ok().and_then(|mut c| c.stdout.take()) {
            pipe_reader(stdout, log_path.clone(), Arc::clone(&ready), Arc::clone(&players));
        }
        if let Some(stderr) = child.lock().ok().and_then(|mut c| c.stderr.take()) {
            pipe_reader(stderr, log_path.clone(), Arc::clone(&ready), Arc::clone(&players));
        }
        Ok(Self {
            child,
            stdin,
            log_path,
            pid,
            started_at: Instant::now(),
            ready,
            players,
            cpu_sample: Arc::new(Mutex::new(None)),
        })
    }

    pub fn command(&self, command: &str) -> io::Result<()> {
        if command.contains('\n') || command.contains('\r') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "multiline command rejected"));
        }
        let mut guard = self.stdin.lock().expect("server stdin lock");
        let stdin = guard.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "server stdin closed"))?;
        writeln!(stdin, "{command}")?;
        stdin.flush()
    }

    pub fn graceful_stop(&self, timeout: Duration) -> io::Result<()> {
        let _ = self.command("stop");
        let started = Instant::now();
        loop {
            if let Some(_status) = self.child.lock().expect("server child lock").try_wait()? { return Ok(()); }
            if started.elapsed() >= timeout { break; }
            thread::sleep(Duration::from_millis(250));
        }
        let mut child=self.child.lock().expect("server child lock");
        child.kill()?;
        child.wait().map(|_|())
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    pub fn uptime(&self) -> Duration {
        self.started_at.elapsed()
    }

    pub fn player_names(&self) -> Vec<String> {
        let mut rows: Vec<_> = self.players.lock().expect("server players lock").iter().cloned().collect();
        rows.sort_by_key(|name| name.to_ascii_lowercase());
        rows
    }

    pub fn process_metrics(&self) -> ProcessMetrics {
        let memory_bytes = process_memory_bytes(self.pid).unwrap_or(0);
        let Some(cpu_time) = process_cpu_time_100ns(self.pid) else {
            return ProcessMetrics { memory_bytes, cpu_percent: 0.0 };
        };
        let now = Instant::now();
        let mut sample = self.cpu_sample.lock().expect("server cpu sample lock");
        let cpu_percent = if let Some((before_at, before_cpu)) = *sample {
            let wall = now.duration_since(before_at).as_secs_f64();
            let cpu = cpu_time.saturating_sub(before_cpu) as f64 / 10_000_000.0;
            let logical = std::thread::available_parallelism().map(|v| v.get()).unwrap_or(1) as f64;
            if wall > 0.0 { ((cpu / wall / logical) * 100.0).clamp(0.0, 100.0) as f32 } else { 0.0 }
        } else {
            0.0
        };
        *sample = Some((now, cpu_time));
        ProcessMetrics { memory_bytes, cpu_percent }
    }
}

fn pipe_reader<R: io::Read + Send + 'static>(
    reader: R,
    log_path: PathBuf,
    ready: Arc<AtomicBool>,
    players: Arc<Mutex<HashSet<String>>>,
) {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    update_runtime_state(&line, &ready, &players);
                    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&log_path) {
                        let _ = file.write_all(line.as_bytes());
                    }
                }
                Err(_) => break,
            }
        }
    });
}

fn update_runtime_state(line: &str, ready: &AtomicBool, players: &Mutex<HashSet<String>>) {
    if line.contains("Done (") && line.contains("For help, type") {
        ready.store(true, Ordering::Relaxed);
    }
    let message = line.rsplit("]: ").next().unwrap_or(line).trim();
    if let Some(name) = message.strip_suffix(" joined the game") {
        let name = name.trim();
        if valid_player_name(name) { players.lock().expect("server players lock").insert(name.to_string()); }
    } else if let Some(name) = message.strip_suffix(" left the game") {
        players.lock().expect("server players lock").remove(name.trim());
    }
}

fn valid_player_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(windows)]
fn process_memory_bytes(pid: u32) -> Option<u64> {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
        },
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if handle.is_null() { return None; }
        let mut counters: PROCESS_MEMORY_COUNTERS = zeroed();
        let ok = GetProcessMemoryInfo(handle, &mut counters, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) != 0;
        let _ = CloseHandle(handle);
        ok.then_some(counters.WorkingSetSize as u64)
    }
}

#[cfg(not(windows))]
fn process_memory_bytes(_pid: u32) -> Option<u64> { None }

#[cfg(windows)]
fn process_cpu_time_100ns(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    fn filetime_value(value: FILETIME) -> u64 {
        ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() { return None; }
        let mut created = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut exited = created;
        let mut kernel = created;
        let mut user = created;
        let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        let _ = CloseHandle(handle);
        ok.then_some(filetime_value(kernel).saturating_add(filetime_value(user)))
    }
}

#[cfg(not(windows))]
fn process_cpu_time_100ns(_pid: u32) -> Option<u64> { None }
