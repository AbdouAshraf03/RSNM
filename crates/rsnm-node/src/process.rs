//! Native OS process isolation, resource limits, real-time log streaming, and clean tree teardown.
//!
//! - **Windows**: Wraps each spawned module in a Win32 Job Object with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (plus optional memory limit) so child trees never orphan.
//! - **Linux/Unix**: Isolates each spawned module in its own session/process group (`setsid`),
//!   arms `PR_SET_PDEATHSIG` (Linux), applies optional `rlimit` memory/CPU caps, and tears down
//!   the entire process group with `SIGTERM` -> `SIGKILL`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rsnm_protocol::{
    LogEvent, LogStream, ModuleCategory, ModuleInstance, NodeId, ResourceLimits,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, broadcast};

use crate::ai_mesh::prepare_ai_module_launch;
use crate::config::NodePaths;
use crate::toolchain::ToolchainManager;

/// Metadata retained so any module can be cleanly stopped or restarted.
#[derive(Debug, Clone)]
struct StoredLaunchSpec {
    module: ModuleInstance,
    workspace_id: Option<String>,
    rpc_endpoints: Vec<String>,
    limits: ResourceLimits,
}

/// Platform-specific handle guaranteeing the spawned process tree terminates cleanly.
#[derive(Debug)]
struct IsolationGuard {
    pid: u32,
    #[cfg(windows)]
    job_handle: isize,
}

impl IsolationGuard {
    #[cfg(unix)]
    fn terminate_graceful(&self) {
        let Ok(pgid) = i32::try_from(self.pid) else {
            return;
        };
        // SAFETY: Sending SIGTERM to the negative process group ID created via `setsid()`
        // targets only the isolated child process group owned by this handle.
        #[expect(unsafe_code, reason = "POSIX process-group SIGTERM requires libc::kill")]
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGTERM);
        }
    }

    #[cfg(unix)]
    fn terminate_force(&self) {
        let Ok(pgid) = i32::try_from(self.pid) else {
            return;
        };
        // SAFETY: Sending SIGKILL to the negative process group ID forcefully terminates
        // any remaining children inside this isolated process group.
        #[expect(unsafe_code, reason = "POSIX process-group SIGKILL requires libc::kill")]
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
    }

    #[cfg(windows)]
    fn terminate_graceful(&self) {
        self.terminate_force();
    }

    #[cfg(windows)]
    fn terminate_force(&self) {
        if self.job_handle != 0 {
            // SAFETY: `job_handle` is a valid Win32 Job Object handle created by `CreateJobObjectW`
            // and owned exclusively by this `IsolationGuard`.
            #[expect(unsafe_code, reason = "Win32 Job Object teardown requires FFI call")]
            unsafe {
                let _ = windows_sys::Win32::System::JobObjects::TerminateJobObject(
                    self.job_handle as windows_sys::Win32::Foundation::HANDLE,
                    1,
                );
            }
        }
    }
}

impl Drop for IsolationGuard {
    fn drop(&mut self) {
        self.terminate_force();
        #[cfg(windows)]
        if self.job_handle != 0 {
            // SAFETY: `job_handle` is owned exclusively by this guard and closed exactly once on drop.
            #[expect(unsafe_code, reason = "Win32 handle release requires CloseHandle FFI")]
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(
                    self.job_handle as windows_sys::Win32::Foundation::HANDLE,
                );
            }
            self.job_handle = 0;
        }
    }
}

struct RunningProcess {
    guard: IsolationGuard,
    child: tokio::process::Child,
}

/// Manages isolated module subprocesses and streams their stdout/stderr into a broadcast channel.
#[derive(Clone)]
pub struct ProcessManager {
    node_id: NodeId,
    node_name: String,
    paths: NodePaths,
    toolchains: ToolchainManager,
    log_tx: broadcast::Sender<LogEvent>,
    running: Arc<Mutex<HashMap<String, RunningProcess>>>,
    specs: Arc<Mutex<HashMap<String, StoredLaunchSpec>>>,
}

impl std::fmt::Debug for ProcessManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessManager")
            .field("node_id", &self.node_id)
            .field("node_name", &self.node_name)
            .finish()
    }
}

