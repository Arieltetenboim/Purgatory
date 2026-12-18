use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;

use crate::log_buffer::{IncomingLog, append_file_line};
use crate::paths::exe_name;
use crate::process::{DiscoveredProcess, ProcessLifetime};

#[derive(Clone, Debug)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Inherited environment keys removed from this child. Applied after `env`,
    /// so a removed key is not kept from the parent process.
    pub env_remove: Vec<String>,
    pub log_name: &'static str,
    /// Live UI pump (session jobs). Detached server uses file stdio instead.
    pub ui_pump: bool,
    pub lifetime: ProcessLifetime,
}

/// Stable enough to reject PID reuse across Hub restarts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub exe_path: PathBuf,
    /// Seconds since UNIX epoch from the OS process table.
    pub start_time_secs: u64,
}

pub trait ProcessBackend {
    fn spawn(
        &mut self,
        spec: SpawnSpec,
        incoming: &IncomingLog,
        log_dir: &Path,
    ) -> Result<u32, String>;
    fn try_wait(&mut self, pid: u32) -> Option<i32>;
    fn is_alive(&mut self, pid: u32) -> bool;
    /// Live process identity, or `None` when the PID is gone or unreadable.
    fn process_identity(&mut self, pid: u32) -> Option<ProcessIdentity>;
    fn kill_tree(&mut self, pid: u32);
    fn discover_workspace(&mut self, stem: &str, target_prefix: &Path) -> Vec<DiscoveredProcess>;
    /// Drop the wait-handle without killing. Used so Hub exit does not reap a detached server.
    fn detach(&mut self, pid: u32);
    fn run_capture(&mut self, spec: SpawnSpec) -> Result<CapturedOutput, String>;
    /// Visible console (quality gate / analyze). Detached from Hub lifetime.
    fn spawn_visible(&mut self, spec: SpawnSpec) -> Result<u32, String>;
    /// Kill All only: cargo process whose command line contains this workspace root.
    fn kill_workspace_cargo(&mut self, root: &Path) -> usize;
}

#[derive(Clone, Debug, Default)]
pub struct CapturedOutput {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
}

enum OwnedChild {
    Session(Child),
    Detached(Child),
}

pub struct StdProcessBackend {
    children: HashMap<u32, OwnedChild>,
    reaped: HashMap<u32, i32>,
}

impl StdProcessBackend {
    pub fn new() -> Self {
        Self {
            children: HashMap::new(),
            reaped: HashMap::new(),
        }
    }

    fn reap_child(&mut self, pid: u32) -> Option<i32> {
        let child = match self.children.get_mut(&pid) {
            Some(OwnedChild::Session(c) | OwnedChild::Detached(c)) => c,
            None => return None,
        };
        match child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) => {
                self.children.remove(&pid);
                Some(status.code().unwrap_or(1))
            }
            Err(_) => {
                self.children.remove(&pid);
                Some(1)
            }
        }
    }
}

impl Default for StdProcessBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StdProcessBackend {
    fn drop(&mut self) {
        let pids: Vec<(u32, bool)> = self
            .children
            .iter()
            .map(|(pid, c)| (*pid, matches!(c, OwnedChild::Session(_))))
            .collect();
        for (pid, session) in pids {
            if session {
                kill_process_tree(pid);
            }
            self.children.remove(&pid);
        }
    }
}

