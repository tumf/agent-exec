//! Implementation of the `run` sub-command.
//!
//! Design decisions (from design.md):
//! - `run` spawns a short-lived front-end that forks a `_supervise` child.
//! - The supervisor continues logging stdout/stderr after `run` returns.
//! - `run` returns launch metadata immediately; observation is delegated to
//!   `status` / `wait` / `tail`.

use anyhow::{Context, Result};
use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use tracing::{debug, info, warn};

use crate::jobstore::{JobDir, generate_job_id, resolve_root};
use crate::schema::{
    JobMeta, JobMetaJob, JobState, JobStateJob, JobStateResult, JobStatus, Response, RunData,
};

#[derive(Debug, Clone)]
pub struct InlineObservation {
    pub waited_ms: u64,
    pub stdout: String,
    pub stderr: String,
    pub stdout_range: [u64; 2],
    pub stderr_range: [u64; 2],
    pub stdout_total_bytes: u64,
    pub stderr_total_bytes: u64,
    pub encoding: String,
    pub state: String,
    pub exit_code: Option<i32>,
    pub finished_at: Option<String>,
    pub signal: Option<String>,
    pub duration_ms: Option<u64>,
}
use crate::tag::dedup_tags;

/// Options for the `run` sub-command.
///
/// # Definition-time option alignment rule
///
/// Every definition-time option accepted here MUST also be accepted by `create` (and vice versa),
/// since both commands write the same persisted job definition to `meta.json`. When adding a
/// new persisted metadata field, wire it through both `run` and `create` unless the spec
/// explicitly documents it as launch-only (e.g. snapshot timing, tail sizing, --wait).
#[derive(Debug)]
pub struct RunOpts<'a> {
    /// Command and arguments to execute.
    pub command: Vec<String>,
    /// Override for jobs root directory.
    pub root: Option<&'a str>,
    /// Disable best-effort auto-GC for this invocation.
    pub no_auto_gc: bool,
    /// Optional auto-GC retention override.
    pub auto_gc_older_than: Option<String>,
    /// Optional auto-GC max-jobs override.
    pub auto_gc_max_jobs: Option<u64>,
    /// Optional auto-GC max-bytes override.
    pub auto_gc_max_bytes: Option<u64>,
    /// Base auto-GC settings resolved from config/defaults.
    pub auto_gc_config: crate::gc::AutoGcConfig,
    /// Wait for inline output observation before returning.
    pub wait: bool,
    /// Maximum wait duration in seconds for inline observation.
    pub until_seconds: u64,
    /// Wait indefinitely for terminal state / observation budget.
    pub forever: bool,
    /// Maximum bytes to include from the head of each stream.
    pub max_bytes: u64,
    pub compression_mode: crate::compress::CompressionMode,
    /// WARNING: Gives up on the job, terminates it, and may permanently lose
    /// unfinished results. Use `until_seconds` to stop waiting without stopping
    /// the job.
    ///
    /// Runtime-abandonment limit in milliseconds; `0` = unlimited (the default).
    /// Any nonzero value requires [`RunOpts::acknowledge_result_loss`].
    pub abandon_job_after_ms: u64,
    /// Explicit acknowledgement that abandonment may lose unfinished results.
    ///
    /// Required when [`RunOpts::abandon_job_after_ms`] is nonzero; the launch is
    /// rejected before the job directory is created otherwise.
    pub acknowledge_result_loss: bool,
    /// Milliseconds after SIGTERM before SIGKILL; 0 = immediate SIGKILL.
    pub kill_after_ms: u64,
    /// Working directory for the command.
    pub cwd: Option<&'a str>,
    /// Environment variables as KEY=VALUE strings.
    pub env_vars: Vec<String>,
    /// Paths to env files, applied in order.
    pub env_files: Vec<String>,
    /// Whether to inherit the current process environment (default: true).
    pub inherit_env: bool,
    /// Keys to mask in JSON output (values replaced with "***").
    pub mask: Vec<String>,
    /// Optional stdin source definition persisted in meta and materialized into stdin.bin.
    pub stdin: Option<StdinSource>,
    /// Maximum bytes allowed for materialized stdin.bin (default: 64 MiB).
    pub stdin_max_bytes: u64,
    /// User-defined tags for this job (deduplicated preserving first-seen order).
    pub tags: Vec<String>,
    /// Override full.log path; None = use job dir.
    pub log: Option<&'a str>,
    /// Interval (ms) for state.json updated_at refresh; 0 = disabled.
    pub progress_every_ms: u64,
    /// Shell command string for command notification sink; executed via platform shell.
    /// None = no command sink.
    pub notify_command: Option<String>,
    /// File path for NDJSON notification sink; None = no file sink.
    pub notify_file: Option<String>,
    /// Pattern to match against output lines (output-match notification).
    pub output_pattern: Option<String>,
    /// Match type for output-match: "contains" or "regex".
    pub output_match_type: Option<String>,
    /// Stream selector: "stdout", "stderr", or "either".
    pub output_stream: Option<String>,
    /// Shell command string for output-match command sink.
    pub output_command: Option<String>,
    /// File path for output-match NDJSON file sink.
    pub output_file: Option<String>,
    /// Resolved shell wrapper argv used to execute command strings.
    /// e.g. `["sh", "-lc"]` or `["bash", "-lc"]`.
    pub shell_wrapper: Vec<String>,
    /// Executable re-executed with the reserved supervisor invocation.
    /// `None` = the current executable (correct for the standalone CLI and for
    /// embedded consumers that install the startup delegation entrypoint).
    pub supervisor_exe: Option<std::path::PathBuf>,
}

impl<'a> Default for RunOpts<'a> {
    fn default() -> Self {
        RunOpts {
            command: vec![],
            root: None,
            no_auto_gc: false,
            auto_gc_older_than: None,
            auto_gc_max_jobs: None,
            auto_gc_max_bytes: None,
            auto_gc_config: crate::gc::AutoGcConfig::default(),
            wait: true,
            until_seconds: 10,
            forever: false,
            max_bytes: 65536,
            compression_mode: crate::compress::CompressionMode::default(),
            abandon_job_after_ms: 0,
            acknowledge_result_loss: false,
            kill_after_ms: 0,
            cwd: None,
            env_vars: vec![],
            env_files: vec![],
            inherit_env: true,
            mask: vec![],
            stdin: None,
            stdin_max_bytes: DEFAULT_STDIN_MAX_BYTES,
            tags: vec![],
            log: None,
            progress_every_ms: 0,
            notify_command: None,
            notify_file: None,
            output_pattern: None,
            output_match_type: None,
            output_stream: None,
            output_command: None,
            output_file: None,
            shell_wrapper: crate::config::default_shell_wrapper(),
            supervisor_exe: None,
        }
    }
}

/// Parameters for spawning a supervisor process.
///
/// Shared by `run::execute` and `start::execute`.
#[derive(Debug, Clone)]
pub enum StdinSource {
    /// Explicit `--stdin -`: caller stdin is required and must be non-interactive.
    CallerStdin,
    /// Caller stdin detected implicitly by `run` because it is not a tty and no
    /// explicit stdin option was given. Unlike `CallerStdin`, an empty read is
    /// treated as "no stdin configured" rather than an empty `stdin.bin`.
    ImplicitCallerStdin,
    Inline(String),
    File(String),
}

pub struct SpawnSupervisorParams {
    /// Executable re-executed with the reserved supervisor invocation.
    ///
    /// The standalone CLI passes its own executable. Embedded consumers pass the
    /// executable that installs [`crate::embedded::delegate_supervisor_startup`],
    /// which defaults to the consumer binary itself.
    pub supervisor_exe: std::path::PathBuf,
    pub job_id: String,
    pub root: std::path::PathBuf,
    pub full_log_path: String,
    /// Already-admitted runtime-abandonment limit in milliseconds; 0 = unlimited.
    /// Handed to the private supervisor over its unchanged `--timeout` wire flag.
    pub abandon_job_after_ms: u64,
    pub kill_after_ms: u64,
    pub cwd: Option<String>,
    pub env_files: Vec<String>,
    pub inherit_env: bool,
    pub stdin_file: Option<String>,
    pub progress_every_ms: u64,
    pub notify_command: Option<String>,
    pub notify_file: Option<String>,
    pub shell_wrapper: Vec<String>,
    pub command: Vec<String>,
}

pub fn resolve_stdin_source(
    stdin: Option<String>,
    stdin_file: Option<String>,
) -> Option<StdinSource> {
    if let Some(value) = stdin {
        if value == "-" {
            Some(StdinSource::CallerStdin)
        } else {
            Some(StdinSource::Inline(value))
        }
    } else {
        stdin_file.map(StdinSource::File)
    }
}

/// Decide the stdin source for a `run` invocation from already-known tty state.
///
/// Explicit `--stdin` / `--stdin-file` stay authoritative. Only when neither is
/// present and caller stdin is a pipe or regular file does `run` capture it
/// implicitly, so `producer | agent-exec run -- consumer` forwards bytes without
/// requiring `--stdin -`. Any other caller stdin (`ignore_caller_stdin`: a tty,
/// or a socket that may never reach EOF) is never read.
///
/// Kept separate from the stdin probe so the decision is unit-testable.
pub fn resolve_run_stdin_source_with_tty(
    stdin: Option<String>,
    stdin_file: Option<String>,
    ignore_caller_stdin: bool,
) -> Option<StdinSource> {
    match resolve_stdin_source(stdin, stdin_file) {
        Some(explicit) => Some(explicit),
        None if ignore_caller_stdin => None,
        None => Some(StdinSource::ImplicitCallerStdin),
    }
}

/// `run`-specific stdin resolution against this process's real stdin.
///
/// Only the CLI `run` surface uses this; `create`, `start`, `restart`, `serve`,
/// and the MCP surfaces keep stdin explicit-only via [`resolve_stdin_source`].
pub fn resolve_run_stdin_source(
    stdin: Option<String>,
    stdin_file: Option<String>,
) -> Option<StdinSource> {
    resolve_run_stdin_source_with_tty(stdin, stdin_file, !caller_stdin_is_pipe_or_file())
}

/// Implicit capture reads to EOF, so it is limited to stdin kinds that reach one.
/// A socket (Node's default `child_process.spawn` stdin) can stay open forever.
fn caller_stdin_is_pipe_or_file() -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        use std::os::unix::fs::FileTypeExt;
        std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .and_then(|fd| std::fs::File::from(fd).metadata())
            .is_ok_and(|m| m.file_type().is_fifo() || m.file_type().is_file())
    }
    #[cfg(not(unix))]
    {
        !std::io::stdin().is_terminal()
    }
}

/// Reject `--stdin -` against an interactive terminal.
///
/// `ImplicitCallerStdin` is never produced for a tty caller, so it needs no
/// check here.
pub fn validate_stdin_source(stdin: Option<&StdinSource>) -> Result<()> {
    if matches!(stdin, Some(StdinSource::CallerStdin)) {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            return Err(anyhow::anyhow!(StdinRequired(
                "stdin_required: --stdin - requires non-interactive stdin (pipe/heredoc/redirect)"
                    .to_string(),
            )));
        }
    }
    Ok(())
}

fn create_stdin_file(path: &std::path::Path) -> Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("create materialized stdin {}", path.display()))
    }
    #[cfg(not(unix))]
    {
        std::fs::File::create(path)
            .with_context(|| format!("create materialized stdin {}", path.display()))
    }
}

struct LimitedWriter<W> {
    inner: W,
    written: u64,
    limit: u64,
}