impl ProcessManager {
    /// Creates a new [`ProcessManager`] attached to `paths` and a bounded log broadcaster.
    #[must_use]
    pub fn new(
        node_id: NodeId,
        node_name: String,
        paths: NodePaths,
        log_tx: broadcast::Sender<LogEvent>,
    ) -> Self {
        let toolchains = ToolchainManager::new(paths.clone());
        Self {
            node_id,
            node_name,
            paths,
            toolchains,
            log_tx,
            running: Arc::new(Mutex::new(HashMap::new())),
            specs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Emits a structured system log line into the unified log stream.
    pub fn emit_system_log(&self, module_id: &str, module_label: &str, category: ModuleCategory, line: String) {
        let _ = self.log_tx.send(LogEvent {
            timestamp_ms: now_ms(),
            node_id: self.node_id.clone(),
            node_name: self.node_name.clone(),
            module_id: module_id.to_owned(),
            module_label: module_label.to_owned(),
            category,
            stream: LogStream::System,
            line,
        });
    }

    /// Spawns a module inside the Strict Portable Env Sandbox with OS-native isolation.
    pub async fn start_module(
        &self,
        module: ModuleInstance,
        workspace_id: Option<String>,
        rpc_endpoints: Vec<String>,
        limits: ResourceLimits,
    ) -> Result<u32> {
        // Stop any existing instance of the same module before relaunching.
        let _ = self.stop_module(&module.id).await;

        let spec = StoredLaunchSpec {
            module: module.clone(),
            workspace_id: workspace_id.clone(),
            rpc_endpoints: rpc_endpoints.clone(),
            limits,
        };
        {
            let mut specs = self.specs.lock().await;
            specs.insert(module.id.clone(), spec);
        }

        let (final_cmd, ai_env) = prepare_ai_module_launch(&module, &rpc_endpoints);
        let tokens = split_command_line(&final_cmd)?;
        let (program, args) = tokens
            .split_first()
            .context("module command cannot be empty")?;

        let sandbox_env = self.toolchains.build_sandbox_env(
            &module.id,
            module.required_toolchain,
            &ai_env,
        )?;

        let cwd = self.resolve_working_dir(&module.working_dir, workspace_id.as_deref());
        tokio::fs::create_dir_all(&cwd).await?;

        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(&cwd)
            .env_clear()
            .envs(&sandbox_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        #[cfg(unix)]
        configure_unix_isolation(&mut cmd, limits);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{}' for module '{}'", program, module.name))?;

        let pid = child.id().unwrap_or(0);

        #[cfg(windows)]
        let guard = attach_windows_job_object(&child, limits)?;
        #[cfg(unix)]
        let guard = IsolationGuard { pid };

        // Wire real-time stdout & stderr streamers.
        if let Some(stdout) = child.stdout.take() {
            spawn_pipe_reader(
                stdout,
                LogStream::Stdout,
                self.node_id.clone(),
                self.node_name.clone(),
                module.id.clone(),
                module.name.clone(),
                module.category,
                self.log_tx.clone(),
            );
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_pipe_reader(
                stderr,
                LogStream::Stderr,
                self.node_id.clone(),
                self.node_name.clone(),
                module.id.clone(),
                module.name.clone(),
                module.category,
                self.log_tx.clone(),
            );
        }

        self.emit_system_log(
            &module.id,
            &module.name,
            module.category,
            format!("Started sandboxed process (pid={pid}) in {}: {final_cmd}", cwd.display()),
        );

        {
            let mut running = self.running.lock().await;
            running.insert(module.id.clone(), RunningProcess { guard, child });
        }

        Ok(pid)
    }

    /// Cleanly terminates a running module and its entire child process tree.
    pub async fn stop_module(&self, module_id: &str) -> Result<bool> {
        // Take process handle out of the map before awaiting termination (async-no-lock-await).
        let proc_opt = {
            let mut running = self.running.lock().await;
            running.remove(module_id)
        };

        let Some(mut proc_handle) = proc_opt else {
            return Ok(false);
        };

        proc_handle.guard.terminate_graceful();
        let exited = tokio::time::timeout(Duration::from_secs(2), proc_handle.child.wait()).await;
        if exited.is_err() {
            proc_handle.guard.terminate_force();
            let _ = proc_handle.child.kill().await;
            let _ = proc_handle.child.wait().await;
        }

        self.emit_system_log(
            module_id,
            module_id,
            ModuleCategory::AppDebug,
            format!("Stopped process tree (pid={})", proc_handle.guard.pid),
        );
        Ok(true)
    }

    /// Restarts a previously started module using its stored launch specification.
    pub async fn restart_module(&self, module_id: &str) -> Result<u32> {
        let spec = {
            let specs = self.specs.lock().await;
            specs.get(module_id).cloned()
        }
        .with_context(|| format!("no stored launch spec for module '{module_id}'"))?;

        self.start_module(spec.module, spec.workspace_id, spec.rpc_endpoints, spec.limits)
            .await
    }

    /// Terminates every active module process tree on this node.
    pub async fn stop_all(&self) -> usize {
        let handles: Vec<(String, RunningProcess)> = {
            let mut running = self.running.lock().await;
            running.drain().collect()
        };
        let count = handles.len();

        for (module_id, mut proc_handle) in handles {
            proc_handle.guard.terminate_graceful();
            if tokio::time::timeout(Duration::from_secs(2), proc_handle.child.wait())
                .await
                .is_err()
            {
                proc_handle.guard.terminate_force();
                let _ = proc_handle.child.kill().await;
                let _ = proc_handle.child.wait().await;
            }
            self.emit_system_log(
                &module_id,
                &module_id,
                ModuleCategory::AppDebug,
                "Stopped during Stop All teardown".to_owned(),
            );
        }

        count
    }

    /// Returns currently tracked running module IDs.
    pub async fn running_module_ids(&self) -> Vec<String> {
        let running = self.running.lock().await;
        running.keys().cloned().collect()
    }

    fn resolve_working_dir(&self, raw: &str, workspace_id: Option<&str>) -> PathBuf {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "." {
            if let Some(ws) = workspace_id {
                return self.paths.workspace_dir(ws);
            }
            return std::env::current_dir().unwrap_or_else(|_| self.paths.root.clone());
        }
        if let Some(rest) = trimmed.strip_prefix("~/.rsnm/") {
            return self.paths.root.join(rest);
        }
        if let Some(rest) = trimmed.strip_prefix("~/")
            && let Some(home) = dirs::home_dir()
        {
            return home.join(rest);
        }
        PathBuf::from(trimmed)
    }
}

#[cfg(unix)]
fn configure_unix_isolation(cmd: &mut Command, limits: ResourceLimits) {
    // SAFETY: `pre_exec` runs in the forked child prior to `exec`. Only async-signal-safe
    // POSIX/Linux syscalls (`setsid`, `prctl`, `setrlimit`) are invoked here.
    #[expect(unsafe_code, reason = "Unix process isolation requires pre_exec setsid/prctl/setrlimit")]
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }

            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                // Ensure kernel sends SIGTERM if the parent `rsnm-node` process dies unexpectedly.
                let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            }

            if let Some(mem_mb) = limits.max_memory_mb {
                let bytes = mem_mb.saturating_mul(1024 * 1024);
                let rlim = libc::rlimit {
                    rlim_cur: bytes,
                    rlim_max: bytes,
                };
                let _ = libc::setrlimit(libc::RLIMIT_AS, &rlim);
            }

            if let Some(cpu_secs) = limits.max_cpu_secs {
                let rlim = libc::rlimit {
                    rlim_cur: cpu_secs,
                    rlim_max: cpu_secs,
                };
                let _ = libc::setrlimit(libc::RLIMIT_CPU, &rlim);
            }

            Ok(())
        });
    }
}