impl ProcessBackend for StdProcessBackend {
    fn spawn(
        &mut self,
        spec: SpawnSpec,
        incoming: &IncomingLog,
        log_dir: &Path,
    ) -> Result<u32, String> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null());
        configure_child_env(&mut cmd, &spec);

        let log_path = log_dir.join(format!("{}.log", spec.log_name));
        let secrets = connection_secrets(&spec.env);
        let mut child = if spec.lifetime == ProcessLifetime::Detached {
            spawn_detached(&spec, &log_path)?
        } else {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            apply_session_flags(&mut cmd);
            apply_own_process_group(&mut cmd);
            cmd.spawn()
                .map_err(|e| format!("failed to start {}: {e}", spec.program.display()))?
        };
        let pid = child.id();
        if spec.lifetime != ProcessLifetime::Detached && spec.ui_pump {
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            if let Some(out) = stdout {
                spawn_pump(
                    spec.log_name,
                    out,
                    log_path.clone(),
                    Some(incoming.clone()),
                    secrets.clone(),
                );
            }
            if let Some(err) = stderr {
                spawn_pump(
                    spec.log_name,
                    err,
                    log_path,
                    Some(incoming.clone()),
                    secrets.clone(),
                );
            }
        } else if spec.lifetime != ProcessLifetime::Detached {
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            if let Some(out) = stdout {
                spawn_pump(spec.log_name, out, log_path.clone(), None, secrets.clone());
            }
            if let Some(err) = stderr {
                spawn_pump(spec.log_name, err, log_path, None, secrets);
            }
        }
        let owned = match spec.lifetime {
            ProcessLifetime::Session => OwnedChild::Session(child),
            ProcessLifetime::Detached => OwnedChild::Detached(child),
        };
        self.children.insert(pid, owned);
        Ok(pid)
    }

    fn try_wait(&mut self, pid: u32) -> Option<i32> {
        if let Some(code) = self.reaped.remove(&pid) {
            return Some(code);
        }
        if let Some(code) = self.reap_child(pid) {
            return Some(code);
        }
        None
    }

    fn is_alive(&mut self, pid: u32) -> bool {
        if self.reaped.contains_key(&pid) {
            return false;
        }
        if self.children.contains_key(&pid) {
            if let Some(code) = self.reap_child(pid) {
                self.reaped.insert(pid, code);
                return false;
            }
            return true;
        }
        pid_alive_external(pid)
    }

    fn process_identity(&mut self, pid: u32) -> Option<ProcessIdentity> {
        if !self.is_alive(pid) {
            return None;
        }
        read_process_identity(pid)
    }

    fn kill_tree(&mut self, pid: u32) {
        kill_process_tree(pid);
        self.children.remove(&pid);
    }

    fn discover_workspace(&mut self, stem: &str, target_prefix: &Path) -> Vec<DiscoveredProcess> {
        discover_under_target(stem, target_prefix)
    }

    fn detach(&mut self, pid: u32) {
        if let Some(OwnedChild::Session(child)) = self.children.remove(&pid) {
            self.children.insert(pid, OwnedChild::Detached(child));
        }
    }

    fn run_capture(&mut self, spec: SpawnSpec) -> Result<CapturedOutput, String> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_child_env(&mut cmd, &spec);
        apply_session_flags(&mut cmd);
        let output = cmd
            .output()
            .map_err(|e| format!("failed to run {}: {e}", spec.program.display()))?;
        Ok(CapturedOutput {
            exit: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn spawn_visible(&mut self, spec: SpawnSpec) -> Result<u32, String> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args).current_dir(&spec.cwd);
        configure_child_env(&mut cmd, &spec);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0000_0010 | CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP);
        }
        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to start visible {}: {e}", spec.program.display()))?;
        let pid = child.id();
        self.children.insert(pid, OwnedChild::Detached(child));
        Ok(pid)
    }

    fn kill_workspace_cargo(&mut self, root: &Path) -> usize {
        let pids = discover_workspace_cargo(root);
        let n = pids.len();
        for pid in pids {
            self.kill_tree(pid);
        }
        n
    }
}

fn open_inheritable_append(path: &Path) -> Result<std::fs::File, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    opts.open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))
}

fn spawn_pump(
    name: &'static str,
    stream: impl Read + Send + 'static,
    log_path: PathBuf,
    incoming: Option<IncomingLog>,
    secrets: Vec<String>,
) {
    thread::Builder::new()
        .name(format!("purgatory-log-{name}"))
        .spawn(move || {
            let reader = BufReader::new(stream);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let line = redact_process_text(&line.replace('\u{0007}', ""), &secrets);
                if line.is_empty() {
                    continue;
                }
                if let Some(parent) = log_path.parent() {
                    let _ = append_file_line(
                        parent,
                        log_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("child.log"),
                        &line,
                    );
                }
                if let Some(ui) = &incoming {
                    ui.push(name, &line);
                }
            }
        })
        .ok();
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