impl<W: std::io::Write> std::io::Write for LimitedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() as u64 > self.limit {
            return Err(std::io::Error::other("stdin_too_large"));
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn materialize_stdin(
    job_dir: &JobDir,
    stdin: Option<&StdinSource>,
    max_bytes: u64,
) -> Result<Option<String>> {
    let Some(source) = stdin else {
        return Ok(None);
    };

    let target_name = "stdin.bin".to_string();
    let target_path = job_dir.path.join(&target_name);
    let file = create_stdin_file(&target_path)?;
    let mut target = LimitedWriter {
        inner: file,
        written: 0,
        limit: max_bytes,
    };

    let copy_result = match source {
        StdinSource::CallerStdin | StdinSource::ImplicitCallerStdin => {
            let mut stdin = std::io::stdin();
            std::io::copy(&mut stdin, &mut target).context("materialize caller stdin to stdin.bin")
        }
        StdinSource::Inline(value) => {
            use std::io::Write;
            target
                .write_all(value.as_bytes())
                .map(|_| value.len() as u64)
                .context("write inline stdin to stdin.bin")
        }
        StdinSource::File(path) => {
            let mut input = std::fs::File::open(path)
                .with_context(|| format!("open --stdin-file source {}", path))?;
            std::io::copy(&mut input, &mut target)
                .with_context(|| format!("copy --stdin-file source {} to stdin.bin", path))
        }
    };

    let copied = match copy_result {
        Ok(copied) => copied,
        Err(e) => {
            drop(target);
            let _ = std::fs::remove_file(&target_path);
            let is_too_large = e
                .chain()
                .any(|cause| cause.to_string().contains("stdin_too_large"));
            if is_too_large {
                return Err(anyhow::anyhow!(StdinTooLarge(format!(
                    "stdin_too_large: input exceeds {} byte limit",
                    max_bytes
                ))));
            }
            return Err(e);
        }
    };

    // An implicitly detected stdin that yields no bytes (for example `< /dev/null`
    // or an already-closed pipe) is indistinguishable from "no stdin configured"
    // for the child, so keep the historical null child stdin instead of leaving an
    // empty stdin.bin and a stdin_file reference behind. Explicit sources always
    // materialize, so `--stdin ""` and `--stdin -` keep their existing behavior.
    if copied == 0 && matches!(source, StdinSource::ImplicitCallerStdin) {
        drop(target);
        let _ = std::fs::remove_file(&target_path);
        return Ok(None);
    }

    Ok(Some(target_name))
}

fn resolve_stdin_path(job_dir: &JobDir, stdin_file: Option<&str>) -> Option<std::path::PathBuf> {
    stdin_file.map(|p| {
        let path = std::path::Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            job_dir.path.join(path)
        }
    })
}

#[derive(Debug)]
pub struct StdinRequired(pub String);

impl std::fmt::Display for StdinRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for StdinRequired {}

#[derive(Debug)]
pub struct StdinTooLarge(pub String);

impl std::fmt::Display for StdinTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for StdinTooLarge {}

/// First sentence of every public description of `abandon-job-after`.
///
/// Naming is the first warning; this is the second. Every launch surface — CLI
/// help, MCP schema, HTTP schema, and the public Rust API docs — begins its
/// description of the control with this text so no caller can reach it while
/// still believing it merely bounds observation.
pub const ABANDON_JOB_AFTER_WARNING: &str = "WARNING: Gives up on the job, terminates it, and may permanently lose unfinished results. Use until to stop waiting without stopping the job.";

/// Sentinel error type for an unacknowledged destructive launch request.
///
/// Raised before any job directory is created, so a rejected request never
/// leaves a persisted definition behind. Callers map it to the stable
/// `result_loss_not_acknowledged` error code.
#[derive(Debug)]
pub struct ResultLossNotAcknowledged(pub String);

impl std::fmt::Display for ResultLossNotAcknowledged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ResultLossNotAcknowledged {}

/// Sentinel error type for a removed public `timeout` launch input.
///
/// The old spelling is a migration trap, never an alias: it is rejected before
/// job creation and can no longer launch a workload. Callers map it to the
/// stable `removed_option` error code.
#[derive(Debug)]
pub struct LegacyTimeoutInput(pub String);

impl std::fmt::Display for LegacyTimeoutInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for LegacyTimeoutInput {}

/// Migration guidance for a removed public `timeout` input on `surface`.
///
/// The message names both safe replacements so the caller can pick by intent:
/// the destructive control for deliberate abandonment, and the non-destructive
/// observation bound for merely wanting to stop waiting.
pub fn legacy_timeout_migration_message(
    legacy_input: &str,
    abandon_input: &str,
    acknowledge_input: &str,
    until_input: &str,
) -> String {
    format!(
        "{legacy_input} has been removed because it did not say which lifetime it limited. \
         To give up on the job and terminate it, accepting that unfinished results may be \
         permanently lost, use {abandon_input} together with {acknowledge_input}. To stop \
         waiting without stopping the job, use {until_input}."
    )
}

/// Guidance for a destructive launch request that carries no acknowledgement.
pub fn result_loss_acknowledgement_message(
    abandon_input: &str,
    acknowledge_input: &str,
    until_input: &str,
) -> String {
    format!(
        "{ABANDON_JOB_AFTER_WARNING} {abandon_input} therefore requires {acknowledge_input}. \
         Re-run with {acknowledge_input} to accept losing unfinished results, or use \
         {until_input} to stop waiting without stopping the job."
    )
}

/// Admission rule for the destructive runtime-abandonment control.
///
/// A zero limit is not destructive and needs no acknowledgement; any nonzero
/// limit does. Kept free of I/O so the decision is directly unit-testable.
pub fn validate_result_loss_acknowledgement(
    abandon_job_after_ms: u64,
    acknowledge_result_loss: bool,
    abandon_input: &str,
    acknowledge_input: &str,
    until_input: &str,
) -> Result<(), ResultLossNotAcknowledged> {
    if abandon_job_after_ms > 0 && !acknowledge_result_loss {
        return Err(ResultLossNotAcknowledged(
            result_loss_acknowledgement_message(abandon_input, acknowledge_input, until_input),
        ));
    }
    Ok(())
}

/// CLI spellings of the abandonment admission inputs.
pub const CLI_ABANDON_INPUT: &str = "--abandon-job-after";
/// CLI spelling of the result-loss acknowledgement flag.
pub const CLI_ACKNOWLEDGE_INPUT: &str = "--acknowledge-result-loss";
/// CLI spelling of the non-destructive observation bound.
pub const CLI_UNTIL_INPUT: &str = "--until";
/// Structured (MCP/HTTP/embedded) spelling of the abandonment control.
pub const API_ABANDON_INPUT: &str = "abandon_job_after";
/// Structured spelling of the result-loss acknowledgement.
pub const API_ACKNOWLEDGE_INPUT: &str = "acknowledge_result_loss";
/// Structured spelling of the non-destructive observation bound.
pub const API_UNTIL_INPUT: &str = "until";

/// Sentinel error type for supervisor launch failures.
///
/// Raised when the selected supervisor executable cannot be spawned, exits
/// before acknowledging startup (for example an embedding consumer that never
/// installed [`crate::embedded::delegate_supervisor_startup`]), or fails to
/// acknowledge within [`SUPERVISOR_ACK_TIMEOUT`]. Callers map it to the stable
/// `launch_failed` error code.
#[derive(Debug)]
pub struct SupervisorLaunchFailed(pub String);

impl std::fmt::Display for SupervisorLaunchFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "supervisor launch failed: {}", self.0)
    }
}

impl std::error::Error for SupervisorLaunchFailed {}

/// Fixed startup acknowledgement deadline for a delegated supervisor.
///
/// This is a launch-integrity check rather than workload observation, so it
/// applies to no-wait launches too and is independent of `--until`.
pub const SUPERVISOR_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

const SUPERVISOR_ACK_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);

/// Grace period the launcher allows for the state write that immediately follows
/// a supervisor acknowledgement it lost the marker race against.
const SUPERVISOR_ACK_GRACE: std::time::Duration = std::time::Duration::from_millis(1000);

/// Name of the per-launch acknowledgement marker inside a job directory.
///
/// The marker is claimed with an atomic `create_new`, which is the mutual
/// exclusion primitive between the launcher (committing terminal `failed` after
/// the deadline) and the delegated supervisor (committing `running`). Exactly one
/// of them can win, so a late supervisor can never resurrect a failed launch and
/// the launcher can never mark a live supervisor as failed.
pub const SUPERVISOR_ACK_FILE: &str = "supervisor.ack";

/// Atomically claim the startup acknowledgement marker for this launch attempt.
///
/// Returns `Ok(true)` when the caller claimed it, `Ok(false)` when the other side
/// already did.
pub fn claim_supervisor_ack(job_dir: &JobDir) -> Result<bool> {
    let path = job_dir.path.join(SUPERVISOR_ACK_FILE);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(anyhow::Error::new(err))
            .with_context(|| format!("claim supervisor acknowledgement marker {}", path.display())),
    }
}

/// Remove the acknowledgement marker so the job directory can be launched again.
///
/// Used by `restart`, which reuses an existing job directory for a new run.
pub fn clear_supervisor_ack(job_dir: &JobDir) -> Result<()> {
    let path = job_dir.path.join(SUPERVISOR_ACK_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(anyhow::Error::new(err))
            .with_context(|| format!("clear supervisor acknowledgement marker {}", path.display())),
    }
}

/// Resolve the default supervisor executable (the current process executable).
pub fn default_supervisor_exe() -> Result<std::path::PathBuf> {
    std::env::current_exe().context("resolve current exe")
}

/// Persist the terminal `failed` state for a job whose launch never started a workload.
///
/// No `running` transition and no completion notification are produced: the
/// workload never ran, so there is nothing to report as finished. The job
/// directory is preserved so `status` and `list` observers can still see it.
fn write_launch_failed_state(job_dir: &JobDir) -> Result<()> {
    let now = now_rfc3339();
    let state = JobState {
        job: JobStateJob {
            id: job_dir.job_id.clone(),
            status: JobStatus::Failed,
            started_at: None,
        },
        result: JobStateResult {
            exit_code: None,
            signal: None,
            duration_ms: None,
        },
        pid: None,
        finished_at: Some(now.clone()),
        updated_at: now,
        logs_drained: true,
        abandoned_by: None,
        result_loss: None,
        windows_job_name: None,
    };
    job_dir.write_state(&state)
}

/// Commit a launch failure, unless a delegated supervisor acknowledged first.
///
/// Returns `Ok(started_at)` when the supervisor won the marker race after all (the
/// launch actually succeeded), and `Err(SupervisorLaunchFailed)` when the launcher
/// won and recorded terminal `failed`.
fn commit_launch_failure(job_dir: &JobDir, reason: String) -> Result<String> {
    let launcher_won = claim_supervisor_ack(job_dir).unwrap_or(true);
    if launcher_won {
        if let Err(err) = write_launch_failed_state(job_dir) {
            warn!(
                job_id = %job_dir.job_id,
                error = %err,
                "failed to persist terminal failed state for a failed launch"
            );
        }
        return Err(anyhow::Error::new(SupervisorLaunchFailed(reason)));
    }

    // The supervisor claimed the marker first; its `running` write follows
    // immediately, so wait briefly for it before deciding.
    let deadline = std::time::Instant::now() + SUPERVISOR_ACK_GRACE;
    loop {
        if let Some(started_at) = read_acknowledged_started_at(job_dir) {
            debug!(
                job_id = %job_dir.job_id,
                "supervisor acknowledged startup while the launcher was committing failure"
            );
            return Ok(started_at);
        }
        if std::time::Instant::now() >= deadline {
            return Err(anyhow::Error::new(SupervisorLaunchFailed(format!(
                "{reason} (supervisor claimed the acknowledgement marker but never \
                 published a running state)"
            ))));
        }
        std::thread::sleep(SUPERVISOR_ACK_POLL_INTERVAL);
    }
}

/// Read the acknowledged `started_at`, or `None` while the job is still `created`.
fn read_acknowledged_started_at(job_dir: &JobDir) -> Option<String> {
    let state = job_dir.read_state().ok()?;
    if *state.status() == JobStatus::Created {
        return None;
    }
    Some(
        state
            .started_at()
            .map(|s| s.to_string())
            .unwrap_or_else(now_rfc3339),
    )
}