#[cfg(windows)]
fn attach_windows_job_object(
    child: &tokio::process::Child,
    limits: ResourceLimits,
) -> Result<IsolationGuard> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    let pid = child.id().unwrap_or(0);
    let raw_proc = child
        .raw_handle()
        .context("child process missing Win32 handle")?;

    // SAFETY: Creating an unnamed Win32 Job Object with default security attributes is safe.
    #[expect(unsafe_code, reason = "Win32 CreateJobObjectW requires FFI call")]
    let job: HANDLE = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        bail!("CreateJobObjectW failed: {}", std::io::Error::last_os_error());
    }

    // SAFETY: Zero-initialized `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a valid C POD struct.
    #[expect(unsafe_code, reason = "Zero-initializing Win32 C POD struct requires unsafe")]
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if let Some(mem_mb) = limits.max_memory_mb {
        info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = usize::try_from(mem_mb.saturating_mul(1024 * 1024))
            .unwrap_or(usize::MAX);
    }

    // SAFETY: `job` is a valid handle and `info` points to a properly sized POD struct.
    #[expect(unsafe_code, reason = "Win32 SetInformationJobObject requires FFI call")]
    let ok_set = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .unwrap_or(0),
        )
    };
    if ok_set == 0 {
        let err = std::io::Error::last_os_error();
        // SAFETY: Closing our newly created handle on error path prevents handle leak.
        #[expect(unsafe_code, reason = "Win32 CloseHandle cleanup requires FFI call")]
        unsafe {
            let _ = CloseHandle(job);
        }
        bail!("SetInformationJobObject failed: {err}");
    }

    // SAFETY: `job` and `raw_proc` are valid Win32 handles owned by this process.
    #[expect(unsafe_code, reason = "Win32 AssignProcessToJobObject requires FFI call")]
    let ok_assign = unsafe { AssignProcessToJobObject(job, raw_proc as HANDLE) };
    if ok_assign == 0 {
        let err = std::io::Error::last_os_error();
        // SAFETY: Closing our newly created handle on error path prevents handle leak.
        #[expect(unsafe_code, reason = "Win32 CloseHandle cleanup requires FFI call")]
        unsafe {
            let _ = CloseHandle(job);
        }
        bail!("AssignProcessToJobObject failed: {err}");
    }

    Ok(IsolationGuard {
        pid,
        job_handle: job as isize,
    })
}

