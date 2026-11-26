//! Implementation of the `serve` sub-command.
//!
//! Starts an HTTP server that exposes job operations as REST endpoints.
//! Endpoints mirror the existing CLI subcommands.
//!
//! Default bind address: `127.0.0.1:19263` (localhost only).

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response as AxumResponse},
    routing::{get, post, put},
};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use crate::jobstore::{JobDir, JobNotFound, generate_job_id, resolve_root};
use crate::schema::{JobMeta, JobMetaJob, Response, RunData, SCHEMA_VERSION};

/// Options for the `serve` sub-command.
pub struct ServeOpts {
    pub bind: String,
    pub root: Option<String>,
    pub insecure: bool,
    pub allow_origin: Option<String>,
}

#[derive(Clone)]
struct AppState {
    root: Option<String>,
    token: Option<String>,
    allow_origin: Option<String>,
    /// Bound port when bound to loopback; enables the DNS-rebinding Host guard.
    loopback_port: Option<u16>,
}

/// Returns true if the address is a loopback address.
pub fn is_loopback(addr: &std::net::SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Execute `serve`: start the HTTP server and block until shutdown.
pub fn execute(opts: ServeOpts) -> Result<()> {
    let addr: std::net::SocketAddr = opts
        .bind
        .parse()
        .map_err(|e| anyhow::anyhow!("invalid bind address '{}': {e}", opts.bind))?;

    if !is_loopback(&addr) {
        if !opts.insecure {
            let err = error_json(
                "serve_unsafe_bind",
                &format!("refusing to bind to non-loopback address {addr} without --insecure"),
            );
            eprintln!("Error: non-loopback bind address {addr} requires --insecure flag");
            println!("{}", serde_json::to_string(&err).unwrap());
            std::process::exit(1);
        }

        let token = std::env::var("AGENT_EXEC_SERVE_TOKEN").ok();
        if token.as_ref().is_none_or(|t| t.is_empty()) {
            let err = error_json(
                "serve_unsafe_bind",
                &format!(
                    "refusing to bind to non-loopback address {addr} without AGENT_EXEC_SERVE_TOKEN"
                ),
            );
            eprintln!(
                "Error: non-loopback bind address {addr} requires AGENT_EXEC_SERVE_TOKEN to be set"
            );
            println!("{}", serde_json::to_string(&err).unwrap());
            std::process::exit(1);
        }
    }

    if let Some(ref origin) = opts.allow_origin
        && origin == "*"
    {
        let err = error_json("invalid_config", "wildcard '*' origin is not allowed");
        eprintln!("Error: --allow-origin '*' is not permitted");
        println!("{}", serde_json::to_string(&err).unwrap());
        std::process::exit(1);
    }

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async_main(opts, addr))
}

async fn async_main(opts: ServeOpts, addr: std::net::SocketAddr) -> Result<()> {
    let token = std::env::var("AGENT_EXEC_SERVE_TOKEN")
        .ok()
        .filter(|t| !t.is_empty());

    let state = Arc::new(AppState {
        root: opts.root,
        token,
        allow_origin: opts.allow_origin,
        loopback_port: is_loopback(&addr).then(|| addr.port()),
    });

    let mutating_routes = Router::new()
        .route("/exec", post(exec_handler))
        .route("/kill/{id}", post(kill_handler))
        // Flat job-operation namespace, same shape as /kill/{id}: the method
        // carries the intent, so replacing and removing a deadline need no
        // extra path segment.
        .route(
            "/abandon/{id}",
            put(set_abandonment_handler).delete(clear_abandonment_handler),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let readonly_routes = Router::new()
        .route("/health", get(health_handler))
        .route("/status/{id}", get(status_handler))
        .route("/tail/{id}", get(tail_handler))
        .route("/wait/{id}", get(wait_handler));

    let mut router = Router::new()
        .merge(mutating_routes)
        .merge(readonly_routes)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            host_guard_middleware,
        ))
        .with_state(state.clone());

    if let Some(ref origin) = state.allow_origin {
        use tower_http::cors::CorsLayer;
        let cors = CorsLayer::new()
            .allow_origin(
                origin
                    .parse::<axum::http::HeaderValue>()
                    .map_err(|e| anyhow::anyhow!("invalid origin '{}': {e}", origin))?,
            )
            .allow_methods([
                axum::http::Method::GET,
                axum::http::Method::POST,
                // Abandonment updates are the only routes that use these, and a
                // preflight that omits them would make the whole control
                // unreachable from a browser client.
                axum::http::Method::PUT,
                axum::http::Method::DELETE,
                axum::http::Method::OPTIONS,
            ])
            .allow_headers([
                axum::http::header::AUTHORIZATION,
                axum::http::header::CONTENT_TYPE,
            ]);
        router = router.layer(cors);
    }

    tracing::info!("serve listening on {addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router).await?;
    Ok(())
}