/// Wait for the delegated supervisor to acknowledge startup.
///
/// Acknowledgement is the supervisor's atomic transition of the pre-created job
/// out of `created`. Three failure shapes are detected: the supervisor exits
/// early (no delegation installed, or delegation rejected the invocation), it
/// never acknowledges within [`SUPERVISOR_ACK_TIMEOUT`], or it acknowledged after
/// the launcher already committed failure.
fn await_supervisor_ack(job_dir: &JobDir, supervisor: &mut std::process::Child) -> Result<String> {
    let deadline = std::time::Instant::now() + SUPERVISOR_ACK_TIMEOUT;
    loop {
        if let Some(started_at) = read_acknowledged_started_at(job_dir) {
            return Ok(started_at);
        }

        if let Ok(Some(status)) = supervisor.try_wait() {
            // The process is gone; re-check once so an acknowledgement written
            // just before exit is not misread as a failure.
            if let Some(started_at) = read_acknowledged_started_at(job_dir) {
                return Ok(started_at);
            }
            return commit_launch_failure(
                job_dir,
                format!(
                    "supervisor executable exited with {status} before acknowledging startup; \
                     the selected executable must call \
                     agent_exec::embedded::delegate_supervisor_startup() before its own \
                     argument parsing"
                ),
            );
        }

        if std::time::Instant::now() >= deadline {
            return commit_launch_failure(
                job_dir,
                format!(
                    "supervisor did not acknowledge startup within {}s",
                    SUPERVISOR_ACK_TIMEOUT.as_secs()
                ),
            );
        }

        std::thread::sleep(SUPERVISOR_ACK_POLL_INTERVAL);
    }
}

pub fn open_child_stdin(job_dir: &JobDir, stdin_file: Option<&str>) -> Result<std::process::Stdio> {
    if let Some(path) = resolve_stdin_path(job_dir, stdin_file) {
        let file = std::fs::File::open(&path)
            .with_context(|| format!("open materialized stdin {}", path.display()))?;
        Ok(std::process::Stdio::from(file))
    } else {
        Ok(std::process::Stdio::null())
    }
}

pub const DEFAULT_STDIN_MAX_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB

pub fn materialize_stdin_for_job(
    job_dir: &JobDir,
    stdin: Option<&StdinSource>,
    max_bytes: u64,
) -> Result<Option<String>> {
    materialize_stdin(job_dir, stdin, max_bytes)
}

/// Take ownership of a child process spawned by agent-exec so its exit status is
/// collected once it terminates.
///
/// On Unix, dropping `std::process::Child` does not wait for the process, so a
/// long-lived launcher (`mcp`, `serve`) accumulates one zombie entry per finished
/// supervisor until it exits. A dedicated thread owns exactly this `Child` and
/// waits for it. No process-wide `SIGCHLD` handler and no `waitpid(-1, ...)` is
/// installed, so exit statuses owned by other components are never consumed.
///
/// Reaping is resource cleanup only: it never signals the child, never blocks the
/// caller, and never touches persisted job state, so managed jobs stay detached.
/// If the launcher exits first, the operating system reparents the still-running
/// child exactly as before.
#[cfg(unix)]
pub fn reap_spawned_child(mut child: std::process::Child) {
    let child_pid = child.id();
    let spawned = std::thread::Builder::new()
        .name("agent-exec-reaper".to_string())
        .spawn(move || match child.wait() {
            Ok(status) => debug!(child_pid, ?status, "reaped spawned child"),
            Err(err) => debug!(child_pid, %err, "failed to reap spawned child"),
        });
    if let Err(err) = spawned {
        // Falling back to the previous drop-without-wait behavior is preferable to
        // failing the launch: the job itself is unaffected by a missing reaper.
        debug!(child_pid, %err, "failed to start reaper thread");
    }
}

/// Windows waits for process handles through the existing Job Object lifecycle and
/// has no zombie-entry semantics, so ownership transfer is a no-op there.
#[cfg(not(unix))]
pub fn reap_spawned_child(_child: std::process::Child) {}

/// Build the reserved supervisor invocation for `params`, excluding the
/// executable itself.
///
/// Split out of [`spawn_supervisor_process`] so this producer and its private
/// consumer, `SuperviseArgs::parse` in [`crate::embedded`], can be tested
/// against each other without spawning a process. The grammar is private: the
/// runtime-abandonment limit deliberately keeps its original `--timeout` wire
/// spelling so the internal handoff never becomes a second public migration
/// surface.
pub fn supervisor_argv(params: &SpawnSupervisorParams) -> Result<Vec<std::ffi::OsString>> {
    let mut argv: Vec<std::ffi::OsString> = vec![
        crate::embedded::SUPERVISOR_MARKER.into(),
        "--job-id".into(),
        params.job_id.clone().into(),
        "--supervise-root".into(),
        params.root.display().to_string().into(),
        "--full-log".into(),
        params.full_log_path.clone().into(),
    ];

    if params.abandon_job_after_ms > 0 {
        let abandon_job_after_seconds = params.abandon_job_after_ms.saturating_add(999) / 1000;
        argv.push("--timeout".into());
        argv.push(abandon_job_after_seconds.to_string().into());
    }
    if params.kill_after_ms > 0 {
        let kill_after_seconds = params.kill_after_ms.saturating_add(999) / 1000;
        argv.push("--kill-after".into());
        argv.push(kill_after_seconds.to_string().into());
    }
    if let Some(ref cwd) = params.cwd {
        argv.push("--cwd".into());
        argv.push(cwd.clone().into());
    }
    for env_file in &params.env_files {
        argv.push("--env-file".into());
        argv.push(env_file.clone().into());
    }
    if !params.inherit_env {
        argv.push("--no-inherit-env".into());
    }
    if let Some(ref stdin_file) = params.stdin_file {
        argv.push("--stdin-file".into());
        argv.push(stdin_file.clone().into());
    }
    if params.progress_every_ms > 0 {
        let progress_every_seconds = params.progress_every_ms.saturating_add(999) / 1000;
        argv.push("--progress-every".into());
        argv.push(progress_every_seconds.to_string().into());
    }
    if let Some(ref nc) = params.notify_command {
        argv.push("--notify-command".into());
        argv.push(nc.clone().into());
    }
    if let Some(ref nf) = params.notify_file {
        argv.push("--notify-file".into());
        argv.push(nf.clone().into());
    }
    let wrapper_json =
        serde_json::to_string(&params.shell_wrapper).context("serialize shell wrapper")?;
    argv.push("--shell-wrapper-resolved".into());
    argv.push(wrapper_json.into());

    argv.push("--".into());
    argv.extend(params.command.iter().map(std::ffi::OsString::from));
    Ok(argv)
}

/// Re-execute the selected supervisor executable and wait for it to acknowledge startup.
///
/// The caller MUST have persisted the job's `created` state before calling this;
/// the acknowledgement is detected as the supervisor's transition out of `created`.
/// On success the job is `running` and supervision is detached from this process.
/// On failure the job is left in terminal `failed` and no workload was launched.
///
/// Returns the supervisor PID and the acknowledged `started_at` timestamp.
/// Also handles the Windows Job Object handshake before returning.
pub fn spawn_supervisor_process(
    job_dir: &JobDir,
    params: SpawnSupervisorParams,
) -> Result<(u32, String)> {
    let mut supervisor_cmd = Command::new(&params.supervisor_exe);
    supervisor_cmd
        .args(supervisor_argv(&params)?)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // Own process group: a caller that signals its whole group (timeout(1),
    // agent tool cancellation) must not take the detached supervisor with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut supervisor_cmd, 0);

    let mut supervisor = match supervisor_cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            // An unusable supervisor executable is a launch failure, not an
            // internal error: commit terminal `failed` and report it as such.
            // No supervisor exists, so the launcher always wins the marker race.
            let _ = claim_supervisor_ack(job_dir);
            if let Err(state_err) = write_launch_failed_state(job_dir) {
                warn!(
                    job_id = %job_dir.job_id,
                    error = %state_err,
                    "failed to persist terminal failed state for an unspawnable supervisor"
                );
            }
            return Err(anyhow::Error::new(SupervisorLaunchFailed(format!(
                "spawn supervisor executable {}: {err}",
                params.supervisor_exe.display()
            ))));
        }
    };
    let supervisor_pid = supervisor.id();
    debug!(supervisor_pid, "supervisor spawned");

    // The supervisor — not the launcher — publishes the initial `running` state,
    // so `running` is never observable unless validated delegated supervision
    // actually claimed this job.
    let started_at = match await_supervisor_ack(job_dir, &mut supervisor) {
        Ok(started_at) => started_at,
        Err(err) => {
            reap_spawned_child(supervisor);
            return Err(err);
        }
    };

    // Windows Job Object handshake.
    #[cfg(windows)]
    {
        let handshake_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(10));
            if let Ok(current_state) = job_dir.read_state() {
                let supervisor_updated = current_state
                    .pid
                    .map(|p| p != supervisor_pid)
                    .unwrap_or(false)
                    || *current_state.status() == crate::schema::JobStatus::Failed;
                if supervisor_updated {
                    if *current_state.status() == crate::schema::JobStatus::Failed {
                        anyhow::bail!(
                            "supervisor failed to assign child process to Job Object \
                             (Windows MUST requirement); see stderr for details"
                        );
                    }
                    debug!("supervisor confirmed Job Object assignment via state.json handshake");
                    break;
                }
            }
            if std::time::Instant::now() >= handshake_deadline {
                debug!("supervisor handshake timed out; proceeding with initial state");
                break;
            }
        }
    }

    // Keep ownership of the supervisor child so long-lived launchers collect its
    // exit status instead of leaking a zombie entry. This does not wait here, so
    // the launch response and managed-job detachment are unchanged.
    reap_spawned_child(supervisor);

    Ok((supervisor_pid, started_at))
}

/// Pre-create empty log files (stdout.log, stderr.log, full.log) so they exist
/// immediately after job creation, before the supervisor starts writing.
pub fn pre_create_log_files(job_dir: &JobDir) -> Result<()> {
    for log_path in [
        job_dir.stdout_path(),
        job_dir.stderr_path(),
        job_dir.full_log_path(),
    ] {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("pre-create log file {}", log_path.display()))?;
    }
    Ok(())
}

/// Execute `run`: spawn job and return launch metadata immediately.
pub fn execute(opts: RunOpts) -> Result<()> {
    run_response(opts)?.print();
    Ok(())
}