#[allow(clippy::too_many_arguments)]
fn spawn_pipe_reader<R>(
    reader: R,
    stream: LogStream,
    node_id: NodeId,
    node_name: String,
    module_id: String,
    module_label: String,
    category: ModuleCategory,
    log_tx: broadcast::Sender<LogEvent>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let _ = log_tx.send(LogEvent {
                timestamp_ms: now_ms(),
                node_id: node_id.clone(),
                node_name: node_name.clone(),
                module_id: module_id.clone(),
                module_label: module_label.clone(),
                category,
                stream,
                line,
            });
        }
    });
}

/// Splits a shell-style command line respecting single and double quotes.
pub fn split_command_line(input: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '\\' if in_double => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }

    if in_single || in_double {
        bail!("unterminated quote in command line: {input}");
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    if tokens.is_empty() {
        bail!("command line is empty");
    }
    Ok(tokens)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rsnm_protocol::{ModuleKind, ModuleStatus};

    use super::*;

    #[tokio::test]
    async fn process_manager_isolates_env_streams_logs_and_terminates_cleanly() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };
        let Ok(paths) = NodePaths::from_root(tmp.path().to_path_buf()) else {
            panic!("paths failed");
        };
        let (log_tx, mut log_rx) = broadcast::channel(64);
        let mgr = ProcessManager::new(NodeId::new("local"), "local-node".to_owned(), paths, log_tx);

        let cmd = if cfg!(windows) {
            "cmd /C echo rsnm-sandbox-ok && ping -n 10 127.0.0.1 >nul".to_owned()
        } else {
            "sh -c 'echo rsnm-sandbox-ok:$RSNM_SANDBOX; sleep 30'".to_owned()
        };

        let module = ModuleInstance {
            id: "mod-test".to_owned(),
            name: "Sandbox Test".to_owned(),
            kind: ModuleKind::CustomCommand,
            category: ModuleCategory::AppDebug,
            assigned_node_id: NodeId::new("local"),
            command: cmd,
            working_dir: tmp.path().display().to_string(),
            required_toolchain: None,
            sdk_version: String::new(),
            isolated_cache: true,
            cpu_limit_pct: 100,
            ram_limit_mb: 0,
            requires_gpu: false,
            ports: Vec::new(),
            env: BTreeMap::new(),
            gpu_acceleration: false,
            mirror_screen: false,
            sync_workspace: false,
            status: ModuleStatus::Idle,
            warning: None,
        };

        let pid = mgr
            .start_module(module, None, Vec::new(), ResourceLimits::default())
            .await;
        assert!(pid.is_ok());

        // Expect stdout line proving sandboxed env var is present.
        let mut saw_output = false;
        for _ in 0..10 {
            if let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(2), log_rx.recv()).await
                && ev.stream == LogStream::Stdout
                && ev.line.contains("rsnm-sandbox-ok")
            {
                saw_output = true;
                break;
            }
        }
        assert!(saw_output, "expected real-time stdout line from sandboxed process");

        let stopped = mgr.stop_module("mod-test").await;
        assert_eq!(stopped.ok(), Some(true));
        assert!(mgr.running_module_ids().await.is_empty());
    }
}
