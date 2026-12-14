use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) fn launch_npc_lab() -> Result<(), String> {
    let root = workspace_root()?;
    #[cfg(windows)]
    {
        let launcher = root.join("tools").join("npc_lab").join("run.ps1");
        launch_hidden_powershell(&root, &launcher, &[], "npc-lab.log", LogMode::Append)
    }
    #[cfg(not(windows))]
    {
        // Same entry point and port as tools/npc_lab/run.ps1.
        launch_python_lab(
            &root,
            "npc_lab",
            "server_n6.py",
            8765,
            true,
            "npc-lab.log",
            LogMode::Append,
        )
    }
}

pub(crate) fn launch_mob_lab() -> Result<(), String> {
    let root = workspace_root()?;
    #[cfg(windows)]
    {
        let launcher = root.join("tools").join("mob_lab").join("run.ps1");
        launch_visible_powershell(&root, &launcher, &[])
    }
    #[cfg(not(windows))]
    {
        launch_python_lab(
            &root,
            "mob_lab",
            "server.py",
            8766,
            true,
            "mob-lab.log",
            LogMode::Truncate,
        )
    }
}

pub(crate) fn launch_item_lab() -> Result<(), String> {
    let root = workspace_root()?;
    #[cfg(windows)]
    {
        let launcher = root.join("tools").join("item_lab").join("run.ps1");
        launch_visible_powershell(&root, &launcher, &[])
    }
    #[cfg(not(windows))]
    {
        // item_lab/server.py derives the workspace from its own location and
        // has no --root flag.
        launch_python_lab(
            &root,
            "item_lab",
            "server.py",
            8767,
            false,
            "item-lab.log",
            LogMode::Truncate,
        )
    }
}

pub(crate) fn launch_map_lab() -> Result<(), String> {
    let root = workspace_root()?;
    #[cfg(windows)]
    {
        let launcher = root.join("tools").join("map_lab").join("run.ps1");
        launch_visible_powershell(&root, &launcher, &[])
    }
    #[cfg(not(windows))]
    {
        // Same command as tools/map_lab/run.ps1.
        launch_detached_unix(
            &root,
            "cargo",
            &["run", "-p", "purgatory-map-lab"],
            "map-lab.log",
            LogMode::Truncate,
        )
    }
}

pub(crate) fn launch_asset_slicer() -> Result<(), String> {
    let root = workspace_root()?;
    let tool = root.join("tools").join("asset_slicer").join("index.html");

    if !tool.is_file() {
        return Err(format!("Asset Slicer not found: {}", tool.display()));
    }

    #[cfg(windows)]
    {
        use std::time::{SystemTime, UNIX_EPOCH};

        let cache_bust = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| format!("asset slicer launch clock: {err}"))?
            .as_millis();
        let file_url = format!(
            "file:///{}?purgatory_reload={cache_bust}",
            tool.to_string_lossy()
                .replace('\\', "/")
                .replace(' ', "%20")
        );

        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(&file_url)
            .current_dir(&root)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("launch {file_url}: {err}"))
    }

    #[cfg(not(windows))]
    {
        open_path_unix(&tool, "Asset Slicer")
    }
}

pub(crate) fn launch_character_lab() -> Result<(), String> {
    let root = workspace_root()?;
    crate::authoring_template::export_character_lab_contract()?;
    crate::authoring_template::export_character_base_template_v1()?;
    let tool = root
        .join("tools")
        .join("Character part lab")
        .join("purgatory_character_part_tool_step1.html");

    if !tool.is_file() {
        return Err(format!("Character Lab not found: {}", tool.display()));
    }

    #[cfg(windows)]
    {
        use std::time::{SystemTime, UNIX_EPOCH};

        let cache_bust = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| format!("character lab launch clock: {err}"))?
            .as_millis();
        let file_url = format!(
            "file:///{}?purgatory_reload={cache_bust}",
            tool.to_string_lossy()
                .replace('\\', "/")
                .replace(' ', "%20")
        );

        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(&file_url)
            .current_dir(&root)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("launch {file_url}: {err}"))
    }

    #[cfg(not(windows))]
    {
        open_path_unix(&tool, "Character Lab")
    }
}

pub(crate) fn launch_quality_gate(profile: &str) -> Result<(), String> {
    let root = workspace_root()?;
    let log_path = root.join("logs").join("dev-tools").join("quality-gate.log");

    #[cfg(windows)]
    let launched = {
        let script = root.join("scripts").join("check.ps1");
        launch_hidden_powershell(
            &root,
            &script,
            &[profile],
            "quality-gate.log",
            LogMode::Truncate,
        )
    };
    #[cfg(not(windows))]
    let launched = {
        let script = root.join("scripts").join("check.sh");
        if script.is_file() {
            launch_detached_unix(
                &root,
                "bash",
                &[&script.to_string_lossy(), profile],
                "quality-gate.log",
                LogMode::Truncate,
            )
        } else {
            Err(format!("launcher not found: {}", script.display()))
        }
    };

    match launched {
        Ok(()) => Ok(()),
        Err(err) => {
            record_quality_gate_launch_failure(&log_path, &err);
            Err(err)
        }
    }
}