pub fn run_response(opts: RunOpts) -> Result<Response<RunData>> {
    if opts.command.is_empty() {
        anyhow::bail!("no command specified for run");
    }

    // Admission runs before the jobs root or any job directory is touched, so a
    // rejected destructive request leaves nothing persisted behind.
    validate_result_loss_acknowledgement(
        opts.abandon_job_after_ms,
        opts.acknowledge_result_loss,
        API_ABANDON_INPUT,
        API_ACKNOWLEDGE_INPUT,
        API_UNTIL_INPUT,
    )?;

    let elapsed_start = std::time::Instant::now();

    let root = resolve_root(opts.root);
    std::fs::create_dir_all(&root)
        .with_context(|| format!("create jobs root {}", root.display()))?;

    let job_id = generate_job_id(&root)?;
    let created_at = now_rfc3339();

    // Extract only the key names from KEY=VALUE env var strings (values are not persisted).
    let env_keys: Vec<String> = opts
        .env_vars
        .iter()
        .map(|kv| kv.split('=').next().unwrap_or(kv.as_str()).to_string())
        .collect();

    // Apply masking: replace values of masked keys with "***" in env_vars for metadata.
    let masked_env_vars = mask_env_vars(&opts.env_vars, &opts.mask);

    // Resolve the effective working directory for this job.
    // If --cwd was specified, use that path; otherwise use the current process's working directory.
    // Canonicalize the path for consistent comparison; fall back to absolute path on failure.
    let effective_cwd = resolve_effective_cwd(opts.cwd);

    // Build output-match config from definition-time options (same logic as `create` and `notify set`).
    let on_output_match = crate::notify::build_output_match_config(
        opts.output_pattern,
        opts.output_match_type,
        opts.output_stream,
        opts.output_command,
        opts.output_file,
        None,
    );

    let notification =
        if opts.notify_command.is_some() || opts.notify_file.is_some() || on_output_match.is_some()
        {
            Some(crate::schema::NotificationConfig {
                notify_command: opts.notify_command.clone(),
                notify_file: opts.notify_file.clone(),
                on_output_match,
            })
        } else {
            None
        };

    // Validate and deduplicate tags (preserving first-seen order).
    let tags = dedup_tags(opts.tags)?;

    let meta = JobMeta {
        job: JobMetaJob { id: job_id.clone() },
        schema_version: crate::schema::SCHEMA_VERSION.to_string(),
        command: opts.command.clone(),
        created_at: created_at.clone(),
        root: root.display().to_string(),
        env_keys,
        env_vars: masked_env_vars.clone(),
        // Real values (meta.json is 0600): the supervisor reads them from here
        // instead of argv, and `restart` relaunches with them.
        env_vars_runtime: opts.env_vars.clone(),
        mask: opts.mask.clone(),
        cwd: Some(effective_cwd),
        notification,
        // Execution-definition fields (used by start if ever applicable).
        inherit_env: opts.inherit_env,
        env_files: opts.env_files.clone(),
        // Dual-written for one migration release so an older binary reading only
        // `timeout_ms` preserves the same limit; see `JobMeta::set_abandon_job_after_ms`.
        abandon_job_after_ms: Some(opts.abandon_job_after_ms),
        timeout_ms: Some(opts.abandon_job_after_ms),
        kill_after_ms: opts.kill_after_ms,
        progress_every_ms: opts.progress_every_ms,
        shell_wrapper: Some(opts.shell_wrapper.clone()),
        stdin_file: None,
        tags: tags.clone(),
    };

    validate_stdin_source(opts.stdin.as_ref())?;

    let job_dir = JobDir::create(&root, &job_id, &meta)?;
    let stdin_file =
        materialize_stdin_for_job(&job_dir, opts.stdin.as_ref(), opts.stdin_max_bytes)?;
    if stdin_file.is_some() {
        let mut meta_with_stdin = meta.clone();
        meta_with_stdin.stdin_file = stdin_file.clone();
        job_dir.write_meta_atomic(&meta_with_stdin)?;
    }
    info!(job_id = %job_id, "created job directory");

    // Determine the full.log path (may be overridden by --log).
    let full_log_path = if let Some(log) = opts.log {
        log.to_string()
    } else {
        job_dir.full_log_path().display().to_string()
    };

    // Pre-create empty log files so they exist before the supervisor starts.
    pre_create_log_files(&job_dir)?;

    // Publish the pre-launch `created` state. `running` is written only by the
    // delegated supervisor once it acknowledges startup, so the observable
    // sequence is `created -> running` on success and `created -> failed` when
    // the launch never produced validated supervision.
    job_dir.init_state_created()?;

    let supervisor_exe = match opts.supervisor_exe {
        Some(exe) => exe,
        None => default_supervisor_exe()?,
    };

    // Spawn the supervisor using the shared helper. It reads the real env values
    // from meta.json `env_vars_runtime`, never from argv (visible in `ps`).
    let (_supervisor_pid, _started_at) = spawn_supervisor_process(
        &job_dir,
        SpawnSupervisorParams {
            supervisor_exe,
            job_id: job_id.clone(),
            root: root.clone(),
            full_log_path: full_log_path.clone(),
            abandon_job_after_ms: opts.abandon_job_after_ms,
            kill_after_ms: opts.kill_after_ms,
            cwd: opts.cwd.map(|s| s.to_string()),
            env_files: opts.env_files.clone(),
            inherit_env: opts.inherit_env,
            stdin_file: stdin_file.clone(),
            progress_every_ms: opts.progress_every_ms,
            notify_command: opts.notify_command.clone(),
            notify_file: opts.notify_file.clone(),
            shell_wrapper: opts.shell_wrapper.clone(),
            command: opts.command.clone(),
        },
    )?;

    // Compute absolute paths for stdout.log and stderr.log.
    let stdout_log_path = job_dir.stdout_path().display().to_string();
    let stderr_log_path = job_dir.stderr_path().display().to_string();

    let observation = observe_inline_output(
        &job_dir,
        opts.wait,
        opts.until_seconds,
        opts.forever,
        opts.max_bytes,
    )?;
    let elapsed_ms = elapsed_start.elapsed().as_millis() as u64;
    let compression = crate::compress::compress(crate::compress::CompressionInput {
        command: &opts.command,
        stdout: &observation.stdout,
        stderr: &observation.stderr,
        stdout_original_bytes: observation.stdout_total_bytes,
        stderr_original_bytes: observation.stderr_total_bytes,
        mode: opts.compression_mode,
    });

    if !opts.no_auto_gc {
        let mut auto_cfg = opts.auto_gc_config.clone();
        if let Some(v) = opts.auto_gc_older_than {
            auto_cfg.older_than = v;
        }
        if let Some(v) = opts.auto_gc_max_jobs {
            auto_cfg.max_jobs = usize::try_from(v).ok();
        }
        if let Some(v) = opts.auto_gc_max_bytes {
            auto_cfg.max_bytes = Some(v);
        }
        crate::gc::maybe_run_auto_gc(&root, &auto_cfg);
    }

    let response = Response::new(
        "run",
        RunData {
            job_id,
            root: crate::jobstore::root_reference(&root)?,
            state: observation.state,
            tags,
            // Include masked env_vars in the JSON response so callers can inspect
            // which variables were set (with secret values replaced by "***").
            env_vars: masked_env_vars,
            stdout_log_path,
            stderr_log_path,
            elapsed_ms,
            waited_ms: observation.waited_ms,
            stdout: observation.stdout,
            stderr: observation.stderr,
            stdout_range: observation.stdout_range,
            stderr_range: observation.stderr_range,
            stdout_total_bytes: observation.stdout_total_bytes,
            stderr_total_bytes: observation.stderr_total_bytes,
            encoding: observation.encoding,
            exit_code: observation.exit_code,
            finished_at: observation.finished_at,
            signal: observation.signal,
            duration_ms: observation.duration_ms,
            compression,
            // Populated by adapters that own the completion contract (MCP `run`);
            // the canonical response asserts nothing about delivery by itself.
            notification: None,
        },
    );
    Ok(response)
}

/// Options for the `_supervise` internal sub-command.
///
/// Masking is the responsibility of `run` (which writes masked values to meta.json
/// and includes them in the JSON response). The supervisor only needs the real
/// environment variable values to launch the child process correctly.
#[derive(Debug)]
pub struct SuperviseOpts<'a> {
    pub job_id: &'a str,
    pub root: &'a Path,
    pub command: &'a [String],
    /// Override full.log path; None = use job dir default.
    pub full_log: Option<&'a str>,
    /// Already-admitted runtime-abandonment limit in milliseconds; 0 = unlimited.
    ///
    /// The supervisor is an internal boundary, not a public admission boundary:
    /// result-loss acknowledgement was enforced when the definition was created.
    pub abandon_job_after_ms: u64,
    /// Milliseconds after SIGTERM before SIGKILL; 0 = immediate SIGKILL.
    pub kill_after_ms: u64,
    /// Working directory for the child process.
    pub cwd: Option<&'a str>,
    /// Extra KEY=VALUE pairs applied after meta.json `env_vars_runtime`.
    /// Only an older launcher passes these (on argv); new launchers leave it empty.
    pub env_vars: Vec<String>,
    /// Paths to env files, applied in order.
    pub env_files: Vec<String>,
    /// Whether to inherit the current process environment.
    pub inherit_env: bool,
    /// Materialized stdin file path (relative to job dir) to feed child stdin.
    pub stdin_file: Option<String>,
    /// Interval (ms) for state.json updated_at refresh; 0 = disabled.
    pub progress_every_ms: u64,
    /// Shell command string for command notification sink; executed via platform shell.
    /// None = no command sink.
    pub notify_command: Option<String>,
    /// File path for NDJSON notification sink; None = no file sink.
    pub notify_file: Option<String>,
    /// Resolved shell wrapper argv used to execute command strings.
    pub shell_wrapper: Vec<String>,
}

/// Deadline `seconds` after `start`; `None` (no deadline) when it is beyond what
/// `Instant` can represent, so a huge `--until` behaves like `--forever`.
pub fn observation_deadline(start: std::time::Instant, seconds: u64) -> Option<std::time::Instant> {
    start.checked_add(std::time::Duration::from_secs(seconds))
}