fn redact_process_text(text: &str, secrets: &[String]) -> String {
    let mut text = purgatory_persistence::redact_connection_text(text);
    for secret in secrets {
        if secret.len() >= 4 {
            text = text.replace(secret, "[redacted]");
        }
    }
    text
}

/// Passwords embedded in connection URLs this child received, plus the
/// DEV_ADMIN token. Used only to redact process output. The returned values
/// must not be logged.
fn connection_secrets(env: &[(String, String)]) -> Vec<String> {
    let mut secrets = Vec::new();
    for (key, value) in env {
        let secret = if key == purgatory_common::DEV_ADMIN_TOKEN_ENV {
            Some(value.clone())
        } else {
            password_in_connection_url(value)
        };
        let Some(secret) = secret else {
            continue;
        };
        if secret.len() >= 4 && !secrets.iter().any(|known| known == &secret) {
            secrets.push(secret);
        }
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets
}

fn password_in_connection_url(value: &str) -> Option<String> {
    let rest = value
        .strip_prefix("postgresql://")
        .or_else(|| value.strip_prefix("postgres://"))?;
    let (userinfo, _) = rest.split_once('@')?;
    let (_, password) = userinfo.split_once(':')?;
    let password = percent_decode(password);
    if password.is_empty() {
        None
    } else {
        Some(password)
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        // Parse hex digits on bytes: slicing `text` here would panic when the
        // two bytes after `%` split a multi-byte UTF-8 character.
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
        {
            out.push(high << 4 | low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn configure_child_env(cmd: &mut Command, spec: &SpawnSpec) {
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    for key in &spec.env_remove {
        cmd.env_remove(key);
    }
}

/// Suppress a Windows console window for short-lived / session child processes.
/// No-op on non-Windows. Used by Hub session spawns and Git identity probes.
pub(crate) fn apply_session_flags(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

/// Unix: start the child as leader of its own process group so the whole tree
/// (cargo, rustc, the server) can be signalled together. No-op on Windows,
/// where `taskkill /T` walks the tree instead.
fn apply_own_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let _ = cmd;
}

fn apply_detached_flags(cmd: &mut Command, breakaway: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        if breakaway {
            flags |= CREATE_BREAKAWAY_FROM_JOB;
        }
        cmd.creation_flags(flags);
    }
    apply_own_process_group(cmd);
    let _ = breakaway;
}

fn spawn_detached(spec: &SpawnSpec, log_path: &Path) -> Result<Child, String> {
    let attempt = |breakaway: bool| -> Result<Child, String> {
        let file = open_inheritable_append(log_path)?;
        let err_file = file
            .try_clone()
            .map_err(|e| format!("clone log {}: {e}", log_path.display()))?;
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null());
        configure_child_env(&mut cmd, spec);
        cmd.stdout(Stdio::from(file));
        cmd.stderr(Stdio::from(err_file));
        apply_detached_flags(&mut cmd, breakaway);
        cmd.spawn()
            .map_err(|e| format!("failed to start {}: {e}", spec.program.display()))
    };
    match attempt(true) {
        Ok(child) => Ok(child),
        Err(first) => attempt(false).or(Err(first)),
    }
}

fn kill_process_tree(pid: u32) {
    if pid <= 4 {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        // Children are spawned as process-group leaders (see
        // `apply_own_process_group`), so `-pid` signals the whole tree (cargo,
        // rustc, the server). A pid that is not a group leader (an adopted
        // process) has no group of that id, so fall back to signalling it
        // directly.
        let _ = Command::new("sh")
            .args([
                "-c",
                r#"kill -s TERM -- "-$1" 2>/dev/null || kill -s TERM -- "$1" 2>/dev/null"#,
                "sh",
                &pid.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn pid_alive_external(pid: u32) -> bool {
    discover_pid_exists(pid)
}

fn discover_pid_exists(pid: u32) -> bool {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    sys.process(Pid::from_u32(pid)).is_some()
}

fn read_process_identity(pid: u32) -> Option<ProcessIdentity> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    let proc = sys.process(Pid::from_u32(pid))?;
    let exe = proc.exe()?.to_path_buf();
    Some(ProcessIdentity {
        exe_path: exe,
        start_time_secs: proc.start_time(),
    })
}

fn discover_workspace_cargo(root: &Path) -> Vec<u32> {
    use sysinfo::{ProcessesToUpdate, System};
    let root_needle = root.to_string_lossy().to_lowercase();
    if root_needle.is_empty() {
        return Vec::new();
    }
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut out = Vec::new();
    for (pid, proc) in sys.processes() {
        let name = proc.name().to_string_lossy();
        if !(name.eq_ignore_ascii_case("cargo.exe") || name.eq_ignore_ascii_case("cargo")) {
            continue;
        }
        let line = proc
            .cmd()
            .iter()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if line.contains(&root_needle) {
            out.push(pid.as_u32());
        }
    }
    out
}

fn discover_under_target(stem: &str, target_prefix: &Path) -> Vec<DiscoveredProcess> {
    use sysinfo::{ProcessesToUpdate, System};
    let want = exe_name(stem);
    let mut sys = System::new();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut out = Vec::new();
    for (pid, proc) in sys.processes() {
        let name = proc.name().to_string_lossy();
        if !name.eq_ignore_ascii_case(&want) {
            continue;
        }
        let Some(exe) = proc.exe() else { continue };
        if !exe.starts_with(target_prefix) {
            continue;
        }
        let args = proc
            .cmd()
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        if crate::process::is_database_admin_command(&args) {
            continue;
        }
        out.push(DiscoveredProcess {
            pid: pid.as_u32(),
            exe_path: exe.to_path_buf(),
            args,
        });
    }
    out
}

/// Test double. Spawned PIDs are synthetic; discovery is injected.
#[derive(Default)]
pub struct FakeProcessBackend {
    next_pid: u32,
    pub alive: HashMap<u32, FakeProc>,
    pub discovered: Vec<DiscoveredProcess>,
    pub spawn_log: Vec<String>,
    pub lifetimes: Vec<ProcessLifetime>,
    pub probe_exit: Option<i32>,
    pub cargo_exit: i32,
    pub hold_cargo: bool,
    pub server_spawn_fail: bool,
    pub client_spawn_fail: bool,
    pub kill_log: Vec<u32>,
    pub detach_log: Vec<u32>,
    pub harness_exit: Option<i32>,
    pub print_env_exit: i32,
    pub print_env_stdout: String,
    pub print_env_stderr: String,
    pub extra_env_log: Vec<(String, String)>,
    pub captured_env: Vec<CapturedProcessEnv>,
}

pub type CapturedProcessEnv = (String, Vec<(String, String)>, Vec<String>);

pub struct FakeProc {
    pub kind: FakeKind,
    pub pending_exit: Option<i32>,
    pub identity: Option<ProcessIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FakeKind {
    Cargo,
    Server,
    Probe,
    Harness,
    Other,
}

impl FakeProcessBackend {
    pub fn new() -> Self {
        Self {
            next_pid: 100,
            cargo_exit: 0,
            harness_exit: Some(0),
            print_env_exit: 0,
            print_env_stdout: r#"[["PURGATORY_ADMISSION_CAP","256"],["PURGATORY_METRICS_PORT","5002"],["PURGATORY_LOAD_VALIDATION","{}"]]"#.to_string(),
            ..Self::default()
        }
    }

    fn alloc(&mut self) -> u32 {
        self.next_pid += 1;
        self.next_pid
    }
}

impl ProcessBackend for FakeProcessBackend {
    fn spawn(
        &mut self,
        spec: SpawnSpec,
        _incoming: &IncomingLog,
        _log_dir: &Path,
    ) -> Result<u32, String> {
        let name = spec
            .program
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let spawned = format!("{} {}", name, spec.args.join(" "));
        self.spawn_log.push(spawned.clone());
        self.captured_env
            .push((spawned, spec.env.clone(), spec.env_remove.clone()));
        self.lifetimes.push(spec.lifetime);
        if name.contains("purgatory-server") {
            self.extra_env_log.extend(spec.env.iter().cloned());
        }
        if name.contains("purgatory-server") && self.server_spawn_fail {
            return Err("server executable failed to start".to_string());
        }
        if name.contains("purgatory-client") && self.client_spawn_fail {
            return Err("client executable failed to start".to_string());
        }
        let pid = self.alloc();
        let (kind, pending_exit) = if name.contains("cargo") {
            let pending = if self.hold_cargo {
                None
            } else {
                Some(self.cargo_exit)
            };
            (FakeKind::Cargo, pending)
        } else if spec.args.iter().any(|a| a == "--probe") {
            (FakeKind::Probe, self.probe_exit)
        } else if name.contains("purgatory-load") {
            (FakeKind::Harness, self.harness_exit)
        } else if name.contains("purgatory-client") {
            (FakeKind::Other, None)
        } else if name.contains("purgatory-server") {
            (FakeKind::Server, None)
        } else {
            (FakeKind::Other, None)
        };
        let identity = ProcessIdentity {
            exe_path: spec.program.clone(),
            start_time_secs: u64::from(pid),
        };
        self.alive.insert(
            pid,
            FakeProc {
                kind,
                pending_exit,
                identity: Some(identity),
            },
        );
        Ok(pid)
    }

    fn try_wait(&mut self, pid: u32) -> Option<i32> {
        let proc = self.alive.get_mut(&pid)?;
        if let Some(code) = proc.pending_exit {
            self.alive.remove(&pid);
            return Some(code);
        }
        None
    }

    fn is_alive(&mut self, pid: u32) -> bool {
        self.alive.contains_key(&pid)
    }

    fn process_identity(&mut self, pid: u32) -> Option<ProcessIdentity> {
        self.alive.get(&pid)?.identity.clone()
    }

    fn kill_tree(&mut self, pid: u32) {
        self.kill_log.push(pid);
        self.alive.remove(&pid);
    }

    fn discover_workspace(&mut self, stem: &str, _target_prefix: &Path) -> Vec<DiscoveredProcess> {
        self.discovered
            .iter()
            .filter(|d| {
                d.exe_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(stem))
            })
            .cloned()
            .collect()
    }

    fn detach(&mut self, pid: u32) {
        self.detach_log.push(pid);
    }

    fn run_capture(&mut self, spec: SpawnSpec) -> Result<CapturedOutput, String> {
        self.spawn_log.push(format!(
            "capture {} {}",
            spec.program.display(),
            spec.args.join(" ")
        ));
        Ok(CapturedOutput {
            exit: self.print_env_exit,
            stdout: self.print_env_stdout.clone(),
            stderr: self.print_env_stderr.clone(),
        })
    }

    fn spawn_visible(&mut self, spec: SpawnSpec) -> Result<u32, String> {
        self.spawn_log.push(format!(
            "visible {} {}",
            spec.program.display(),
            spec.args.join(" ")
        ));
        self.lifetimes.push(ProcessLifetime::Detached);
        let pid = self.alloc();
        self.alive.insert(
            pid,
            FakeProc {
                kind: FakeKind::Other,
                pending_exit: None,
                identity: None,
            },
        );
        Ok(pid)
    }

    fn kill_workspace_cargo(&mut self, _root: &Path) -> usize {
        let pids: Vec<u32> = self
            .alive
            .iter()
            .filter(|(_, p)| p.kind == FakeKind::Cargo)
            .map(|(pid, _)| *pid)
            .collect();
        let n = pids.len();
        for pid in pids {
            self.kill_tree(pid);
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_process_receives_runtime_settings_and_drops_removed_keys() {
        let mut cmd = env_dump_command();
        cmd.env(
            "PURGATORY_DATABASE_ADMIN_URL",
            "postgresql://postgres:admin-secret-value@127.0.0.1:5432/postgres?sslmode=disable",
        );
        cmd.env(
            "PURGATORY_DATABASE_MIGRATION_URL",
            "postgresql://purgatory_migrator:migration-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable",
        );
        configure_child_env(
            &mut cmd,
            &SpawnSpec {
                program: PathBuf::new(),
                args: Vec::new(),
                cwd: PathBuf::new(),
                env: vec![
                    (
                        "PURGATORY_DATABASE_URL".into(),
                        "postgresql://purgatory_dev:runtime-secret-value@127.0.0.1:5432/Purgatory_dev?sslmode=disable".into(),
                    ),
                    ("PURGATORY_DATABASE_SCHEMA".into(), "purgatory_game".into()),
                    ("PURGATORY_DEPLOYMENT_ID".into(), "purgatory-dev".into()),
                ],
                env_remove: vec![
                    "PURGATORY_DATABASE_ADMIN_URL".into(),
                    "PURGATORY_DATABASE_MIGRATION_URL".into(),
                ],
                log_name: "test",
                ui_pump: false,
                lifetime: ProcessLifetime::Session,
            },
        );
        let output = cmd.output().expect("environment dump");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("PURGATORY_DATABASE_SCHEMA=purgatory_game"),
            "child is missing the schema"
        );
        assert!(
            text.contains("PURGATORY_DEPLOYMENT_ID=purgatory-dev"),
            "child is missing the deployment id"
        );
        assert!(
            text.contains("Purgatory_dev"),
            "child is missing the database name"
        );
        assert!(
            text.contains("runtime-secret-value"),
            "child is missing the runtime credential"
        );
        assert!(
            !text.contains("admin-secret-value"),
            "child kept the administrator credential"
        );
        assert!(
            !text.contains("migration-secret-value"),
            "child kept the migration credential"
        );
    }

    #[test]
    fn process_output_redacts_connection_urls_and_embedded_passwords() {
        let env = [(
            "PURGATORY_DATABASE_ADMIN_URL".to_string(),
            "postgresql://postgres:admin-secret-value@127.0.0.1:5432/postgres?sslmode=disable"
                .to_string(),
        )];
        let secrets = connection_secrets(&env);
        let line = redact_process_text(
            "failed admin-secret-value postgresql://postgres:admin-secret-value@127.0.0.1:5432/postgres?sslmode=disable",
            &secrets,
        );
        assert!(!line.contains("admin-secret-value"));
        assert!(!line.contains("postgresql://"));
        assert!(line.contains("[redacted]"));

        let encoded = [(
            "PURGATORY_DATABASE_URL".to_string(),
            "postgresql://purgatory_dev:p%40ssword@127.0.0.1:5432/Purgatory_dev".to_string(),
        )];
        let secrets = connection_secrets(&encoded);
        let line = redact_process_text("authentication failed for p@ssword", &secrets);
        assert!(!line.contains("p@ssword"));
    }

    #[test]
    fn percent_decode_handles_multibyte_after_percent() {
        // `%` followed by a multi-byte character must not panic.
        assert_eq!(percent_decode("a%\u{e9}b"), "a%\u{e9}b");
        assert_eq!(percent_decode("%\u{e9}"), "%\u{e9}");
        assert_eq!(percent_decode("p%40ss%2"), "p@ss%2");
        assert_eq!(percent_decode("%4"), "%4");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
    }

    #[cfg(windows)]
    fn env_dump_command() -> Command {
        let mut cmd = Command::new("cmd");
        cmd.args(["/d", "/c", "set"]);
        cmd
    }

    #[cfg(not(windows))]
    fn env_dump_command() -> Command {
        Command::new("env")
    }
}