fn workspace_root() -> Result<PathBuf, String> {
    purgatory_dev_runtime::WorkspacePaths::detect().map(|paths| paths.root)
}

#[derive(Clone, Copy)]
enum LogMode {
    Append,
    Truncate,
}

fn open_log_pair(log_path: &Path, mode: LogMode) -> Result<(std::fs::File, std::fs::File), String> {
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create {}: {err}", parent.display()))?;
    }

    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    match mode {
        LogMode::Append => {
            options.append(true);
        }
        LogMode::Truncate => {
            options.truncate(true);
        }
    }

    let stdout = options
        .open(log_path)
        .map_err(|err| format!("open {}: {err}", log_path.display()))?;
    let stderr = stdout
        .try_clone()
        .map_err(|err| format!("clone {}: {err}", log_path.display()))?;
    Ok((stdout, stderr))
}

#[cfg(windows)]
fn launch_visible_powershell(
    root: &Path,
    script: &Path,
    extra_args: &[&str],
) -> Result<(), String> {
    if !script.is_file() {
        return Err(format!("launcher not found: {}", script.display()));
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .args(extra_args)
            .current_dir(root)
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .map(|_| ())
            .map_err(|err| format!("launch {}: {err}", script.display()))
    }
}

#[cfg(windows)]
fn launch_hidden_powershell(
    root: &Path,
    script: &Path,
    extra_args: &[&str],
    log_name: &str,
    mode: LogMode,
) -> Result<(), String> {
    if !script.is_file() {
        return Err(format!("launcher not found: {}", script.display()));
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

        let log_path = root.join("logs").join("dev-tools").join(log_name);
        let attempt = |breakaway: bool| -> Result<(), String> {
            let (stdout, stderr) = open_log_pair(&log_path, mode)?;
            let mut flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
            if breakaway {
                flags |= CREATE_BREAKAWAY_FROM_JOB;
            }

            let mut command = std::process::Command::new("powershell.exe");
            command
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(script)
                .args(extra_args)
                .current_dir(root)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::from(stdout))
                .stderr(std::process::Stdio::from(stderr))
                .creation_flags(flags)
                .spawn()
                .map(|_| ())
                .map_err(|err| format!("launch {}: {err}", script.display()))
        };

        match attempt(true) {
            Ok(()) => Ok(()),
            Err(first) => attempt(false).map_err(|second| {
                format!("{first}; fallback without job breakaway also failed: {second}")
            }),
        }
    }
}

/// macOS/Linux: open a file with the desktop's default handler.
#[cfg(not(windows))]
fn open_path_unix(path: &Path, what: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("open {what} ({}): {err}", path.display()))
}

/// macOS/Linux: run a command detached from the Hub (own process group, output
/// appended/truncated into `logs/dev-tools/<log_name>`).
#[cfg(not(windows))]
fn launch_detached_unix(
    root: &Path,
    program: &str,
    args: &[&str],
    log_name: &str,
    mode: LogMode,
) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let log_path = root.join("logs").join("dev-tools").join(log_name);
    let (stdout, stderr) = open_log_pair(&log_path, mode)?;
    std::process::Command::new(program)
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(stdout))
        .stderr(std::process::Stdio::from(stderr))
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("launch {program}: {err}"))
}

/// macOS/Linux: start a Python lab server (`tools/<lab_dir>/<script>`) the way
/// its `run.ps1` does: loopback port, `--open` to show the browser.
#[cfg(not(windows))]
fn launch_python_lab(
    root: &Path,
    lab_dir: &str,
    script: &str,
    port: u16,
    pass_root: bool,
    log_name: &str,
    mode: LogMode,
) -> Result<(), String> {
    let server = root.join("tools").join(lab_dir).join(script);
    if !server.is_file() {
        return Err(format!("launcher not found: {}", server.display()));
    }
    let python = ["python3", "python"]
        .into_iter()
        .find(|name| purgatory_dev_runtime::find_in_path(name).is_some())
        .ok_or_else(|| "Python 3 not found on PATH (python3)".to_owned())?;
    let server_arg = server.to_string_lossy().into_owned();
    let root_arg = root.to_string_lossy().into_owned();
    let port_arg = port.to_string();
    let mut args = vec![server_arg.as_str()];
    if pass_root {
        args.extend(["--root", root_arg.as_str()]);
    }
    args.extend(["--port", port_arg.as_str(), "--open"]);
    launch_detached_unix(root, python, &args, log_name, mode)
}

fn record_quality_gate_launch_failure(log_path: &Path, err: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    else {
        return;
    };
    let _ = writeln!(file, "HUB_GATE|LAUNCH_FAIL|quality|Quality Gate");
    let _ = writeln!(file, "Quality Gate launch failed: {err}");
}