/// Resolve the effective working directory for a job.
///
/// If `cwd_override` is `Some`, use that path as the base. Otherwise use the
/// current process working directory. In either case, attempt to canonicalize
/// the path for consistent comparison; on failure, fall back to the absolute
/// path representation (avoids symlink / permission issues on some systems).
pub fn observe_inline_output(
    job_dir: &JobDir,
    wait: bool,
    until_seconds: u64,
    forever: bool,
    max_bytes: u64,
) -> Result<InlineObservation> {
    let started = std::time::Instant::now();
    let deadline = if wait {
        if forever {
            None
        } else {
            observation_deadline(started, until_seconds)
        }
    } else {
        Some(started)
    };

    if wait {
        loop {
            // Output alone is no reason to return: a command that prints and then
            // fails must still be observed as failed within the budget.
            if !job_dir.read_state()?.status().is_non_terminal() {
                break;
            }

            if let Some(dl) = deadline
                && std::time::Instant::now() >= dl
            {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    let state = job_dir.read_state()?;
    let stdout = job_dir.read_head_metrics("stdout.log", max_bytes);
    let stderr = job_dir.read_head_metrics("stderr.log", max_bytes);

    Ok(InlineObservation {
        waited_ms: if wait {
            started.elapsed().as_millis() as u64
        } else {
            0
        },
        stdout: stdout.head,
        stderr: stderr.head,
        stdout_range: stdout.range,
        stderr_range: stderr.range,
        stdout_total_bytes: stdout.observed_bytes,
        stderr_total_bytes: stderr.observed_bytes,
        encoding: "utf-8-lossy".to_string(),
        state: state.status().as_str().to_string(),
        exit_code: state.exit_code(),
        signal: state.signal().map(|s| s.to_string()),
        duration_ms: state.duration_ms(),
        finished_at: state.finished_at,
    })
}

pub fn resolve_effective_cwd(cwd_override: Option<&str>) -> String {
    let base = match cwd_override {
        Some(p) => std::path::PathBuf::from(p),
        None => std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    };

    // Prefer canonicalized (resolves symlinks); fall back to making the path absolute.
    match base.canonicalize() {
        Ok(canonical) => canonical.display().to_string(),
        Err(_) => {
            // If base is already absolute, use as-is; otherwise prepend cwd.
            if base.is_absolute() {
                base.display().to_string()
            } else {
                // Best-effort: join with cwd, ignore errors.
                let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
                cwd.join(base).display().to_string()
            }
        }
    }
}

/// Mask the values of specified keys in a list of KEY=VALUE strings.
/// Keys listed in `mask_keys` will have their value replaced with "***".
pub fn mask_env_vars(env_vars: &[String], mask_keys: &[String]) -> Vec<String> {
    if mask_keys.is_empty() {
        return env_vars.to_vec();
    }
    env_vars
        .iter()
        .map(|s| {
            let (key, _val) = parse_env_var(s);
            if mask_keys.iter().any(|k| k == &key) {
                format!("{key}=***")
            } else {
                s.clone()
            }
        })
        .collect()
}

/// Parse a single KEY=VALUE or KEY= string into (key, value).
fn parse_env_var(s: &str) -> (String, String) {
    if let Some(pos) = s.find('=') {
        (s[..pos].to_string(), s[pos + 1..].to_string())
    } else {
        (s.to_string(), String::new())
    }
}

/// Load environment variables from a .env-style file.
/// Supports KEY=VALUE lines; lines starting with '#' and empty lines are ignored.
fn load_env_file(path: &str) -> Result<Vec<(String, String)>> {
    let contents =
        std::fs::read_to_string(path).with_context(|| format!("read env-file {path}"))?;
    let mut vars = Vec::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        vars.push(parse_env_var(line));
    }
    Ok(vars)
}

/// Shared state for output-match checking, used by streaming threads in `supervise`.
///
/// Reloads `meta.json` on every observed line so that a `notify set` update is
/// visible for the very next line, regardless of how recently the last reload
/// occurred.  Multiple streaming threads share the same checker via `Arc`; the
/// internal `Mutex` serialises access.
struct OutputMatchChecker {
    job_dir_path: std::path::PathBuf,
    shell_wrapper: Vec<String>,
    inner: std::sync::Mutex<OutputMatchInner>,
}

struct OutputMatchInner {
    config: Option<crate::schema::NotificationConfig>,
}

impl OutputMatchChecker {
    fn new(
        job_dir_path: std::path::PathBuf,
        shell_wrapper: Vec<String>,
        initial_config: Option<crate::schema::NotificationConfig>,
    ) -> Self {
        Self {
            job_dir_path,
            shell_wrapper,
            inner: std::sync::Mutex::new(OutputMatchInner {
                config: initial_config,
            }),
        }
    }

    /// Check a newly observed output line for a configured match.
    ///
    /// Reloads `meta.json` on every call so that `notify set` updates are
    /// visible for the next line without any delay.
    /// Dispatches `job.output.matched` events outside the lock to avoid blocking
    /// other streaming threads.
    fn check_line(&self, line: &str, stream: &str) {
        use crate::schema::{OutputMatchStream, OutputMatchType};

        // Lock, reload, evaluate match, then release before dispatching.
        let match_info: Option<crate::schema::OutputMatchConfig> = {
            let mut inner = self.inner.lock().unwrap();

            // Reload config on every line to pick up `notify set` updates immediately.
            {
                let meta_path = self.job_dir_path.join("meta.json");
                if let Ok(raw) = std::fs::read(&meta_path)
                    && let Ok(meta) = serde_json::from_slice::<crate::schema::JobMeta>(&raw)
                {
                    inner.config = meta.notification;
                }
            }

            let Some(ref notification) = inner.config else {
                return;
            };
            let Some(ref match_cfg) = notification.on_output_match else {
                return;
            };

            // Check stream filter.
            let stream_matches = match match_cfg.stream {
                OutputMatchStream::Stdout => stream == "stdout",
                OutputMatchStream::Stderr => stream == "stderr",
                OutputMatchStream::Either => true,
            };
            if !stream_matches {
                return;
            }

            // Check pattern.
            let matched = match &match_cfg.match_type {
                OutputMatchType::Contains => line.contains(&match_cfg.pattern),
                OutputMatchType::Regex => regex::Regex::new(&match_cfg.pattern)
                    .map(|re| re.is_match(line))
                    .unwrap_or(false),
            };

            if matched {
                Some(match_cfg.clone())
            } else {
                None
            }
        }; // Lock released.

        if let Some(match_cfg) = match_info {
            self.dispatch_match(line, stream, &match_cfg);
        }
    }

    /// Dispatch a `job.output.matched` event and append a delivery record to
    /// `notification_events.ndjson`.  Failures are non-fatal.
    fn dispatch_match(
        &self,
        line: &str,
        stream: &str,
        match_cfg: &crate::schema::OutputMatchConfig,
    ) {
        use std::io::Write;

        let job_id = self
            .job_dir_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");

        let stdout_log_path = self.job_dir_path.join("stdout.log").display().to_string();
        let stderr_log_path = self.job_dir_path.join("stderr.log").display().to_string();
        let events_path = self.job_dir_path.join("notification_events.ndjson");
        let events_path_str = events_path.display().to_string();

        let match_type_str = match &match_cfg.match_type {
            crate::schema::OutputMatchType::Contains => "contains",
            crate::schema::OutputMatchType::Regex => "regex",
        };

        let event = crate::schema::OutputMatchEvent {
            schema_version: crate::schema::SCHEMA_VERSION.to_string(),
            event_type: "job.output.matched".to_string(),
            job_id: job_id.to_string(),
            pattern: match_cfg.pattern.clone(),
            match_type: match_type_str.to_string(),
            stream: stream.to_string(),
            line: line.to_string(),
            stdout_log_path,
            stderr_log_path,
        };

        let event_json = serde_json::to_string(&event).unwrap_or_default();
        let mut delivery_results: Vec<crate::schema::SinkDeliveryResult> = Vec::new();

        if let Some(ref cmd) = match_cfg.command {
            delivery_results.push(dispatch_command_sink(
                cmd,
                &event_json,
                job_id,
                &events_path_str,
                &self.shell_wrapper,
                "job.output.matched",
            ));
        }
        if let Some(ref file_path) = match_cfg.file {
            delivery_results.push(dispatch_file_sink(file_path, &event_json));
        }

        // Append delivery record to notification_events.ndjson.
        let record = crate::schema::OutputMatchEventRecord {
            event,
            delivery_results,
        };
        if let Ok(record_json) = serde_json::to_string(&record)
            && let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&events_path)
        {
            let _ = writeln!(f, "{record_json}");
        }
    }
}

/// Longest `full.log` line before a newline-free stream is split (keeps the
/// supervisor's memory bounded). A split can cut a UTF-8 char; `stdout.log` /
/// `stderr.log` still hold the raw bytes.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Stream bytes from a child process output pipe to an individual log file and
/// to the shared `full.log`.
///
/// Reads byte chunks (not lines) so that output without a trailing newline is
/// still captured in the individual log immediately.  The `full.log` format
/// `"<RFC3339> [LABEL] <line>"` is maintained via a line-accumulation buffer:
/// bytes are appended to the buffer until a newline is found, at which point a
/// formatted line is written to `full.log`.  Any remaining bytes at EOF are
/// flushed as a final line.
///
/// The optional `on_line` callback is invoked for each complete line (without
/// the trailing newline) and is used to drive output-match checking.
///
/// This helper is used by both the stdout and stderr monitoring threads inside
/// [`supervise`], replacing the previously duplicated per-stream implementations.
/// Buffer size (8192 bytes) and newline-split logic are preserved unchanged.
fn stream_to_logs<R, F>(
    stream: R,
    log_path: &std::path::Path,
    full_log: std::sync::Arc<std::sync::Mutex<std::fs::File>>,
    label: &str,
    on_line: Option<F>,
) where
    R: std::io::Read,
    F: Fn(&str),
{
    use std::io::Write;
    let mut log_file = std::fs::File::create(log_path).expect("create stream log file in thread");
    let mut stream = stream;
    let mut buf = [0u8; 8192];
    // Incomplete-line buffer for full.log formatting.
    let mut line_buf: Vec<u8> = Vec::new();
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break, // EOF
            Ok(n) => {
                let chunk = &buf[..n];
                // Write raw bytes to the individual log (captures partial lines too).
                let _ = log_file.write_all(chunk);
                // Accumulate bytes for full.log line formatting. A line longer than
                // MAX_LINE_BYTES is flushed in pieces so newline-free output stays bounded.
                for &b in chunk {
                    if b == b'\n' || line_buf.len() >= MAX_LINE_BYTES {
                        let line = String::from_utf8_lossy(&line_buf);
                        if let Ok(mut fl) = full_log.lock() {
                            let ts = now_rfc3339();
                            let _ = writeln!(fl, "{ts} [{label}] {line}");
                        }
                        if let Some(ref f) = on_line {
                            f(&line);
                        }
                        line_buf.clear();
                    }
                    if b != b'\n' {
                        line_buf.push(b);
                    }
                }
            }
            Err(_) => break,
        }
    }
    // Flush any remaining incomplete line to full.log and trigger callback.
    if !line_buf.is_empty() {
        let line = String::from_utf8_lossy(&line_buf);
        if let Ok(mut fl) = full_log.lock() {
            let ts = now_rfc3339();
            let _ = writeln!(fl, "{ts} [{label}] {line}");
        }
        if let Some(ref f) = on_line {
            f(&line);
        }
    }
}

/// Internal supervisor sub-command.
///
/// Runs the target command, streams stdout/stderr to individual log files
/// (`stdout.log`, `stderr.log`) **and** to the combined `full.log`, then
/// updates `state.json` when the process finishes.
///
/// On Windows, the child process is assigned to a named Job Object so that
/// the entire process tree can be terminated with a single `kill` call.
/// The Job Object name is recorded in `state.json` as `windows_job_name`.
pub fn supervise(opts: SuperviseOpts) -> Result<()> {
    if opts.command.is_empty() {
        anyhow::bail!("supervisor: no command");
    }
    if opts.shell_wrapper.is_empty() {
        anyhow::bail!("supervisor: shell wrapper must not be empty");
    }

    // Resolve the pre-created job by its exact ID under the explicit root, then
    // confirm its persisted identity. A delegated invocation always names an
    // existing job created by the launcher, so anything else fails closed before
    // a workload can be launched.
    let job_dir = open_supervised_job(opts.root, opts.job_id)?;

    let mut acknowledged = false;
    let result = supervise_inner(opts, &job_dir, &mut acknowledged);
    if result.is_err() && acknowledged {
        // This process owns the job's launch attempt, so a failure after
        // acknowledgement must not leave the job permanently `running`.
        record_supervisor_failure(&job_dir);
    }
    result
}

/// Open a pre-created job directory for delegated supervision.
///
/// Prefix resolution is deliberately not used: generated supervisor invocations
/// always carry the full job ID, and accepting a prefix would let a malformed
/// invocation attach to the wrong job.
fn open_supervised_job(root: &Path, job_id: &str) -> Result<JobDir> {
    let job_dir = JobDir::open(root, job_id)?;
    if job_dir.job_id != job_id {
        anyhow::bail!(
            "supervisor: job id {job_id} does not exactly identify a job under {}",
            root.display()
        );
    }
    let meta = job_dir.read_meta()?;
    if meta.job_id() != job_id {
        anyhow::bail!(
            "supervisor: job {job_id} metadata identity mismatch: meta.json has {}",
            meta.job_id()
        );
    }
    Ok(job_dir)
}

/// Record terminal `failed` for a job whose supervision aborted after acknowledgement.
///
/// A state already written by the normal exit paths (including the Windows Job
/// Object failure path) is never overwritten.
fn record_supervisor_failure(job_dir: &JobDir) {
    match job_dir.read_state() {
        Ok(state) if !state.status().is_non_terminal() => {}
        _ => {
            if let Err(err) = write_launch_failed_state(job_dir) {
                warn!(
                    job_id = %job_dir.job_id,
                    error = %err,
                    "failed to persist terminal failed state after supervisor error"
                );
            }
        }
    }
}