// ---- Auth middleware ----

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> AxumResponse {
    // A foreign Origin means a browser page on another site (CORS simple
    // requests skip preflight), so reject it before the token check.
    if let Some(origin) = request.headers().get(axum::http::header::ORIGIN)
        && origin.to_str().ok() != state.allow_origin.as_deref()
    {
        return err_resp(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "request Origin is not allowed",
        );
    }

    if let Some(ref expected) = state.token {
        let auth_header = request
            .headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());

        let valid = match auth_header {
            Some(h) if h.starts_with("Bearer ") => &h[7..] == expected.as_str(),
            _ => false,
        };

        if !valid {
            return err_resp(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing or invalid Bearer token",
            );
        }
    }

    next.run(request).await
}

/// DNS-rebinding guard: on a loopback bind only loopback Host values are accepted.
async fn host_guard_middleware(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> AxumResponse {
    if let Some(port) = state.loopback_port
        && let Some(host) = request.headers().get(axum::http::header::HOST)
    {
        let allowed = host.to_str().is_ok_and(|h| {
            h == format!("127.0.0.1:{port}")
                || h == format!("[::1]:{port}")
                || h.eq_ignore_ascii_case(&format!("localhost:{port}"))
        });
        if !allowed {
            return err_resp(
                StatusCode::FORBIDDEN,
                "host_not_allowed",
                "request Host is not allowed",
            );
        }
    }

    next.run(request).await
}

// ---- Shared error/response helpers ----

fn error_json(code: &str, message: &str) -> serde_json::Value {
    serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "ok": false,
        "type": "error",
        "error": {
            "code": code,
            "message": message,
            "retryable": false
        }
    })
}

fn err_resp(status: StatusCode, code: &str, message: &str) -> AxumResponse {
    (status, Json(error_json(code, message))).into_response()
}

fn map_err_to_response(e: anyhow::Error) -> AxumResponse {
    if let Some(missing) = e.downcast_ref::<JobNotFound>() {
        // Same typed rendering as the CLI and MCP adapters; only the HTTP status
        // classification is served-specific.
        let response = crate::schema::job_not_found_error(
            missing,
            e.downcast_ref::<crate::jobstore::SearchedRoot>(),
        );
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::to_value(&response).expect("error serialization")),
        )
            .into_response()
    } else if let Some(inconsistent) = e.downcast_ref::<crate::wait::JobObservationInconsistent>() {
        // Saved state conflicts with process observation; retryable, not a job outcome.
        (
            StatusCode::CONFLICT,
            Json(serde_json::to_value(inconsistent.error_response()).expect("error serialization")),
        )
            .into_response()
    } else if let Some(amb) = e.downcast_ref::<crate::jobstore::AmbiguousJobId>() {
        let truncated = amb.candidates.len() > 20;
        let candidates: Vec<&str> = amb.candidates.iter().take(20).map(|s| s.as_str()).collect();
        let mut json = error_json("ambiguous_job_id", &format!("{e:#}"));
        json["error"]["details"] = serde_json::json!({
            "candidates": candidates,
            "truncated": truncated,
        });
        (StatusCode::BAD_REQUEST, Json(json)).into_response()
    } else if e
        .downcast_ref::<crate::jobstore::InvalidJobState>()
        .is_some()
    {
        err_resp(StatusCode::BAD_REQUEST, "invalid_state", &format!("{e:#}"))
    } else if e
        .downcast_ref::<crate::run::ResultLossNotAcknowledged>()
        .is_some()
    {
        err_resp(
            StatusCode::BAD_REQUEST,
            "result_loss_not_acknowledged",
            &format!("{e:#}"),
        )
    } else if e
        .downcast_ref::<crate::run::SupervisorLaunchFailed>()
        .is_some()
    {
        err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "launch_failed",
            &format!("{e:#}"),
        )
    } else {
        err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("{e:#}"),
        )
    }
}

// ---- GET /health ----

async fn health_handler() -> impl IntoResponse {
    let resp = serde_json::json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "type": "health"
    });
    (StatusCode::OK, Json(resp))
}

// ---- POST /exec ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecRequest {
    command: Option<Vec<String>>,
    cwd: Option<String>,
    env: Option<HashMap<String, String>>,
    /// WARNING: Gives up on the job, terminates it, and may permanently lose
    /// unfinished results. Use `until` to stop waiting without stopping the job.
    ///
    /// Seconds; omitted or `null` = unlimited. Requires
    /// `acknowledge_result_loss = true`.
    abandon_job_after: Option<f64>,
    /// Explicit acknowledgement that abandonment may lose unfinished results.
    acknowledge_result_loss: Option<bool>,
    /// Removed launch input, accepted only so the rejection can carry migration
    /// guidance instead of a generic unknown-field error. Never launches a job.
    timeout: Option<serde_json::Value>,
    /// Removed launch input; see [`ExecRequest::timeout`].
    timeout_ms: Option<serde_json::Value>,
    wait: Option<bool>,
    until: Option<u64>,
    max_bytes: Option<u64>,
}

async fn exec_handler(State(state): State<Arc<AppState>>, request: Request) -> AxumResponse {
    // Read body bytes manually to control error handling.
    let body_bytes = match axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "failed to read request body",
            );
        }
    };

    if body_bytes.is_empty() {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "request body is required",
        );
    }

    let req: ExecRequest = match serde_json::from_slice(&body_bytes) {
        Ok(r) => r,
        Err(e) => {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                &format!("invalid JSON: {e}"),
            );
        }
    };

    // Legacy launch inputs are rejected before anything is created, and the
    // error names both replacements so the caller can pick by intent.
    for legacy in ["timeout", "timeout_ms"] {
        let supplied = match legacy {
            "timeout" => req.timeout.is_some(),
            _ => req.timeout_ms.is_some(),
        };
        if supplied {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "removed_option",
                &crate::run::legacy_timeout_migration_message(
                    legacy,
                    crate::run::API_ABANDON_INPUT,
                    crate::run::API_ACKNOWLEDGE_INPUT,
                    crate::run::API_UNTIL_INPUT,
                ),
            );
        }
    }

    let command = match req.command {
        Some(c) if !c.is_empty() => c,
        _ => {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "command field is required and must be non-empty",
            );
        }
    };

    let abandon_job_after_ms = match req.abandon_job_after {
        Some(seconds) if seconds.is_nan() || seconds < 0.0 => {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "abandon_job_after must be a nonnegative number of seconds",
            );
        }
        Some(seconds) => (seconds * 1000.0) as u64,
        None => 0,
    };
    let acknowledge_result_loss = req.acknowledge_result_loss.unwrap_or(false);
    if let Err(e) = crate::run::validate_result_loss_acknowledgement(
        abandon_job_after_ms,
        acknowledge_result_loss,
        crate::run::API_ABANDON_INPUT,
        crate::run::API_ACKNOWLEDGE_INPUT,
        crate::run::API_UNTIL_INPUT,
    ) {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "result_loss_not_acknowledged",
            &e.to_string(),
        );
    }

    let root_opt = state.root.clone();
    let env_vars: Vec<String> = req
        .env
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    let cwd = req.cwd;
    let wait = req.wait.unwrap_or(true);
    let until = req.until.unwrap_or(10);
    let max_bytes = req.max_bytes.unwrap_or(65536);

    let result = tokio::task::spawn_blocking(move || {
        run_exec_inner(ExecParams {
            root: root_opt,
            command,
            cwd,
            env_vars,
            abandon_job_after_ms,
            wait,
            until,
            max_bytes,
        })
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

struct ExecParams {
    root: Option<String>,
    command: Vec<String>,
    cwd: Option<String>,
    env_vars: Vec<String>,
    /// Already-admitted runtime-abandonment limit in milliseconds; 0 = unlimited.
    abandon_job_after_ms: u64,
    wait: bool,
    until: u64,
    max_bytes: u64,
}

fn run_exec_inner(p: ExecParams) -> Result<serde_json::Value> {
    use crate::run::{
        SpawnSupervisorParams, now_rfc3339_pub, observe_inline_output, pre_create_log_files,
        resolve_effective_cwd, spawn_supervisor_process,
    };

    let elapsed_start = std::time::Instant::now();
    let resolved_root = resolve_root(p.root.as_deref());
    std::fs::create_dir_all(&resolved_root)
        .map_err(|e| anyhow::anyhow!("create jobs root: {e}"))?;

    let job_id = generate_job_id(&resolved_root)?;
    let created_at = now_rfc3339_pub();
    let effective_cwd = resolve_effective_cwd(p.cwd.as_deref());
    let shell_wrapper = crate::config::default_shell_wrapper();

    let env_keys: Vec<String> = p
        .env_vars
        .iter()
        .map(|kv| kv.split('=').next().unwrap_or(kv).to_string())
        .collect();

    let meta = JobMeta {
        job: JobMetaJob { id: job_id.clone() },
        schema_version: SCHEMA_VERSION.to_string(),
        command: p.command.clone(),
        created_at,
        root: resolved_root.display().to_string(),
        env_keys,
        env_vars: p.env_vars.clone(),
        env_vars_runtime: vec![],
        mask: vec![],
        cwd: Some(effective_cwd),
        notification: None,
        inherit_env: true,
        env_files: vec![],
        // Dual-written for one migration release; see `JobMeta::set_abandon_job_after_ms`.
        abandon_job_after_ms: Some(p.abandon_job_after_ms),
        timeout_ms: Some(p.abandon_job_after_ms),
        kill_after_ms: 0,
        progress_every_ms: 0,
        shell_wrapper: Some(shell_wrapper.clone()),
        stdin_file: None,
        tags: vec![],
    };

    let job_dir = JobDir::create(&resolved_root, &job_id, &meta)?;
    pre_create_log_files(&job_dir)?;
    // `running` is published by the acknowledged supervisor, not by this launcher.
    job_dir.init_state_created()?;

    spawn_supervisor_process(
        &job_dir,
        SpawnSupervisorParams {
            supervisor_exe: crate::run::default_supervisor_exe()?,
            job_id: job_id.clone(),
            root: resolved_root.clone(),
            full_log_path: job_dir.full_log_path().display().to_string(),
            abandon_job_after_ms: p.abandon_job_after_ms,
            kill_after_ms: 0,
            cwd: p.cwd.clone(),
            env_vars: p.env_vars.clone(),
            env_files: vec![],
            inherit_env: true,
            stdin_file: None,
            progress_every_ms: 0,
            notify_command: None,
            notify_file: None,
            shell_wrapper: shell_wrapper.clone(),
            command: p.command.clone(),
        },
    )?;

    let stdout_log_path = job_dir.stdout_path().display().to_string();
    let stderr_log_path = job_dir.stderr_path().display().to_string();

    let observation = observe_inline_output(&job_dir, p.wait, p.until, false, p.max_bytes)?;

    let elapsed_ms = elapsed_start.elapsed().as_millis() as u64;

    let response = Response::new(
        "run",
        RunData {
            job_id,
            root: crate::jobstore::root_reference(&resolved_root)?,
            state: observation.state,
            tags: vec![],
            env_vars: vec![],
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
            compression: None,
            notification: None,
        },
    );

    Ok(serde_json::to_value(&response)?)
}

// ---- GET /status/:id ----

async fn status_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AxumResponse {
    let root_opt = state.root.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Adapter only: the typed implementation does the work.
        let response = crate::status::status_response(crate::status::StatusOpts {
            job_id: &id,
            root: root_opt.as_deref(),
        })?;
        Ok::<_, anyhow::Error>(serde_json::to_value(&response)?)
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

// ---- GET /tail/:id ----

async fn tail_handler(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> AxumResponse {
    let root_opt = state.root.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Adapter only: the typed implementation does the work. The HTTP tail
        // contract has never included compression, so the mode stays `Off`.
        let response = crate::tail::tail_response(crate::tail::TailOpts {
            job_id: &id,
            root: root_opt.as_deref(),
            tail_lines: 50,
            max_bytes: 65536,
            compression_mode: crate::compress::CompressionMode::Off,
        })?;
        Ok::<_, anyhow::Error>(serde_json::to_value(&response)?)
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

// ---- GET /wait/:id ----

async fn wait_handler(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> AxumResponse {
    let root_opt = state.root.clone();
    let result = tokio::task::spawn_blocking(move || {
        let response = crate::wait::wait_response(crate::wait::WaitOpts {
            job_id: &id,
            root: root_opt.as_deref(),
            poll_seconds: 1,
            until_seconds: 0,
            forever: true,
        })?;
        Ok::<_, anyhow::Error>(serde_json::to_value(&response)?)
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

// ---- POST /kill/:id ----

#[derive(Deserialize)]
struct KillQuery {
    #[serde(default)]
    no_wait: Option<bool>,
}

async fn kill_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<KillQuery>,
) -> AxumResponse {
    let root_opt = state.root.clone();
    let no_wait = query.no_wait.unwrap_or(false);
    let result = tokio::task::spawn_blocking(move || {
        let data = crate::kill::execute_inner(crate::kill::KillOpts {
            job_id: &id,
            root: root_opt.as_deref(),
            signal: "TERM",
            no_wait,
        })?;
        let response = Response::new("kill", data);
        Ok::<_, anyhow::Error>(serde_json::to_value(&response)?)
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

// ---- PUT /abandon/:id, DELETE /abandon/:id ----

/// Structured spelling of the runtime abandonment deadline input.
const API_ABANDON_IN_INPUT: &str = "abandon_in";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetAbandonmentRequest {
    /// WARNING: Gives up on the job, terminates it, and may permanently lose
    /// unfinished results. Use `until` on an observation endpoint to stop
    /// waiting without stopping the job.
    ///
    /// Seconds from durable acceptance of this update, not from job start.
    abandon_in: Option<f64>,
    /// Explicit acknowledgement that the replaced deadline may permanently lose
    /// unfinished results. Required for every set.
    acknowledge_result_loss: Option<bool>,
}

async fn set_abandonment_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> AxumResponse {
    let req: SetAbandonmentRequest = if body.is_empty() {
        SetAbandonmentRequest {
            abandon_in: None,
            acknowledge_result_loss: None,
        }
    } else {
        match serde_json::from_slice(&body) {
            Ok(r) => r,
            Err(e) => {
                return err_resp(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    &format!("invalid JSON: {e}"),
                );
            }
        }
    };

    // Admission first, before the job store is touched: a rejected request must
    // never mutate control state.
    if let Err(e) = crate::abandon::require_set_acknowledgement(
        req.acknowledge_result_loss.unwrap_or(false),
        API_ABANDON_IN_INPUT,
        crate::run::API_ACKNOWLEDGE_INPUT,
    ) {
        return err_resp(
            StatusCode::BAD_REQUEST,
            "result_loss_not_acknowledged",
            &e.to_string(),
        );
    }

    let abandon_in_ms = match req.abandon_in {
        Some(seconds) if seconds.is_finite() && seconds >= 0.0 => (seconds * 1000.0) as u64,
        _ => {
            return err_resp(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "abandon_in must be a nonnegative number of seconds",
            );
        }
    };

    abandon_response(state, id, Some(abandon_in_ms)).await
}

async fn clear_abandonment_handler(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AxumResponse {
    abandon_response(state, id, None).await
}

/// Shared adapter: the canonical locked transition does the work.
async fn abandon_response(
    state: Arc<AppState>,
    id: String,
    abandon_in_ms: Option<u64>,
) -> AxumResponse {
    let root_opt = state.root.clone();
    let result = tokio::task::spawn_blocking(move || {
        let response = crate::abandon::update_response(crate::abandon::AbandonUpdateOpts {
            job_id: &id,
            root: root_opt.as_deref(),
            abandon_in_ms,
        })?;
        Ok::<_, anyhow::Error>(serde_json::to_value(&response)?)
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => map_err_to_response(e),
        Err(e) => err_resp(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("task error: {e}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt as _;

    #[test]
    fn test_is_loopback_ipv4_localhost() {
        let addr: std::net::SocketAddr = "127.0.0.1:8080".parse().unwrap();
        assert!(is_loopback(&addr));
    }

    #[test]
    fn test_is_loopback_ipv4_127_range() {
        let addr: std::net::SocketAddr = "127.0.0.2:8080".parse().unwrap();
        assert!(is_loopback(&addr));
    }

    #[test]
    fn test_is_loopback_ipv6() {
        let addr: std::net::SocketAddr = "[::1]:8080".parse().unwrap();
        assert!(is_loopback(&addr));
    }

    #[test]
    fn test_not_loopback_wildcard() {
        let addr: std::net::SocketAddr = "0.0.0.0:8080".parse().unwrap();
        assert!(!is_loopback(&addr));
    }

    #[test]
    fn test_not_loopback_external() {
        let addr: std::net::SocketAddr = "192.168.1.1:8080".parse().unwrap();
        assert!(!is_loopback(&addr));
    }

    #[test]
    fn test_not_loopback_ipv6_all() {
        let addr: std::net::SocketAddr = "[::]:8080".parse().unwrap();
        assert!(!is_loopback(&addr));
    }

    #[test]
    fn test_error_json_structure() {
        let val = error_json("test_code", "test message");
        assert_eq!(val["ok"], false);
        assert_eq!(val["error"]["code"], "test_code");
        assert_eq!(val["error"]["message"], "test message");
        assert_eq!(val["type"], "error");
    }

    fn test_app(token: Option<&str>) -> Router {
        test_app_with(token, None, None)
    }

    fn test_app_with(
        token: Option<&str>,
        allow_origin: Option<&str>,
        loopback_port: Option<u16>,
    ) -> Router {
        let state = Arc::new(AppState {
            root: None,
            token: token.map(|t| t.to_string()),
            allow_origin: allow_origin.map(|o| o.to_string()),
            loopback_port,
        });
        Router::new()
            .route("/test", get(|| async { "ok" }))
            .layer(middleware::from_fn_with_state(
                state.clone(),
                auth_middleware,
            ))
            .layer(middleware::from_fn_with_state(
                state.clone(),
                host_guard_middleware,
            ))
            .with_state(state)
    }

    fn req_with(
        name: &str,
        value: axum::http::HeaderValue,
    ) -> axum::http::Request<axum::body::Body> {
        axum::http::Request::builder()
            .uri("/test")
            .header(name, value)
            .body(axum::body::Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn serve_guard_non_utf8_origin_is_rejected() {
        let origin = axum::http::HeaderValue::from_bytes(b"\xff").unwrap();
        let resp = test_app_with(None, Some("https://example.com"), None)
            .oneshot(req_with("Origin", origin))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn serve_guard_null_origin_is_rejected() {
        let resp = test_app(None)
            .oneshot(req_with("Origin", "null".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn serve_guard_allowed_origin_passes() {
        let resp = test_app_with(None, Some("https://example.com"), None)
            .oneshot(req_with("Origin", "https://example.com".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn serve_guard_host_mismatch_is_rejected() {
        let app = test_app_with(None, None, Some(19263));
        let resp = app
            .clone()
            .oneshot(req_with("Host", "evil.example:19263".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        for ok in [
            "localhost:19263",
            "LocalHost:19263",
            "127.0.0.1:19263",
            "[::1]:19263",
        ] {
            let resp = app
                .clone()
                .oneshot(req_with("Host", ok.parse().unwrap()))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "{ok}");
        }
        // Non-loopback bind: no Host guard.
        let resp = test_app_with(None, None, None)
            .oneshot(req_with("Host", "evil.example:19263".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    fn req(uri: &str, auth: Option<&str>) -> axum::http::Request<axum::body::Body> {
        let mut b = axum::http::Request::builder().uri(uri);
        if let Some(a) = auth {
            b = b.header("Authorization", a);
        }
        b.body(axum::body::Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn test_auth_middleware_no_token_configured() {
        let resp = test_app(None).oneshot(req("/test", None)).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_auth_middleware_valid_token() {
        let resp = test_app(Some("secret123"))
            .oneshot(req("/test", Some("Bearer secret123")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_auth_middleware_missing_token() {
        let resp = test_app(Some("secret123"))
            .oneshot(req("/test", None))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_auth_middleware_wrong_token() {
        let resp = test_app(Some("secret123"))
            .oneshot(req("/test", Some("Bearer wrong")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_auth_middleware_non_bearer_scheme() {
        let resp = test_app(Some("secret123"))
            .oneshot(req("/test", Some("Basic secret123")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn exec_request_deserializes_new_fields() {
        let json = r#"{"command":["echo","hi"],"wait":false,"until":5,"max_bytes":1024,"abandon_job_after":30.5,"acknowledge_result_loss":true}"#;
        let req: ExecRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.wait, Some(false));
        assert_eq!(req.until, Some(5));
        assert_eq!(req.max_bytes, Some(1024));
        assert!((req.abandon_job_after.unwrap() - 30.5).abs() < f64::EPSILON);
        assert_eq!(req.acknowledge_result_loss, Some(true));
    }

    #[test]
    fn exec_request_defaults_when_omitted() {
        let json = r#"{"command":["echo","hi"]}"#;
        let req: ExecRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.wait, None);
        assert_eq!(req.until, None);
        assert_eq!(req.max_bytes, None);
        assert_eq!(req.abandon_job_after, None);
        assert_eq!(req.acknowledge_result_loss, None);
        assert_eq!(req.timeout, None);
        assert_eq!(req.timeout_ms, None);
    }

    /// Legacy launch inputs stay parseable on purpose: the handler turns them
    /// into actionable migration errors instead of a generic unknown-field
    /// rejection, and neither spelling can reach job creation.
    #[test]
    fn exec_request_captures_legacy_launch_inputs_for_migration_errors() {
        let req: ExecRequest =
            serde_json::from_str(r#"{"command":["echo","hi"],"timeout":1}"#).unwrap();
        assert_eq!(req.timeout, Some(serde_json::json!(1)));

        let req: ExecRequest =
            serde_json::from_str(r#"{"command":["echo","hi"],"timeout_ms":1000}"#).unwrap();
        assert_eq!(req.timeout_ms, Some(serde_json::json!(1000)));
    }
}