fn supervise_inner(opts: SuperviseOpts, job_dir: &JobDir, acknowledged: &mut bool) -> Result<()> {
    use std::sync::{Arc, Mutex};

    let job_id = opts.job_id;
    let command = opts.command;

    // Read meta.json for notification config and cwd (used in completion event).
    let meta = job_dir.read_meta()?;
    // Use the actual execution start time, not meta.created_at.
    // For `run`, these are nearly identical. For `start`, the job may have
    // been created long before it was started.
    let started_at = now_rfc3339();

    // Determine full.log path.
    let full_log_path = if let Some(p) = opts.full_log {
        std::path::PathBuf::from(p)
    } else {
        job_dir.full_log_path()
    };

    // Create the full.log file (shared between stdout/stderr threads).
    // Ensure parent directories exist for custom paths.
    if let Some(parent) = full_log_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create dir for full.log: {}", parent.display()))?;
    }
    let full_log_file = std::fs::File::create(&full_log_path).context("create full.log")?;
    let full_log = Arc::new(Mutex::new(full_log_file));

    // Startup acknowledgement.
    //
    // Claiming the marker is the atomic hand-off with the launcher: exactly one
    // side wins, so a supervisor that arrives after the launcher already
    // committed terminal `failed` refuses to run the workload instead of
    // resurrecting the job. Only after winning does this process publish the
    // initial `running` state with its own PID, which is what the launcher polls
    // for. On Windows the named Job Object can only be assigned once the child
    // exists, so that MUST requirement stays enforced by the launcher's existing
    // `state.json` handshake immediately after this acknowledgement.
    if !claim_supervisor_ack(job_dir)? {
        anyhow::bail!(
            "supervisor: launch for job {job_id} was already committed as failed; \
             refusing to start the workload"
        );
    }
    *acknowledged = true;

    // Author (or re-arm) the abandonment control *before* publishing `running`.
    // Ordering is the compatibility contract: once a job is observable as
    // running under this supervisor, its control record exists, so a running job
    // without one can only be owned by a supervisor that predates the mutable
    // control and must reject deadline changes instead of faking them.
    crate::abandon::prepare_launch_control(job_dir, opts.abandon_job_after_ms)?;

    job_dir.init_state(std::process::id(), &started_at)?;

    // Execute command through the shell wrapper.
    //
    // Two launch modes:
    //
    //   String mode (command.len() == 1):  The single element is a shell command
    //   string passed as-is to the wrapper (e.g. `"echo hello && ls"` preserves
    //   shell operators).  The wrapper process is the workload boundary.
    //
    //   Argv mode (command.len() > 1):  The wrapper is used for login-shell
    //   environment initialisation but immediately hands off to the target via
    //   `exec "$@"`.  The shell replaces itself so the observed child PID and
    //   lifecycle align with the intended workload, not the wrapper.
    //
    // --notify-command delivery always uses the wrapper in string mode
    // (see dispatch_command_sink); this change only affects job argv launches.
    let mut child_cmd = Command::new(&opts.shell_wrapper[0]);
    if command.len() == 1 {
        // Shell-string mode: pass the command string to the wrapper as-is.
        child_cmd.args(&opts.shell_wrapper[1..]).arg(&command[0]);
    } else {
        // Argv mode: launch the workload via the shell wrapper.
        //
        // On Unix the wrapper hands off to the workload via `exec "$@"` so the
        // shell replaces itself and the observed PID / lifecycle align with the
        // intended workload, not the wrapper.
        //
        // On non-Unix platforms (Windows) there is no POSIX `exec`; the wrapper
        // is invoked in shell-string mode with the argv joined into a single
        // quoted command string, preserving the existing cmd/C semantics.
        #[cfg(unix)]
        {
            // `--` serves as $0; argv elements become $1..$n so `$@` expands
            // to the full workload argv.
            child_cmd
                .args(&opts.shell_wrapper[1..])
                .arg("exec \"$@\"")
                .arg("--")
                .args(command);
        }
        #[cfg(not(unix))]
        {
            // Windows fallback: join argv into a shell-compatible string and
            // pass it to the wrapper as a single command string (same as
            // shell-string mode), so cmd /C semantics are preserved.
            let joined = command
                .iter()
                .map(|a| {
                    if a.contains(' ') {
                        format!("\"{}\"", a)
                    } else {
                        a.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            child_cmd.args(&opts.shell_wrapper[1..]).arg(joined);
        }
    }

    if opts.inherit_env {
        // Start with the current environment (default).
    } else {
        child_cmd.env_clear();
    }

    // Apply env files in order.
    for env_file in &opts.env_files {
        let vars = load_env_file(env_file)?;
        for (k, v) in vars {
            child_cmd.env(&k, &v);
        }
    }

    // Apply --env KEY=VALUE overrides (applied after env-files). `opts.env_vars`
    // is only non-empty when an older launcher still passed `--env` on argv.
    for env_var in meta.env_vars_runtime.iter().chain(&opts.env_vars) {
        let (k, v) = parse_env_var(env_var);
        child_cmd.env(&k, &v);
    }

    // Set working directory if specified.
    if let Some(cwd) = opts.cwd {
        child_cmd.current_dir(cwd);
    }

    // Put the child in its own process group so that timeout signals
    // (SIGTERM / SIGKILL) reach the entire process tree, not just the
    // shell wrapper.  Without this, `sh -lc "sleep 60"` would absorb
    // the signal while the grandchild (`sleep`) keeps running.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and called before exec.
        unsafe {
            child_cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }

    // Spawn the child with piped stdout/stderr so we can tee to logs.
    let child_stdin = open_child_stdin(job_dir, opts.stdin_file.as_deref())?;
    let mut child = child_cmd
        .stdin(child_stdin)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("supervisor: spawn child")?;

    let pid = child.id();
    info!(job_id, pid, "child process started");

    // On Windows, assign child to a named Job Object for process-tree management.
    // The job name is derived from the job_id so that `kill` can look it up.
    // Assignment is a MUST requirement on Windows: if it fails, the supervisor
    // kills the child process and updates state.json to "failed" before returning
    // an error, so that the run front-end (which may have already returned) can
    // detect the failure via state.json on next poll.
    #[cfg(windows)]
    let windows_job_name = {
        match assign_to_job_object(job_id, pid) {
            Ok(name) => Some(name),
            Err(e) => {
                // Job Object assignment failed. Per design.md this is a MUST
                // requirement on Windows. Kill the child process and update
                // state.json to "failed" so the run front-end can detect it.
                let kill_err = child.kill();
                let _ = child.wait(); // reap to avoid zombies

                let failed_state = JobState {
                    job: JobStateJob {
                        id: job_id.to_string(),
                        status: JobStatus::Failed,
                        started_at: Some(started_at.clone()),
                    },
                    result: JobStateResult {
                        exit_code: None,
                        signal: None,
                        duration_ms: None,
                    },
                    pid: Some(pid),
                    finished_at: Some(now_rfc3339()),
                    updated_at: now_rfc3339(),
                    logs_drained: true,
                    abandoned_by: None,
                    result_loss: None,
                    windows_job_name: None,
                };
                // Best-effort: if writing state fails, we still propagate the
                // original assignment error.
                let _ = job_dir.write_state(&failed_state);

                // Dispatch completion event for the failed state if notifications are configured.
                // This mirrors the dispatch logic in the normal exit path so that callers
                // receive a job.finished event even when the supervisor fails early (Windows only).
                if opts.notify_command.is_some() || opts.notify_file.is_some() {
                    let finished_at_ts =
                        failed_state.finished_at.clone().unwrap_or_else(now_rfc3339);
                    let stdout_log = job_dir.stdout_path().display().to_string();
                    let stderr_log = job_dir.stderr_path().display().to_string();
                    let fail_event = crate::schema::CompletionEvent {
                        schema_version: crate::schema::SCHEMA_VERSION.to_string(),
                        event_type: "job.finished".to_string(),
                        job_id: job_id.to_string(),
                        state: JobStatus::Failed.as_str().to_string(),
                        command: meta.command.clone(),
                        cwd: meta.cwd.clone(),
                        started_at: started_at.clone(),
                        finished_at: finished_at_ts,
                        duration_ms: None,
                        exit_code: None,
                        signal: None,
                        // A launch that never ran a workload cannot have abandoned one.
                        abandoned_by: None,
                        result_loss: None,
                        stdout_log_path: stdout_log,
                        stderr_log_path: stderr_log,
                    };
                    let fail_event_json = serde_json::to_string(&fail_event).unwrap_or_default();
                    let fail_event_path = job_dir.completion_event_path().display().to_string();
                    let mut fail_delivery_results: Vec<crate::schema::SinkDeliveryResult> =
                        Vec::new();
                    if let Err(we) = job_dir.write_completion_event_atomic(
                        &crate::schema::CompletionEventRecord {
                            event: fail_event.clone(),
                            delivery_results: vec![],
                        },
                    ) {
                        warn!(
                            job_id,
                            error = %we,
                            "failed to write initial completion_event.json for failed job"
                        );
                    }
                    if let Some(ref shell_cmd) = opts.notify_command {
                        fail_delivery_results.push(dispatch_command_sink(
                            shell_cmd,
                            &fail_event_json,
                            job_id,
                            &fail_event_path,
                            &opts.shell_wrapper,
                            "job.finished",
                        ));
                    }
                    if let Some(ref file_path) = opts.notify_file {
                        fail_delivery_results.push(dispatch_file_sink(file_path, &fail_event_json));
                    }
                    if let Err(we) = job_dir.write_completion_event_atomic(
                        &crate::schema::CompletionEventRecord {
                            event: fail_event,
                            delivery_results: fail_delivery_results,
                        },
                    ) {
                        warn!(
                            job_id,
                            error = %we,
                            "failed to update completion_event.json with delivery results for failed job"
                        );
                    }
                }

                if let Err(ke) = kill_err {
                    return Err(anyhow::anyhow!(
                        "supervisor: failed to assign pid {pid} to Job Object \
                         (Windows MUST requirement): {e}; also failed to kill child: {ke}"
                    ));
                }
                return Err(anyhow::anyhow!(
                    "supervisor: failed to assign pid {pid} to Job Object \
                     (Windows MUST requirement); child process was killed; \
                     consider running outside a nested Job Object environment: {e}"
                ));
            }
        }
    };
    #[cfg(not(windows))]
    let windows_job_name: Option<String> = None;

    // Update state.json with real child PID and Windows Job Object name.
    // On Windows, windows_job_name is always Some at this point (guaranteed
    // by the MUST requirement above), so state.json will always contain the
    // Job Object identifier while the job is running.
    let state = JobState {
        job: JobStateJob {
            id: job_id.to_string(),
            status: JobStatus::Running,
            started_at: Some(started_at.clone()),
        },
        result: JobStateResult {
            exit_code: None,
            signal: None,
            duration_ms: None,
        },
        pid: Some(pid),
        finished_at: None,
        updated_at: now_rfc3339(),
        logs_drained: true,
        abandoned_by: None,
        result_loss: None,
        windows_job_name,
    };
    job_dir.write_state(&state)?;

    let child_start_time = std::time::Instant::now();

    // Take stdout/stderr handles before moving child.
    let child_stdout = child.stdout.take().expect("child stdout piped");
    let child_stderr = child.stderr.take().expect("child stderr piped");

    // Create shared output-match checker from the initial meta notification config.
    let match_checker = std::sync::Arc::new(OutputMatchChecker::new(
        job_dir.path.clone(),
        opts.shell_wrapper.clone(),
        meta.notification.clone(),
    ));

    // Completion channels for log threads: each thread sends `()` after stream_to_logs returns.
    // Used for bounded joins below (allows supervisor to exit promptly when descendants
    // hold inherited pipe ends open indefinitely).
    let (tx_stdout_done, rx_stdout_done) = std::sync::mpsc::channel::<()>();
    let (tx_stderr_done, rx_stderr_done) = std::sync::mpsc::channel::<()>();

    // Thread: read stdout, write to stdout.log and full.log.
    let stdout_log_path = job_dir.stdout_path();
    let full_log_stdout = Arc::clone(&full_log);
    let match_checker_stdout = std::sync::Arc::clone(&match_checker);
    let t_stdout = std::thread::spawn(move || {
        stream_to_logs(
            child_stdout,
            &stdout_log_path,
            full_log_stdout,
            "STDOUT",
            Some(move |line: &str| match_checker_stdout.check_line(line, "stdout")),
        );
        let _ = tx_stdout_done.send(());
    });

    // Thread: read stderr, write to stderr.log and full.log.
    let stderr_log_path = job_dir.stderr_path();
    let full_log_stderr = Arc::clone(&full_log);
    let match_checker_stderr = std::sync::Arc::clone(&match_checker);
    let t_stderr = std::thread::spawn(move || {
        stream_to_logs(
            child_stderr,
            &stderr_log_path,
            full_log_stderr,
            "STDERR",
            Some(move |line: &str| match_checker_stderr.check_line(line, "stderr")),
        );
        let _ = tx_stderr_done.send(());
    });

    // Abandonment control observation / kill-after / progress-every handling.
    //
    // The observer runs for *every* managed workload, including unlimited jobs
    // with progress reporting disabled: a deadline can be set at any time while
    // the job runs, and a supervisor that only started watching when the launch
    // definition carried a limit could never honour one.
    let kill_after_ms = opts.kill_after_ms;
    let progress_every_ms = opts.progress_every_ms;
    let watcher_job_dir = JobDir {
        path: job_dir.path.clone(),
        job_id: job_id.to_string(),
    };
    let job_id_str = job_id.to_string();

    // Child completion is published through a condition variable rather than a
    // polled flag. The observer now runs for every workload, so its shutdown
    // latency became the supervisor's shutdown latency: a poll-only watcher
    // would keep the supervisor alive for up to one cadence after the workload
    // exited, widening the window in which a late `notify set` is still picked
    // up at completion.
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicBool, Ordering};
    let child_done = Arc::new((Mutex::new(false), Condvar::new()));
    // Set only when the effective control actually fired. A control that never
    // fired must not mark the terminal result as abandoned.
    let abandoned = Arc::new(AtomicBool::new(false));

    let watcher = {
        let child_done_clone = Arc::clone(&child_done);
        let abandoned_clone = Arc::clone(&abandoned);
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let progress_dur = if progress_every_ms > 0 {
                Some(std::time::Duration::from_millis(progress_every_ms))
            } else {
                None
            };

            // Bounded observation cadence: an update accepted at any instant is
            // acted on within one interval.
            let poll_interval = std::time::Duration::from_millis(100);

            loop {
                let (lock, cvar) = &*child_done_clone;
                {
                    let done = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let (done, _) = cvar
                        .wait_timeout(done, poll_interval)
                        .unwrap_or_else(|e| e.into_inner());
                    // Exit the observer loop if the child process has finished.
                    if *done {
                        break;
                    }
                }

                // Re-read the durable control on every wake. A timer that merely
                // expired is never a reason to signal: only the current locked
                // revision decides, so an accepted update or clear is observed
                // before the old deadline could act.
                if let Some(control) = crate::abandon::read_control(&watcher_job_dir)
                    && control.is_due(crate::abandon::now_unix_ms())
                    && matches!(
                        crate::abandon::try_trigger(
                            &watcher_job_dir,
                            control.revision,
                            pid,
                            crate::abandon::now_unix_ms(),
                        ),
                        Ok(crate::abandon::TriggerOutcome::Triggered)
                    )
                {
                    // SeqCst so the terminal-state writer below observes the flag
                    // that was set before the signal that ended the child.
                    abandoned_clone.store(true, Ordering::SeqCst);
                    crate::abandon::signal_abandonment(&job_id_str, pid, kill_after_ms);
                    break;
                }

                // Progress-every: update updated_at periodically.
                if let Some(pd) = progress_dur {
                    let elapsed_ms = start.elapsed().as_millis() as u64;
                    let pd_ms = pd.as_millis() as u64;
                    let poll_ms = poll_interval.as_millis() as u64;
                    if elapsed_ms % pd_ms < poll_ms {
                        // Hold the completion lock across read-modify-write so a
                        // stale `running` can never overwrite the terminal state.
                        let done = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if !*done && let Ok(mut st) = watcher_job_dir.read_state() {
                            st.updated_at = now_rfc3339();
                            let _ = watcher_job_dir.write_state(&st);
                        }
                    }
                }
            }
        })
    };

    // Wait for child to finish.
    let exit_status = child.wait().context("wait for child")?;

    // Wake the observer immediately so it exits its loop without waiting out the
    // current cadence interval.
    {
        let (lock, cvar) = &*child_done;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cvar.notify_all();
    }

    // Persist terminal state immediately after the wrapped root process exits.
    // This must happen BEFORE joining log threads, because log threads block on
    // EOF of stdout/stderr pipes and descendant processes that inherited those
    // pipes may keep them open indefinitely. Persisting state here ensures that
    // `status` and `wait` can observe the terminal state without waiting for
    // all descendants to close their inherited handles.
    let duration_ms = child_start_time.elapsed().as_millis() as u64;
    let exit_code = exit_status.code();
    let finished_at = now_rfc3339();

    // Detect signal-killed processes on Unix for accurate state and completion event.
    #[cfg(unix)]
    let (terminal_status, signal_name) = {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = exit_status.signal() {
            (JobStatus::Killed, Some(sig.to_string()))
        } else {
            (JobStatus::Exited, None)
        }
    };
    #[cfg(not(unix))]
    let (terminal_status, signal_name) = (JobStatus::Exited, None::<String>);

    // The terminal state value itself is unchanged by this contract; abandonment
    // is identified by additive provenance markers instead. A configured limit
    // that never fired leaves both markers absent.
    let (abandoned_by, result_loss) = if abandoned.load(Ordering::SeqCst) {
        (
            Some(crate::schema::ABANDONED_BY_ABANDON_JOB_AFTER.to_string()),
            Some(true),
        )
    } else {
        (None, None)
    };

    let mut state = JobState {
        job: JobStateJob {
            id: job_id.to_string(),
            status: terminal_status.clone(),
            started_at: Some(started_at.clone()),
        },
        result: JobStateResult {
            exit_code,
            signal: signal_name.clone(),
            duration_ms: Some(duration_ms),
        },
        pid: Some(pid),
        finished_at: Some(finished_at.clone()),
        updated_at: now_rfc3339(),
        logs_drained: false,
        abandoned_by: abandoned_by.clone(),
        result_loss,
        windows_job_name: None, // not needed after process exits
    };
    job_dir.write_state(&state)?;
    info!(job_id, ?exit_code, "child process finished");

    // Bounded join for log-reader threads.
    //
    // After the wrapped root process exits, we give log threads a short window
    // to drain any remaining output and fire output-match callbacks (which is
    // the common case: no descendants, pipe write-end closes promptly).
    //
    // If a thread does not complete within the window, it is detached (dropped).
    // Detaching means the thread will be killed when the supervisor process exits,
    // which is the correct trade-off: supervisor must not linger indefinitely
    // because a descendant holds an inherited pipe write-end open.
    const LOG_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2000);
    let drain_deadline = std::time::Instant::now() + LOG_DRAIN_TIMEOUT;

    let remaining = drain_deadline
        .checked_duration_since(std::time::Instant::now())
        .unwrap_or(std::time::Duration::ZERO);
    if rx_stdout_done.recv_timeout(remaining).is_ok() {
        let _ = t_stdout.join();
    } else {
        drop(t_stdout); // detach: descendant holds the pipe open
    }

    let remaining = drain_deadline
        .checked_duration_since(std::time::Instant::now())
        .unwrap_or(std::time::Duration::ZERO);
    if rx_stderr_done.recv_timeout(remaining).is_ok() {
        let _ = t_stderr.join();
    } else {
        drop(t_stderr); // detach: descendant holds the pipe open
    }

    state.logs_drained = true;
    state.updated_at = now_rfc3339();
    job_dir.write_state(&state)?;

    // Join the control observer; it exits promptly once child_done is set.
    let _ = watcher.join();

    // Reload the latest notification config from meta.json to pick up any post-creation
    // updates (e.g. from `notify set` invoked after the job was launched).
    let latest_notification = job_dir.read_meta().ok().and_then(|m| m.notification);
    let (current_notify_command, current_notify_file) = match &latest_notification {
        Some(n) => (n.notify_command.clone(), n.notify_file.clone()),
        None => (None, None),
    };

    // Dispatch completion event to configured notification sinks.
    // Failure here must not alter job state (delivery result is recorded separately).
    let has_notification = current_notify_command.is_some() || current_notify_file.is_some();
    if has_notification {
        let stdout_log = job_dir.stdout_path().display().to_string();
        let stderr_log = job_dir.stderr_path().display().to_string();
        let event = crate::schema::CompletionEvent {
            schema_version: crate::schema::SCHEMA_VERSION.to_string(),
            event_type: "job.finished".to_string(),
            job_id: job_id.to_string(),
            state: terminal_status.as_str().to_string(),
            command: meta.command.clone(),
            cwd: meta.cwd.clone(),
            started_at,
            finished_at,
            duration_ms: Some(duration_ms),
            exit_code,
            signal: signal_name,
            abandoned_by,
            result_loss,
            stdout_log_path: stdout_log,
            stderr_log_path: stderr_log,
        };

        let event_json = serde_json::to_string(&event).unwrap_or_default();
        let event_path = job_dir.completion_event_path().display().to_string();
        let mut delivery_results: Vec<crate::schema::SinkDeliveryResult> = Vec::new();

        // Write initial completion_event.json before dispatching sinks.
        if let Err(e) =
            job_dir.write_completion_event_atomic(&crate::schema::CompletionEventRecord {
                event: event.clone(),
                delivery_results: vec![],
            })
        {
            warn!(job_id, error = %e, "failed to write initial completion_event.json");
        }

        if let Some(ref shell_cmd) = current_notify_command {
            delivery_results.push(dispatch_command_sink(
                shell_cmd,
                &event_json,
                job_id,
                &event_path,
                &opts.shell_wrapper,
                "job.finished",
            ));
        }
        if let Some(ref file_path) = current_notify_file {
            delivery_results.push(dispatch_file_sink(file_path, &event_json));
        }

        // Update completion_event.json with delivery results.
        if let Err(e) =
            job_dir.write_completion_event_atomic(&crate::schema::CompletionEventRecord {
                event,
                delivery_results,
            })
        {
            warn!(job_id, error = %e, "failed to update completion_event.json with delivery results");
        }
    }

    Ok(())
}

/// Dispatch the command sink: execute the shell command string via the configured shell wrapper,
/// pass event JSON via stdin, and set AGENT_EXEC_EVENT_PATH / AGENT_EXEC_JOB_ID /
/// AGENT_EXEC_EVENT_TYPE env vars.
///
/// The shell wrapper argv (e.g. `["sh", "-lc"]`) is provided by the caller.
/// The command string is appended as the final argument to the wrapper.
fn dispatch_command_sink(
    shell_cmd: &str,
    event_json: &str,
    job_id: &str,
    event_path: &str,
    shell_wrapper: &[String],
    event_type: &str,
) -> crate::schema::SinkDeliveryResult {
    use std::io::Write;
    let attempted_at = now_rfc3339();
    let target = shell_cmd.to_string();

    if shell_cmd.trim().is_empty() {
        return crate::schema::SinkDeliveryResult {
            sink_type: "command".to_string(),
            target,
            success: false,
            error: Some("empty shell command".to_string()),
            attempted_at,
        };
    }

    if shell_wrapper.is_empty() {
        return crate::schema::SinkDeliveryResult {
            sink_type: "command".to_string(),
            target,
            success: false,
            error: Some("shell wrapper must not be empty".to_string()),
            attempted_at,
        };
    }

    let mut cmd = Command::new(&shell_wrapper[0]);
    cmd.args(&shell_wrapper[1..]).arg(shell_cmd);

    cmd.env("AGENT_EXEC_EVENT_PATH", event_path);
    cmd.env("AGENT_EXEC_JOB_ID", job_id);
    cmd.env("AGENT_EXEC_EVENT_TYPE", event_type);
    cmd.stdin(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());

    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(event_json.as_bytes());
            }
            match child.wait() {
                Ok(status) if status.success() => crate::schema::SinkDeliveryResult {
                    sink_type: "command".to_string(),
                    target,
                    success: true,
                    error: None,
                    attempted_at,
                },
                Ok(status) => crate::schema::SinkDeliveryResult {
                    sink_type: "command".to_string(),
                    target,
                    success: false,
                    error: Some(format!("exited with status {status}")),
                    attempted_at,
                },
                Err(e) => crate::schema::SinkDeliveryResult {
                    sink_type: "command".to_string(),
                    target,
                    success: false,
                    error: Some(format!("wait error: {e}")),
                    attempted_at,
                },
            }
        }
        Err(e) => crate::schema::SinkDeliveryResult {
            sink_type: "command".to_string(),
            target,
            success: false,
            error: Some(format!("spawn error: {e}")),
            attempted_at,
        },
    }
}

/// Dispatch the file sink: append event JSON as a single NDJSON line.
/// Creates parent directories automatically.
fn dispatch_file_sink(file_path: &str, event_json: &str) -> crate::schema::SinkDeliveryResult {
    use std::io::Write;
    let attempted_at = now_rfc3339();
    let path = std::path::Path::new(file_path);

    if let Some(parent) = path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return crate::schema::SinkDeliveryResult {
            sink_type: "file".to_string(),
            target: file_path.to_string(),
            success: false,
            error: Some(format!("create parent dir: {e}")),
            attempted_at,
        };
    }

    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(mut f) => match writeln!(f, "{event_json}") {
            Ok(_) => crate::schema::SinkDeliveryResult {
                sink_type: "file".to_string(),
                target: file_path.to_string(),
                success: true,
                error: None,
                attempted_at,
            },
            Err(e) => crate::schema::SinkDeliveryResult {
                sink_type: "file".to_string(),
                target: file_path.to_string(),
                success: false,
                error: Some(format!("write error: {e}")),
                attempted_at,
            },
        },
        Err(e) => crate::schema::SinkDeliveryResult {
            sink_type: "file".to_string(),
            target: file_path.to_string(),
            success: false,
            error: Some(format!("open error: {e}")),
            attempted_at,
        },
    }
}

/// Public alias so other modules can call the timestamp helper.
pub fn now_rfc3339_pub() -> String {
    now_rfc3339()
}

/// Format whole Unix seconds as an RFC 3339 UTC timestamp.
///
/// Exposed so [`crate::abandon`] can build millisecond-precision deadlines on
/// the same conversion this crate already uses everywhere else.
pub fn format_rfc3339_pub(secs: u64) -> String {
    format_rfc3339(secs)
}

fn now_rfc3339() -> String {
    // Use a simple approach that works without chrono.
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format_rfc3339(d.as_secs())
}

fn format_rfc3339(secs: u64) -> String {
    // Manual conversion of Unix timestamp to UTC date-time string.
    let mut s = secs;
    let seconds = s % 60;
    s /= 60;
    let minutes = s % 60;
    s /= 60;
    let hours = s % 24;
    s /= 24;

    // Days since 1970-01-01
    let mut days = s;
    let mut year = 1970u64;
    loop {
        let days_in_year = if is_leap(year) { 366 } else { 365 };
        if days < days_in_year {
            break;
        }
        days -= days_in_year;
        year += 1;
    }

    let leap = is_leap(year);
    let month_days: [u64; 12] = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0usize;
    for (i, &d) in month_days.iter().enumerate() {
        if days < d {
            month = i;
            break;
        }
        days -= d;
    }
    let day = days + 1;

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year,
        month + 1,
        day,
        hours,
        minutes,
        seconds
    )
}

/// Parse an RFC 3339 UTC timestamp produced by [`format_rfc3339`] back into
/// seconds since the Unix epoch.
///
/// Accepts the second-resolution `YYYY-MM-DDTHH:MM:SSZ` shape this crate
/// persists, tolerating a lower-case `t`/`z` separator, a fractional-second
/// suffix, and an explicit `+00:00` offset.  Returns `None` for anything that is
/// not a well-formed UTC timestamp, so callers can simply omit derived values.
pub fn parse_rfc3339_secs(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<u64> { s.get(range)?.parse::<u64>().ok() };

    let year = num(0..4)?;
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let month = num(5..7)?;
    let day = num(8..10)?;
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let hours = num(11..13)?;
    let minutes = num(14..16)?;
    let seconds = num(17..19)?;

    // Only UTC timestamps are produced by this crate; reject anything else
    // rather than silently reporting a skewed duration.  A fractional-second
    // suffix is tolerated and ignored because this crate persists whole seconds.
    let rest = &s[19..];
    let offset_at = rest.find(['+', '-', 'Z', 'z'])?;
    let fraction = &rest[..offset_at];
    let fraction_ok = match fraction.strip_prefix(['.', ',']) {
        Some(digits) => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
        None => fraction.is_empty(),
    };
    if !fraction_ok {
        return None;
    }
    if !matches!(
        &rest[offset_at..],
        "Z" | "z" | "+00:00" | "-00:00" | "+0000" | "-0000"
    ) {
        return None;
    }

    if year < 1970 || !(1..=12).contains(&month) || day < 1 || hours > 23 || minutes > 59 {
        return None;
    }

    let leap = is_leap(year);
    let month_days: [u64; 12] = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day > month_days[(month - 1) as usize] {
        return None;
    }

    let mut days: u64 = 0;
    for y in 1970..year {
        days += if is_leap(y) { 366 } else { 365 };
    }
    days += month_days.iter().take((month - 1) as usize).sum::<u64>();
    days += day - 1;

    Some(((days * 24 + hours) * 60 + minutes) * 60 + seconds)
}

fn is_leap(year: u64) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// Windows-only: create a named Job Object and assign the given child process
/// to it so that the entire process tree can be terminated via `kill`.
///
/// The Job Object is named `"AgentExec-{job_id}"`. This name is stored in
/// `state.json` so that future `kill` invocations can open the same Job Object
/// by name and call `TerminateJobObject` to stop the whole tree.
///
/// Returns `Ok(name)` on success.  Returns `Err` on failure — the caller
/// (`supervise`) treats failure as a fatal error because reliable process-tree
/// management is a Windows MUST requirement (design.md).
#[cfg(windows)]
fn assign_to_job_object(job_id: &str, pid: u32) -> Result<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    use windows::core::HSTRING;

    let job_name = format!("AgentExec-{job_id}");
    let hname = HSTRING::from(job_name.as_str());

    unsafe {
        // Open the child process handle (needed for AssignProcessToJobObject).
        let proc_handle =
            OpenProcess(PROCESS_TERMINATE | PROCESS_SET_QUOTA, false, pid).map_err(|e| {
                anyhow::anyhow!(
                    "supervisor: OpenProcess(pid={pid}) failed — cannot assign to Job Object: {e}"
                )
            })?;

        // Create a named Job Object.
        let job = match CreateJobObjectW(None, &hname) {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseHandle(proc_handle);
                return Err(anyhow::anyhow!(
                    "supervisor: CreateJobObjectW({job_name}) failed: {e}"
                ));
            }
        };

        // Assign the child process to the Job Object.
        // This can fail if the process is already in another job (e.g. CI/nested).
        // Per design.md, assignment is a MUST on Windows — failure is a fatal error.
        if let Err(e) = AssignProcessToJobObject(job, proc_handle) {
            let _ = CloseHandle(job);
            let _ = CloseHandle(proc_handle);
            return Err(anyhow::anyhow!(
                "supervisor: AssignProcessToJobObject(pid={pid}) failed \
                 (process may already belong to another Job Object, e.g. in a CI environment): {e}"
            ));
        }

        // Keep job handle open for the lifetime of the supervisor so the Job
        // Object remains valid. We intentionally do NOT close it here.
        // The OS will close it automatically when the supervisor exits.
        // (We close proc_handle since we only needed it for assignment.)
        let _ = CloseHandle(proc_handle);
        // Note: job handle is intentionally leaked here to keep the Job Object alive.
        // The handle will be closed when the supervisor process exits.
        std::mem::forget(job);
    }

    info!(job_id, name = %job_name, "supervisor: child assigned to Job Object");
    Ok(job_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_to_logs_bounds_newline_free_lines() {
        let dir = tempfile::tempdir().unwrap();
        let full_log = std::sync::Arc::new(std::sync::Mutex::new(
            std::fs::File::create(dir.path().join("full.log")).unwrap(),
        ));
        let input = vec![b'x'; 3 * MAX_LINE_BYTES + 10];
        let longest = std::cell::Cell::new(0usize);
        stream_to_logs(
            input.as_slice(),
            &dir.path().join("stdout.log"),
            full_log,
            "STDOUT",
            Some(|line: &str| longest.set(longest.get().max(line.len()))),
        );
        assert_eq!(longest.get(), MAX_LINE_BYTES);
        // The per-stream log still holds every raw byte.
        assert_eq!(
            std::fs::read(dir.path().join("stdout.log")).unwrap().len(),
            input.len()
        );
    }

    #[test]
    fn abandon_job_after_zero_needs_no_acknowledgement() {
        // The default is unlimited, which is not destructive.
        assert!(
            validate_result_loss_acknowledgement(
                0,
                false,
                CLI_ABANDON_INPUT,
                CLI_ACKNOWLEDGE_INPUT,
                CLI_UNTIL_INPUT,
            )
            .is_ok()
        );
    }

    #[test]
    fn abandon_job_after_nonzero_requires_acknowledgement() {
        let err = validate_result_loss_acknowledgement(
            1,
            false,
            CLI_ABANDON_INPUT,
            CLI_ACKNOWLEDGE_INPUT,
            CLI_UNTIL_INPUT,
        )
        .expect_err("a nonzero limit without acknowledgement must be rejected");
        let message = err.to_string();
        assert!(message.starts_with(ABANDON_JOB_AFTER_WARNING), "{message}");
        for expected in [CLI_ACKNOWLEDGE_INPUT, CLI_UNTIL_INPUT] {
            assert!(message.contains(expected), "{message}");
        }

        assert!(
            validate_result_loss_acknowledgement(
                1,
                true,
                CLI_ABANDON_INPUT,
                CLI_ACKNOWLEDGE_INPUT,
                CLI_UNTIL_INPUT,
            )
            .is_ok()
        );
    }

    #[test]
    fn abandon_job_after_legacy_migration_message_names_both_alternatives() {
        let message = legacy_timeout_migration_message(
            "--timeout",
            CLI_ABANDON_INPUT,
            CLI_ACKNOWLEDGE_INPUT,
            CLI_UNTIL_INPUT,
        );
        for expected in [
            "--timeout",
            CLI_ABANDON_INPUT,
            CLI_ACKNOWLEDGE_INPUT,
            CLI_UNTIL_INPUT,
        ] {
            assert!(message.contains(expected), "{message}");
        }
    }

    #[test]
    fn rfc3339_epoch() {
        assert_eq!(format_rfc3339(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn rfc3339_known_date() {
        // 2024-01-01T00:00:00Z = 1704067200
        assert_eq!(format_rfc3339(1704067200), "2024-01-01T00:00:00Z");
    }

    #[test]
    fn rfc3339_round_trips_through_the_parser() {
        for secs in [0u64, 1, 1704067200, 1709164800, 2_000_000_000] {
            assert_eq!(
                parse_rfc3339_secs(&format_rfc3339(secs)),
                Some(secs),
                "round trip failed for {secs}"
            );
        }
    }

    #[test]
    fn rfc3339_parser_accepts_tolerated_utc_spellings() {
        assert_eq!(
            parse_rfc3339_secs("2024-01-01T00:00:00.123Z"),
            Some(1704067200)
        );
        assert_eq!(parse_rfc3339_secs("2024-01-01t00:00:00z"), Some(1704067200));
        assert_eq!(
            parse_rfc3339_secs("2024-01-01T00:00:00+00:00"),
            Some(1704067200)
        );
    }

    #[test]
    fn rfc3339_parser_rejects_malformed_or_non_utc_input() {
        for bad in [
            "",
            "2024-01-01",
            "2024-01-01T00:00:00",
            "2024-13-01T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00+09:00",
            "not-a-timestamp-at-all",
        ] {
            assert_eq!(parse_rfc3339_secs(bad), None, "expected None for {bad:?}");
        }
    }

    #[test]
    fn run_stdin_is_implicit_when_caller_stdin_is_piped() {
        assert!(matches!(
            resolve_run_stdin_source_with_tty(None, None, false),
            Some(StdinSource::ImplicitCallerStdin)
        ));
    }

    #[test]
    fn run_stdin_stays_absent_when_caller_stdin_is_a_tty() {
        assert!(resolve_run_stdin_source_with_tty(None, None, true).is_none());
    }

    #[test]
    fn explicit_run_stdin_options_win_over_implicit_detection() {
        assert!(matches!(
            resolve_run_stdin_source_with_tty(Some("explicit".to_string()), None, false),
            Some(StdinSource::Inline(v)) if v == "explicit"
        ));
        assert!(matches!(
            resolve_run_stdin_source_with_tty(Some("-".to_string()), None, false),
            Some(StdinSource::CallerStdin)
        ));
        assert!(matches!(
            resolve_run_stdin_source_with_tty(None, Some("/tmp/in.txt".to_string()), false),
            Some(StdinSource::File(p)) if p == "/tmp/in.txt"
        ));
    }

    #[test]
    fn create_style_resolution_never_captures_stdin_implicitly() {
        assert!(resolve_stdin_source(None, None).is_none());
    }
}
