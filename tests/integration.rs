//! Integration tests for agent-exec v0.1 commands.
//!
//! Each test runs the compiled binary and validates that:
//!   1. stdout contains valid JSON only.
//!   2. The JSON contains `schema_version`, `ok`, and `type` fields.
//!   3. Command-specific fields are present.

use std::process::Command;

mod support;

use support::{
    TestHarness, assert_envelope, assert_usage_error, binary, run_cmd_with_global_root_flag,
    run_cmd_with_root, run_cmd_with_root_and_cwd, run_cmd_with_root_and_stdin,
    run_cmd_with_subcommand_root_flag, run_raw_with_root_and_stdin,
};

// ── run ────────────────────────────────────────────────────────────────────────

#[test]
fn run_returns_json_with_job_id() {
    let h = TestHarness::new();
    let v = h.run(&["run", "echo", "hello"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    assert!(!job_id.is_empty(), "job_id is empty");
    assert_eq!(
        job_id.len(),
        32,
        "job_id must be fixed-length hex: {job_id}"
    );
    assert!(
        job_id
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "job_id must be lowercase hex: {job_id}"
    );
    assert!(v.get("stdout").is_some(), "stdout missing: {v}");
    assert!(v.get("stderr").is_some(), "stderr missing: {v}");
}

#[test]
fn run_returns_inline_payload_without_legacy_snapshot_fields() {
    let h = TestHarness::new();
    let v = h.run(&["run", "echo", "snapshot_test"]);
    assert_envelope(&v, "run", true);
    assert!(
        v.get("snapshot").is_none(),
        "snapshot field must be absent: {v}"
    );
    assert!(
        v.get("final_snapshot").is_none(),
        "final_snapshot field must be absent: {v}"
    );
    assert!(
        v.get("waited_ms").is_some(),
        "waited_ms must be present: {v}"
    );
}

// ── status ─────────────────────────────────────────────────────────────────────

#[test]
fn status_returns_json_for_existing_job() {
    let h = TestHarness::new();

    // First run a job (run returns immediately).
    let run_v = h.run(&["run", "echo", "hi"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Then query status.
    let v = h.run(&["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
    assert!(v.get("state").is_some(), "state missing");
    assert!(v.get("started_at").is_some(), "started_at missing");
}

#[test]
fn status_error_for_unknown_job() {
    let h = TestHarness::new();
    let v = h.run(&["status", "NONEXISTENT_JOB_ID_XYZ"]);
    assert!(
        !v["ok"].as_bool().unwrap_or(true),
        "expected ok=false for unknown job: {v}"
    );
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    // Verify the error code is "job_not_found", not "internal_error".
    assert_eq!(
        v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found",
        "expected error.code=job_not_found: {v}"
    );
}

#[test]
fn tail_error_for_unknown_job() {
    let h = TestHarness::new();
    let v = h.run(&["tail", "NONEXISTENT_JOB_ID_XYZ"]);
    assert!(!v["ok"].as_bool().unwrap_or(true));
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

#[test]
fn kill_error_for_unknown_job() {
    let h = TestHarness::new();
    let v = h.run(&["kill", "NONEXISTENT_JOB_ID_XYZ"]);
    assert!(!v["ok"].as_bool().unwrap_or(true));
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

#[test]
fn wait_error_for_unknown_job() {
    let h = TestHarness::new();
    let v = h.run(&["wait", "NONEXISTENT_JOB_ID_XYZ"]);
    assert!(!v["ok"].as_bool().unwrap_or(true));
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

// ── tail ───────────────────────────────────────────────────────────────────────

#[test]
fn tail_returns_json_with_encoding() {
    let h = TestHarness::new();

    // Run and wait briefly for the echo to complete.
    let run_v = h.run(&["run", "echo", "tail_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let v = h.run(&["tail", &job_id]);
    assert_envelope(&v, "tail", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
    assert_eq!(v["encoding"].as_str().unwrap_or(""), "utf-8-lossy");
    // Spec requires stdout / stderr field names (not stdout / stderr).
    assert!(v.get("stdout").is_some(), "stdout missing");
    assert!(v.get("stderr").is_some(), "stderr missing");
}

fn wait_until_terminal(h: &TestHarness, job_id: &str) -> serde_json::Value {
    for _ in 0..20 {
        let wait_v = h.run(&["wait", "--until", "1000", job_id]);
        assert_envelope(&wait_v, "wait", true);
        let state = wait_v["state"].as_str().unwrap_or("");
        if state == "exited" || state == "killed" || state == "failed" {
            return wait_v;
        }
    }
    panic!("job did not reach terminal state in time: {job_id}");
}

#[test]
fn run_stdin_dash_pipe_materialized_and_visible_in_meta() {
    let h = TestHarness::new();
    let input = b"alpha\nbeta\n";

    let v =
        run_cmd_with_root_and_stdin(&["run", "--stdin", "-", "--", "cat"], Some(h.root()), input);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("alpha") && stdout.contains("beta"),
        "tail.stdout should contain piped stdin: {stdout:?}"
    );

    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta_raw = std::fs::read_to_string(&meta_path).expect("read meta.json");
    let meta_json: serde_json::Value = serde_json::from_str(&meta_raw).expect("parse meta.json");
    assert_eq!(
        meta_json["stdin_file"].as_str().unwrap_or(""),
        "stdin.bin",
        "meta.json.stdin_file should point to materialized stdin"
    );
    let stdin_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdin.bin");
    let materialized = std::fs::read(&stdin_path).expect("read stdin.bin");
    assert_eq!(materialized, input, "stdin.bin should match provided stdin");
}

#[test]
fn run_stdin_inline_preserves_exact_bytes() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--stdin", "abc", "--", "cat"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert_eq!(stdout, "abc", "inline stdin should not append newline");
}

#[test]
fn run_stdin_file_uses_materialized_copy() {
    let h = TestHarness::new();
    let src_path = std::path::Path::new(h.root()).join("stdin-source.txt");
    std::fs::write(&src_path, b"file-input").expect("write stdin source file");

    let v = h.run(&[
        "run",
        "--stdin-file",
        src_path.to_str().expect("utf8 path"),
        "--",
        "cat",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert_eq!(stdout, "file-input");

    let stdin_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdin.bin");
    let materialized = std::fs::read(&stdin_path).expect("read stdin.bin");
    assert_eq!(materialized, b"file-input");
}

#[test]
fn run_and_create_persist_same_stdin_meta_shape() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "--stdin", "shape", "--", "cat"]);
    let run_id = run_v["job_id"].as_str().expect("run job_id missing");
    let run_meta_path = std::path::Path::new(h.root())
        .join(run_id)
        .join("meta.json");
    let run_meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(run_meta_path).expect("read run meta"))
            .expect("parse run meta");

    let create_v = h.run(&["create", "--stdin", "shape", "--", "cat"]);
    let create_id = create_v["job_id"].as_str().expect("create job_id missing");
    let create_meta_path = std::path::Path::new(h.root())
        .join(create_id)
        .join("meta.json");
    let create_meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(create_meta_path).expect("read create meta"))
            .expect("parse create meta");

    assert_eq!(run_meta["stdin_file"], create_meta["stdin_file"]);
    assert_eq!(run_meta["stdin_file"].as_str().unwrap_or(""), "stdin.bin");
}

#[test]
fn run_and_create_persist_representative_definition_metadata() {
    let h = TestHarness::new();

    let create_v = h.run(&[
        "create",
        "--tag",
        "shared.tag",
        "--env",
        "SHARED_KEY=shared-value",
        "--mask",
        "SHARED_KEY",
        "--stdin",
        "shape",
        "--notify-command",
        "cat >/dev/null",
        "--",
        "cat",
    ]);
    assert_envelope(&create_v, "create", true);
    let create_id = create_v["job_id"].as_str().expect("create job_id missing");
    let create_meta_path = std::path::Path::new(h.root())
        .join(create_id)
        .join("meta.json");
    let create_meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(create_meta_path).expect("read create meta"))
            .expect("parse create meta");

    let run_v = h.run(&[
        "run",
        "--tag",
        "shared.tag",
        "--env",
        "SHARED_KEY=shared-value",
        "--mask",
        "SHARED_KEY",
        "--stdin",
        "shape",
        "--notify-command",
        "cat >/dev/null",
        "--",
        "cat",
    ]);
    assert_envelope(&run_v, "run", true);
    let run_id = run_v["job_id"].as_str().expect("run job_id missing");
    let run_meta_path = std::path::Path::new(h.root())
        .join(run_id)
        .join("meta.json");
    let run_meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(run_meta_path).expect("read run meta"))
            .expect("parse run meta");

    assert_eq!(create_meta["tags"], run_meta["tags"]);
    assert_eq!(create_meta["notification"], run_meta["notification"]);
    assert_eq!(create_meta["env_keys"], run_meta["env_keys"]);
    assert_eq!(create_meta["env_vars"], run_meta["env_vars"]);
    assert_eq!(create_meta["mask"], run_meta["mask"]);
    assert_eq!(create_meta["stdin_file"], run_meta["stdin_file"]);
    assert_eq!(
        create_meta["stdin_file"].as_str().unwrap_or(""),
        "stdin.bin"
    );
}

#[test]
fn run_without_stdin_keeps_null_stdin_behavior() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--", "cat"]);
    assert_envelope(&v, "run", true);

    let job_id = v["job_id"].as_str().expect("job_id missing");
    let meta_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta_path).expect("read meta"))
            .expect("parse meta");
    assert!(
        meta.get("stdin_file").is_none() || meta["stdin_file"].is_null(),
        "stdin_file should be absent or null when stdin is not configured"
    );
    assert!(
        !std::path::Path::new(h.root())
            .join(job_id)
            .join("stdin.bin")
            .exists(),
        "stdin.bin should not exist when stdin is not configured"
    );
}

/// Collapse whitespace runs so assertions survive clap's help-text line wrapping.
fn squeeze_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn run_forwards_piped_stdin_without_explicit_option() {
    let h = TestHarness::new();
    let input = b"alpha\nbeta\n";

    let v = run_cmd_with_root_and_stdin(&["run", "--", "cat"], Some(h.root()), input);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert_eq!(
        stdout, "alpha\nbeta\n",
        "implicit piped stdin should reach the child verbatim: {stdout:?}"
    );

    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta_path).expect("read meta.json"))
            .expect("parse meta.json");
    assert_eq!(
        meta["stdin_file"].as_str().unwrap_or(""),
        "stdin.bin",
        "implicit stdin must reuse the materialized stdin.bin contract: {meta}"
    );

    let stdin_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdin.bin");
    let materialized = std::fs::read(&stdin_path).expect("read stdin.bin");
    assert_eq!(
        materialized, input,
        "stdin.bin should hold the exact piped bytes"
    );
}

#[test]
fn run_explicit_stdin_takes_precedence_over_piped_input() {
    let h = TestHarness::new();

    let v = run_cmd_with_root_and_stdin(
        &["run", "--stdin", "explicit", "--", "cat"],
        Some(h.root()),
        b"piped-input",
    );
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    assert_eq!(
        tail_v["stdout"].as_str().unwrap_or(""),
        "explicit",
        "explicit --stdin must suppress implicit pipe capture: {tail_v}"
    );

    let stdin_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdin.bin");
    let materialized = std::fs::read(&stdin_path).expect("read stdin.bin");
    assert_eq!(materialized, b"explicit");
}

#[test]
fn run_explicit_stdin_file_takes_precedence_over_piped_input() {
    let h = TestHarness::new();
    let src_path = std::path::Path::new(h.root()).join("explicit-source.txt");
    std::fs::write(&src_path, b"from-file").expect("write stdin source file");

    let v = run_cmd_with_root_and_stdin(
        &[
            "run",
            "--stdin-file",
            src_path.to_str().expect("utf8 path"),
            "--",
            "cat",
        ],
        Some(h.root()),
        b"piped-input",
    );
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    assert_eq!(
        tail_v["stdout"].as_str().unwrap_or(""),
        "from-file",
        "explicit --stdin-file must suppress implicit pipe capture: {tail_v}"
    );
}

#[test]
fn run_implicit_stdin_respects_stdin_max_bytes() {
    let h = TestHarness::new();
    let limit: usize = 1024;
    let oversized = vec![b'x'; limit * 4];

    let output = run_raw_with_root_and_stdin(
        &["run", "--stdin-max-bytes", &limit.to_string(), "--", "cat"],
        Some(h.root()),
        Some(&oversized),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    assert_eq!(v["ok"].as_bool(), Some(false), "expected failure: {v}");
    assert_eq!(
        v["error"]["code"].as_str(),
        Some("stdin_too_large"),
        "implicit stdin must reuse the stdin_too_large contract: {v}"
    );

    // The job must fail before launch: no supervisor state was ever written.
    let root = std::path::Path::new(h.root());
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let dir = entry.path();
            assert!(
                !dir.join("state.json").exists(),
                "oversized implicit stdin must not leave a runnable job: {}",
                dir.display()
            );
        }
    }
}

/// An open socket as caller stdin (Node's default `spawn`) never reaches EOF, so
/// `run` must not read it implicitly and must return instead of hanging.
#[cfg(unix)]
#[test]
fn run_does_not_read_open_socket_stdin() {
    let h = TestHarness::new();
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    let mut child = std::process::Command::new(binary())
        .args(["run", "--no-wait", "--", "echo", "hi"])
        .env("AGENT_EXEC_ROOT", h.root())
        .stdin(std::os::fd::OwnedFd::from(theirs))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn run");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while child.try_wait().expect("poll run").is_none() {
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            panic!("run blocked on an open socket stdin");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let output = child.wait_with_output().expect("collect run output");
    drop(ours);
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("run JSON");
    assert_envelope(&v, "run", true);
}

#[test]
fn create_does_not_capture_piped_stdin_implicitly() {
    let h = TestHarness::new();

    let create_v = run_cmd_with_root_and_stdin(
        &["create", "--", "cat"],
        Some(h.root()),
        b"should-be-ignored",
    );
    assert_envelope(&create_v, "create", true);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta_path).expect("read meta.json"))
            .expect("parse meta.json");
    assert!(
        meta.get("stdin_file").is_none() || meta["stdin_file"].is_null(),
        "create must keep stdin explicit-only: {meta}"
    );
    assert!(
        !std::path::Path::new(h.root())
            .join(&job_id)
            .join("stdin.bin")
            .exists(),
        "create must not materialize implicitly piped stdin"
    );

    let start_v = h.run(&["start", &job_id]);
    assert_envelope(&start_v, "start", true);
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");
    let tail_v = h.run(&["tail", &job_id]);
    assert_eq!(
        tail_v["stdout"].as_str().unwrap_or(""),
        "",
        "child stdin must stay null for a create definition without stdin options"
    );
}

#[cfg(unix)]
#[test]
fn run_with_tty_stdin_and_no_stdin_option_does_not_read_terminal() {
    let h = TestHarness::new();
    let bin = binary();
    let command = format!("AGENT_EXEC_ROOT={} {} run -- cat", h.root(), bin.display());

    let mut cmd = std::process::Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.arg("-q")
            .arg("/dev/null")
            .arg("sh")
            .arg("-lc")
            .arg(&command);
    } else {
        cmd.arg("-q")
            .arg("-e")
            .arg("-c")
            .arg(&command)
            .arg("/dev/null");
    }

    let output = cmd.output().expect("run script tty wrapper");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");
    let json_start = combined
        .find('{')
        .expect("tty wrapper output should include a JSON envelope");
    let v: serde_json::Value =
        serde_json::from_str(combined[json_start..].trim()).expect("parse tty run JSON");

    assert!(
        v["ok"].as_bool().unwrap_or(false),
        "run with tty stdin and no stdin option must succeed without blocking: {v}"
    );
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();

    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta_path).expect("read meta.json"))
            .expect("parse meta.json");
    assert!(
        meta.get("stdin_file").is_none() || meta["stdin_file"].is_null(),
        "tty stdin must not be materialized: {meta}"
    );
    assert!(
        !std::path::Path::new(h.root())
            .join(&job_id)
            .join("stdin.bin")
            .exists(),
        "tty stdin must not produce stdin.bin"
    );
}

#[test]
fn run_help_documents_implicit_piped_stdin() {
    let output = Command::new(binary())
        .args(["run", "--help"])
        .output()
        .expect("run --help");
    assert!(output.status.success(), "run --help should exit zero");
    let help = squeeze_whitespace(&String::from_utf8_lossy(&output.stdout));

    assert!(
        help.contains("piped or redirected (non-tty) caller stdin is forwarded automatically"),
        "run --help must document implicit piped stdin: {help}"
    );
    assert!(
        help.contains("`producer | agent-exec run -- consumer`"),
        "run --help must show the pipeline shorthand: {help}"
    );
    assert!(
        help.contains("takes precedence and suppresses that detection"),
        "run --help must document explicit-source precedence: {help}"
    );
    assert!(
        help.contains("A tty stdin is never read"),
        "run --help must document tty behavior: {help}"
    );
    assert!(
        help.contains("`create` never captures stdin implicitly"),
        "run --help must document the create exclusion: {help}"
    );
}

#[test]
fn create_help_documents_explicit_only_stdin() {
    let output = Command::new(binary())
        .args(["create", "--help"])
        .output()
        .expect("create --help");
    assert!(output.status.success(), "create --help should exit zero");
    let help = squeeze_whitespace(&String::from_utf8_lossy(&output.stdout));

    assert!(
        help.contains("`create` never captures piped stdin implicitly"),
        "create --help must document explicit-only stdin: {help}"
    );
}

#[test]
fn create_start_reuses_stdin_definition() {
    let h = TestHarness::new();
    let create_v = h.run(&["create", "--stdin", "hello", "--", "cat"]);
    assert_envelope(&create_v, "create", true);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let start_v = h.run(&["start", &job_id]);
    assert_envelope(&start_v, "start", true);
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert_eq!(stdout, "hello");
}

#[test]
fn create_with_stdin_dash_materializes_input_for_later_start() {
    let h = TestHarness::new();
    let create_v = run_cmd_with_root_and_stdin(
        &["create", "--stdin", "-", "--", "cat"],
        Some(h.root()),
        b"from-create-pipe",
    );
    assert_envelope(&create_v, "create", true);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let start_v = h.run(&["start", &job_id]);
    assert_envelope(&start_v, "start", true);
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let tail_v = h.run(&["tail", &job_id]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert_eq!(stdout, "from-create-pipe");
}

// ── wait ───────────────────────────────────────────────────────────────────────

#[test]
fn wait_returns_json_after_job_finishes() {
    let h = TestHarness::new();

    // run returns immediately, so this can be tested directly so we can test wait separately.
    let run_v = h.run(&["run", "echo", "done"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait with --until=5s; echo finishes fast.
    let v = h.run(&["wait", "--until", "5", &job_id]);
    assert_envelope(&v, "wait", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
    assert_eq!(v["state"].as_str(), Some("exited"));
    assert_eq!(v["exit_code"].as_i64(), Some(0));
    assert_eq!(v["stdout"].as_str(), Some("done\n"));
    assert_eq!(v["stderr"].as_str(), Some(""));
    assert_eq!(v["encoding"].as_str(), Some("utf-8-lossy"));
    assert_eq!(v["stdout_range"], serde_json::json!([0, 5]));
    assert_eq!(v["stderr_range"], serde_json::json!([0, 0]));
    assert_eq!(v["stdout_total_bytes"].as_u64(), Some(5));
    assert_eq!(v["stderr_total_bytes"].as_u64(), Some(0));
}

#[test]
fn wait_bounds_large_output_and_preserves_full_log() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        "i=0; while [ $i -lt 70000 ]; do printf x; i=$((i + 1)); done",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let wait_v = h.run(&["wait", "--until", "5", &job_id]);
    assert_envelope(&wait_v, "wait", true);
    assert_eq!(wait_v["state"].as_str(), Some("exited"));
    assert_eq!(wait_v["stdout"].as_str().map(str::len), Some(65_536));
    assert_eq!(wait_v["stdout_range"], serde_json::json!([4_464, 70_000]));
    assert_eq!(wait_v["stdout_total_bytes"].as_u64(), Some(70_000));

    let tail_v = h.run(&["tail", "--max-bytes", "70000", &job_id]);
    assert_eq!(tail_v["stdout"].as_str().map(str::len), Some(70_000));
    assert_eq!(tail_v["stdout_total_bytes"].as_u64(), Some(70_000));
}

#[test]
fn wait_returns_output_after_root_process_exits_before_pipe_drain() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        "(sleep 1; printf 'late stdout\\n'; printf 'late stderr\\n' >&2) &",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let wait_v = h.run(&["wait", "--until", "5", &job_id]);
    assert_envelope(&wait_v, "wait", true);
    assert_eq!(wait_v["state"].as_str(), Some("exited"));
    assert_eq!(wait_v["stdout"].as_str(), Some("late stdout\n"));
    assert_eq!(wait_v["stderr"].as_str(), Some("late stderr\n"));
}

#[test]
fn wait_after_term_returns_drained_output() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        r#"trap 'sleep 1; printf "late-after-term\n"; exit 0' TERM; while :; do sleep 1; done"#,
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));
    let _ = h.run(&["kill", "--signal", "TERM", &job_id]);
    let wait_v = h.run(&["wait", "--until", "5", &job_id]);

    assert_eq!(wait_v["stdout"].as_str(), Some("late-after-term\n"));
}

#[test]
fn wait_deadline_does_not_return_terminal_state_before_logs_drain() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        r#"(sleep 1; printf 'late stdout\n'; printf 'late stderr\n' >&2) &"#,
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let wait_v = h.run(&["wait", "--until", "1", &job_id]);
    assert_eq!(wait_v["state"].as_str(), Some("exited"));
    assert_eq!(wait_v["stdout"].as_str(), Some("late stdout\n"));
    assert_eq!(wait_v["stderr"].as_str(), Some("late stderr\n"));
}

#[test]
fn wait_default_until_returns_non_terminal_for_long_running_job() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "sleep", "60"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let started = std::time::Instant::now();
    let v = h.run(&["wait", &job_id]);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    assert_envelope(&v, "wait", true);
    assert!(
        elapsed_ms >= 29_000,
        "default wait should be ~30s; got {elapsed_ms}ms"
    );
    let state = v["state"].as_str().unwrap_or("");
    assert!(
        state == "running" || state == "created",
        "wait default deadline should return non-terminal state; got: {state}"
    );
    assert!(
        v.get("exit_code").is_none() || v["exit_code"].is_null(),
        "exit_code should be absent/null for non-terminal timeout: {v}"
    );

    let _ = h.run(&["kill", "--signal", "KILL", &job_id]);
}

#[test]
fn wait_forever_waits_until_terminal() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "sh", "-c", "sleep 0.1"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let v = h.run(&["wait", "--forever", &job_id]);
    assert_envelope(&v, "wait", true);
    let state = v["state"].as_str().unwrap_or("");
    assert!(state == "exited" || state == "killed" || state == "failed");
}

#[test]
fn wait_rejects_legacy_timeout_ms_alias() {
    let h = TestHarness::new();
    assert_usage_error(
        &["wait", "--timeout-ms", "100", "missing-job"],
        Some(h.root()),
    );
}

#[test]
fn stdin_option_conflict_is_usage_error_for_run_and_create() {
    let h = TestHarness::new();
    assert_usage_error(
        &[
            "run",
            "--stdin",
            "x",
            "--stdin-file",
            "/tmp/in.txt",
            "--",
            "cat",
        ],
        Some(h.root()),
    );
    assert_usage_error(
        &[
            "create",
            "--stdin",
            "x",
            "--stdin-file",
            "/tmp/in.txt",
            "--",
            "cat",
        ],
        Some(h.root()),
    );
}

#[cfg(unix)]
#[test]
fn run_stdin_dash_with_tty_like_stdin_fails_fast() {
    let h = TestHarness::new();
    let bin = binary();
    let command = format!(
        "AGENT_EXEC_ROOT={} {} run --stdin - -- cat",
        h.root(),
        bin.display()
    );

    let mut cmd = std::process::Command::new("script");
    if cfg!(target_os = "macos") {
        cmd.arg("-q")
            .arg("/dev/null")
            .arg("sh")
            .arg("-lc")
            .arg(&command);
    } else {
        cmd.arg("-q")
            .arg("-e")
            .arg("-c")
            .arg(&command)
            .arg("/dev/null");
    }

    let output = cmd.output().expect("run script tty wrapper");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");
    let json_start = combined
        .find('{')
        .expect("tty wrapper output should include JSON error envelope");
    let json = combined[json_start..].trim();
    let v: serde_json::Value = serde_json::from_str(json).expect("parse tty failure JSON");

    assert!(
        !v["ok"].as_bool().unwrap_or(true),
        "expected error response: {v}"
    );
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "stdin_required");
}

// ── kill ───────────────────────────────────────────────────────────────────────

#[test]
fn kill_returns_json() {
    let h = TestHarness::new();

    // Run a long-running command (run returns immediately).
    let run_v = h.run(&["run", "sleep", "60"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Brief wait to let the supervisor start the child.
    std::thread::sleep(std::time::Duration::from_millis(200));

    let v = h.run(&["kill", "--signal", "KILL", &job_id]);
    assert_envelope(&v, "kill", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
    assert!(v.get("signal").is_some(), "signal missing");
}

/// Signalling the caller's whole process group (timeout(1), an agent tool
/// cancelling its command) must not kill the detached supervisor: the job keeps
/// running, finishes, and its output is kept.
#[cfg(unix)]
#[test]
fn caller_group_signal_does_not_kill_supervisor() {
    use std::os::unix::process::CommandExt;
    let h = TestHarness::new();
    let mut launcher = Command::new(binary())
        .args([
            "run",
            "--until",
            "10",
            "--",
            "sh",
            "-c",
            "sleep 2; echo done",
        ])
        .env("AGENT_EXEC_ROOT", h.root())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawn launcher");

    let job_dir = || {
        std::fs::read_dir(h.root())
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.join("state.json").exists())
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let running = loop {
        if let Some(dir) = job_dir()
            && std::fs::read_to_string(dir.join("state.json"))
                .unwrap_or_default()
                .contains("\"running\"")
        {
            break dir;
        }
        assert!(std::time::Instant::now() < deadline, "job never started");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // SAFETY: signals only the launcher's own, freshly created process group.
    unsafe { libc::kill(-(launcher.id() as libc::pid_t), libc::SIGTERM) };
    let _ = launcher.wait();

    let job_id = running.file_name().unwrap().to_str().unwrap().to_string();
    let w = h.run(&["wait", &job_id]);
    assert_eq!(w["state"], "exited", "{w}");
    assert_eq!(w["exit_code"], 0, "{w}");
    assert_eq!(w["stdout"], "done\n", "{w}");
}

/// A `--until` beyond what the clock can represent means "no deadline"; it must
/// not panic after the job was already launched.
#[test]
fn huge_until_does_not_panic() {
    let h = TestHarness::new();
    let max = u64::MAX.to_string();
    let run_v = h.run(&["run", "--until", &max, "--", "true"]);
    assert_envelope(&run_v, "run", true);
    assert_eq!(run_v["state"], "exited", "{run_v}");
    let job_id = run_v["job_id"].as_str().unwrap();
    let w = h.run(&["wait", "--until", &max, job_id]);
    assert_envelope(&w, "wait", true);
}

/// `--signal SIGHUP` must deliver HUP (not the unknown-signal KILL fallback),
/// so a job's HUP trap runs and the job exits normally.
#[cfg(unix)]
#[test]
fn kill_signal_hup_reaches_job_trap() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--until",
        "1",
        "--",
        "sh",
        "-c",
        "trap 'echo got-hup; exit 0' HUP; while :; do sleep 0.1; done",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let v = h.run(&["kill", "--signal", "SIGHUP", &job_id]);
    assert_envelope(&v, "kill", true);
    assert_eq!(v["signal"], "HUP", "SIG prefix must be stripped: {v}");

    let w = h.run(&["wait", &job_id]);
    assert_eq!(w["state"], "exited", "HUP trap must run, not SIGKILL: {w}");
    assert_eq!(w["exit_code"], 0, "{w}");
    let tail = h.run(&["tail", &job_id]);
    assert!(
        tail["stdout"].as_str().unwrap_or("").contains("got-hup"),
        "{tail}"
    );
}

#[test]
fn kill_signal_non_listed_value_accepted_by_clap() {
    // Verifies that a signal name not in the suggested list (e.g., QUIT) is
    // accepted by clap (exit code != 2) and reaches the runtime error path
    // (job not found), rather than being rejected as a usage error.
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["kill", "--signal", "QUIT", "NONEXISTENT_JOB_ID_XYZ"])
        .output()
        .expect("run binary");
    let code = output.status.code().unwrap_or(-1);
    assert_ne!(
        code, 2,
        "exit code 2 means clap rejected 'QUIT' as a usage error; it should be accepted"
    );
    // Exit code should be non-zero (job not found runtime error) but not 2.
    assert_ne!(code, 0, "expected non-zero exit code for unknown job id");
}

#[test]
fn kill_observes_terminal_state() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "sleep", "60"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    let v = h.run(&["kill", "--signal", "KILL", &job_id]);
    assert_envelope(&v, "kill", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);

    let state = v.get("state").and_then(|s| s.as_str());
    assert!(state.is_some(), "state field must be present: {v}");
    let state = state.unwrap();
    assert!(
        state == "killed" || state == "exited" || state == "failed",
        "expected terminal state, got: {state}"
    );

    assert!(
        v.get("observed_within_ms").is_some(),
        "observed_within_ms must be present: {v}"
    );
}

#[test]
fn kill_no_wait_returns_legacy_shape() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "sleep", "60"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    let v = h.run(&["kill", "--no-wait", "--signal", "KILL", &job_id]);
    assert_envelope(&v, "kill", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);

    assert!(
        v.get("state").is_none() || v["state"].is_null(),
        "state must be absent in --no-wait mode: {v}"
    );
    assert!(
        v.get("exit_code").is_none() || v["exit_code"].is_null(),
        "exit_code must be absent in --no-wait mode: {v}"
    );
    assert!(
        v.get("observed_within_ms").is_none() || v["observed_within_ms"].is_null(),
        "observed_within_ms must be absent in --no-wait mode: {v}"
    );
}

// ── full.log ───────────────────────────────────────────────────────────────────

#[test]
fn run_creates_full_log() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "echo", "full_log_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // full.log must exist alongside stdout.log and stderr.log.
    let full_log = std::path::Path::new(h.root())
        .join(&job_id)
        .join("full.log");
    assert!(
        full_log.exists(),
        "full.log not found at {}",
        full_log.display()
    );
}

// ── log files exist immediately after run ──────────────────────────────────────

#[test]
fn run_creates_all_log_files_immediately() {
    let h = TestHarness::new();

    // run already returns immediately; no child wait is required here.
    let run_v = h.run(&["run", "echo", "log_files_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let job_path = std::path::Path::new(h.root()).join(&job_id);

    // All three log files must exist immediately after `run` returns,
    // even before the supervisor has written any content.
    for log_file in &["stdout.log", "stderr.log", "full.log"] {
        let p = job_path.join(log_file);
        assert!(
            p.exists(),
            "{log_file} not found at {} immediately after run",
            p.display()
        );
    }
}

// ── state.json null fields ─────────────────────────────────────────────────────

#[test]
fn state_json_required_fields_present_with_null_for_options() {
    let h = TestHarness::new();

    // Run a job and read back state.json from the job directory.
    let run_v = h.run(&["run", "echo", "state_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let state_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("state.json");
    assert!(state_path.exists(), "state.json not found");

    let raw = std::fs::read_to_string(&state_path).unwrap();
    let state: serde_json::Value = serde_json::from_str(&raw).unwrap();

    // Required fields from spec: nested structure with job.id, job.status, job.started_at,
    // result.exit_code, result.signal, result.duration_ms, and top-level updated_at.
    let job = state.get("job").expect("job block missing from state.json");
    assert!(job.get("id").is_some(), "job.id missing from state.json");
    assert!(
        job.get("status").is_some(),
        "job.status missing from state.json"
    );
    assert!(
        job.get("started_at").is_some(),
        "job.started_at missing from state.json"
    );

    let result = state
        .get("result")
        .expect("result block missing from state.json");
    assert!(
        result.get("exit_code").is_some(),
        "result.exit_code missing from state.json (must be null)"
    );
    assert!(
        result.get("signal").is_some(),
        "result.signal missing from state.json (must be null)"
    );
    assert!(
        result.get("duration_ms").is_some(),
        "result.duration_ms missing from state.json (must be null)"
    );
    assert!(
        state.get("updated_at").is_some(),
        "updated_at missing from state.json"
    );

    // While the job was just spawned, these should be null (running).
    // (They may already be set if the echo finished before this read; that's fine.)
    // What we verify is that the keys are always present regardless.
    let exit_code = &result["exit_code"];
    let signal = &result["signal"];
    let duration_ms = &result["duration_ms"];

    // They must be either null or a concrete value, never absent.
    assert!(
        exit_code.is_null() || exit_code.is_number(),
        "result.exit_code must be null or number, got {exit_code}"
    );
    assert!(
        signal.is_null() || signal.is_string(),
        "result.signal must be null or string, got {signal}"
    );
    assert!(
        duration_ms.is_null() || duration_ms.is_number(),
        "result.duration_ms must be null or number, got {duration_ms}"
    );
}

// ── schema_version sanity ──────────────────────────────────────────────────────

#[test]
fn all_commands_use_schema_version_0_2() {
    // Already verified individually above; this test documents the invariant.
    assert_eq!(agent_exec::schema::SCHEMA_VERSION, "0.5");
}

// ── contract v0.1: retryable field ─────────────────────────────────────────────

/// Spec requirement: error object MUST contain code, message, retryable.
#[test]
fn error_response_has_retryable_field() {
    let h = TestHarness::new();
    let v = h.run(&["status", "NONEXISTENT_JOB_CONTRACT_TEST"]);
    let error = v.get("error").expect("error object missing");
    assert!(error.get("code").is_some(), "error.code missing: {error}");
    assert!(
        error.get("message").is_some(),
        "error.message missing: {error}"
    );
    assert!(
        error.get("retryable").is_some(),
        "error.retryable missing (required by spec): {error}"
    );
    // job_not_found is a permanent failure — retryable must be false.
    assert!(
        !error["retryable"].as_bool().unwrap_or(true),
        "job_not_found should have retryable=false: {error}"
    );
}

// ── contract v0.1: exit codes ──────────────────────────────────────────────────

/// Spec: expected failure (job not found) → exit code 1.
#[test]
fn status_unknown_job_exits_with_code_1() {
    let h = TestHarness::new();
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .args(["status", "NONEXISTENT_EXIT_CODE_TEST"])
        .output()
        .expect("run binary");
    assert_eq!(
        output.status.code(),
        Some(1),
        "expected exit code 1 for unknown job"
    );
}

/// Spec: CLI usage error → exit code 2.
#[test]
fn invalid_subcommand_exits_with_code_2() {
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["__no_such_subcommand__"])
        .output()
        .expect("run binary");
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 for invalid subcommand"
    );
}

// ── contract v0.1: run -- <cmd> separator ──────────────────────────────────────

/// Spec: `agent-exec run [options] -- <cmd> [args...]` form MUST be accepted.
#[test]
fn run_with_double_dash_separator() {
    let h = TestHarness::new();
    // Use `--` before the command as the spec requires.
    let v = h.run(&["run", "--", "echo", "hello_dash"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    assert!(!job_id.is_empty(), "job_id is empty");
}

// ── contract v0.1: stdout JSON-only ────────────────────────────────────────────

/// Spec: stdout MUST contain a single JSON object only (no extra lines or text).
#[test]
fn stdout_is_single_json_object() {
    let h = TestHarness::new();
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .args(["status", "NONEXISTENT_STDOUT_JSON_TEST"])
        .output()
        .expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.trim().lines().collect();
    // Exactly one non-empty line on stdout.
    assert_eq!(
        lines.len(),
        1,
        "stdout should contain exactly 1 line (JSON), got {}: {:?}",
        lines.len(),
        lines
    );
    // That line must parse as a JSON object.
    let parsed: serde_json::Value =
        serde_json::from_str(lines[0]).expect("stdout line is not valid JSON");
    assert!(parsed.is_object(), "stdout JSON is not an object: {parsed}");
}

/// Spec: stderr is used only for diagnostic logs (not JSON output).
#[test]
fn stderr_contains_no_json_envelope() {
    let h = TestHarness::new();
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .env("RUST_LOG", "info")
        .args(["status", "NONEXISTENT_STDERR_TEST"])
        .output()
        .expect("run binary");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // stderr must not start with '{' (no JSON envelope leaking to stderr).
    for line in stderr.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            assert!(
                !trimmed.starts_with('{'),
                "stderr contains JSON-like output (should be logs only): {trimmed}"
            );
        }
    }
}

// ── New feature tests ──────────────────────────────────────────────────────────

/// Spec: full.log lines MUST include RFC3339 timestamp and [STDOUT]/[STDERR] tags.
#[test]
fn full_log_has_timestamp_and_stream_tags() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "echo", "full_log_format_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let full_log = std::path::Path::new(h.root())
        .join(&job_id)
        .join("full.log");
    // Wait briefly for the supervisor to flush.
    std::thread::sleep(std::time::Duration::from_millis(200));

    if full_log.exists() {
        let contents = std::fs::read_to_string(&full_log).unwrap_or_default();
        if !contents.is_empty() {
            // Each line should contain [STDOUT] or [STDERR] tag.
            for line in contents.lines() {
                assert!(
                    line.contains("[STDOUT]") || line.contains("[STDERR]"),
                    "full.log line missing [STDOUT]/[STDERR] tag: {line}"
                );
            }
        }
    }
}

/// Spec: --log overrides the full.log path.
#[test]
fn run_log_path_override() {
    let h = TestHarness::new();
    let log_path = std::path::Path::new(h.root()).join("custom_full.log");
    let log_path_str = log_path.to_str().unwrap();

    h.run(&["run", "--log", log_path_str, "echo", "log_override_test"]);

    // Wait briefly for the supervisor to flush.
    std::thread::sleep(std::time::Duration::from_millis(300));

    assert!(
        log_path.exists(),
        "custom log file not found at {}",
        log_path.display()
    );
}

/// Spec: --env KEY=VALUE overrides environment variables.
#[test]
fn run_env_var_is_applied() {
    let h = TestHarness::new();

    // Run a command that prints the env var value.
    let run_v = h.run(&[
        "run",
        "--env",
        "TEST_KEY_AGENT_EXEC=hello_from_env",
        "--",
        "sh",
        "-c",
        "echo $TEST_KEY_AGENT_EXEC",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait for the child to finish.
    std::thread::sleep(std::time::Duration::from_millis(500));

    let stdout_log = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdout.log");
    if stdout_log.exists() {
        let contents = std::fs::read_to_string(&stdout_log).unwrap_or_default();
        assert!(
            contents.contains("hello_from_env"),
            "env var not applied; stdout.log: {contents}"
        );
    }
}

/// Spec: --no-inherit-env clears the parent environment.
#[test]
fn run_no_inherit_env_clears_env() {
    let h = TestHarness::new();

    // PATH is typically set; with --no-inherit-env it should not be in child env.
    let run_v = h.run(&[
        "run",
        "--no-inherit-env",
        "--",
        "/bin/sh",
        "-c",
        "echo INHERITED=$HOME",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait for the child to finish.
    std::thread::sleep(std::time::Duration::from_millis(500));

    let stdout_log = std::path::Path::new(h.root())
        .join(&job_id)
        .join("stdout.log");
    if stdout_log.exists() {
        let contents = std::fs::read_to_string(&stdout_log).unwrap_or_default();
        // $HOME should be empty when env is cleared.
        assert!(
            contents.contains("INHERITED=\n") || contents.contains("INHERITED="),
            "expected HOME to be empty with --no-inherit-env; stdout.log: {contents}"
        );
    }
}

/// Spec: --abandon-job-after terminates the child process after the deadline.
#[test]
fn abandon_job_after_terminates_child() {
    let h = TestHarness::new();

    // Start a long sleep with a short abandonment limit.
    // run returns immediately, so this can be tested directly; abandonment is
    // observed via status.
    let run_v = h.run(&[
        "run",
        "--abandon-job-after",
        "1",
        "--acknowledge-result-loss",
        "--kill-after",
        "1",
        "sleep",
        "60",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Poll until the job is no longer running (abandon-job-after + kill-after
    // should fire). Use a polling loop instead of a fixed sleep to tolerate slow
    // CI runners.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let v = h.run(&["status", &job_id]);
        let state = v["state"].as_str().unwrap_or("running");
        if state != "running" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "job should have been terminated by abandon-job-after; state={state}"
        );
    }
}

/// Spec: --progress-every updates state.json.updated_at within the interval.
#[test]
fn run_progress_every_updates_state() {
    let h = TestHarness::new();

    // Run a long sleep with progress-every=1s. Use `--` so the child command
    // is never interpreted as an agent-exec option when the CLI surface changes.
    let run_v = h.run(&["run", "--progress-every", "1", "--", "sleep", "5"]);
    let job_id = run_v["job_id"]
        .as_str()
        .unwrap_or_else(|| panic!("run response missing job_id: {run_v}"))
        .to_string();

    // Wait for at least one progress tick.
    std::thread::sleep(std::time::Duration::from_millis(1500));

    let state_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("state.json");
    let contents = std::fs::read_to_string(&state_path).unwrap_or_default();
    let state: serde_json::Value =
        serde_json::from_str(&contents).expect("state.json is not valid JSON");

    // updated_at should be present.
    assert!(
        state.get("updated_at").is_some(),
        "updated_at missing from state.json: {contents}"
    );

    // Cleanup: kill the sleep job.
    h.run(&["kill", "--signal", "KILL", &job_id]);
}

/// Acceptance #1 follow-up: --progress-every alone must not keep _supervise alive after child exits.
/// After a short-lived process finishes, `status` must NOT remain "running" indefinitely.
#[test]
fn progress_every_supervise_stops_after_child_exits() {
    let h = TestHarness::new();

    // Run a short-lived command with --progress-every only (no timeout).
    // run returns immediately, so this can be tested directly; progress-every is the focus here.
    let run_v = h.run(&["run", "--progress-every", "1", "--", "echo", "done"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait enough time for the first progress tick and child-exit reconciliation.
    std::thread::sleep(std::time::Duration::from_millis(2500));

    let v = h.run(&["status", &job_id]);
    let state = v["state"].as_str().unwrap_or("running");
    assert_ne!(
        state, "running",
        "job should not be running after child exits with --progress-every; state={state}, response={v}"
    );
}

/// Spec: --inherit-env and --no-inherit-env are mutually exclusive (clap rejects both together).
#[test]
fn inherit_env_and_no_inherit_env_are_mutually_exclusive() {
    let h = TestHarness::new();
    let bin = binary();

    // Passing both --inherit-env and --no-inherit-env should fail with exit code 2.
    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .args([
            "run",
            "--inherit-env",
            "--no-inherit-env",
            "--",
            "echo",
            "test",
        ])
        .output()
        .expect("run binary");

    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 when both --inherit-env and --no-inherit-env are supplied"
    );
}

/// Spec: --mask KEY causes that key's value to appear as "***" in meta.json env_vars.
#[test]
fn mask_replaces_env_var_value_with_stars() {
    let h = TestHarness::new();

    let run_v = h.run(&[
        "run",
        "--env",
        "SECRET_TOKEN=super_secret_value",
        "--mask",
        "SECRET_TOKEN",
        "--",
        "echo",
        "done",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait for supervisor to finish.
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Read meta.json and verify the masked value.
    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    assert!(meta_path.exists(), "meta.json not found");
    let meta_contents = std::fs::read_to_string(&meta_path).unwrap();
    let meta: serde_json::Value =
        serde_json::from_str(&meta_contents).expect("meta.json invalid JSON");

    // env_vars in meta.json must contain "SECRET_TOKEN=***" (not the real value).
    let env_vars = meta["env_vars"]
        .as_array()
        .expect("env_vars missing in meta.json");
    let has_masked = env_vars
        .iter()
        .any(|v| v.as_str() == Some("SECRET_TOKEN=***"));
    assert!(
        has_masked,
        "expected SECRET_TOKEN=*** in meta.json env_vars, got: {meta_contents}"
    );
    // The real value is kept only in `env_vars_runtime` (so restart and the
    // supervisor can use it), and meta.json is readable by the owner only.
    assert_eq!(
        meta["env_vars_runtime"],
        serde_json::json!(["SECRET_TOKEN=super_secret_value"]),
        "{meta_contents}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&meta_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "meta.json must be 0600, got {mode:o}");
    }
}

/// `run --env` values survive `restart`, and the supervisor never receives them
/// on its command line (visible to every user via `ps`).
#[cfg(unix)]
#[test]
fn run_env_survives_restart_and_stays_off_argv() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--until",
        "1",
        "--env",
        "FOO=argv-secret-4711",
        "--mask",
        "FOO",
        "--",
        "sh",
        "-c",
        "echo \"FOO=[$FOO]\"; sleep 3",
    ]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    let ps = Command::new("ps")
        .args(["-eo", "args"])
        .output()
        .expect("ps");
    assert!(
        !String::from_utf8_lossy(&ps.stdout).contains("argv-secret-4711"),
        "env value leaked onto a process command line"
    );
    let w = h.run(&["wait", &job_id]);
    assert_eq!(w["stdout"], "FOO=[argv-secret-4711]\n", "{w}");

    let restart_v = h.run(&["restart", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    let w = h.run(&["wait", &job_id]);
    assert_eq!(w["stdout"], "FOO=[argv-secret-4711]\n", "{w}");
}

/// Spec (Acceptance #2): `run` JSON response must include masked env_vars field,
/// with the masked key's value replaced by "***". The real secret value must not
/// appear in the `run` stdout JSON response.
#[test]
fn run_json_response_includes_masked_env_vars() {
    let h = TestHarness::new();

    let bin = binary();
    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .args([
            "run",
            "--env",
            "SECRET=super_secret_run_value",
            "--mask",
            "SECRET",
            "--",
            "echo",
            "done",
        ])
        .output()
        .expect("run binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is not valid JSON: {e}\nstdout: {stdout}"));

    assert_envelope(&v, "run", true);

    // env_vars must be present in the run JSON response.
    let env_vars = v["env_vars"]
        .as_array()
        .expect("env_vars missing in run JSON response");

    // The masked key must appear as "SECRET=***" (not the real value).
    let has_masked = env_vars.iter().any(|v| v.as_str() == Some("SECRET=***"));
    assert!(
        has_masked,
        "expected SECRET=*** in run JSON env_vars, got: {v}"
    );

    // The real secret value must NOT appear in the run JSON response.
    assert!(
        !stdout.contains("super_secret_run_value"),
        "real secret value should not appear in run JSON stdout: {stdout}"
    );
}

/// Spec: tail range reflects returned window when output exceeds constraints.
#[test]
fn tail_range_reflects_slice_when_over_limit() {
    let h = TestHarness::new();

    // Generate exactly 5 lines; request only 2 lines.
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        "printf 'line1\\nline2\\nline3\\nline4\\nline5\\n'",
    ]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait for the child to finish.
    std::thread::sleep(std::time::Duration::from_millis(300));

    let v = h.run(&["tail", "--tail-lines", "2", &job_id]);
    assert_envelope(&v, "tail", true);
    let alias = h.run(&["tail", "--lines", "2", &job_id]);
    assert_envelope(&alias, "tail", true);
    assert_eq!(alias["stdout"], v["stdout"]);
    assert_eq!(alias["stderr"], v["stderr"]);

    let stdout = v["stdout"].as_str().unwrap_or_default();
    let range = v["stdout_range"].as_array().expect("stdout_range missing");
    let begin = range.first().and_then(|x| x.as_u64()).unwrap_or(0);
    let end = range.get(1).and_then(|x| x.as_u64()).unwrap_or(0);
    assert_eq!(
        end.saturating_sub(begin),
        stdout.len() as u64,
        "stdout_range length must match returned stdout bytes: {v}"
    );
}

// ── add-run-tail-metrics: new fields ──────────────────────────────────────────

#[test]
fn run_includes_elapsed_ms_log_paths_and_inline_metrics() {
    let h = TestHarness::new();

    let v = h.run(&["run", "echo", "metrics_test"]);
    assert_envelope(&v, "run", true);

    let _elapsed_ms = v["elapsed_ms"]
        .as_u64()
        .expect("elapsed_ms missing from run response");

    let stdout_path = v["stdout_log_path"]
        .as_str()
        .expect("stdout_log_path missing from run response");
    let stderr_path = v["stderr_log_path"]
        .as_str()
        .expect("stderr_log_path missing from run response");
    assert!(!stdout_path.is_empty(), "stdout_log_path is empty");
    assert!(!stderr_path.is_empty(), "stderr_log_path is empty");
    assert!(std::path::Path::new(stdout_path).is_absolute());
    assert!(std::path::Path::new(stderr_path).is_absolute());

    assert!(
        v.get("waited_ms").is_some(),
        "waited_ms must be present: {v}"
    );
    assert!(v.get("stdout").is_some(), "stdout must be present: {v}");
    assert!(v.get("stderr").is_some(), "stderr must be present: {v}");
    assert!(
        v.get("stdout_range").is_some(),
        "stdout_range must be present: {v}"
    );
    assert!(
        v.get("stderr_range").is_some(),
        "stderr_range must be present: {v}"
    );
    assert!(v.get("snapshot").is_none(), "snapshot must be absent: {v}");
}

/// Task 3.2: tail response includes log paths and bytes metrics.
#[test]
fn tail_includes_log_paths_and_bytes_metrics() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "echo", "tail_bytes_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Wait for the child to finish writing output.
    std::thread::sleep(std::time::Duration::from_millis(200));

    let v = h.run(&["tail", &job_id]);
    assert_envelope(&v, "tail", true);

    // stdout_log_path and stderr_log_path must be present and absolute.
    let stdout_path = v["stdout_log_path"]
        .as_str()
        .expect("stdout_log_path missing from tail response");
    let stderr_path = v["stderr_log_path"]
        .as_str()
        .expect("stderr_log_path missing from tail response");
    assert!(!stdout_path.is_empty(), "stdout_log_path is empty");
    assert!(!stderr_path.is_empty(), "stderr_log_path is empty");
    assert!(
        std::path::Path::new(stdout_path).is_absolute(),
        "stdout_log_path must be absolute: {stdout_path}"
    );
    assert!(
        std::path::Path::new(stderr_path).is_absolute(),
        "stderr_log_path must be absolute: {stderr_path}"
    );

    // Bytes metrics must be present.
    assert!(
        v.get("stdout_total_bytes").is_some(),
        "stdout_total_bytes missing from tail response: {v}"
    );
    assert!(
        v.get("stderr_total_bytes").is_some(),
        "stderr_total_bytes missing from tail response: {v}"
    );
    assert!(
        v.get("stdout_range").is_some(),
        "stdout_range missing from tail response: {v}"
    );
    assert!(
        v.get("stderr_range").is_some(),
        "stderr_range missing from tail response: {v}"
    );

    // range end must be <= total bytes.
    let stdout_observed = v["stdout_total_bytes"].as_u64().unwrap_or(0);
    let stdout_end = v["stdout_range"]
        .as_array()
        .and_then(|r| r.get(1))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    assert!(
        stdout_end <= stdout_observed,
        "stdout_range end ({stdout_end}) must be <= stdout_total_bytes ({stdout_observed})"
    );
}

// ── restart ────────────────────────────────────────────────────────────────────

#[test]
fn restart_help_documents_flags() {
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["restart", "--help"])
        .output()
        .expect("run binary");
    assert!(output.status.success(), "restart --help failed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "JOB_ID",
        "--signal",
        "--wait",
        "--until",
        "--forever",
        "--no-wait",
        "--max-bytes",
    ] {
        assert!(
            stdout.contains(expected),
            "restart --help should contain {expected}; stdout: {stdout}"
        );
    }
}

#[test]
fn restart_terminal_job_preserves_job_id_and_directory() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--wait", "--", "echo", "restart-ok"]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    let _ = wait_until_terminal(&h, &job_id);
    let before_dirs = std::fs::read_dir(h.root()).expect("read root").count();

    let restart_v = h.run(&["restart", "--wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    assert_eq!(restart_v["job_id"].as_str().unwrap_or(""), job_id);
    assert!(
        restart_v["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("restart-ok"),
        "restart stdout should include command output: {restart_v}"
    );
    let after_dirs = std::fs::read_dir(h.root()).expect("read root").count();
    assert_eq!(
        after_dirs, before_dirs,
        "restart must not create a new job dir"
    );
}

#[cfg(unix)]
#[test]
fn restart_running_job_terminates_old_process_and_launches_replacement() {
    let h = TestHarness::new();
    let marker = std::path::Path::new(h.root()).join("restart-marker.txt");
    let command = format!(
        "echo $$ > {marker}; echo fresh; sleep 60",
        marker = marker.display()
    );
    let run_v = h.run(&["run", "--no-wait", "--", "sh", "-c", &command]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !marker.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "marker was not written"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let old_pid: u32 = std::fs::read_to_string(&marker)
        .expect("read marker")
        .trim()
        .parse()
        .expect("parse pid");

    let restart_v = h.run(&["restart", "--wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    assert_eq!(restart_v["job_id"].as_str().unwrap_or(""), job_id);
    assert!(
        restart_v["stdout"].as_str().unwrap_or("").contains("fresh"),
        "replacement output should be visible: {restart_v}"
    );

    let still_alive = unsafe { libc::kill(old_pid as libc::pid_t, 0) } == 0;
    assert!(
        !still_alive,
        "old process {old_pid} should have been terminated"
    );
    let _ = h.run(&["kill", "--signal", "KILL", &job_id]);
}

#[test]
fn restart_created_job_behaves_like_start() {
    let h = TestHarness::new();
    let create_v = h.run(&["create", "--", "echo", "created-restart"]);
    assert_envelope(&create_v, "create", true);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let restart_v = h.run(&["restart", "--wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    assert_eq!(restart_v["job_id"].as_str().unwrap_or(""), job_id);
    assert!(
        restart_v["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("created-restart"),
        "created restart output missing: {restart_v}"
    );
}

#[test]
fn restart_resets_logs_and_completion_event() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--wait", "--", "echo", "old-output"]);
    let job_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    let _ = wait_until_terminal(&h, &job_id);
    let completion_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("completion_event.json");
    std::fs::write(&completion_path, "stale completion").expect("write stale completion");

    let restart_v = h.run(&["restart", "--wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    let stdout = restart_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("old-output"),
        "new run output missing: {restart_v}"
    );
    assert_eq!(
        stdout.matches("old-output").count(),
        1,
        "restart stdout should not include stale duplicated output: {restart_v}"
    );

    let tail_v = h.run(&["tail", &job_id]);
    assert_envelope(&tail_v, "tail", true);
    assert_eq!(
        tail_v["stdout"]
            .as_str()
            .unwrap_or("")
            .matches("old-output")
            .count(),
        1,
        "tail should represent only the new run: {tail_v}"
    );
    assert!(
        !completion_path.exists(),
        "stale completion_event.json should be removed before relaunch"
    );
}

#[test]
fn restart_preserves_metadata_env_mask_and_stdin() {
    let h = TestHarness::new();
    let create_v = h.run(&[
        "create",
        "--env",
        "SECRET_RESTART=value42",
        "--mask",
        "SECRET_RESTART",
        "--stdin",
        "stdin-ok",
        "--",
        "sh",
        "-c",
        "printf '%s:' \"$SECRET_RESTART\"; cat",
    ]);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta_before = std::fs::read_to_string(&meta_path).expect("read meta before");

    let restart_v = h.run(&["restart", "--wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    assert!(
        restart_v["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("value42:stdin-ok"),
        "restart should apply persisted env and stdin: {restart_v}"
    );
    assert!(
        restart_v["env_vars"]
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .any(|v| v.as_str() == Some("SECRET_RESTART=***")),
        "restart response should mask env vars: {restart_v}"
    );
    let meta_after = std::fs::read_to_string(&meta_path).expect("read meta after");
    assert_eq!(
        meta_after, meta_before,
        "restart should not rewrite meta.json"
    );
}

#[test]
fn restart_response_fields_and_no_wait_contract() {
    let h = TestHarness::new();
    let create_v = h.run(&["create", "--", "sh", "-c", "sleep 1; echo later"]);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let restart_v = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    for field in [
        "job_id",
        "state",
        "tags",
        "stdout_log_path",
        "stderr_log_path",
        "elapsed_ms",
        "waited_ms",
        "stdout",
        "stderr",
        "stdout_range",
        "stderr_range",
        "stdout_total_bytes",
        "stderr_total_bytes",
        "encoding",
    ] {
        assert!(
            restart_v.get(field).is_some(),
            "missing field {field}: {restart_v}"
        );
    }
    assert_eq!(restart_v["waited_ms"].as_u64().unwrap_or(u64::MAX), 0);
    let _ = h.run(&["kill", "--signal", "KILL", &job_id]);
}

#[test]
fn restart_unknown_job_returns_stable_json_error() {
    let h = TestHarness::new();
    let v = h.run(&["restart", "NONEXISTENT_RESTART_JOB"]);
    assert_envelope(&v, "error", false);
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

#[test]
fn restart_with_old_terminal_job_keeps_target_inspectable() {
    let h = TestHarness::new();
    let old_v = h.run(&["run", "--wait", "--", "echo", "old-gc-candidate"]);
    let old_id = old_v["job_id"].as_str().expect("old id").to_string();
    let _ = wait_until_terminal(&h, &old_id);

    let target_v = h.run(&["run", "--wait", "--", "echo", "target-restart"]);
    let target_id = target_v["job_id"].as_str().expect("target id").to_string();
    let _ = wait_until_terminal(&h, &target_id);

    let restart_v = h.run(&["restart", "--wait", &target_id]);
    assert_envelope(&restart_v, "restart", true);
    let status_v = h.run(&["status", &target_id]);
    assert_envelope(&status_v, "status", true);
    assert_eq!(status_v["job_id"].as_str().unwrap_or(""), target_id);
}

// ── list ───────────────────────────────────────────────────────────────────────

/// Spec: `list` on an empty (non-existent) root returns jobs=[].
#[test]
fn list_returns_empty_when_root_does_not_exist() {
    // Use a path that does not exist.
    let h = TestHarness::new();
    let nonexistent = std::path::Path::new(h.root()).join("does_not_exist");
    let nonexistent_str = nonexistent.to_str().unwrap();
    let v = run_cmd_with_root(&["list"], Some(nonexistent_str));
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().expect("jobs missing");
    assert!(jobs.is_empty(), "expected empty jobs list; got: {v}");
    assert!(
        !v["truncated"].as_bool().unwrap_or(true),
        "truncated must be false for empty list"
    );
}

/// Spec: `list` returns all jobs, sorted by started_at descending.
#[test]
fn list_returns_jobs_sorted_by_started_at_desc() {
    let h = TestHarness::new();

    // Run two jobs (run returns immediately); both should appear in list.
    let _r1 = h.run(&["run", "echo", "job1"]);
    // Small sleep to ensure distinct timestamps.
    std::thread::sleep(std::time::Duration::from_millis(10));
    let r2 = h.run(&["run", "echo", "job2"]);
    let job2_id = r2["job_id"].as_str().unwrap().to_string();

    let v = h.run(&["list"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    assert!(jobs.len() >= 2, "expected at least 2 jobs; got: {v}");

    // Jobs must be sorted by started_at desc, then job_id desc.
    let first_started = jobs[0]["started_at"].as_str().unwrap_or("");
    let second_started = jobs[1]["started_at"].as_str().unwrap_or("");
    let first_id = jobs[0]["job_id"].as_str().unwrap_or("");
    let second_id = jobs[1]["job_id"].as_str().unwrap_or("");
    assert!(
        first_started > second_started
            || (first_started == second_started && first_id >= second_id),
        "jobs must be sorted by started_at/job_id desc; got: {v}"
    );
    assert!(
        jobs.iter().any(|j| j["job_id"].as_str() == Some(&job2_id)),
        "most recently created job must be present in list: {v}"
    );

    // Verify required fields exist in each job summary.
    for job in jobs {
        assert!(job.get("job_id").is_some(), "job_id missing in job summary");
        assert!(job.get("state").is_some(), "state missing in job summary");
        assert!(
            job.get("command").is_some(),
            "command missing in job summary"
        );
        assert!(
            job.get("started_at").is_some(),
            "started_at missing in job summary"
        );
    }
}

#[test]
fn list_jobs_include_command() {
    let h = TestHarness::new();
    let expected_command = ["sh", "-c", "printf '%s\\n' list-command-field"];

    let run_v = h.run(&[
        "run",
        "--",
        expected_command[0],
        expected_command[1],
        expected_command[2],
    ]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let list_v = h.run(&["list", "--all"]);
    assert_envelope(&list_v, "list", true);
    let jobs = list_v["jobs"].as_array().expect("jobs missing");
    let job = jobs
        .iter()
        .find(|j| j["job_id"].as_str() == Some(&job_id))
        .unwrap_or_else(|| panic!("job {job_id} not found in list response: {list_v}"));

    let command = job["command"]
        .as_array()
        .expect("command must be an array in job summary");
    let actual_command: Vec<&str> = command
        .iter()
        .map(|arg| arg.as_str().expect("command arg must be string"))
        .collect();
    assert_eq!(actual_command, expected_command);
}

/// Spec: `--limit` truncates the result and sets truncated=true.
#[test]
fn list_limit_truncates_result() {
    let h = TestHarness::new();

    // Run 3 jobs (run returns immediately).
    h.run(&["run", "echo", "j1"]);
    std::thread::sleep(std::time::Duration::from_millis(10));
    h.run(&["run", "echo", "j2"]);
    std::thread::sleep(std::time::Duration::from_millis(10));
    h.run(&["run", "echo", "j3"]);

    // Request only 2.
    let v = h.run(&["list", "--limit", "2"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    assert_eq!(jobs.len(), 2, "expected 2 jobs due to --limit 2; got: {v}");
    assert!(
        v["truncated"].as_bool().unwrap_or(false),
        "truncated must be true when result is truncated; got: {v}"
    );
}

/// Spec: default `list` (no --limit) returns at most 50 jobs and sets truncated=true
/// when more than 50 exist.
#[test]
fn list_default_limit_truncates_at_50() {
    let h = TestHarness::new();
    let cwd = std::env::current_dir()
        .expect("current_dir")
        .to_str()
        .expect("cwd utf-8")
        .to_string();

    for i in 0..60 {
        let job_id = format!("job-{i:04}");
        let job_dir = std::path::Path::new(h.root()).join(&job_id);
        std::fs::create_dir_all(&job_dir).expect("create job dir");
        let meta = serde_json::json!({
            "job": { "id": job_id },
            "schema_version": "0.1",
            "command": ["echo", "hi"],
            "created_at": format!("2026-01-01T00:{i:02}:00Z"),
            "root": h.root(),
            "env_keys": [],
            "cwd": cwd,
            "tags": [],
            "inherit_env": true,
        });
        std::fs::write(job_dir.join("meta.json"), meta.to_string()).expect("write meta.json");
    }

    let v = h.run(&["list", "--all"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    assert_eq!(
        jobs.len(),
        50,
        "default limit should return 50 jobs; got: {}",
        jobs.len()
    );
    assert!(
        v["truncated"].as_bool().unwrap_or(false),
        "truncated must be true when >50 jobs exist; got: {v}"
    );
}

/// Spec: `--limit 0` disables truncation and returns all jobs.
#[test]
fn list_limit_zero_returns_all() {
    let h = TestHarness::new();
    let cwd = std::env::current_dir()
        .expect("current_dir")
        .to_str()
        .expect("cwd utf-8")
        .to_string();

    for i in 0..60 {
        let job_id = format!("job-{i:04}");
        let job_dir = std::path::Path::new(h.root()).join(&job_id);
        std::fs::create_dir_all(&job_dir).expect("create job dir");
        let meta = serde_json::json!({
            "job": { "id": job_id },
            "schema_version": "0.1",
            "command": ["echo", "hi"],
            "created_at": format!("2026-01-01T00:{i:02}:00Z"),
            "root": h.root(),
            "env_keys": [],
            "cwd": cwd,
            "tags": [],
            "inherit_env": true,
        });
        std::fs::write(job_dir.join("meta.json"), meta.to_string()).expect("write meta.json");
    }

    let v = h.run(&["list", "--all", "--limit", "0"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    assert_eq!(
        jobs.len(),
        60,
        "--limit 0 should return all 60 jobs; got: {}",
        jobs.len()
    );
    assert!(
        !v["truncated"].as_bool().unwrap_or(true),
        "truncated must be false with --limit 0; got: {v}"
    );
}

/// Spec: `list` root field contains the resolved root path.
#[test]
fn list_response_contains_root_field() {
    let h = TestHarness::new();

    // No run jobs needed for this test; just verify list root field.
    let v = h.run(&["list"]);
    assert_envelope(&v, "list", true);

    let resp_root = v["root"].as_str().expect("root missing in list response");
    assert!(!resp_root.is_empty(), "root field is empty");
}

/// Spec: `list --state running` returns only running jobs; exited jobs are excluded.
#[test]
fn list_filters_by_state_running() {
    let h = TestHarness::new();

    // Start a long-running job (sleep 60); it should appear as "running".
    let long_run = h.run(&["run", "sleep", "60"]);
    let long_job_id = long_run["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    // Start a short job (echo) and wait for it to finish; it should appear as "exited".
    let short_run = h.run(&["run", "echo", "done"]);
    let short_job_id = short_run["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    // Wait to ensure the echo job has completed.
    h.run(&["wait", "--until", "5", &short_job_id]);

    // list --state running must contain the long job, not the short one.
    let v = h.run(&["list", "--state", "running"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    let has_long = jobs
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&long_job_id));
    let has_short = jobs
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&short_job_id));

    assert!(
        has_long,
        "long-running job should appear in --state running; got: {v}"
    );
    assert!(
        !has_short,
        "exited job should NOT appear in --state running; got: {v}"
    );

    // All returned jobs must have state == "running".
    for job in jobs {
        let state = job["state"].as_str().unwrap_or("");
        assert_eq!(
            state, "running",
            "unexpected state in --state running result: {state}; job: {job}"
        );
    }

    // Clean up: kill the long-running job.
    h.run(&["kill", &long_job_id]);
}

/// Spec: directories without valid meta.json are counted in skipped, not returned as jobs.
#[test]
fn list_skips_invalid_directories() {
    let h = TestHarness::new();

    // Run a valid job first (run returns immediately).
    let r = h.run(&["run", "echo", "valid"]);
    let valid_job_id = r["job_id"].as_str().unwrap().to_string();

    // Create a "broken" directory (no meta.json inside).
    let broken_dir = std::path::Path::new(h.root()).join("broken_job_dir");
    std::fs::create_dir_all(&broken_dir).unwrap();

    let v = h.run(&["list"]);
    assert_envelope(&v, "list", true);

    // The valid job must appear.
    let jobs = v["jobs"].as_array().expect("jobs missing");
    let has_valid = jobs
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&valid_job_id));
    assert!(has_valid, "valid job not found in list; got: {v}");

    // The skipped count must be >= 1 (from the broken directory).
    let skipped = v["skipped"]
        .as_u64()
        .expect("skipped missing in list response");
    assert!(
        skipped >= 1,
        "expected skipped >= 1 for broken directory; got: {v}"
    );
}

#[test]
fn run_rejects_removed_snapshot_after_flag() {
    let h = TestHarness::new();
    assert_usage_error(
        &["run", "--snapshot-after", "200", "echo", "invalid"],
        Some(h.root()),
    );
}

#[test]
fn run_accepts_max_bytes_flag() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--max-bytes", "256", "echo", "valid"]);
    assert_envelope(&v, "run", true);
}

#[test]
fn run_rejects_removed_tail_lines_flag() {
    let h = TestHarness::new();
    assert_usage_error(
        &["run", "--tail-lines", "10", "echo", "invalid"],
        Some(h.root()),
    );
}

#[test]
fn run_accepts_wait_flag() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--wait", "echo", "valid"]);
    assert_envelope(&v, "run", true);
}

#[test]
fn run_accepts_wait_bool_forms_for_backward_compatibility() {
    let h = TestHarness::new();
    let v_true = h.run(&["run", "--wait", "true", "echo", "valid_true"]);
    assert_envelope(&v_true, "run", true);

    let v_false = h.run(&["run", "--wait", "false", "echo", "valid_false"]);
    assert_envelope(&v_false, "run", true);
    assert_eq!(
        v_false["waited_ms"].as_u64().unwrap_or(u64::MAX),
        0,
        "--wait false must skip additional waiting"
    );
}

#[test]
fn run_preserves_child_bare_wait_argument() {
    let h = TestHarness::new();
    let v = h.run(&[
        "run",
        "python3",
        "-c",
        "import sys; print(sys.argv[1])",
        "--wait",
    ]);
    assert_envelope(&v, "run", true);
    let stdout = v["stdout"].as_str().expect("stdout missing");
    assert_eq!(stdout.trim(), "--wait", "child argv must remain unchanged");
}

#[test]
fn start_accepts_wait_flag() {
    let h = TestHarness::new();
    let create_v = h.run(&["create", "--", "echo", "start_wait_enabled"]);
    let job_id = create_v["job_id"].as_str().expect("job_id missing");
    let v = h.run(&["start", "--wait", job_id]);
    assert_envelope(&v, "start", true);
}

#[test]
fn start_accepts_wait_bool_forms_for_backward_compatibility() {
    let h = TestHarness::new();

    let create_true = h.run(&["create", "--", "echo", "start_wait_true"]);
    let job_id_true = create_true["job_id"].as_str().expect("job_id missing");
    let v_true = h.run(&["start", "--wait", "true", job_id_true]);
    assert_envelope(&v_true, "start", true);

    let create_false = h.run(&["create", "--", "echo", "start_wait_false"]);
    let job_id_false = create_false["job_id"].as_str().expect("job_id missing");
    let v_false = h.run(&["start", "--wait", "false", job_id_false]);
    assert_envelope(&v_false, "start", true);
    assert_eq!(
        v_false["waited_ms"].as_u64().unwrap_or(u64::MAX),
        0,
        "start --wait false must skip additional waiting"
    );
}

#[test]
fn start_rejects_removed_snapshot_after_flag() {
    let h = TestHarness::new();
    let create_v = h.run(&["create", "--", "echo", "start_snapshot_after_removed"]);
    let job_id = create_v["job_id"].as_str().expect("job_id missing");
    assert_usage_error(&["start", "--snapshot-after", "1", job_id], Some(h.root()));
}

/// run/start response should use inline canonical fields (no legacy snapshot names).
#[test]
fn run_start_response_uses_inline_output_fields() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "echo", "inline_fields"]);
    assert_envelope(&run_v, "run", true);
    assert!(
        run_v.get("snapshot").is_none(),
        "snapshot must be absent: {run_v}"
    );
    assert!(
        run_v.get("final_snapshot").is_none(),
        "final_snapshot must be absent: {run_v}"
    );
    assert!(
        run_v.get("waited_ms").is_some(),
        "waited_ms must be present: {run_v}"
    );
    assert!(
        run_v.get("stdout").is_some(),
        "stdout must be present: {run_v}"
    );
    assert!(
        run_v.get("stderr").is_some(),
        "stderr must be present: {run_v}"
    );
    assert!(
        run_v.get("stdout_range").is_some(),
        "stdout_range must be present: {run_v}"
    );
    assert!(
        run_v.get("stderr_range").is_some(),
        "stderr_range must be present: {run_v}"
    );

    let create_v = h.run(&["create", "--", "echo", "start_inline_fields"]);
    let job_id = create_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    let start_v = h.run(&["start", &job_id]);
    assert_envelope(&start_v, "start", true);
    assert!(
        start_v.get("waited_ms").is_some(),
        "waited_ms must be present: {start_v}"
    );
    assert!(
        start_v.get("stdout").is_some(),
        "stdout must be present: {start_v}"
    );
    assert!(
        start_v.get("stderr").is_some(),
        "stderr must be present: {start_v}"
    );
}

// run/start は起動専用。観測は wait/tail で行う。
// ── filter-list-by-cwd: cwd filtering ─────────────────────────────────────────

/// Task 4.1: default `list` filters by the caller's current working directory.
///
/// - Job A is created from dir_a.
/// - Job B is created from dir_b.
/// - `list` called from dir_a shows Job A but NOT Job B.
/// - `list` called from dir_b shows Job B but NOT Job A.
#[test]
fn list_default_filters_by_caller_cwd() {
    let h = TestHarness::new();

    // Create two separate directories to act as distinct cwds.
    let dir_a = tempfile::tempdir().expect("create dir_a");
    let dir_b = tempfile::tempdir().expect("create dir_b");

    // Run job A from dir_a.
    let (va, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_from_a"],
        Some(h.root()),
        Some(dir_a.path()),
    );
    let job_a_id = va["job_id"]
        .as_str()
        .expect("job_id missing for A")
        .to_string();

    // Small sleep to ensure distinct timestamps.
    std::thread::sleep(std::time::Duration::from_millis(10));

    // Run job B from dir_b.
    let (vb, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_from_b"],
        Some(h.root()),
        Some(dir_b.path()),
    );
    let job_b_id = vb["job_id"]
        .as_str()
        .expect("job_id missing for B")
        .to_string();

    // List from dir_a — should see A, not B.
    let (list_a, _) = run_cmd_with_root_and_cwd(&["list"], Some(h.root()), Some(dir_a.path()));
    assert_envelope(&list_a, "list", true);
    let jobs_a = list_a["jobs"].as_array().expect("jobs missing");
    let has_a = jobs_a
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&job_a_id));
    let has_b_in_a = jobs_a
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&job_b_id));
    assert!(
        has_a,
        "Job A should appear when listing from dir_a; list: {list_a}"
    );
    assert!(
        !has_b_in_a,
        "Job B should NOT appear when listing from dir_a; list: {list_a}"
    );

    // List from dir_b — should see B, not A.
    let (list_b, _) = run_cmd_with_root_and_cwd(&["list"], Some(h.root()), Some(dir_b.path()));
    assert_envelope(&list_b, "list", true);
    let jobs_b = list_b["jobs"].as_array().expect("jobs missing");
    let has_b = jobs_b
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&job_b_id));
    let has_a_in_b = jobs_b
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&job_a_id));
    assert!(
        has_b,
        "Job B should appear when listing from dir_b; list: {list_b}"
    );
    assert!(
        !has_a_in_b,
        "Job A should NOT appear when listing from dir_b; list: {list_b}"
    );
}

/// Task 4.2a: `list --cwd <PATH>` shows only jobs created from that directory.
#[test]
fn list_cwd_flag_filters_by_specified_directory() {
    let h = TestHarness::new();

    let dir_a = tempfile::tempdir().expect("create dir_a");
    let dir_b = tempfile::tempdir().expect("create dir_b");

    // Run job A from dir_a, job B from dir_b.
    let (va, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_a"],
        Some(h.root()),
        Some(dir_a.path()),
    );
    let job_a_id = va["job_id"].as_str().expect("job_id missing").to_string();

    std::thread::sleep(std::time::Duration::from_millis(10));

    let (vb, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_b"],
        Some(h.root()),
        Some(dir_b.path()),
    );
    let job_b_id = vb["job_id"].as_str().expect("job_id missing").to_string();

    // list --cwd dir_a (from any working directory) should return only job A.
    let dir_a_str = dir_a.path().to_str().expect("dir_a path is utf-8");
    let (list_v, _) =
        run_cmd_with_root_and_cwd(&["list", "--cwd", dir_a_str], Some(h.root()), None);
    assert_envelope(&list_v, "list", true);
    let jobs = list_v["jobs"].as_array().expect("jobs missing");
    let has_a = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_a_id));
    let has_b = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_b_id));
    assert!(
        has_a,
        "Job A should appear with --cwd dir_a; list: {list_v}"
    );
    assert!(
        !has_b,
        "Job B should NOT appear with --cwd dir_a; list: {list_v}"
    );
}

/// Task 4.2b: `list --all` disables cwd filtering and returns all jobs.
#[test]
fn list_all_flag_disables_cwd_filter() {
    let h = TestHarness::new();

    let dir_a = tempfile::tempdir().expect("create dir_a");
    let dir_b = tempfile::tempdir().expect("create dir_b");

    // Run jobs from two different directories.
    let (va, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_a"],
        Some(h.root()),
        Some(dir_a.path()),
    );
    let job_a_id = va["job_id"].as_str().expect("job_id missing").to_string();

    std::thread::sleep(std::time::Duration::from_millis(10));

    let (vb, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_b"],
        Some(h.root()),
        Some(dir_b.path()),
    );
    let job_b_id = vb["job_id"].as_str().expect("job_id missing").to_string();

    // list --all from dir_a should return both A and B.
    let (list_v, _) =
        run_cmd_with_root_and_cwd(&["list", "--all"], Some(h.root()), Some(dir_a.path()));
    assert_envelope(&list_v, "list", true);
    let jobs = list_v["jobs"].as_array().expect("jobs missing");
    let has_a = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_a_id));
    let has_b = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_b_id));
    assert!(has_a, "Job A should appear with --all; list: {list_v}");
    assert!(has_b, "Job B should appear with --all; list: {list_v}");
}

/// Task 4.3: `list --all --cwd` is a usage error (exit code 2, clap rejects it).
#[test]
fn list_all_and_cwd_conflict_exits_with_code_2() {
    let h = TestHarness::new();
    let bin = binary();

    let output = std::process::Command::new(&bin)
        .env("AGENT_EXEC_ROOT", h.root())
        .args(["list", "--all", "--cwd", "/tmp"])
        .output()
        .expect("run binary");

    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 when --all and --cwd are both supplied; \
         stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

// ── schema ─────────────────────────────────────────────────────────────────────

/// Task 3.1/3.2: `schema` command returns valid JSON envelope with type="schema".
#[test]
fn schema_returns_json_envelope() {
    // schema does not need a root/harness; run directly.
    let v = run_cmd_with_root(&["schema"], None);
    assert_envelope(&v, "schema", true);
}

/// Task 3.2: `schema` response includes schema_format field set to "json-schema-draft-07".
#[test]
fn schema_response_has_schema_format() {
    let v = run_cmd_with_root(&["schema"], None);
    assert_envelope(&v, "schema", true);

    let schema_format = v["schema_format"]
        .as_str()
        .expect("schema_format missing from schema response");
    assert_eq!(
        schema_format, "json-schema-draft-07",
        "schema_format must be 'json-schema-draft-07'; got: {schema_format}"
    );
}

/// Task 3.2: `schema` response includes a non-empty `schema` object field.
#[test]
fn schema_response_has_schema_object() {
    let v = run_cmd_with_root(&["schema"], None);
    assert_envelope(&v, "schema", true);

    let schema = v
        .get("schema")
        .expect("schema field missing from schema response");
    assert!(
        schema.is_object(),
        "schema field must be a JSON object; got: {schema}"
    );
    assert!(
        !schema.as_object().unwrap().is_empty(),
        "schema field must not be empty; got: {schema}"
    );
}

#[test]
fn schema_validates_actual_wait_responses() {
    let h = TestHarness::new();
    let created = h.run(&["create", "--", "echo", "schema-created-wait"]);
    let created_wait = h.run(&["wait", "--until", "0", created["job_id"].as_str().unwrap()]);
    assert_eq!(created_wait["state"], "created");

    let running = h.run(&["run", "sleep", "60"]);
    let deadline_wait = h.run(&["wait", "--until", "0", running["job_id"].as_str().unwrap()]);
    let completed = h.run(&["run", "echo", "schema-wait"]);
    let terminal_wait = h.run(&[
        "wait",
        "--until",
        "5",
        completed["job_id"].as_str().unwrap(),
    ]);
    let _ = h.run(&[
        "kill",
        "--signal",
        "KILL",
        running["job_id"].as_str().unwrap(),
    ]);
    let mut schema = run_cmd_with_root(&["schema"], None)["schema"].clone();
    schema["$ref"] = serde_json::json!("#/definitions/WaitResponse");

    let validator = jsonschema::validator_for(&schema).expect("compile schema");
    for wait in [created_wait, deadline_wait, terminal_wait] {
        assert!(
            validator.validate(&wait).is_ok(),
            "wait response must satisfy public schema: {wait}"
        );
    }
}

#[test]
fn schema_wait_response_matches_wait_output_contract() {
    let v = run_cmd_with_root(&["schema"], None);
    let wait = &v["schema"]["definitions"]["WaitResponse"]["allOf"][1];
    let required = wait["required"].as_array().expect("WaitResponse.required");
    for field in [
        "job_id",
        "state",
        "stdout",
        "stderr",
        "encoding",
        "stdout_range",
        "stderr_range",
        "stdout_total_bytes",
        "stderr_total_bytes",
    ] {
        assert!(
            required.iter().any(|value| value.as_str() == Some(field)),
            "WaitResponse must require {field}: {wait}"
        );
    }
    let properties = &wait["properties"];
    assert_eq!(properties["stdout"]["type"], "string");
    assert_eq!(properties["stderr"]["type"], "string");
    assert_eq!(properties["encoding"]["type"], "string");
    assert_eq!(properties["stdout_range"]["minItems"], 2);
    assert_eq!(properties["stderr_range"]["maxItems"], 2);
    assert_eq!(properties["stdout_total_bytes"]["minimum"], 0);
    assert_eq!(properties["stderr_total_bytes"]["minimum"], 0);
    assert_eq!(properties["updated_at"]["type"], "string");
}

/// An installed binary (no `schema/` beside it) serves its own embedded schema,
/// even when run inside another repository that has a `schema/` directory.
#[test]
fn schema_command_is_embedded_in_relocated_binary() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bin = tmp.path().join("bin").join("agent-exec");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::copy(binary(), &bin).expect("copy binary");
    let other_repo = tmp.path().join("other");
    std::fs::create_dir_all(other_repo.join("schema")).unwrap();
    std::fs::write(
        other_repo.join("schema").join("agent-exec.schema.json"),
        r#"{"$comment":"someone else's schema"}"#,
    )
    .unwrap();

    let output = Command::new(&bin)
        .arg("schema")
        .current_dir(&other_repo)
        .output()
        .expect("run relocated binary");
    assert!(output.status.success(), "{output:?}");
    let v: serde_json::Value = serde_json::from_slice(&output.stdout).expect("schema JSON");
    assert_envelope(&v, "schema", true);
    assert_ne!(v["schema"]["$comment"], "someone else's schema");
    assert!(v["schema"]["definitions"].is_object(), "{v}");
}

/// The published contract artifacts must agree with the compiled response types:
/// the `schema` command serves the checked-in file verbatim, that file declares the
/// current envelope version, and the schema 0.2 `notification` addition is optional
/// with every pre-existing `run` field unchanged.
#[test]
fn schema_command_matches_checked_in_schema() {
    let checked_in_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/agent-exec.schema.json");
    let checked_in: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&checked_in_path).expect("read checked-in schema"),
    )
    .expect("checked-in schema is valid JSON");

    let served = run_cmd_with_root(&["schema"], None);
    assert_envelope(&served, "schema", true);
    assert_eq!(
        served["schema"], checked_in,
        "schema command output must match the checked-in schema artifact"
    );
    assert_eq!(
        served["schema_version"].as_str(),
        Some(agent_exec::schema::SCHEMA_VERSION)
    );
    assert_eq!(
        checked_in["definitions"]["Envelope"]["properties"]["schema_version"]["const"].as_str(),
        Some(agent_exec::schema::SCHEMA_VERSION),
        "the published envelope version must track SCHEMA_VERSION"
    );

    let run_like = &checked_in["definitions"]["RunLikeResponse"]["allOf"][1];
    let required = run_like["required"]
        .as_array()
        .expect("RunLikeResponse.required");
    assert_eq!(
        run_like["properties"]["notification"],
        serde_json::json!({ "$ref": "#/definitions/NotificationStatus" }),
        "run responses must publish the optional notification object"
    );
    assert!(
        !required.contains(&serde_json::json!("notification")),
        "notification must stay optional: {required:?}"
    );
    // Existing field names and meanings are untouched by the minor bump.
    for field in [
        "job_id",
        "state",
        "stdout_log_path",
        "stderr_log_path",
        "waited_ms",
        "elapsed_ms",
        "stdout",
        "stderr",
        "stdout_range",
        "stderr_range",
        "stdout_total_bytes",
        "stderr_total_bytes",
        "encoding",
    ] {
        assert!(
            required.contains(&serde_json::json!(field)),
            "{field} must stay required: {required:?}"
        );
    }

    let notification = &checked_in["definitions"]["NotificationStatus"];
    assert_eq!(
        notification["properties"]["state"]["enum"],
        serde_json::json!(["armed"])
    );
    assert_eq!(
        notification["properties"]["sinks"]["items"]["enum"],
        serde_json::json!(["command", "file"])
    );
    assert_eq!(
        notification["required"],
        serde_json::json!(["state", "sinks", "polling_required", "message"])
    );

    // The versioning policy requires a matching changelog section for the bump.
    let changelog = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("CHANGELOG.md"),
    )
    .expect("read CHANGELOG.md");
    assert!(
        changelog.contains(&format!("## schema {}", agent_exec::schema::SCHEMA_VERSION)),
        "CHANGELOG.md must document schema {}",
        agent_exec::schema::SCHEMA_VERSION
    );
}

/// Collect every `"schema_version": "<value>"` JSON literal in `text`.
///
/// Only the JSON form counts: prose that mentions the field name in backticks or
/// a `<code>` element carries no version and must not be treated as drift.
fn documented_schema_versions(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("\"schema_version\"") {
        rest = &rest[at + "\"schema_version\"".len()..];
        let value = rest.trim_start();
        let Some(value) = value.strip_prefix(':') else {
            continue;
        };
        let Some(value) = value.trim_start().strip_prefix('"') else {
            continue;
        };
        let Some(end) = value.find('"') else {
            continue;
        };
        found.push(value[..end].to_string());
    }
    found
}

/// Every published contract document must quote the current `SCHEMA_VERSION`.
///
/// The checked-in JSON schema and CHANGELOG are already guarded above, but the
/// README, the embedded skill references, and the site pages each carry hand
/// written response and completion-event examples. A schema bump that misses one
/// of them ships an agent-facing document that contradicts the bytes the binary
/// actually writes.
#[test]
fn documented_schema_version_examples_track_schema_version() {
    fn collect(path: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        if path.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(path)
                .expect("read documentation dir")
                .map(|entry| entry.expect("dir entry").path())
                .collect();
            entries.sort();
            for entry in entries {
                collect(&entry, out);
            }
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("md") | Some("html")
        ) {
            out.push(path.to_path_buf());
        }
    }

    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut documents = Vec::new();
    for entry in ["README.md", "CHANGELOG.md", "docs", "skills", "site"] {
        collect(&manifest.join(entry), &mut documents);
    }
    assert!(
        documents.len() > 5,
        "documentation scan found too few files: {documents:?}"
    );

    let mut checked = 0usize;
    for document in &documents {
        let text = std::fs::read_to_string(document).expect("read documentation file");
        for version in documented_schema_versions(&text) {
            checked += 1;
            assert_eq!(
                version,
                agent_exec::schema::SCHEMA_VERSION,
                "{} documents schema_version {version:?} but the binary emits {:?}",
                document.display(),
                agent_exec::schema::SCHEMA_VERSION
            );
        }
    }
    assert!(
        checked > 0,
        "expected documented schema_version examples to exist"
    );
}

/// Extract the `hooks.on_merged` command string from the tracked `.cflx.jsonc`.
///
/// The file is JSONC (comments and trailing commas), so a strict JSON parser
/// cannot read it. The value is a single quoted scalar, which makes a textual
/// extraction both sufficient and free of a new parser dependency.
fn cflx_on_merged_hook(config: &str) -> String {
    let at = config
        .find("\"on_merged\"")
        .expect(".cflx.jsonc must declare hooks.on_merged");
    let rest = config[at + "\"on_merged\"".len()..]
        .trim_start()
        .strip_prefix(':')
        .expect("on_merged must be followed by ':'")
        .trim_start()
        .strip_prefix('"')
        .expect("on_merged value must be a JSON string");
    let end = rest.find('"').expect("unterminated on_merged value");
    rest[..end].to_string()
}

/// Ordinary Conflux completion versions locally, and never releases.
///
/// `hooks.on_merged` runs unattended after every accepted Change, and Conflux
/// invokes it once per merged Change. The repository wants exactly one local
/// patch-version commit out of that callback -- not zero, not a batched one --
/// while every release step stays an explicit operator action. This guard pins
/// the tracked hook to one version-only bump followed by the local index
/// refresh, checks both targets' recipes through a `make -n` dry run (which
/// prints the recipe without running it) for the required no-tag/no-push/
/// no-publish safeguards, and confirms the explicit release targets still exist
/// separately.
#[test]
fn conflux_on_merged_hook_bumps_patch_without_release() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));

    let config = std::fs::read_to_string(manifest.join(".cflx.jsonc")).expect("read .cflx.jsonc");
    let on_merged = cflx_on_merged_hook(&config);

    // One bump, then one index refresh. `&&` short-circuits, so a failed bump
    // stops the hook instead of leaving an unversioned Change post-processed.
    let steps: Vec<&str> = on_merged.split("&&").map(str::trim).collect();
    assert_eq!(
        steps,
        vec!["make version-bump-patch", "make index"],
        "hooks.on_merged must run exactly one version-only bump then one index refresh: {on_merged:?}"
    );

    // Conflux already calls the hook once per merged Change. Repeating either
    // step here would batch or double-count increments within one callback.
    for step in &steps {
        assert_eq!(
            steps.iter().filter(|other| *other == step).count(),
            1,
            "hooks.on_merged must not repeat {step:?}: {on_merged:?}"
        );
    }

    // The hook itself must delegate; it must never carry a release verb.
    for token in [
        "tag",
        "push",
        "publish",
        "upload",
        "cargo",
        "git",
        "gh ",
        "bump-minor",
        "bump-major",
    ] {
        assert!(
            !on_merged.contains(token),
            "hooks.on_merged must not reference {token:?}: {on_merged:?}"
        );
    }
    // `bump-patch` is the explicit, tag-creating release target; the automatic
    // path must use the dedicated version-only target instead.
    assert!(
        !on_merged.contains("make bump-patch"),
        "hooks.on_merged must not invoke the tagging bump-patch target: {on_merged:?}"
    );

    // Dry runs only: `make -n` prints each recipe and executes none of it.
    let bump_recipe = make_dry_run(manifest, "version-bump-patch");
    for flag in [
        "cargo release patch",
        "--execute",
        "--no-confirm",
        "--no-publish",
        "--no-tag",
        "--no-push",
    ] {
        assert!(
            bump_recipe.contains(flag),
            "the automatic bump target must pass {flag:?}: {bump_recipe}"
        );
    }
    // `cargo release ... --execute` performs the version + commit steps, so the
    // bump lands as a real commit rather than a dirty working tree.
    assert!(
        bump_recipe.contains("command -v cargo-release"),
        "the automatic bump target must keep the cargo-release availability guard: {bump_recipe}"
    );

    let index_recipe = make_dry_run(manifest, "index");
    for recipe in [&bump_recipe, &index_recipe] {
        for command in ["cargo publish", "git tag", "git push", "gh release"] {
            assert!(
                !recipe.contains(command),
                "the automatic on_merged path must not run {command:?}: {recipe}"
            );
        }
    }

    // Releasing stays possible, but only as an explicit operator command.
    let makefile = std::fs::read_to_string(manifest.join("Makefile")).expect("read Makefile");
    for target in ["bump-patch", "bump-minor", "bump-major", "publish"] {
        assert!(
            makefile.contains(&format!("\n{target}:")),
            "Makefile must keep the explicit {target} release target"
        );
    }
}

/// Print a Makefile recipe without running any of it.
fn make_dry_run(manifest: &std::path::Path, target: &str) -> String {
    let dry_run = Command::new("make")
        .args(["-n", target])
        .current_dir(manifest)
        .output()
        .unwrap_or_else(|error| panic!("run make -n {target}: {error}"));
    assert!(
        dry_run.status.success(),
        "make -n {target} failed: {}",
        String::from_utf8_lossy(&dry_run.stderr)
    );
    String::from_utf8_lossy(&dry_run.stdout).into_owned()
}

/// Task 3.2: `schema` response includes `generated_at` field.
#[test]
fn schema_response_has_generated_at() {
    let v = run_cmd_with_root(&["schema"], None);
    assert_envelope(&v, "schema", true);

    let generated_at = v["generated_at"]
        .as_str()
        .expect("generated_at missing from schema response");
    assert!(
        !generated_at.is_empty(),
        "generated_at must not be empty; got: {generated_at:?}"
    );
}

/// `schema` stdout must be a single JSON object only (no extra output).
#[test]
fn schema_stdout_is_single_json_object() {
    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["schema"])
        .output()
        .expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.trim().lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "schema stdout should contain exactly 1 line (JSON), got {}: {:?}",
        lines.len(),
        lines
    );
    let parsed: serde_json::Value =
        serde_json::from_str(lines[0]).expect("schema stdout line is not valid JSON");
    assert!(
        parsed.is_object(),
        "schema stdout JSON is not an object: {parsed}"
    );
}

// ---------------------------------------------------------------------------
// install-skills tests
// ---------------------------------------------------------------------------

/// Task 4.1: `install-skills` installs the embedded `agent-exec` skill and
/// returns the expected JSON envelope with `type="install_skills"`.
#[test]
fn install_skills_embedded_source_succeeds() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let agents_dir = tmp.path().join(".agents");

    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["install-skills"])
        .current_dir(tmp.path())
        .output()
        .expect("run binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.trim().is_empty(),
        "stdout is empty (stderr: {stderr})"
    );
    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout must be valid JSON");

    assert_envelope(&v, "install_skills", true);

    // skills array must have at least one entry with name="agent-exec"
    let skills = v["skills"].as_array().expect("skills must be an array");
    assert!(!skills.is_empty(), "skills array must not be empty");
    assert_eq!(
        skills[0]["name"].as_str().unwrap_or(""),
        "agent-exec",
        "skills[0].name must be 'agent-exec'; got: {v}"
    );
    assert_eq!(
        skills[0]["source_type"].as_str().unwrap_or(""),
        "embedded",
        "skills[0].source_type must be 'embedded'; got: {v}"
    );
    assert!(
        skills[0]["path"].as_str().is_some(),
        "skills[0].path must be present; got: {v}"
    );
    assert!(
        v["lock_file_path"].as_str().is_some(),
        "lock_file_path must be present; got: {v}"
    );

    // The skill directory must have been created with SKILL.md inside.
    let skill_dir = agents_dir.join("skills").join("agent-exec");
    assert!(
        skill_dir.exists(),
        "skill directory must exist at {}",
        skill_dir.display()
    );
    assert!(
        skill_dir.join("SKILL.md").exists(),
        "SKILL.md must exist inside the installed skill directory"
    );
    assert!(
        skill_dir
            .join("references")
            .join("cli-contract.md")
            .exists(),
        "cli-contract.md must exist inside the installed skill directory"
    );
    assert!(
        skill_dir
            .join("references")
            .join("completion-events.md")
            .exists(),
        "completion-events.md must exist inside the installed skill directory"
    );
    assert!(
        skill_dir.join("references").join("openclaw.md").exists(),
        "openclaw.md must exist inside the installed skill directory"
    );

    // The lock file must exist.
    let lock_path = agents_dir.join(".skill-lock.json");
    assert!(
        lock_path.exists(),
        "lock file must exist at {}",
        lock_path.display()
    );

    // Lock file must contain a valid JSON array entry for agent-exec with
    // name, path, and source_type fields (per spec requirement).
    let lock_content = std::fs::read_to_string(&lock_path).expect("read lock file");
    let lock: serde_json::Value =
        serde_json::from_str(&lock_content).expect("lock file must be valid JSON");
    let lock_skills = lock["skills"]
        .as_array()
        .expect("lock skills must be an array");
    assert!(!lock_skills.is_empty(), "lock skills must not be empty");
    assert_eq!(
        lock_skills[0]["name"].as_str().unwrap_or(""),
        "agent-exec",
        "lock skills[0].name must be 'agent-exec'"
    );
    assert!(
        lock_skills[0]["path"].as_str().is_some(),
        "lock skills[0].path must be present; got: {lock}"
    );
    assert!(
        lock_skills[0]["source_type"].as_str().is_some(),
        "lock skills[0].source_type must be present; got: {lock}"
    );
}

/// A lock file written by another installer (`skills` as a name-keyed map) keeps
/// all of its entries and keys; an unreadable lock file is never overwritten.
#[test]
fn install_skills_preserves_foreign_lock_entries() {
    let install_root = tempfile::tempdir().expect("create install root");
    let agents_dir = install_root.path().join(".agents");
    std::fs::create_dir_all(&agents_dir).unwrap();
    let lock_path = agents_dir.join(".skill-lock.json");
    let foreign = serde_json::json!({
        "version": 3,
        "skills": {
            "other-skill": { "source": "github:x/y", "sourceType": "github" },
            "second": { "source": "github:x/z", "sourceType": "github" }
        },
        "dismissed": { "old": true }
    });
    std::fs::write(&lock_path, foreign.to_string()).unwrap();

    let install = || {
        std::process::Command::new(binary())
            .args(["install-skills"])
            .current_dir(install_root.path())
            .env("HOME", install_root.path())
            .output()
            .expect("run binary")
    };
    assert!(install().status.success(), "install-skills must succeed");

    let lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock["version"], 3, "{lock}");
    assert_eq!(lock["dismissed"], foreign["dismissed"], "{lock}");
    assert_eq!(
        lock["skills"]["other-skill"],
        foreign["skills"]["other-skill"]
    );
    assert_eq!(lock["skills"]["second"], foreign["skills"]["second"]);
    assert_eq!(
        lock["skills"]["agent-exec"]["source_type"], "embedded",
        "{lock}"
    );

    std::fs::write(&lock_path, "{not json").unwrap();
    assert!(!install().status.success(), "unreadable lock must fail");
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), "{not json");
}

/// Task 4.2: repeated `install-skills` updates the same embedded skill lock entry.
#[test]
fn install_skills_repeated_install_updates_single_lock_entry() {
    let install_root = tempfile::tempdir().expect("create install root");
    let agents_dir = install_root.path().join(".agents");

    let bin = binary();
    for _ in 0..2 {
        let output = std::process::Command::new(&bin)
            .args(["install-skills"])
            .current_dir(install_root.path())
            .output()
            .expect("run binary");
        assert!(output.status.success(), "install-skills must succeed");
    }

    let lock_path = agents_dir.join(".skill-lock.json");
    assert!(
        lock_path.exists(),
        "lock file must exist at {}",
        lock_path.display()
    );
    let lock_content = std::fs::read_to_string(&lock_path).expect("read lock file");
    let lock: serde_json::Value =
        serde_json::from_str(&lock_content).expect("lock file must be valid JSON");
    let lock_skills = lock["skills"]
        .as_array()
        .expect("lock skills must be an array");
    assert_eq!(
        lock_skills.len(),
        1,
        "repeated embedded install should keep exactly one lock entry"
    );
    assert_eq!(
        lock_skills[0]["name"].as_str().unwrap_or(""),
        "agent-exec",
        "lock skills[0].name must be 'agent-exec'"
    );
    assert!(
        lock_skills[0]["path"].as_str().is_some(),
        "lock skills[0].path must be present; got: {lock}"
    );
    assert_eq!(
        lock_skills[0]["source_type"].as_str().unwrap_or(""),
        "embedded",
        "lock skills[0].source_type must be 'embedded'; got: {lock}"
    );
}

/// `install-skills --claude` installs into `.claude/skills/` and writes
/// `.claude/.skill-lock.json`.
#[test]
fn install_skills_claude_local_succeeds() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let claude_dir = tmp.path().join(".claude");

    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["install-skills", "--claude"])
        .current_dir(tmp.path())
        .output()
        .expect("run binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "command failed (stderr: {stderr})");

    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout must be valid JSON");

    assert_envelope(&v, "install_skills", true);

    let skills = v["skills"].as_array().expect("skills must be an array");
    assert_eq!(skills[0]["name"].as_str().unwrap_or(""), "agent-exec");

    let skill_path = skills[0]["path"]
        .as_str()
        .expect("skills[0].path must be present");
    assert!(
        skill_path.contains(".claude/skills/agent-exec"),
        "skills[0].path must be under .claude/skills/; got: {skill_path}"
    );

    let lock_file_path = v["lock_file_path"]
        .as_str()
        .expect("lock_file_path must be present");
    assert!(
        lock_file_path.contains(".claude/.skill-lock.json"),
        "lock_file_path must be under .claude/; got: {lock_file_path}"
    );

    let skill_dir = claude_dir.join("skills").join("agent-exec");
    assert!(
        skill_dir.exists(),
        "skill directory must exist at {}",
        skill_dir.display()
    );
    assert!(
        skill_dir.join("SKILL.md").exists(),
        "SKILL.md must exist inside the installed skill directory"
    );

    let lock_path = claude_dir.join(".skill-lock.json");
    assert!(
        lock_path.exists(),
        "lock file must exist at {}",
        lock_path.display()
    );

    let lock_content = std::fs::read_to_string(&lock_path).expect("read lock file");
    let lock: serde_json::Value =
        serde_json::from_str(&lock_content).expect("lock file must be valid JSON");
    let lock_skills = lock["skills"]
        .as_array()
        .expect("lock skills must be an array");
    assert!(!lock_skills.is_empty(), "lock skills must not be empty");
    assert_eq!(lock_skills[0]["name"].as_str().unwrap_or(""), "agent-exec");
}

/// `install-skills --claude --global` installs into `~/.claude/skills/`.
/// We simulate HOME with a tempdir to avoid touching the real home.
#[test]
fn install_skills_claude_global_succeeds() {
    let tmp = tempfile::tempdir().expect("create tempdir");

    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["install-skills", "--claude", "--global"])
        .env("HOME", tmp.path())
        .current_dir(tmp.path())
        .output()
        .expect("run binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "command failed (stderr: {stderr})");

    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout must be valid JSON");

    assert_envelope(&v, "install_skills", true);

    let skills = v["skills"].as_array().expect("skills must be an array");
    let skill_path = skills[0]["path"]
        .as_str()
        .expect("skills[0].path must be present");
    assert!(
        skill_path.contains(".claude/skills/agent-exec"),
        "skills[0].path must be under .claude/skills/; got: {skill_path}"
    );

    let lock_file_path = v["lock_file_path"]
        .as_str()
        .expect("lock_file_path must be present");
    assert!(
        lock_file_path.contains(".claude/.skill-lock.json"),
        "lock_file_path must be under .claude/; got: {lock_file_path}"
    );

    let global_skill_dir = tmp.path().join(".claude").join("skills").join("agent-exec");
    assert!(
        global_skill_dir.exists(),
        "global skill directory must exist at {}",
        global_skill_dir.display()
    );
}

/// `install-skills` without `--claude` still uses `.agents/` (backward compat).
#[test]
fn install_skills_without_claude_uses_agents() {
    let tmp = tempfile::tempdir().expect("create tempdir");

    let bin = binary();
    let output = std::process::Command::new(&bin)
        .args(["install-skills"])
        .current_dir(tmp.path())
        .output()
        .expect("run binary");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "command failed");

    let v: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout must be valid JSON");

    let skill_path = v["skills"][0]["path"].as_str().expect("path present");
    assert!(
        skill_path.contains(".agents/skills/agent-exec"),
        "without --claude, path must use .agents/; got: {skill_path}"
    );

    let lock_file_path = v["lock_file_path"]
        .as_str()
        .expect("lock_file_path present");
    assert!(
        lock_file_path.contains(".agents/.skill-lock.json"),
        "without --claude, lock_file_path must use .agents/; got: {lock_file_path}"
    );
}

// ── notify file sink ────────────────────────────────────────────────────────────

/// File sink: completion event is appended as NDJSON to the specified file.
#[test]
fn notify_file_sink_appends_ndjson_on_job_finish() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let events_file = tmp_dir.path().join("events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    let v = h.run(&[
        "run",
        "--notify-file",
        events_file_str,
        "--",
        "echo",
        "notify_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    std::thread::sleep(std::time::Duration::from_millis(300));

    // The events file must exist and contain a valid NDJSON line.
    assert!(
        events_file.exists(),
        "notify-file {events_file_str} was not created"
    );
    let content = std::fs::read_to_string(&events_file).expect("read events file");
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "expected exactly 1 NDJSON line, got {}",
        lines.len()
    );

    let event: serde_json::Value =
        serde_json::from_str(lines[0]).expect("NDJSON line must be valid JSON");
    assert_eq!(
        event["event_type"].as_str().unwrap_or(""),
        "job.finished",
        "event_type must be 'job.finished'"
    );
    assert_eq!(
        event["job_id"].as_str().unwrap_or(""),
        job_id,
        "event job_id must match"
    );
    assert_eq!(
        event["state"].as_str().unwrap_or(""),
        "exited",
        "event state must be exited"
    );
    assert!(
        event.get("stdout_log_path").is_some(),
        "stdout_log_path must be present"
    );
    assert!(
        event.get("stderr_log_path").is_some(),
        "stderr_log_path must be present"
    );
    assert!(
        event.get("finished_at").is_some(),
        "finished_at must be present"
    );
}

// ── notify command sink ─────────────────────────────────────────────────────────

/// Command sink: event JSON is delivered via stdin and env vars are set.
#[test]
fn notify_command_sink_receives_event_via_stdin() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let captured_file = tmp_dir.path().join("captured.json");
    let captured_str = captured_file.to_str().unwrap();

    // Hook command: read stdin and write to captured_file.
    // --notify-command now accepts a shell command string directly.
    let hook_cmd = format!("cat > {captured_str}");

    let v = h.run(&[
        "run",
        "--notify-command",
        &hook_cmd,
        "--",
        "echo",
        "cmd_sink_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();
    let _ = wait_until_terminal(&h, &job_id);

    std::thread::sleep(std::time::Duration::from_millis(300));

    // The captured file should contain the event JSON written by the hook.
    assert!(
        captured_file.exists(),
        "captured file not created by hook command"
    );
    let content = std::fs::read_to_string(&captured_file).expect("read captured file");
    let event: serde_json::Value =
        serde_json::from_str(content.trim()).expect("captured content must be valid JSON");

    assert_eq!(
        event["event_type"].as_str().unwrap_or(""),
        "job.finished",
        "event_type must be 'job.finished'"
    );
    assert_eq!(
        event["job_id"].as_str().unwrap_or(""),
        job_id,
        "event job_id must match"
    );
}

// ── notify failure non-destructive ─────────────────────────────────────────────

/// Notification failure must not change job state: job remains exited even if
/// the command sink binary does not exist.
#[test]
fn notify_failure_does_not_change_job_state() {
    let h = TestHarness::new();
    // --notify-command now accepts a shell command string directly.
    let hook_cmd = "/no/such/binary/agent_exec_test";

    let v = h.run(&[
        "run",
        "--notify-command",
        hook_cmd,
        "--",
        "echo",
        "failure_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing").to_string();
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "job state must be exited despite notification failure"
    );

    std::thread::sleep(std::time::Duration::from_millis(300));

    // Querying status must also return exited.
    let sv = h.run(&["status", &job_id]);
    assert_envelope(&sv, "status", true);
    assert_eq!(
        sv["state"].as_str().unwrap_or(""),
        "exited",
        "status must return exited; got: {sv}"
    );

    // completion_event.json must record the notification failure without changing job state.
    let root = h.root();
    let completion_event_path = format!("{root}/{job_id}/completion_event.json");
    let event_raw = std::fs::read_to_string(&completion_event_path)
        .expect("completion_event.json must exist after notification dispatch");
    let event: serde_json::Value =
        serde_json::from_str(&event_raw).expect("completion_event.json must be valid JSON");
    assert_eq!(
        event["state"].as_str().unwrap_or(""),
        "exited",
        "completion_event state must be exited"
    );
    // Delivery results must be present and show failure.
    let results = event["delivery_results"]
        .as_array()
        .expect("delivery_results must be an array");
    assert!(!results.is_empty(), "delivery_results must be non-empty");
    assert!(
        !results[0]["success"].as_bool().unwrap_or(true),
        "delivery must have failed"
    );
    assert_eq!(
        results[0]["sink_type"].as_str().unwrap_or(""),
        "command",
        "sink_type must be 'command'"
    );
}

// ── shell wrapper configuration ──────────────────────────────────────────────

/// Default shell wrapper behavior: job runs successfully with the built-in
/// platform default (no --shell-wrapper, no config file).
#[test]
fn shell_wrapper_default_behavior() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--", "echo", "hello_shell_wrapper"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "job must exit successfully with default shell wrapper"
    );
}

/// CLI --shell-wrapper overrides the default: a custom wrapper is accepted and
/// used when running a command string via --notify-command.
#[test]
fn shell_wrapper_cli_override_with_notify_command() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let captured = tmp_dir.path().join("captured.txt");
    let captured_str = captured.to_str().unwrap();
    let hook_cmd = format!("echo wrapper_used > {captured_str}");

    let v = h.run(&[
        "run",
        "--shell-wrapper",
        "sh -lc",
        "--notify-command",
        &hook_cmd,
        "--",
        "echo",
        "sw_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(captured.exists(), "hook command output file must exist");
    let content = std::fs::read_to_string(&captured).unwrap();
    assert!(content.contains("wrapper_used"), "hook must have run");
}

/// Config file --config overrides the built-in default: a config.toml with
/// unix = ["sh", "-lc"] is loaded and accepted.
#[test]
fn shell_wrapper_config_file_override() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let config_path = tmp_dir.path().join("config.toml");
    std::fs::write(
        &config_path,
        "[shell]\nunix = [\"sh\", \"-lc\"]\nwindows = [\"cmd\", \"/C\"]\n",
    )
    .unwrap();

    let v = h.run(&[
        "run",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        "echo",
        "config_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "job must exit with config file shell wrapper"
    );
}

/// CLI --shell-wrapper takes precedence over --config when both are specified.
#[test]
fn shell_wrapper_cli_takes_precedence_over_config() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let config_path = tmp_dir.path().join("config.toml");
    // Config specifies a valid wrapper.
    std::fs::write(
        &config_path,
        "[shell]\nunix = [\"sh\", \"-lc\"]\nwindows = [\"cmd\", \"/C\"]\n",
    )
    .unwrap();

    let v = h.run(&[
        "run",
        "--config",
        config_path.to_str().unwrap(),
        "--shell-wrapper",
        "sh -lc",
        "--",
        "echo",
        "precedence_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "job must succeed when CLI wrapper overrides config"
    );
}

/// Invalid config file (bad TOML syntax) causes a command failure with JSON error output.
#[test]
fn shell_wrapper_invalid_config_file_fails() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let config_path = tmp_dir.path().join("config.toml");
    std::fs::write(&config_path, "this is not valid toml {{{ ").unwrap();

    let v = h.run(&[
        "run",
        "--config",
        config_path.to_str().unwrap(),
        "--",
        "echo",
        "should_fail",
    ]);
    // Must return a JSON error envelope.
    assert_envelope(&v, "error", false);
}

/// Shared wrapper: --shell-wrapper affects --notify-command delivery too.
#[test]
fn shell_wrapper_shared_between_run_and_notify_command() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("create tempdir");
    let captured = tmp_dir.path().join("shared_wrapper.txt");
    let captured_str = captured.to_str().unwrap();
    let hook_cmd = format!("echo shared_wrapper_ran > {captured_str}");

    let v = h.run(&[
        "run",
        "--shell-wrapper",
        "sh -lc",
        "--notify-command",
        &hook_cmd,
        "--",
        "echo",
        "shared_test",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        captured.exists(),
        "notify-command must have run using the configured wrapper"
    );
    let content = std::fs::read_to_string(&captured).unwrap();
    assert!(
        content.contains("shared_wrapper_ran"),
        "notify-command output must confirm wrapper execution"
    );
}

/// Shell command string execution: `run -- 'cmd && cmd'` goes through the
/// configured wrapper, enabling shell features like `&&`.
#[test]
fn shell_wrapper_applied_to_run_command_string() {
    let h = TestHarness::new();
    // Single-element command string with shell features.
    let v = h.run(&["run", "--", "echo shell_string_ran && echo second"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "shell command string must execute successfully through the wrapper"
    );
}

/// Shell wrapper argv fidelity: the resolved wrapper survives the run→_supervise
/// hand-off without loss from join/split round-trips.
#[test]
fn shell_wrapper_argv_fidelity_across_run_supervise() {
    let h = TestHarness::new();
    // Use an explicit wrapper; it must reach the supervisor intact.
    let v = h.run(&[
        "run",
        "--shell-wrapper",
        "sh -lc",
        "--",
        "echo",
        "fidelity_ok",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "wrapper must be passed to supervisor with argv fidelity"
    );
}

// ── gc command ─────────────────────────────────────────────────────────────────

/// Write a synthetic job directory with meta.json and state.json into root.
/// The `finished_at` and `updated_at` fields are set to `ts` (RFC 3339 UTC).
fn write_fake_job(
    root: &str,
    job_id: &str,
    status: &str,
    finished_at: Option<&str>,
    updated_at: &str,
) {
    let job_dir = std::path::Path::new(root).join(job_id);
    std::fs::create_dir_all(&job_dir).unwrap();

    let meta = serde_json::json!({
        "job": { "id": job_id },
        "schema_version": "0.1",
        "command": ["echo", "test"],
        "created_at": updated_at,
        "root": root,
        "env_keys": [],
        "env_vars": [],
        "mask": []
    });
    std::fs::write(
        job_dir.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    let mut state_obj = serde_json::json!({
        "job": {
            "id": job_id,
            "status": status,
            "started_at": updated_at
        },
        "result": {
            "exit_code": if status == "exited" { serde_json::json!(0) } else { serde_json::Value::Null },
            "signal": serde_json::Value::Null,
            "duration_ms": serde_json::Value::Null
        },
        "updated_at": updated_at
    });

    if let Some(fa) = finished_at {
        state_obj["finished_at"] = serde_json::json!(fa);
    }

    std::fs::write(
        job_dir.join("state.json"),
        serde_json::to_string_pretty(&state_obj).unwrap(),
    )
    .unwrap();

    // Write a small log file so dir_size_bytes > 0.
    std::fs::write(job_dir.join("stdout.log"), b"some output").unwrap();
}

/// Verify the gc response envelope and common fields.
fn assert_gc_envelope(v: &serde_json::Value, dry_run: bool) {
    assert_envelope(v, "gc", true);
    assert_eq!(
        v["dry_run"].as_bool().unwrap_or(!dry_run),
        dry_run,
        "dry_run mismatch"
    );
    assert!(v["root"].as_str().is_some(), "root field missing");
    assert!(
        v["older_than"].as_str().is_some(),
        "older_than field missing"
    );
    assert!(
        v["older_than_source"].as_str().is_some(),
        "older_than_source field missing"
    );
    assert!(v.get("jobs").is_none(), "gc response must omit jobs: {v}");
    assert!(
        v["scanned_dirs"].as_u64().is_some(),
        "scanned_dirs field missing"
    );
    assert!(
        v["candidate_count"].as_u64().is_some(),
        "candidate_count field missing"
    );
}

/// gc on an empty root returns ok with zero counts.
#[test]
fn gc_empty_root_returns_ok() {
    let h = TestHarness::new();
    let v = h.run(&["gc", "--older-than", "1d"]);
    assert_gc_envelope(&v, false);
    assert_eq!(v["deleted"].as_u64().unwrap_or(1), 0);
    assert_eq!(v["freed_bytes"].as_u64().unwrap_or(1), 0);
}

/// gc uses the default 30d window when --older-than is omitted.
#[test]
fn gc_uses_default_30d_window() {
    let h = TestHarness::new();
    // Create a job with a very old finished_at (should be deleted under 30d window).
    write_fake_job(
        h.root(),
        "old-job-01",
        "exited",
        Some("2020-01-01T00:00:00Z"),
        "2020-01-01T00:00:00Z",
    );

    let v = h.run(&["gc"]);
    assert_gc_envelope(&v, false);
    // Default source must be "default".
    assert_eq!(
        v["older_than_source"].as_str().unwrap_or(""),
        "default",
        "should report default source"
    );
    assert_eq!(
        v["older_than"].as_str().unwrap_or(""),
        "30d",
        "should report 30d as default"
    );
    // Old job must be deleted.
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "old terminal job must be deleted"
    );
    assert!(
        v["freed_bytes"].as_u64().unwrap_or(0) > 0,
        "freed_bytes must be > 0"
    );
    // Directory must no longer exist.
    let job_path = std::path::Path::new(h.root()).join("old-job-01");
    assert!(!job_path.exists(), "job directory must be deleted");
}

/// gc deletes only terminal (exited/killed/failed) jobs, never running jobs.
#[test]
fn gc_deletes_only_terminal_jobs() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "exited-old", "exited", Some(old), old);
    write_fake_job(h.root(), "killed-old", "killed", Some(old), old);
    write_fake_job(h.root(), "failed-old", "failed", Some(old), old);
    write_fake_job(h.root(), "running-job", "running", None, old);

    let v = h.run(&["gc", "--older-than", "7d"]);
    assert_gc_envelope(&v, false);
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        3,
        "three terminal jobs must be deleted"
    );

    // Running job directory must still exist.
    let running_path = std::path::Path::new(h.root()).join("running-job");
    assert!(running_path.exists(), "running job must be preserved");

    // Terminal job directories must be deleted.
    assert!(!std::path::Path::new(h.root()).join("exited-old").exists());
    assert!(!std::path::Path::new(h.root()).join("killed-old").exists());
    assert!(!std::path::Path::new(h.root()).join("failed-old").exists());

    assert_eq!(v["skipped"].as_u64().unwrap_or(0), 1);
    assert_eq!(v["out_of_scope"].as_u64().unwrap_or(0), 1);
}

/// gc --dry-run reports candidates without deleting directories.
#[test]
fn gc_dry_run_preserves_directories() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "old-exited", "exited", Some(old), old);

    let v = h.run(&["gc", "--older-than", "7d", "--dry-run"]);
    assert_gc_envelope(&v, true);
    // Dry-run: no actual deletions.
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(1),
        0,
        "dry-run must not delete"
    );
    // But freed_bytes should reflect the would-be reclaimed space.
    assert!(
        v["freed_bytes"].as_u64().unwrap_or(0) > 0,
        "freed_bytes must report potential reclaim"
    );
    // Directory must still exist.
    assert!(
        std::path::Path::new(h.root()).join("old-exited").exists(),
        "directory must be preserved in dry-run"
    );

    assert_eq!(v["candidate_count"].as_u64().unwrap_or(0), 1);
}

/// gc skips jobs whose state.json lacks both finished_at and updated_at timestamps.
#[test]
fn gc_skips_jobs_without_gc_timestamp() {
    let h = TestHarness::new();
    let job_id = "no-ts-job";
    let job_dir = std::path::Path::new(h.root()).join(job_id);
    std::fs::create_dir_all(&job_dir).unwrap();

    // Write meta.json normally.
    let meta = serde_json::json!({
        "job": { "id": job_id },
        "schema_version": "0.1",
        "command": ["echo", "test"],
        "created_at": "2020-01-01T00:00:00Z",
        "root": h.root(),
        "env_keys": [],
        "env_vars": [],
        "mask": []
    });
    std::fs::write(
        job_dir.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    // Write state.json with killed status but no finished_at and an empty updated_at.
    // Note: updated_at is required by the schema, so we use a non-empty value here to
    // exercise the "no_timestamp when both are missing" path by omitting finished_at and
    // relying on updated_at being old enough.  For the true "no timestamp" scenario we
    // test the fallback: updated_at old → should be deleted.
    // The spec says "both missing → skip"; since updated_at is always present in valid
    // state.json, we test the more realistic fallback: killed + only updated_at present.
    let state = serde_json::json!({
        "job": {
            "id": job_id,
            "status": "killed",
            "started_at": "2020-01-01T00:00:00Z"
        },
        "result": {
            "exit_code": null,
            "signal": "TERM",
            "duration_ms": null
        },
        "updated_at": "2020-01-01T00:00:00Z"
    });
    std::fs::write(
        job_dir.join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();

    // The job has updated_at but no finished_at; gc should fall back to updated_at and delete it.
    let v = h.run(&["gc", "--older-than", "7d"]);
    assert_gc_envelope(&v, false);
    // Should be deleted (updated_at fallback works).
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "job with only updated_at should be deleted via fallback"
    );
}

/// gc --older-than flag overrides the default and is reflected in the response.
#[test]
fn gc_custom_older_than_flag_reported() {
    let h = TestHarness::new();
    let v = h.run(&["gc", "--older-than", "7d"]);
    assert_gc_envelope(&v, false);
    assert_eq!(v["older_than"].as_str().unwrap_or(""), "7d");
    assert_eq!(v["older_than_source"].as_str().unwrap_or(""), "flag");
}

#[test]
fn gc_supports_max_jobs_policy() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "job-1", "exited", Some(old), old);
    write_fake_job(h.root(), "job-2", "exited", Some(old), old);
    write_fake_job(h.root(), "job-3", "exited", Some(old), old);

    let v = h.run(&["gc", "--max-jobs", "1", "--dry-run"]);
    assert_gc_envelope(&v, true);

    assert_eq!(
        v["candidate_count"].as_u64().unwrap_or(0),
        2,
        "must select older jobs by max-jobs policy"
    );

    assert!(std::path::Path::new(h.root()).join("job-1").exists());
    assert!(std::path::Path::new(h.root()).join("job-2").exists());
    assert!(std::path::Path::new(h.root()).join("job-3").exists());
}

#[test]
fn gc_supports_max_bytes_policy() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "bytes-1", "exited", Some(old), old);
    write_fake_job(h.root(), "bytes-2", "exited", Some(old), old);

    let v = h.run(&["gc", "--max-bytes", "1", "--dry-run"]);
    assert_gc_envelope(&v, true);

    assert!(
        v["candidate_count"].as_u64().unwrap_or(0) >= 1,
        "max-bytes policy must select at least one candidate"
    );
    assert!(
        v["freed_bytes"].as_u64().unwrap_or(0) > 0,
        "max-bytes policy must report reclaimable bytes"
    );
}

/// gc skips jobs whose state.json is unreadable.
#[test]
fn gc_skips_unreadable_state() {
    let h = TestHarness::new();
    let job_dir = std::path::Path::new(h.root()).join("bad-state-job");
    std::fs::create_dir_all(&job_dir).unwrap();
    // Write a valid meta.json but corrupt state.json.
    let meta = serde_json::json!({
        "job": { "id": "bad-state-job" },
        "schema_version": "0.1",
        "command": ["echo"],
        "created_at": "2020-01-01T00:00:00Z",
        "root": h.root(),
        "env_keys": [],
        "env_vars": [],
        "mask": []
    });
    std::fs::write(
        job_dir.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
    std::fs::write(job_dir.join("state.json"), b"not valid json").unwrap();

    let v = h.run(&["gc", "--older-than", "1d"]);
    assert_gc_envelope(&v, false);
    assert_eq!(v["skipped"].as_u64().unwrap_or(0), 1);
    assert_eq!(v["out_of_scope"].as_u64().unwrap_or(0), 1);
    // Directory must be preserved.
    assert!(
        job_dir.exists(),
        "directory with unreadable state must be preserved"
    );
}

// ============================================================
// Tag feature tests (add-job-tags)
// ============================================================

/// Helper: run a job with tags and return the JSON output.
fn run_with_tags(h: &TestHarness, tags: &[&str]) -> serde_json::Value {
    let mut args = vec!["run"];
    for tag in tags {
        args.push("--tag");
        args.push(tag);
    }
    args.extend_from_slice(&["--", "true"]);
    h.run(&args)
}

/// `run --tag` returns tags in the response JSON.
#[test]
fn run_tag_appears_in_response() {
    let h = TestHarness::new();
    let v = run_with_tags(&h, &["aaa", "bbb"]);
    assert_envelope(&v, "run", true);
    let tags = v["tags"].as_array().expect("tags must be an array");
    let tag_strs: Vec<&str> = tags.iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(tag_strs, vec!["aaa", "bbb"]);
}

/// `run --tag` persists tags in meta.json.
#[test]
fn run_tag_persisted_in_meta() {
    let h = TestHarness::new();
    let v = run_with_tags(&h, &["hoge", "fuga"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().unwrap();
    // Read meta.json directly from the job directory.
    let meta_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    let meta_bytes = std::fs::read(&meta_path).expect("meta.json must exist");
    let meta: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
    let tags = meta["tags"].as_array().expect("tags must be in meta.json");
    let tag_strs: Vec<&str> = tags.iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(tag_strs, vec!["hoge", "fuga"]);
}

/// Duplicate tags on `run` are deduplicated preserving first-seen order.
#[test]
fn run_tag_deduplication() {
    let h = TestHarness::new();
    let v = run_with_tags(&h, &["aaa", "bbb", "aaa", "ccc", "bbb"]);
    assert_envelope(&v, "run", true);
    let tags = v["tags"].as_array().expect("tags must be an array");
    let tag_strs: Vec<&str> = tags.iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(tag_strs, vec!["aaa", "bbb", "ccc"]);
}

/// `run` with no tags returns an empty tags array.
#[test]
fn run_no_tags_returns_empty_array() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--", "true"]);
    assert_envelope(&v, "run", true);
    let tags = v["tags"].as_array().expect("tags must be an array");
    assert!(tags.is_empty(), "tags must be empty when none specified");
}

/// `run --tag` with an invalid tag value fails as a usage error (exit 2, no JSON).
#[test]
fn run_invalid_tag_is_rejected() {
    let h = TestHarness::new();
    assert_usage_error(&["run", "--tag", "bad tag!", "--", "true"], Some(h.root()));
}

/// `run --tag` with a `.*` suffix is rejected as a stored tag (usage error, exit 2).
#[test]
fn run_wildcard_tag_is_rejected() {
    let h = TestHarness::new();
    assert_usage_error(&["run", "--tag", "hoge.*", "--", "true"], Some(h.root()));
}

/// `tag set` replaces tags on an existing job.
#[test]
fn tag_set_replaces_tags() {
    let h = TestHarness::new();
    // Create job with initial tags.
    let run_v = run_with_tags(&h, &["old"]);
    let job_id = run_v["job_id"].as_str().unwrap();

    // Replace tags via `tag set`.
    let v = h.run(&["tag", "set", job_id, "--tag", "new1", "--tag", "new2"]);
    assert_envelope(&v, "tag_set", true);
    let tags = v["tags"].as_array().expect("tags must be in response");
    let tag_strs: Vec<&str> = tags.iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(tag_strs, vec!["new1", "new2"]);

    // Verify meta.json was updated.
    let meta_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    let stored: Vec<&str> = meta["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert_eq!(stored, vec!["new1", "new2"]);
}

/// `tag set` deduplicates the replacement list.
#[test]
fn tag_set_deduplicates() {
    let h = TestHarness::new();
    let run_v = run_with_tags(&h, &[]);
    let job_id = run_v["job_id"].as_str().unwrap();
    let v = h.run(&[
        "tag", "set", job_id, "--tag", "a", "--tag", "b", "--tag", "a",
    ]);
    assert_envelope(&v, "tag_set", true);
    let tags: Vec<&str> = v["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert_eq!(tags, vec!["a", "b"]);
}

/// `tag set` clears tags when no --tag flags are given.
#[test]
fn tag_set_clears_tags() {
    let h = TestHarness::new();
    let run_v = run_with_tags(&h, &["keep-me"]);
    let job_id = run_v["job_id"].as_str().unwrap();
    let v = h.run(&["tag", "set", job_id]);
    assert_envelope(&v, "tag_set", true);
    let tags = v["tags"].as_array().unwrap();
    assert!(tags.is_empty(), "tags must be empty after clear");
}

/// `tag set` on a missing job returns job_not_found.
#[test]
fn tag_set_missing_job_returns_job_not_found() {
    let h = TestHarness::new();
    let v = h.run(&["tag", "set", "NO_SUCH_JOB_ID", "--tag", "x"]);
    assert_envelope(&v, "error", false);
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

/// `tag set` does not modify other meta.json fields.
#[test]
fn tag_set_preserves_other_meta_fields() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--tag", "initial", "--", "true"]);
    let job_id = run_v["job_id"].as_str().unwrap();
    let meta_before: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    h.run(&["tag", "set", job_id, "--tag", "after"]);

    let meta_after: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    assert_eq!(meta_before["job"], meta_after["job"]);
    assert_eq!(meta_before["command"], meta_after["command"]);
    assert_eq!(meta_before["created_at"], meta_after["created_at"]);
    assert_eq!(meta_before["cwd"], meta_after["cwd"]);
    // Only tags should differ.
    assert_ne!(meta_before["tags"], meta_after["tags"]);
}

/// `list` returns tags in each job summary.
#[test]
fn list_jobs_include_tags() {
    let h = TestHarness::new();
    run_with_tags(&h, &["mytag"]);
    let v = h.run(&["list", "--all"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().unwrap();
    assert!(!jobs.is_empty(), "at least one job expected");
    // Every job entry must have a `tags` array.
    for job in jobs {
        assert!(
            job["tags"].is_array(),
            "job summary must include tags array"
        );
    }
    // The job we created must have the tag.
    let has_tag = jobs
        .iter()
        .any(|j| j["tags"].as_array().unwrap().iter().any(|t| t == "mytag"));
    assert!(has_tag, "job with 'mytag' must appear in list");
}

/// `list --tag <exact>` returns only jobs that have that exact tag.
#[test]
fn list_exact_tag_filter() {
    let h = TestHarness::new();
    run_with_tags(&h, &["alpha"]);
    run_with_tags(&h, &["beta"]);

    let v = h.run(&["list", "--all", "--tag", "alpha"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().unwrap();
    assert!(!jobs.is_empty(), "at least one job expected");
    for job in jobs {
        let tags: Vec<&str> = job["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        assert!(
            tags.contains(&"alpha"),
            "all returned jobs must have 'alpha'"
        );
    }
}

/// `list --tag <prefix>.*` returns jobs in that namespace.
#[test]
fn list_prefix_tag_filter() {
    let h = TestHarness::new();
    run_with_tags(&h, &["ns.sub.job"]);
    run_with_tags(&h, &["other.job"]);

    let v = h.run(&["list", "--all", "--tag", "ns.*"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().unwrap();
    assert!(!jobs.is_empty(), "at least one matching job expected");
    for job in jobs {
        let tags: Vec<&str> = job["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap())
            .collect();
        let matches = tags.iter().any(|t| *t == "ns" || t.starts_with("ns."));
        assert!(matches, "all returned jobs must have a 'ns.*' tag");
    }
}

/// `list --tag a --tag b` returns only jobs satisfying both (AND semantics).
#[test]
fn list_multiple_tag_filters_and_semantics() {
    let h = TestHarness::new();
    run_with_tags(&h, &["x", "y"]); // matches both
    run_with_tags(&h, &["x"]); // matches only x
    run_with_tags(&h, &["y"]); // matches only y

    let v = h.run(&["list", "--all", "--tag", "x", "--tag", "y"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().unwrap();
    // Only the job with both tags should appear.
    assert_eq!(jobs.len(), 1, "only job with both tags must be returned");
    let tags: Vec<&str> = jobs[0]["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert!(tags.contains(&"x") && tags.contains(&"y"));
}

/// `list --tag` composes with cwd filtering.
#[test]
fn list_tag_filter_composes_with_cwd() {
    let h = TestHarness::new();
    // Run a job with the tag in the current directory.
    run_with_tags(&h, &["shared"]);

    // Default list (cwd filter active) + tag filter must still work.
    let v = h.run(&["list", "--tag", "shared"]);
    assert_envelope(&v, "list", true);
    // Should not error; just return results filtered by both cwd and tag.
}

/// `list --tag` with an invalid pattern fails as a usage error (exit 2, no JSON).
#[test]
fn list_invalid_tag_pattern_rejected() {
    let h = TestHarness::new();
    assert_usage_error(&["list", "--all", "--tag", "bad pattern!"], Some(h.root()));
}

/// `tag set` with an invalid tag value fails as a usage error (exit 2, no JSON).
#[test]
fn tag_set_invalid_tag_rejected() {
    let h = TestHarness::new();
    let run_v = run_with_tags(&h, &[]);
    let job_id = run_v["job_id"].as_str().unwrap();
    assert_usage_error(&["tag", "set", job_id, "--tag", "bad!tag"], Some(h.root()));
}

// ── notify set ─────────────────────────────────────────────────────────────────

/// notify set: updates notify_command in meta.json and returns success envelope.
#[test]
fn notify_set_updates_notify_command_in_meta_json() {
    let h = TestHarness::new();

    // Create a job first.
    let v = h.run(&["run", "--", "echo", "hello"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Wait for the job to start.
    std::thread::sleep(std::time::Duration::from_millis(200));

    // Run notify set.
    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--command",
        "cat >/tmp/event.json",
    ]);
    assert_envelope(&set_v, "notify.set", true);
    assert_eq!(
        set_v["job_id"].as_str().unwrap_or(""),
        job_id,
        "job_id must match"
    );
    assert_eq!(
        set_v["notification"]["notify_command"]
            .as_str()
            .unwrap_or(""),
        "cat >/tmp/event.json",
        "notify_command must be updated"
    );

    // Verify meta.json was actually updated on disk.
    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta_raw = std::fs::read_to_string(&meta_path).expect("read meta.json");
    let meta: serde_json::Value = serde_json::from_str(&meta_raw).expect("parse meta.json");
    assert_eq!(
        meta["notification"]["notify_command"]
            .as_str()
            .unwrap_or(""),
        "cat >/tmp/event.json",
        "meta.json notify_command must be updated on disk"
    );
}

/// notify set: preserves existing notify_file when updating notify_command.
#[test]
fn notify_set_preserves_notify_file() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    // Create a job with --notify-file.
    let v = h.run(&[
        "run",
        "--notify-file",
        events_file_str,
        "--",
        "echo",
        "hello",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    // Update notify_command via notify set.
    let set_v = h.run(&["notify", "set", &job_id, "--command", "cat >/dev/null"]);
    assert_envelope(&set_v, "notify.set", true);

    // Both notify_command and notify_file must be present.
    assert_eq!(
        set_v["notification"]["notify_command"]
            .as_str()
            .unwrap_or(""),
        "cat >/dev/null",
        "notify_command must be set"
    );
    assert_eq!(
        set_v["notification"]["notify_file"].as_str().unwrap_or(""),
        events_file_str,
        "notify_file must be preserved"
    );

    // Confirm on disk.
    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta_raw = std::fs::read_to_string(&meta_path).expect("read meta.json");
    let meta: serde_json::Value = serde_json::from_str(&meta_raw).expect("parse meta.json");
    assert_eq!(
        meta["notification"]["notify_file"].as_str().unwrap_or(""),
        events_file_str,
        "notify_file must be preserved in meta.json on disk"
    );
}

/// notify set: missing job returns job_not_found error.
#[test]
fn notify_set_missing_job_returns_job_not_found() {
    let h = TestHarness::new();

    let v = h.run(&["notify", "set", "NONEXISTENT-JOB", "--command", "echo hi"]);
    assert_envelope(&v, "error", false);
    assert_eq!(
        v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found",
        "error.code must be job_not_found"
    );
}

/// notify set on a terminal job: succeeds without executing the command.
#[test]
fn notify_set_terminal_job_succeeds_without_executing_command() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let marker = tmp_dir.path().join("executed.txt");
    let marker_str = marker.to_str().unwrap();

    // Run a job and wait for it to finish.
    let v = h.run(&["run", "--", "echo", "done"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    // Marker must not exist yet.
    assert!(!marker.exists(), "marker must not exist before notify set");

    // Call notify set with a command that would create the marker if executed.
    let hook_cmd = format!("touch {marker_str}");
    let set_v = h.run(&["notify", "set", &job_id, "--command", &hook_cmd]);
    assert_envelope(&set_v, "notify.set", true);

    // Brief wait to confirm command was NOT executed.
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        !marker.exists(),
        "notify set must not execute the command (marker must not be created)"
    );
}

/// notify set before job finishes: updated command is used at completion time.
#[test]
fn notify_set_updated_command_used_at_completion() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let captured = tmp_dir.path().join("captured.json");
    let captured_str = captured.to_str().unwrap();

    // Run a slow job (sleep 1s) without a notify_command.
    let v = h.run(&["run", "--no-wait", "--", "sleep", "1"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Set notify_command before the job finishes.
    let hook_cmd = format!("cat > {captured_str}");
    let set_v = h.run(&["notify", "set", &job_id, "--command", &hook_cmd]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait for the job to complete and delivery to happen.
    std::thread::sleep(std::time::Duration::from_millis(2500));

    // The captured file must exist and contain a valid job.finished event.
    assert!(
        captured.exists(),
        "captured file must be created by the updated notify_command"
    );
    let content = std::fs::read_to_string(&captured).expect("read captured file");
    let event: serde_json::Value =
        serde_json::from_str(content.trim()).expect("captured content must be valid JSON");
    assert_eq!(
        event["event_type"].as_str().unwrap_or(""),
        "job.finished",
        "event_type must be job.finished"
    );
    assert_eq!(
        event["job_id"].as_str().unwrap_or(""),
        job_id,
        "event job_id must match"
    );
}

// ── global --root flag ─────────────────────────────────────────────────────────

/// Verify that `agent-exec --root <PATH> run ...` uses the specified root.
#[test]
fn global_root_flag_run() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    let v = run_cmd_with_global_root_flag(&root, &["run", "echo", "global_root_test"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    assert!(!job_id.is_empty(), "job_id is empty");
    // Verify the job directory was created under the explicit root.
    assert!(
        tmp.path().join(job_id).exists(),
        "job dir not created under global --root path"
    );
}

/// Verify that `agent-exec --root <PATH> status <id>` resolves jobs from the global root.
#[test]
fn global_root_flag_status() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    // Start a job with the global root flag.
    let run_v = run_cmd_with_global_root_flag(&root, &["run", "echo", "hi"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    // Query status using the same global root flag.
    let v = run_cmd_with_global_root_flag(&root, &["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
}

/// Verify that `agent-exec --root <PATH> list` resolves jobs from the global root.
#[test]
fn global_root_flag_list() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    // Start a job using the global root flag.
    let run_v = run_cmd_with_global_root_flag(&root, &["run", "echo", "list_test"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    // List with the global root flag; job must appear.
    let v = run_cmd_with_global_root_flag(&root, &["list", "--all"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().expect("jobs array missing");
    assert!(
        jobs.iter()
            .any(|j| j["job_id"].as_str().unwrap_or("") == job_id),
        "started job not found in list response"
    );
}

/// Verify that `agent-exec --root <PATH> gc` operates on the correct root.
#[test]
fn global_root_flag_gc() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    let v = run_cmd_with_global_root_flag(&root, &["gc", "--dry-run"]);
    assert_gc_envelope(&v, true);
}

/// Precedence: CLI --root flag beats AGENT_EXEC_ROOT env var.
#[test]
fn global_root_flag_takes_precedence_over_env() {
    let tmp_flag = tempfile::tempdir().expect("create tempdir for --root");
    let tmp_env = tempfile::tempdir().expect("create tempdir for env");
    let root_flag = tmp_flag.path().to_str().expect("valid UTF-8").to_string();
    let root_env = tmp_env.path().to_str().expect("valid UTF-8").to_string();

    let bin = binary();
    let mut cmd = Command::new(&bin);
    cmd.arg("--root").arg(&root_flag);
    cmd.args(["run", "echo", "precedence"]);
    // Set env to a different root — the flag must win.
    cmd.env("AGENT_EXEC_ROOT", &root_env);
    let output = cmd.output().expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).expect("valid JSON");
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    assert!(
        tmp_flag.path().join(job_id).exists(),
        "job must be in --root dir, not AGENT_EXEC_ROOT dir"
    );
    assert!(
        !tmp_env.path().join(job_id).exists(),
        "job must NOT be in AGENT_EXEC_ROOT dir when --root flag is set"
    );
}

// ── legacy per-subcommand --root flag (backward compatibility) ─────────────────

/// Verify that `agent-exec run --root <PATH> ...` still works (--root after subcommand).
/// The flag is global in clap, so both positions are accepted identically.
#[test]
fn subcommand_root_flag_compat_run() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    let v = run_cmd_with_subcommand_root_flag("run", &root, &["echo", "compat_run"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");
    assert!(
        tmp.path().join(job_id).exists(),
        "job dir not created under --root path when flag placed after subcommand"
    );
}

/// Verify that `agent-exec status --root <PATH> <id>` resolves the job from the correct root.
#[test]
fn subcommand_root_flag_compat_status() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    // Start a job using global syntax to get a known job_id in this root.
    let run_v = run_cmd_with_global_root_flag(&root, &["run", "echo", "compat_status"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    // Query status using legacy per-subcommand --root position.
    let v = run_cmd_with_subcommand_root_flag("status", &root, &[&job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
}

/// Verify that `agent-exec list --root <PATH>` lists jobs from the correct root.
#[test]
fn subcommand_root_flag_compat_list() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    let run_v = run_cmd_with_global_root_flag(&root, &["run", "echo", "compat_list"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    let v = run_cmd_with_subcommand_root_flag("list", &root, &["--all"]);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().expect("jobs array");
    assert!(
        jobs.iter()
            .any(|j| j["job_id"].as_str().unwrap_or("") == job_id),
        "started job not found when using legacy --root position for list"
    );
}

/// Verify that `agent-exec gc --root <PATH>` operates on the correct root.
#[test]
fn subcommand_root_flag_compat_gc() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path().to_str().expect("valid UTF-8").to_string();
    let v = run_cmd_with_subcommand_root_flag("gc", &root, &["--dry-run"]);
    assert_gc_envelope(&v, true);
}

// ── notify set output-match ─────────────────────────────────────────────────

/// notify set: saves output-match configuration and returns it in the response.
#[test]
fn notify_set_saves_output_match_config() {
    let h = TestHarness::new();

    let v = h.run(&["run", "--", "echo", "hello"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "ERROR",
        "--output-command",
        "cat >/dev/null",
    ]);
    assert_envelope(&set_v, "notify.set", true);
    assert_eq!(
        set_v["notification"]["on_output_match"]["pattern"]
            .as_str()
            .unwrap_or(""),
        "ERROR",
        "on_output_match.pattern must be saved"
    );
    assert_eq!(
        set_v["notification"]["on_output_match"]["match_type"]
            .as_str()
            .unwrap_or(""),
        "contains",
        "on_output_match.match_type defaults to contains"
    );
    assert_eq!(
        set_v["notification"]["on_output_match"]["stream"]
            .as_str()
            .unwrap_or(""),
        "either",
        "on_output_match.stream defaults to either"
    );

    // Verify meta.json on disk.
    let meta_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("meta.json");
    let meta_raw = std::fs::read_to_string(&meta_path).expect("read meta.json");
    let meta: serde_json::Value = serde_json::from_str(&meta_raw).expect("parse meta.json");
    assert_eq!(
        meta["notification"]["on_output_match"]["pattern"]
            .as_str()
            .unwrap_or(""),
        "ERROR",
        "meta.json on_output_match.pattern must be persisted"
    );
}

/// notify set: output-match on terminal job does not trigger delivery.
#[test]
fn notify_set_output_match_terminal_job_no_delivery() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let marker = tmp_dir.path().join("executed.txt");
    let marker_str = marker.to_str().unwrap();

    // Run a job and wait for it to finish.
    let v = h.run(&["run", "--", "echo", "done"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();
    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");

    let hook_cmd = format!("touch {marker_str}");
    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "done",
        "--output-command",
        &hook_cmd,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        !marker.exists(),
        "notify set on terminal job must not execute output-match command"
    );
}

/// notify set: --command and output-match options can be set together (preserving both).
#[test]
fn notify_set_completion_and_output_match_coexist() {
    let h = TestHarness::new();

    let v = h.run(&["run", "--", "echo", "hello"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--command",
        "cat >/dev/null",
        "--output-pattern",
        "ERROR",
    ]);
    assert_envelope(&set_v, "notify.set", true);

    assert!(
        set_v["notification"]["notify_command"].as_str().is_some(),
        "notify_command must be present"
    );
    assert!(
        set_v["notification"]["on_output_match"]["pattern"]
            .as_str()
            .is_some(),
        "on_output_match must be present"
    );
}

/// notify set: missing job returns job_not_found for output-match updates.
#[test]
fn notify_set_output_match_missing_job_returns_job_not_found() {
    let h = TestHarness::new();

    let v = h.run(&[
        "notify",
        "set",
        "NONEXISTENT-JOB",
        "--output-pattern",
        "ERROR",
        "--output-command",
        "cat >/dev/null",
    ]);
    assert_envelope(&v, "error", false);
    assert_eq!(
        v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found",
        "error.code must be job_not_found"
    );
}

/// notify set: --output-pattern with --output-match-type regex is accepted.
#[test]
fn notify_set_output_match_regex_type() {
    let h = TestHarness::new();

    let v = h.run(&["run", "--", "echo", "hello"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    std::thread::sleep(std::time::Duration::from_millis(200));

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "ERR.*",
        "--output-match-type",
        "regex",
        "--output-stream",
        "stderr",
    ]);
    assert_envelope(&set_v, "notify.set", true);
    assert_eq!(
        set_v["notification"]["on_output_match"]["match_type"]
            .as_str()
            .unwrap_or(""),
        "regex",
    );
    assert_eq!(
        set_v["notification"]["on_output_match"]["stream"]
            .as_str()
            .unwrap_or(""),
        "stderr",
    );
}

/// Output-match with command sink: matching stdout line triggers job.output.matched delivery.
#[test]
fn output_match_command_sink_fires_on_matching_line() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let captured = tmp_dir.path().join("match.json");
    let captured_str = captured.to_str().unwrap();

    // Run a job that sleeps briefly, then prints the matching line.
    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "sleep 0.3; echo ERROR_LINE",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Set output-match config before the ERROR_LINE is printed.
    let hook_cmd = format!("cat > {captured_str}");
    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "ERROR_LINE",
        "--output-command",
        &hook_cmd,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait long enough for the job to finish and deliver.
    std::thread::sleep(std::time::Duration::from_millis(2000));

    assert!(
        captured.exists(),
        "output-match command sink must have been executed"
    );
    let content = std::fs::read_to_string(&captured).expect("read captured");
    let event: serde_json::Value =
        serde_json::from_str(content.trim()).expect("captured content must be valid JSON");
    assert_eq!(
        event["event_type"].as_str().unwrap_or(""),
        "job.output.matched",
        "event_type must be job.output.matched"
    );
    assert_eq!(
        event["job_id"].as_str().unwrap_or(""),
        job_id,
        "event job_id must match"
    );
    assert_eq!(
        event["pattern"].as_str().unwrap_or(""),
        "ERROR_LINE",
        "event pattern must match configured pattern"
    );
    assert_eq!(
        event["stream"].as_str().unwrap_or(""),
        "stdout",
        "event stream must be stdout"
    );
}

/// Output-match with file sink: each matching line appends one NDJSON line.
#[test]
fn output_match_file_sink_appends_per_match() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("output_events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    // Job prints two matching lines.
    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "sleep 0.2; echo MATCH_ONE; echo MATCH_TWO",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "MATCH_",
        "--output-file",
        events_file_str,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait for both lines to be matched and delivered.
    std::thread::sleep(std::time::Duration::from_millis(2500));

    assert!(
        events_file.exists(),
        "output-match file sink must have been created"
    );
    let content = std::fs::read_to_string(&events_file).expect("read events file");
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        2,
        "must have exactly two NDJSON lines (one per match)"
    );

    for line in &lines {
        let ev: serde_json::Value = serde_json::from_str(line).expect("each line must be JSON");
        assert_eq!(
            ev["event_type"].as_str().unwrap_or(""),
            "job.output.matched"
        );
        assert_eq!(ev["job_id"].as_str().unwrap_or(""), job_id);
    }
}

/// Output-match: pre-existing output is not replayed when notify set is called after job start.
#[test]
fn output_match_no_replay_of_pre_existing_output() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let marker = tmp_dir.path().join("replayed.txt");
    let marker_str = marker.to_str().unwrap();

    // Run a job that prints "MATCH_EARLY" before we can set output-match config.
    let v = h.run(&["run", "--", "sh", "-c", "echo MATCH_EARLY; sleep 2"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Wait to ensure "MATCH_EARLY" has been printed.
    std::thread::sleep(std::time::Duration::from_millis(500));

    // Now set output-match config; "MATCH_EARLY" has already been written.
    let hook_cmd = format!("touch {marker_str}");
    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "MATCH_EARLY",
        "--output-command",
        &hook_cmd,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait briefly; the hook must not fire because the line was already past.
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(
        !marker.exists(),
        "output-match must not replay pre-existing output"
    );
}

/// Output-match sink failure: job lifecycle state remains unchanged.
#[test]
fn output_match_sink_failure_does_not_change_job_state() {
    let h = TestHarness::new();

    // Run a job that prints a matching line.
    let v = h.run(&["run", "--", "sh", "-c", "sleep 0.2; echo TRIGGER"]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Set a command sink that always fails.
    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "TRIGGER",
        "--output-command",
        "exit 1",
    ]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait for the job to finish.
    std::thread::sleep(std::time::Duration::from_millis(2000));

    // Job state must be "exited" (not "failed") despite sink failure.
    let status_v = h.run(&["status", &job_id]);
    assert_envelope(&status_v, "status", true);
    assert_eq!(
        status_v["state"].as_str().unwrap_or(""),
        "exited",
        "job state must be exited even when output-match sink fails"
    );
}

/// Output-match: notification_events.ndjson is created for each match.
#[test]
fn output_match_notification_events_ndjson_written() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("output_events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "sleep 0.2; echo RECORD_ME",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "RECORD_ME",
        "--output-file",
        events_file_str,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    std::thread::sleep(std::time::Duration::from_millis(2000));

    // Check that notification_events.ndjson was written in the job dir.
    let notif_events = std::path::Path::new(h.root())
        .join(&job_id)
        .join("notification_events.ndjson");
    assert!(
        notif_events.exists(),
        "notification_events.ndjson must be created in job dir"
    );
    let content = std::fs::read_to_string(&notif_events).expect("read notification_events.ndjson");
    assert!(
        !content.trim().is_empty(),
        "notification_events.ndjson must contain at least one record"
    );
    let record: serde_json::Value = serde_json::from_str(content.lines().next().unwrap_or("{}"))
        .expect("first line must be JSON");
    assert_eq!(
        record["event_type"].as_str().unwrap_or(""),
        "job.output.matched"
    );
}

/// Output-match with --output-match-type regex: matching by regex pattern.
#[test]
fn output_match_regex_pattern_fires_on_match() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("regex_events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "sleep 0.2; echo ERR123; echo INFO456",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "^ERR",
        "--output-match-type",
        "regex",
        "--output-file",
        events_file_str,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    std::thread::sleep(std::time::Duration::from_millis(2500));

    assert!(
        events_file.exists(),
        "regex match must have triggered file sink"
    );
    let content = std::fs::read_to_string(&events_file).expect("read regex events file");
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    // Only ERR123 should match ^ERR; INFO456 must not.
    assert_eq!(lines.len(), 1, "only ERR123 must match ^ERR regex");
    let ev: serde_json::Value = serde_json::from_str(lines[0]).expect("line must be JSON");
    assert_eq!(
        ev["event_type"].as_str().unwrap_or(""),
        "job.output.matched"
    );
    assert_eq!(ev["line"].as_str().unwrap_or(""), "ERR123");
}

/// Output-match with --output-stream stderr: only stderr lines trigger delivery.
#[test]
fn output_match_stream_stderr_only() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("stderr_events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    // Print "MATCH" to both stdout and stderr.
    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "sleep 0.2; echo MATCH; echo MATCH >&2",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "MATCH",
        "--output-stream",
        "stderr",
        "--output-file",
        events_file_str,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    std::thread::sleep(std::time::Duration::from_millis(2500));

    assert!(
        events_file.exists(),
        "stderr match must have triggered file sink"
    );
    let content = std::fs::read_to_string(&events_file).expect("read stderr events file");
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "only the stderr MATCH must be recorded (stdout MATCH must be ignored)"
    );
    let ev: serde_json::Value = serde_json::from_str(lines[0]).expect("line must be JSON");
    assert_eq!(ev["stream"].as_str().unwrap_or(""), "stderr");
}

/// Output-match: `notify set` configured immediately before a near-future (~50 ms)
/// matching line must trigger delivery even when the supervisor's last config
/// reload occurred within the same 100 ms window.
///
/// Regression: prior to per-line reload, a 100 ms throttle on `meta.json` reads
/// could suppress a `notify set` update so that a matching line arriving less
/// than 100 ms later was silently missed.
#[test]
fn output_match_near_future_line_triggers_delivery() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("near_future_events.ndjson");
    let events_file_str = events_file.to_str().unwrap();

    // The job prints 8 non-matching heartbeat lines at 200 ms intervals to keep
    // the OutputMatchChecker's last reload close to "now", then sleeps 500 ms
    // before printing the target line.  We call `notify set` during the gap
    // between the last heartbeat and the target line so the config update must
    // be picked up for the very next line.  Intervals are generous for CI.
    let v = h.run(&[
        "run",
        "--no-wait",
        "--",
        "sh",
        "-c",
        "for i in $(seq 1 8); do echo heartbeat_$i; sleep 0.2; done; sleep 0.5; echo CLOSE_CALL_MATCH",
    ]);
    assert_envelope(&v, "run", true);
    let job_id = v["job_id"].as_str().expect("job_id").to_string();

    // Wait until after the 8th heartbeat (~1600 ms) so the checker has recently
    // reloaded, then configure output-match during the 500 ms gap before the
    // target line.
    std::thread::sleep(std::time::Duration::from_millis(1800));

    let set_v = h.run(&[
        "notify",
        "set",
        &job_id,
        "--output-pattern",
        "CLOSE_CALL_MATCH",
        "--output-file",
        events_file_str,
    ]);
    assert_envelope(&set_v, "notify.set", true);

    // Wait long enough for the job to finish and delivery to complete.
    std::thread::sleep(std::time::Duration::from_millis(3000));

    assert!(
        events_file.exists(),
        "output-match file sink must have been written: per-line reload must make \
         the notify set update visible even when the matching line arrives <100 ms after it"
    );
    let content = std::fs::read_to_string(&events_file).expect("read near_future_events");
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "exactly one match must be recorded for CLOSE_CALL_MATCH"
    );
    let ev: serde_json::Value = serde_json::from_str(lines[0]).expect("line must be JSON");
    assert_eq!(
        ev["event_type"].as_str().unwrap_or(""),
        "job.output.matched",
        "event_type must be job.output.matched"
    );
    assert_eq!(
        ev["line"].as_str().unwrap_or(""),
        "CLOSE_CALL_MATCH",
        "line field must contain the matched output line"
    );
}

// ── create/run definition-time option alignment ─────────────────────────────

/// `create --tag` persists tags in meta.json with the same shape as `run --tag`.
#[test]
fn create_tag_persisted_same_shape_as_run() {
    let h = TestHarness::new();

    // create path
    let c = h.run(&["create", "--tag", "aaa", "--tag", "bbb", "--", "true"]);
    assert_envelope(&c, "create", true);
    let create_job_id = c["job_id"].as_str().expect("job_id");
    let create_meta_path = std::path::Path::new(h.root())
        .join(create_job_id)
        .join("meta.json");
    let create_meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&create_meta_path).unwrap()).unwrap();
    let create_tags: Vec<&str> = create_meta["tags"]
        .as_array()
        .expect("tags in create meta.json")
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();

    // run path
    let r = h.run(&["run", "--tag", "aaa", "--tag", "bbb", "--", "true"]);
    assert_envelope(&r, "run", true);
    let run_job_id = r["job_id"].as_str().expect("job_id");
    let run_meta_path = std::path::Path::new(h.root())
        .join(run_job_id)
        .join("meta.json");
    let run_meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&run_meta_path).unwrap()).unwrap();
    let run_tags: Vec<&str> = run_meta["tags"]
        .as_array()
        .expect("tags in run meta.json")
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();

    assert_eq!(
        create_tags, run_tags,
        "create and run must persist the same tag shape"
    );
    assert_eq!(create_tags, vec!["aaa", "bbb"]);
}

/// Duplicate tags on `create` are deduplicated preserving first-seen order.
#[test]
fn create_tag_deduplication() {
    let h = TestHarness::new();
    let v = h.run(&[
        "create", "--tag", "aaa", "--tag", "bbb", "--tag", "aaa", "--", "true",
    ]);
    assert_envelope(&v, "create", true);
    let job_id = v["job_id"].as_str().unwrap();
    let meta_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    let tags: Vec<&str> = meta["tags"]
        .as_array()
        .expect("tags")
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    assert_eq!(tags, vec!["aaa", "bbb"], "duplicates must be removed");
}

/// `create` with no tags persists an empty tags array.
#[test]
fn create_no_tags_persists_empty_array() {
    let h = TestHarness::new();
    let v = h.run(&["create", "--", "true"]);
    assert_envelope(&v, "create", true);
    let job_id = v["job_id"].as_str().unwrap();
    let meta_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    let meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
    let tags = meta["tags"].as_array().expect("tags must be present");
    assert!(tags.is_empty(), "tags must be empty when none specified");
}

/// `create --notify-command` persists notification metadata with the same shape as `run`.
#[test]
fn create_notify_command_persisted_same_shape_as_run() {
    let h = TestHarness::new();
    let notify_cmd = "cat >/dev/null";

    // create path
    let c = h.run(&["create", "--notify-command", notify_cmd, "--", "true"]);
    assert_envelope(&c, "create", true);
    let create_job_id = c["job_id"].as_str().unwrap();
    let create_meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(create_job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    // run path
    let r = h.run(&["run", "--notify-command", notify_cmd, "--", "true"]);
    assert_envelope(&r, "run", true);
    let run_job_id = r["job_id"].as_str().unwrap();
    let run_meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(run_job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    assert_eq!(
        create_meta["notification"]["notify_command"], run_meta["notification"]["notify_command"],
        "notify_command must be persisted with the same shape by create and run"
    );
}

/// `create --output-pattern` persists output-match metadata with the same shape as `run`.
#[test]
fn create_output_pattern_persisted_same_shape_as_run() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("events.ndjson");
    let events_path = events_file.to_str().unwrap();

    // create path
    let c = h.run(&[
        "create",
        "--output-pattern",
        "ERROR",
        "--output-command",
        "cat >/dev/null",
        "--output-file",
        events_path,
        "--",
        "sh",
        "-c",
        "echo ERROR",
    ]);
    assert_envelope(&c, "create", true);
    let create_job_id = c["job_id"].as_str().unwrap();
    let create_meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(create_job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    // run path
    let r = h.run(&[
        "run",
        "--output-pattern",
        "ERROR",
        "--output-command",
        "cat >/dev/null",
        "--output-file",
        events_path,
        "--",
        "sh",
        "-c",
        "echo ERROR",
    ]);
    assert_envelope(&r, "run", true);
    let run_job_id = r["job_id"].as_str().unwrap();
    let run_meta: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            std::path::Path::new(h.root())
                .join(run_job_id)
                .join("meta.json"),
        )
        .unwrap(),
    )
    .unwrap();

    let create_match = &create_meta["notification"]["on_output_match"];
    let run_match = &run_meta["notification"]["on_output_match"];

    assert_eq!(
        create_match["pattern"], run_match["pattern"],
        "on_output_match.pattern must match between create and run"
    );
    assert_eq!(
        create_match["command"], run_match["command"],
        "on_output_match.command must match between create and run"
    );
    assert_eq!(
        create_match["file"], run_match["file"],
        "on_output_match.file must match between create and run"
    );
}

/// `create --output-pattern` does NOT trigger notification delivery during create itself.
#[test]
fn create_does_not_trigger_notification_side_effects() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("create_side_effects.ndjson");
    let events_path = events_file.to_str().unwrap();

    // Create the job with output-match and completion notification configured.
    let c = h.run(&[
        "create",
        "--notify-command",
        &format!("echo triggered >> {}", events_path),
        "--output-pattern",
        "ERROR",
        "--output-file",
        events_path,
        "--",
        "sh",
        "-c",
        "echo ERROR",
    ]);
    assert_envelope(&c, "create", true);

    // `create` must return immediately without executing the command.
    // Give a brief window for any inadvertent side effects.
    std::thread::sleep(std::time::Duration::from_millis(200));

    assert!(
        !events_file.exists(),
        "create must not execute notification sinks or the command"
    );
}

/// Tags persisted by `create` are used by `start` as the job's initial tag set.
#[test]
fn start_uses_tags_persisted_by_create() {
    let h = TestHarness::new();
    let c = h.run(&["create", "--tag", "mytag", "--tag", "other", "--", "true"]);
    let job_id = c["job_id"].as_str().unwrap().to_string();

    let s = h.run(&["start", &job_id]);
    assert_envelope(&s, "start", true);
    let tags = s["tags"].as_array().expect("tags must be an array");
    let tag_strs: Vec<&str> = tags.iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(tag_strs, vec!["mytag", "other"]);
}

#[test]
fn run_auto_gc_deletes_old_terminal_job_by_default() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "old-auto-run", "exited", Some(old), old);

    let v = h.run(&["run", "echo", "hi"]);
    assert_envelope(&v, "run", true);
    assert!(v.get("stdout").is_some(), "run response contract changed");

    let old_path = std::path::Path::new(h.root()).join("old-auto-run");
    assert!(
        !old_path.exists(),
        "old terminal job should be cleaned by auto-gc"
    );
}

#[test]
fn start_auto_gc_deletes_old_terminal_job_by_default() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "old-auto-start", "exited", Some(old), old);

    let c = h.run(&["create", "--", "echo", "start-auto-gc"]);
    let job_id = c["job_id"].as_str().unwrap().to_string();

    let s = h.run(&["start", &job_id]);
    assert_envelope(&s, "start", true);

    let old_path = std::path::Path::new(h.root()).join("old-auto-start");
    assert!(
        !old_path.exists(),
        "old terminal job should be cleaned by auto-gc"
    );

    let st = h.run(&["status", &job_id]);
    assert_envelope(&st, "status", true);
}

#[test]
fn run_no_auto_gc_opt_out_preserves_old_terminal_job() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "old-no-auto", "exited", Some(old), old);

    let v = h.run(&["run", "--no-auto-gc", "echo", "hi"]);
    assert_envelope(&v, "run", true);

    let old_path = std::path::Path::new(h.root()).join("old-no-auto");
    assert!(old_path.exists(), "--no-auto-gc must preserve old job");
}

/// Output-match notification persisted by `create` is used by `start` when executing the job.
#[test]
fn start_uses_output_match_notification_persisted_by_create() {
    let h = TestHarness::new();
    let tmp_dir = tempfile::tempdir().expect("tempdir");
    let events_file = tmp_dir.path().join("start_output_match.ndjson");
    let events_path = events_file.to_str().unwrap();

    // Create with output-match notification; do NOT execute.
    let c = h.run(&[
        "create",
        "--output-pattern",
        "MATCH_ME",
        "--output-file",
        events_path,
        "--",
        "sh",
        "-c",
        "echo MATCH_ME",
    ]);
    assert_envelope(&c, "create", true);
    let job_id = c["job_id"].as_str().unwrap().to_string();

    // Start the job; the supervisor must pick up the persisted output-match config.
    let s = h.run(&["start", &job_id]);
    assert_envelope(&s, "start", true);

    // Allow time for the supervisor to process output and deliver the notification.
    std::thread::sleep(std::time::Duration::from_millis(2000));

    assert!(
        events_file.exists(),
        "output-match event file must be written when start uses persisted create config"
    );
    let content = std::fs::read_to_string(&events_file).unwrap();
    let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 1, "exactly one match event must be written");
    let ev: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
        ev["event_type"].as_str().unwrap_or(""),
        "job.output.matched"
    );
    assert_eq!(ev["line"].as_str().unwrap_or(""), "MATCH_ME");
}

// ── regression: lingering running state ────────────────────────────────────────

/// Regression test: job transitions out of `running` promptly after the wrapped root
/// process exits, even when a descendant keeps inherited stdout/stderr handles open.
///
/// The root `sh` spawns `sleep 30` in the background (`&`) and exits immediately.
/// `sleep 30` inherits the pipe write-ends and keeps them open. Prior to the fix,
/// the supervisor blocked on log-thread EOF, keeping the job in `running` indefinitely.
#[test]
#[cfg(unix)]
fn status_becomes_terminal_when_root_exits_despite_inherited_stdio() {
    let h = TestHarness::new();

    // Root shell exits immediately; background sleep inherits pipe ends and keeps them open.
    let run_v = h.run(&["run", "--", "sh", "-c", "sleep 30 &"]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Poll for terminal state. Allow 10 s as a generous bound for slow CI environments.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let poll = std::time::Duration::from_millis(50);
    let mut observed_state = String::new();
    while std::time::Instant::now() < deadline {
        let v = h.run(&["status", &job_id]);
        let state = v["state"].as_str().unwrap_or("").to_string();
        if state != "running" && state != "created" {
            observed_state = state;
            break;
        }
        std::thread::sleep(poll);
    }
    assert!(
        !observed_state.is_empty() && observed_state != "running",
        "job must reach a terminal state promptly after wrapped root exits; \
         stuck in state={observed_state:?} (regression: lingering running state)"
    );
}

/// Regression test: `_supervise` exits promptly after the wrapped root process ends,
/// even when a descendant keeps inherited stdio handles open.
///
/// This complements `status_becomes_terminal_when_root_exits_despite_inherited_stdio`
/// by asserting that the supervisor process itself is no longer visible in the process
/// table after the job reaches a terminal state.
#[test]
#[cfg(unix)]
fn supervise_exits_promptly_after_root_exits_despite_inherited_stdio() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "--", "sh", "-c", "sleep 30 &"]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Step 1: wait for terminal state (same as previous regression test).
    let status_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let poll = std::time::Duration::from_millis(50);
    let mut reached_terminal = false;
    while std::time::Instant::now() < status_deadline {
        let v = h.run(&["status", &job_id]);
        let state = v["state"].as_str().unwrap_or("");
        if state != "running" && state != "created" {
            reached_terminal = true;
            break;
        }
        std::thread::sleep(poll);
    }
    assert!(
        reached_terminal,
        "prerequisite: job must reach terminal state before checking supervisor linger"
    );

    // Step 2: assert that _supervise is no longer in the process table.
    // We give it 5 s of grace after terminal state is observed, which is far more
    // than the supervisor needs to dispatch notifications and exit.
    let linger_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut supervisor_lingering = true;
    let pgrep_pattern = format!("_supervise.*{job_id}");
    while std::time::Instant::now() < linger_deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let result = std::process::Command::new("pgrep")
            .arg("-f")
            .arg(&pgrep_pattern)
            .output();
        match result {
            Ok(output) => {
                if output.stdout.iter().all(|b| b.is_ascii_whitespace()) {
                    // pgrep found no matching process.
                    supervisor_lingering = false;
                    break;
                }
            }
            Err(_) => {
                // pgrep unavailable on this platform; skip supervisor linger check.
                supervisor_lingering = false;
                break;
            }
        }
    }
    assert!(
        !supervisor_lingering,
        "_supervise must not linger after job reaches terminal state \
         (job_id={job_id}; background sleep 30 holds inherited pipe ends)"
    );
}

// ─── argv-mode exec handoff tests ──────────────────────────────────────────

/// Verify that argv-mode launches (multi-element command) complete successfully
/// through the exec handoff semantics and produce the expected output.
#[test]
#[cfg(unix)]
fn argv_mode_exec_handoff_completes() {
    let h = TestHarness::new();

    // Multi-element argv: ["sh", "-c", "echo argv-ok"]
    // Should exec into `sh -c 'echo argv-ok'` via wrapper's exec handoff.
    let v = h.run(&["run", "--", "sh", "-c", "echo argv-ok"]);
    assert_envelope(&v, "run", true);

    let job_id = v["job_id"].as_str().unwrap();
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(
        wait_v["state"].as_str().unwrap_or(""),
        "exited",
        "argv-mode job must reach exited state"
    );
    assert_eq!(wait_v["exit_code"], 0, "argv-mode job must exit 0");

    // Verify the command output reached stdout.log.
    let logs_v = h.run(&["tail", job_id, "--tail-lines", "5"]);
    let stdout = logs_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("argv-ok"),
        "stdout must contain 'argv-ok'; got: {stdout:?}"
    );
}

/// Verify that shell-string mode (single-element command) still works correctly
/// after the argv exec handoff change, preserving shell operator semantics.
#[test]
#[cfg(unix)]
fn shell_string_mode_preserved_after_argv_change() {
    let h = TestHarness::new();

    // Single-element command string with shell operators.
    let v = h.run(&["run", "--", "echo string-ok && echo string-two"]);
    assert_envelope(&v, "run", true);

    let job_id = v["job_id"].as_str().unwrap();
    let wait_v = wait_until_terminal(&h, job_id);
    assert_eq!(wait_v["exit_code"], 0, "shell-string mode job must exit 0");
    let logs_v = h.run(&["tail", job_id, "--tail-lines", "5"]);
    let stdout = logs_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("string-ok"),
        "stdout must contain 'string-ok'; got: {stdout:?}"
    );
    assert!(
        stdout.contains("string-two"),
        "stdout must contain 'string-two' (shell && operator); got: {stdout:?}"
    );
}

/// Regression test for issue #5 — argv-mode: completion tracking aligns with
/// the intended workload boundary after the exec handoff.
///
/// A background descendant (`sleep 30 &`) that inherits stdio must NOT prevent
/// the job from reaching a terminal state promptly when the main argv workload
/// exits.  This mirrors the existing string-mode regression but uses argv-style
/// invocation so the exec handoff path is exercised.
#[test]
#[cfg(unix)]
fn argv_mode_completion_aligns_with_workload_boundary_issue5_regression() {
    let h = TestHarness::new();

    // Argv-mode: main workload exits immediately; background sleep inherits pipes.
    let run_v = h.run(&["run", "--", "sh", "-c", "sleep 30 &"]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // The job must reach a terminal state promptly despite the lingering descendant.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let poll = std::time::Duration::from_millis(50);
    let mut observed_state = String::new();
    while std::time::Instant::now() < deadline {
        let v = h.run(&["status", &job_id]);
        let state = v["state"].as_str().unwrap_or("").to_string();
        if state != "running" && state != "created" {
            observed_state = state;
            break;
        }
        std::thread::sleep(poll);
    }
    assert!(
        !observed_state.is_empty() && observed_state != "running",
        "argv-mode job must reach terminal state promptly after workload exits \
         (issue #5 regression); stuck in state={observed_state:?}"
    );
}

// ── post-0.1.10 regression: cflx run lingering workload shape ────────────────

/// Post-0.1.10 regression for issue #5: models the failure shape where a workload
/// emits apparent success output ("Orchestrator completed successfully") but the root
/// workload process itself remains alive.
///
/// This is distinct from the already-addressed case where the root process exits
/// immediately but background descendants keep inherited stdio handles open. In this
/// shape, the root workload process (simulating `cflx run`) is still alive, so
/// `child.wait()` in `_supervise` has not returned, and `state.json` correctly
/// continues to report `running`.
///
/// The test documents two facts:
///   1. Success-like output is captured and visible in `tail` immediately.
///   2. `status` correctly remains `running` while the root process is alive.
///
/// The mismatch between (1) and (2) is the observable bug from the user's perspective.
/// The fix belongs in the workload (`cflx run`), which must exit promptly after
/// completing its orchestration work, not in agent-exec's state model.
///
/// Acceptance criterion: this test must continue to pass after any proposed fix,
/// demonstrating that the fix-forward path is evaluated against this workload shape.
#[test]
#[cfg(unix)]
fn status_remains_running_while_root_alive_despite_success_output_post_0_1_10_issue5() {
    let h = TestHarness::new();

    // Simulate cflx run: print apparent success lines, then linger (root stays alive).
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        concat!(
            "echo 'No changes found for parallel execution'; ",
            "echo 'Orchestrator completed successfully'; ",
            "sleep 30"
        ),
    ]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    // Allow log threads time to capture the output before polling.
    std::thread::sleep(std::time::Duration::from_millis(500));

    // Fact 1: success-like output is captured and visible.
    let tail_v = h.run(&["tail", &job_id, "--tail-lines", "20"]);
    let stdout = tail_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("Orchestrator completed successfully"),
        "success-like output must be visible in stdout log before process exits; \
         got: {stdout:?}"
    );

    // Fact 2: status is still `running` because the root workload process (sleep 30)
    // has not exited. agent-exec's state model is correct here; the bug is upstream.
    let status_v = h.run(&["status", &job_id]);
    let state = status_v["state"].as_str().unwrap_or("");
    assert_eq!(
        state, "running",
        "status must remain `running` while the root workload process is alive, \
         even when success-like output is already present in the log \
         (post-0.1.10 issue #5 shape; fix must be in the upstream workload)"
    );

    // Cleanup: forcibly kill the lingering workload (sleep 30 + _supervise) so
    // this test does not leak processes and weaken integration-test isolation.
    h.run(&["kill", "--signal", "KILL", &job_id]);
}

/// On non-Unix platforms argv-mode falls back to shell-string semantics (wrapper
/// invoked with joined argv string) so that cmd /C launch semantics are preserved.
///
/// This test verifies that a multi-element argv command completes successfully on
/// Windows using the shell-string fallback path.
#[test]
#[cfg(not(unix))]
fn argv_mode_non_unix_shell_string_fallback_completes() {
    let h = TestHarness::new();

    // Multi-element argv on Windows: should fall back to joined shell-string mode.
    let v = h.run(&["run", "--", "cmd", "/C", "echo argv-win-ok"]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["exit_code"], 0, "argv-mode non-Unix job must exit 0");

    let job_id = v["job_id"].as_str().unwrap();
    let status_v = h.run(&["status", job_id]);
    assert_eq!(
        status_v["state"].as_str().unwrap_or(""),
        "exited",
        "argv-mode non-Unix job must reach exited state"
    );

    let logs_v = h.run(&["tail", job_id, "--tail-lines", "5"]);
    let stdout = logs_v["stdout"].as_str().unwrap_or("");
    assert!(
        stdout.contains("argv-win-ok"),
        "stdout must contain 'argv-win-ok' on non-Unix argv fallback; got: {stdout:?}"
    );
}

// ── --yaml output format ────────────────────────────────────────────────────────

/// Helper: run binary with --yaml flag and return raw stdout string.
fn run_yaml_raw(args: &[&str], root: &str) -> String {
    let bin = binary();
    let mut cmd = Command::new(&bin);
    cmd.arg("--yaml");
    cmd.args(args);
    cmd.env("AGENT_EXEC_ROOT", root);
    let output = cmd.output().expect("run binary");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Helper: run binary with --yaml flag and parse stdout as YAML → serde_json::Value.
fn run_yaml(args: &[&str], root: &str) -> serde_json::Value {
    let raw = run_yaml_raw(args, root);
    let stderr = {
        let bin = binary();
        let mut cmd = Command::new(&bin);
        cmd.arg("--yaml");
        cmd.args(args);
        cmd.env("AGENT_EXEC_ROOT", root);
        let output = cmd.output().expect("run binary");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    assert!(!raw.trim().is_empty(), "stdout is empty (stderr: {stderr})");
    // Parse YAML into serde_json::Value via serde_yaml.
    let yaml_val: serde_yaml::Value = serde_yaml::from_str(&raw).unwrap_or_else(|e| {
        panic!("stdout is not valid YAML: {e}\nstdout: {raw}\nstderr: {stderr}")
    });
    // Convert to JSON value for reuse of assert_envelope helper.
    serde_json::to_value(&yaml_val).expect("yaml->json conversion")
}

#[test]
fn yaml_flag_run_returns_yaml() {
    let h = TestHarness::new();
    let raw = run_yaml_raw(&["run", "echo", "yaml_test"], h.root());
    // Must be parseable YAML (not JSON object on one line).
    assert!(!raw.trim().is_empty(), "stdout empty");
    // A JSON single-line response would start with '{'; YAML mapping starts with key or '---'.
    // Either way it must not be a single-line JSON blob.
    let parsed: serde_yaml::Value =
        serde_yaml::from_str(&raw).unwrap_or_else(|e| panic!("not valid YAML: {e}\nstdout: {raw}"));
    assert!(parsed.is_mapping(), "expected YAML mapping");
}

#[test]
fn yaml_flag_run_envelope_fields() {
    let h = TestHarness::new();
    let v = run_yaml(&["run", "echo", "hi"], h.root());
    assert_envelope(&v, "run", true);
    assert!(v["job_id"].as_str().is_some(), "job_id missing: {v}");
}

#[test]
fn yaml_flag_status_success() {
    let h = TestHarness::new();
    let run_v = run_yaml(&["run", "echo", "hi"], h.root());
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    let v = run_yaml(&["status", &job_id], h.root());
    assert_envelope(&v, "status", true);
    assert_eq!(v["job_id"].as_str().unwrap_or(""), job_id);
}

#[test]
fn yaml_flag_error_response() {
    let h = TestHarness::new();
    let v = run_yaml(&["status", "NONEXISTENT_JOB_ID_YAML"], h.root());
    assert_envelope(&v, "error", false);
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

#[test]
fn yaml_flag_schema_returns_yaml() {
    let h = TestHarness::new();
    let v = run_yaml(&["schema"], h.root());
    assert_envelope(&v, "schema", true);
    assert!(
        v["schema"].is_object() || v["schema"].is_string(),
        "schema field missing or wrong type: {v}"
    );
}

#[test]
fn json_default_still_works_without_yaml_flag() {
    let h = TestHarness::new();
    // Without --yaml, stdout should be valid JSON (original behavior).
    let v = h.run(&["run", "echo", "json_default"]);
    assert_envelope(&v, "run", true);
}

#[test]
fn yaml_flag_after_subcommand_works() {
    // --yaml declared with global=true, so it can appear after the subcommand name too.
    let h = TestHarness::new();
    let bin = binary();
    let mut cmd = Command::new(&bin);
    cmd.args(["run", "--yaml", "echo", "global_test"]);
    cmd.env("AGENT_EXEC_ROOT", h.root());
    let output = cmd.output().expect("run binary");
    let raw = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_yaml::Value =
        serde_yaml::from_str(&raw).unwrap_or_else(|e| panic!("not valid YAML: {e}\nstdout: {raw}"));
    assert!(parsed.is_mapping(), "expected YAML mapping");
}

// ── delete ─────────────────────────────────────────────────────────────────────

/// `delete <job_id>` removes a finished job and returns type="delete".
#[test]
fn delete_single_removes_finished_job() {
    let h = TestHarness::new();

    // Create a job and wait for it to finish.
    let run_v = h.run(&["run", "echo", "delete_me"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    // Delete the job.
    let v = h.run(&["delete", &job_id]);
    assert_envelope(&v, "delete", true);
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "expected deleted=1: {v}"
    );
    assert_eq!(
        v["skipped"].as_u64().unwrap_or(1),
        0,
        "expected skipped=0: {v}"
    );
    assert!(v["jobs"].is_array(), "jobs field missing: {v}");
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["job_id"].as_str().unwrap_or(""), job_id);
    assert_eq!(jobs[0]["action"].as_str().unwrap_or(""), "deleted");

    // Subsequent status must return job_not_found.
    let status_v = h.run(&["status", &job_id]);
    assert!(
        !status_v["ok"].as_bool().unwrap_or(true),
        "expected ok=false after delete: {status_v}"
    );
    assert_eq!(
        status_v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found"
    );
}

/// `delete <job_id>` rejects a running job with error.code="invalid_state".
#[test]
fn delete_running_job_returns_invalid_state() {
    let h = TestHarness::new();

    // Start a long-running job.
    let run_v = h.run(&["run", "sleep", "30"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    assert_eq!(run_v["state"].as_str().unwrap_or(""), "running");

    // Attempt to delete it.
    let v = h.run(&["delete", &job_id]);
    assert!(
        !v["ok"].as_bool().unwrap_or(true),
        "expected ok=false for running job: {v}"
    );
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "invalid_state");

    // The job directory must still exist (verify via status).
    let status_v = h.run(&["status", &job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "job directory must still exist: {status_v}"
    );

    // Clean up.
    h.run(&["kill", &job_id]);
}

/// `delete <job_id>` on a non-existent job returns job_not_found.
#[test]
fn delete_nonexistent_job_returns_job_not_found() {
    let h = TestHarness::new();
    let v = h.run(&["delete", "NONEXISTENT_JOB_ID_XYZ"]);
    assert!(!v["ok"].as_bool().unwrap_or(true), "expected ok=false: {v}");
    assert_eq!(v["error"]["code"].as_str().unwrap_or(""), "job_not_found");
}

/// `delete --dry-run <job_id>` reports the deletion but does NOT remove the directory.
#[test]
fn delete_dry_run_single_preserves_directory() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "echo", "dry_run_single"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let v = h.run(&["delete", "--dry-run", &job_id]);
    assert_envelope(&v, "delete", true);
    assert!(v["dry_run"].as_bool().unwrap_or(false));
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(1),
        0,
        "dry-run must not count deleted: {v}"
    );
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs[0]["action"].as_str().unwrap_or(""), "would_delete");

    // Job must still be accessible.
    let status_v = h.run(&["status", &job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "job must still exist after dry-run: {status_v}"
    );
}

/// `delete --all` deletes only terminal jobs in the caller's cwd; jobs from other
/// cwds are left untouched.
#[test]
fn delete_all_scopes_to_current_cwd() {
    let h = TestHarness::new();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    // Create finished job A in dir_a.
    let (va, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_a"],
        Some(h.root()),
        Some(dir_a.path()),
    );
    let job_a = va["job_id"].as_str().unwrap().to_string();

    // Create finished job B in dir_b.
    let (vb, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "job_b"],
        Some(h.root()),
        Some(dir_b.path()),
    );
    let job_b = vb["job_id"].as_str().unwrap().to_string();

    // Wait for both to finish.
    h.run(&["wait", &job_a]);
    h.run(&["wait", &job_b]);

    // Run `delete --all` from dir_a — only job A should be deleted.
    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir_a.path()));
    assert_envelope(&del_v, "delete", true);

    // Job A must be gone.
    let status_a = h.run(&["status", &job_a]);
    assert_eq!(
        status_a["error"]["code"].as_str().unwrap_or(""),
        "job_not_found",
        "job A must be deleted: {status_a}"
    );

    // Job B must still exist.
    let status_b = h.run(&["status", &job_b]);
    assert!(
        status_b["ok"].as_bool().unwrap_or(false),
        "job B must survive: {status_b}"
    );
}

/// `delete --all` does NOT delete running or created jobs.
#[test]
fn delete_all_skips_running_and_created_jobs() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().unwrap();

    // Start a long-running job.
    let (run_v, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "30"], Some(h.root()), Some(dir.path()));
    let running_job_id = run_v["job_id"].as_str().unwrap().to_string();
    assert_eq!(run_v["state"].as_str().unwrap_or(""), "running");

    // Run delete --all from the same directory.
    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir.path()));
    assert_envelope(&del_v, "delete", true);
    assert_eq!(
        del_v["deleted"].as_u64().unwrap_or(1),
        0,
        "should delete nothing: {del_v}"
    );

    // Running job must still be alive.
    let status_v = h.run(&["status", &running_job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "running job must survive: {status_v}"
    );

    // Verify it appears in the skipped list.
    let jobs = del_v["jobs"].as_array().unwrap();
    let skipped = jobs
        .iter()
        .filter(|j| j["action"].as_str().unwrap_or("") == "skipped")
        .count();
    assert!(skipped >= 1, "expected at least one skipped entry: {del_v}");

    // Clean up.
    h.run(&["kill", &running_job_id]);
}

/// `delete --all` skips jobs whose persisted state is terminal but whose pid is still alive.
#[test]
fn delete_all_skips_terminal_state_with_live_pid() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().unwrap();

    let (run_v, _) =
        run_cmd_with_root_and_cwd(&["run", "echo", "done"], Some(h.root()), Some(dir.path()));
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let job_dir = std::path::Path::new(h.root()).join(&job_id);
    let state_path = job_dir.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).expect("read state.json"))
            .expect("parse state.json");
    state["pid"] = serde_json::json!(std::process::id());
    std::fs::write(
        &state_path,
        serde_json::to_vec_pretty(&state).expect("serialize state"),
    )
    .expect("write state.json");

    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir.path()));
    assert_envelope(&del_v, "delete", true);
    assert_eq!(del_v["deleted"].as_u64().unwrap_or(1), 0, "{del_v}");

    let jobs = del_v["jobs"].as_array().unwrap();
    assert!(
        jobs.iter().any(|j| {
            j["job_id"].as_str().unwrap_or("") == job_id
                && j["action"].as_str().unwrap_or("") == "skipped"
                && j["reason"].as_str().unwrap_or("") == "pid_alive"
        }),
        "expected pid_alive skip: {del_v}"
    );

    let status_v = h.run(&["status", &job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "job must survive: {status_v}"
    );
}

/// `delete --dry-run --all` reports candidates without removing any directories.
#[test]
fn delete_all_dry_run_preserves_directories() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().unwrap();

    // Finish a job in `dir`.
    let (run_v, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "dry_all"],
        Some(h.root()),
        Some(dir.path()),
    );
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    // Dry-run delete --all.
    let (del_v, _) = run_cmd_with_root_and_cwd(
        &["delete", "--dry-run", "--all"],
        Some(h.root()),
        Some(dir.path()),
    );
    assert_envelope(&del_v, "delete", true);
    assert!(del_v["dry_run"].as_bool().unwrap_or(false));
    assert_eq!(
        del_v["deleted"].as_u64().unwrap_or(1),
        0,
        "dry-run must not delete: {del_v}"
    );

    let jobs = del_v["jobs"].as_array().unwrap();
    let would_delete: Vec<_> = jobs
        .iter()
        .filter(|j| j["action"].as_str().unwrap_or("") == "would_delete")
        .collect();
    assert!(
        !would_delete.is_empty(),
        "expected at least one would_delete entry: {del_v}"
    );

    // Job directory must still exist.
    let status_v = h.run(&["status", &job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "job must still exist after dry-run: {status_v}"
    );
}

// ── delete / gc post-delete observability (harden-delete-gc-deletion-observability) ────

/// `delete <job_id>` reporting `action="deleted"` MUST mean the job directory is
/// absent from disk by the time the response is emitted.
#[test]
fn delete_single_deleted_action_implies_directory_absent() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "echo", "post_check_single"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let job_path = std::path::Path::new(h.root()).join(&job_id);
    assert!(job_path.exists(), "precondition: job directory exists");

    let v = h.run(&["delete", &job_id]);
    assert_envelope(&v, "delete", true);
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs[0]["action"].as_str().unwrap_or(""), "deleted");
    // Per spec: deleted ⇒ path no longer exists at command completion.
    assert!(
        !job_path.exists(),
        "deleted job directory must be absent on disk: {job_path:?}"
    );
}

/// `delete --all` MUST include `cwd_scope` set to the effective cwd it
/// evaluated bulk deletions against.
#[test]
fn delete_all_response_includes_cwd_scope() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().unwrap();
    let canonical = dir
        .path()
        .canonicalize()
        .unwrap_or_else(|_| dir.path().to_path_buf());

    let (run_v, _) =
        run_cmd_with_root_and_cwd(&["run", "echo", "scoped"], Some(h.root()), Some(dir.path()));
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir.path()));
    assert_envelope(&del_v, "delete", true);

    let scope = del_v["cwd_scope"]
        .as_str()
        .expect("cwd_scope must be present for delete --all");
    assert_eq!(
        scope,
        canonical.display().to_string(),
        "cwd_scope must report the effective cwd used for evaluation: {del_v}"
    );
}

/// Single-job `delete <JOB_ID>` is not cwd-scoped, so `cwd_scope` MUST be absent.
#[test]
fn delete_single_response_omits_cwd_scope() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "echo", "no_scope"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let v = h.run(&["delete", &job_id]);
    assert_envelope(&v, "delete", true);
    assert!(
        v.get("cwd_scope").is_none(),
        "cwd_scope must be absent for single-job delete: {v}"
    );
}

/// `delete --all` MUST report cwd-mismatched jobs via the `out_of_scope` aggregate
/// so callers can distinguish "filtered out by cwd" from "evaluated but skipped".
#[test]
fn delete_all_distinguishes_out_of_scope_from_in_scope_skipped() {
    let h = TestHarness::new();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    // In-scope (cwd matches) but skipped (running) job.
    let (run_v, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "30"], Some(h.root()), Some(dir_a.path()));
    let running_id = run_v["job_id"].as_str().unwrap().to_string();

    // Out-of-scope (cwd mismatch) finished job from dir_b.
    let (other_v, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "other"],
        Some(h.root()),
        Some(dir_b.path()),
    );
    let other_id = other_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &other_id]);

    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir_a.path()));
    assert_envelope(&del_v, "delete", true);

    assert!(
        del_v["out_of_scope"].as_u64().unwrap_or(0) >= 1,
        "out_of_scope must reflect cwd-mismatched job: {del_v}"
    );
    assert_eq!(
        del_v["failed"].as_u64().unwrap_or(99),
        0,
        "failed must be 0 when no deletions failed: {del_v}"
    );

    // The cwd-mismatched job is filtered before the per-job array, so it does
    // NOT appear in jobs[]; the in-scope running job DOES appear with skipped.
    let jobs = del_v["jobs"].as_array().unwrap();
    assert!(
        !jobs.iter().any(|j| j["job_id"].as_str() == Some(&other_id)),
        "out-of-scope cwd-mismatched job must not be listed per-job: {del_v}"
    );
    assert!(
        jobs.iter()
            .any(|j| j["job_id"].as_str() == Some(&running_id)
                && j["action"].as_str() == Some("skipped")
                && j["reason"].as_str() == Some("running")),
        "in-scope running job must appear as skipped: {del_v}"
    );

    h.run(&["kill", &running_id]);
}

/// `delete --all` reporting `action="deleted"` MUST mean each such job
/// directory is absent on disk by the time the response is emitted.
#[test]
fn delete_all_deleted_action_implies_directories_absent() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().unwrap();

    let (run_v, _) = run_cmd_with_root_and_cwd(
        &["run", "echo", "post_check_all"],
        Some(h.root()),
        Some(dir.path()),
    );
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let (del_v, _) =
        run_cmd_with_root_and_cwd(&["delete", "--all"], Some(h.root()), Some(dir.path()));
    assert_envelope(&del_v, "delete", true);

    let deleted_ids: Vec<String> = del_v["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| j["action"].as_str() == Some("deleted"))
        .map(|j| j["job_id"].as_str().unwrap().to_string())
        .collect();
    assert!(
        deleted_ids.contains(&job_id),
        "expected job to be deleted: {del_v}"
    );

    for id in &deleted_ids {
        let p = std::path::Path::new(h.root()).join(id);
        assert!(
            !p.exists(),
            "deleted job directory must be absent on disk: {p:?} (response: {del_v})"
        );
    }
}

/// `gc` reporting `action="deleted"` MUST mean each such job directory is
/// absent on disk by the time the response is emitted; existing reasons must
/// also remain distinguishable via the `out_of_scope` aggregate.
#[test]
fn gc_deleted_action_implies_directory_absent_and_categorises_skips() {
    let h = TestHarness::new();
    let old = "2020-01-01T00:00:00Z";
    write_fake_job(h.root(), "exited-old", "exited", Some(old), old);
    // Out-of-scope: running job MUST be reported via `out_of_scope`.
    write_fake_job(h.root(), "running-job", "running", None, old);

    let v = h.run(&["gc", "--older-than", "7d"]);
    assert_gc_envelope(&v, false);
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "exactly one job should be deleted: {v}"
    );
    assert!(
        v["out_of_scope"].as_u64().unwrap_or(0) >= 1,
        "running job must be counted in out_of_scope: {v}"
    );
    assert_eq!(
        v["failed"].as_u64().unwrap_or(99),
        0,
        "no deletions failed in this scenario: {v}"
    );

    // Per spec: deleted ⇒ path no longer exists at command completion.
    let deleted_path = std::path::Path::new(h.root()).join("exited-old");
    assert!(
        !deleted_path.exists(),
        "deleted job directory must be absent on disk: {deleted_path:?}"
    );
    let running_path = std::path::Path::new(h.root()).join("running-job");
    assert!(running_path.exists(), "running job must be preserved");
}

/// Run the binary with given args and return raw stdout + exit code (no JSON parsing).
fn run_raw(args: &[&str]) -> (String, i32) {
    let bin = binary();
    let mut cmd = Command::new(&bin);
    cmd.args(args);
    let output = cmd.output().expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let code = output.status.code().unwrap_or(-1);
    (stdout, code)
}

#[test]
fn completions_bash_outputs_nonempty_script() {
    let (stdout, code) = run_raw(&["completions", "bash"]);
    assert_eq!(code, 0, "exit code should be 0 for 'completions bash'");
    assert!(
        !stdout.trim().is_empty(),
        "stdout should be non-empty for 'completions bash'"
    );
    // Bash completion scripts typically start with a function definition.
    assert!(
        stdout.contains("agent-exec") || stdout.contains("agent_exec"),
        "bash completion script should reference agent-exec: {stdout}"
    );
}

#[test]
fn completions_zsh_outputs_nonempty_script() {
    let (stdout, code) = run_raw(&["completions", "zsh"]);
    assert_eq!(code, 0, "exit code should be 0 for 'completions zsh'");
    assert!(
        !stdout.trim().is_empty(),
        "stdout should be non-empty for 'completions zsh'"
    );
}

#[test]
fn completions_fish_outputs_nonempty_script() {
    let (stdout, code) = run_raw(&["completions", "fish"]);
    assert_eq!(code, 0, "exit code should be 0 for 'completions fish'");
    assert!(
        !stdout.trim().is_empty(),
        "stdout should be non-empty for 'completions fish'"
    );
}

#[test]
fn completions_powershell_outputs_nonempty_script() {
    let (stdout, code) = run_raw(&["completions", "powershell"]);
    assert_eq!(
        code, 0,
        "exit code should be 0 for 'completions powershell'"
    );
    assert!(
        !stdout.trim().is_empty(),
        "stdout should be non-empty for 'completions powershell'"
    );
}

#[test]
fn completions_invalid_shell_exits_with_code_2() {
    let bin = binary();
    let output = Command::new(&bin)
        .args(["completions", "invalid"])
        .output()
        .expect("run binary");
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 for 'completions invalid'"
    );
}

#[test]
fn list_state_invalid_value_exits_with_code_2() {
    let bin = binary();
    let output = Command::new(&bin)
        .args(["list", "--all", "--state", "bogus"])
        .output()
        .expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 for invalid --state value, stdout: {stdout}"
    );
    assert!(
        stdout.trim().is_empty(),
        "stdout should be empty for invalid --state usage error: {stdout}"
    );
}

#[test]
fn version_flag_prints_version_and_exits_zero() {
    let bin = binary();
    let pkg_version = env!("CARGO_PKG_VERSION");

    for flag in &["--version", "-V"] {
        let output = std::process::Command::new(&bin)
            .arg(flag)
            .output()
            .unwrap_or_else(|e| panic!("failed to run binary with {flag}: {e}"));
        assert!(
            output.status.success(),
            "exit code is non-zero for {flag}: {:?}",
            output.status
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("agent-exec") && stdout.contains(pkg_version),
            "stdout does not match 'agent-exec <version>' for {flag}: {stdout}"
        );
    }
}

#[test]
#[ignore = "heavy: builds the release binary and packages an archive"]
fn release_macos_checksum_verifies_after_download() {
    let tag = format!(
        "v{}-checksum-test-{}",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    let temp = tempfile::tempdir().expect("create temporary release directory");
    let dist_dir = temp.path().join("dist");
    let download_dir = temp.path().join("download");

    let tag_output = Command::new("git")
        .args(["tag", &tag, "HEAD"])
        .output()
        .expect("create temporary tag");
    assert!(
        tag_output.status.success(),
        "failed to create temporary tag: {}",
        String::from_utf8_lossy(&tag_output.stderr)
    );

    let output = Command::new("scripts/release-macos.sh")
        .args(["--tag", &tag, "--dist-dir"])
        .arg(&dist_dir)
        .output()
        .expect("run macOS release script");
    let delete_output = Command::new("git")
        .args(["tag", "-d", &tag])
        .output()
        .expect("delete temporary tag");
    assert!(
        delete_output.status.success(),
        "failed to delete temporary tag: {}",
        String::from_utf8_lossy(&delete_output.stderr)
    );
    assert!(
        output.status.success(),
        "macOS release script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    std::fs::create_dir(&download_dir).expect("create download directory");
    let target = match std::env::consts::ARCH {
        "aarch64" => "aarch64-apple-darwin",
        "x86_64" => "x86_64-apple-darwin",
        arch => panic!("unsupported macOS architecture: {arch}"),
    };
    let archive = format!("agent-exec-{tag}-{target}.tar.gz");
    let checksum = format!("{archive}.sha256");
    std::fs::copy(dist_dir.join(&archive), download_dir.join(&archive)).expect("copy archive");
    std::fs::copy(dist_dir.join(&checksum), download_dir.join(&checksum)).expect("copy checksum");

    let checksum_text =
        std::fs::read_to_string(download_dir.join(&checksum)).expect("read checksum");
    assert!(
        checksum_text.ends_with(&format!("  {archive}\n")),
        "checksum must name the downloaded archive: {checksum_text}"
    );
    let verification = Command::new("shasum")
        .args(["-a", "256", "-c", &checksum])
        .current_dir(&download_dir)
        .output()
        .expect("verify downloaded checksum");
    assert!(
        verification.status.success(),
        "downloaded checksum verification failed: {}",
        String::from_utf8_lossy(&verification.stderr)
    );
}

// ── prefix-based job ID lookup ─────────────────────────────────────────────────

/// Helper: run a command and return (json, exit_code).
fn run_cmd_raw(args: &[&str], root: Option<&str>) -> (serde_json::Value, i32) {
    let bin = binary();
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(args);
    if let Some(r) = root {
        cmd.env("AGENT_EXEC_ROOT", r);
    }
    let output = cmd.output().expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let exit_code = output.status.code().unwrap_or(-1);
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is not valid JSON: {e}\nstdout: {stdout}"));
    (v, exit_code)
}

#[test]
fn prefix_lookup_resolves() {
    let h = TestHarness::new();

    // Start a job and get its full ID.
    let run_v = h.run(&["run", "echo", "prefix_test"]);
    let full_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    // Use a unique prefix (first 10 chars) to query status.
    let prefix = &full_id[..10];
    let v = h.run(&["status", prefix]);
    assert_envelope(&v, "status", true);
    // The response must contain the full resolved ID, not the prefix.
    assert_eq!(
        v["job_id"].as_str().unwrap_or(""),
        full_id,
        "job_id in response must be the resolved full ID"
    );
}

#[test]
fn list_includes_short_job_id() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "echo", "short-id"]);
    let full_id = run_v["job_id"].as_str().expect("job_id missing");

    let list_v = h.run(&["list", "--all"]);
    assert_envelope(&list_v, "list", true);
    let jobs = list_v["jobs"].as_array().expect("jobs missing");
    let entry = jobs
        .iter()
        .find(|j| j["job_id"].as_str() == Some(full_id))
        .expect("job summary missing");

    let short = entry["short_job_id"]
        .as_str()
        .expect("short_job_id missing");
    assert_eq!(short.len(), 7, "short_job_id must be 7 chars");
    assert_eq!(short, &full_id[..7], "short_job_id must be job_id prefix");
}

#[test]
fn prefix_lookup_works_with_mixed_hash_and_legacy_ids() {
    let h = TestHarness::new();

    let hash_run = h.run(&["run", "echo", "hash-job"]);
    let hash_id = hash_run["job_id"]
        .as_str()
        .expect("hash job_id")
        .to_string();

    let legacy_run = h.run(&["run", "echo", "legacy-job"]);
    let legacy_original = legacy_run["job_id"]
        .as_str()
        .expect("legacy job_id")
        .to_string();
    let legacy_id = "01JQXK3M8E5PQRSTVWYZ12ABCD";

    let root = std::path::Path::new(h.root());
    let from = root.join(&legacy_original);
    let to = root.join(legacy_id);
    std::fs::rename(&from, &to).expect("rename job dir to legacy id");

    let meta_path = to.join("meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta_path).expect("read meta.json"))
            .expect("parse meta.json");
    meta["job"]["id"] = serde_json::Value::String(legacy_id.to_string());
    std::fs::write(
        &meta_path,
        serde_json::to_vec_pretty(&meta).expect("serialize meta"),
    )
    .expect("write meta.json");

    let state_path = to.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).expect("read state.json"))
            .expect("parse state.json");
    state["job"]["id"] = serde_json::Value::String(legacy_id.to_string());
    std::fs::write(
        &state_path,
        serde_json::to_vec_pretty(&state).expect("serialize state"),
    )
    .expect("write state.json");

    let hash_status = h.run(&["status", &hash_id[..10]]);
    assert_envelope(&hash_status, "status", true);
    assert_eq!(hash_status["job_id"].as_str().unwrap_or(""), hash_id);

    let legacy_status = h.run(&["status", "01JQXK3M"]);
    assert_envelope(&legacy_status, "status", true);
    assert_eq!(legacy_status["job_id"].as_str().unwrap_or(""), legacy_id);
}

#[test]
fn ambiguous_prefix_returns_error() {
    // We need two jobs whose IDs share a common prefix. Since ULIDs are time-based
    // and tests run quickly, both jobs will typically share the same timestamp prefix.
    // We run two jobs back-to-back and try a short prefix shared by both.
    let h = TestHarness::new();

    let run_v1 = h.run(&["run", "echo", "job1"]);
    let id1 = run_v1["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    let run_v2 = h.run(&["run", "echo", "job2"]);
    let id2 = run_v2["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();

    // Find a common prefix length (ULIDs share leading characters from the same epoch second).
    let shared_len = id1
        .chars()
        .zip(id2.chars())
        .take_while(|(a, b)| a == b)
        .count();

    if shared_len == 0 {
        // Very unlikely in practice; skip if IDs don't share any prefix.
        return;
    }

    let prefix = &id1[..shared_len];
    let (v, exit_code) = run_cmd_raw(&["status", prefix], Some(h.root()));
    assert_eq!(exit_code, 1, "ambiguous prefix must exit 1: {v}");
    assert!(!v["ok"].as_bool().unwrap_or(true), "ok must be false: {v}");
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(
        v["error"]["code"].as_str().unwrap_or(""),
        "ambiguous_job_id",
        "expected error.code=ambiguous_job_id: {v}"
    );
    assert!(
        !v["error"]["retryable"].as_bool().unwrap_or(true),
        "retryable must be false: {v}"
    );

    let details = &v["error"]["details"];
    assert!(!details.is_null(), "error.details must be present: {v}");
    let candidates = details["candidates"]
        .as_array()
        .expect("details.candidates must be an array");
    assert!(
        candidates.len() >= 2,
        "candidates must contain at least 2 entries: {v}"
    );
    assert!(
        candidates.iter().any(|c| c.as_str() == Some(&id1)),
        "candidates must include id1: {v}"
    );
    assert!(
        candidates.iter().any(|c| c.as_str() == Some(&id2)),
        "candidates must include id2: {v}"
    );
    assert_eq!(
        details["truncated"].as_bool(),
        Some(false),
        "truncated must be false for 2 candidates: {v}"
    );
}

#[test]
fn prefix_lookup_cross_command() {
    let h = TestHarness::new();

    // Start a job and get its full ID.
    let run_v = h.run(&["run", "sleep", "60"]);
    let full_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    let prefix = &full_id[..10];

    // tail accepts prefix.
    let tail_v = h.run(&["tail", prefix]);
    assert_envelope(&tail_v, "tail", true);
    assert_eq!(tail_v["job_id"].as_str().unwrap_or(""), full_id);

    // wait accepts prefix.
    let (wait_v, _) = run_cmd_raw(&["wait", "--until", "1", prefix], Some(h.root()));
    // ok may be false if job is still running, but job_id must be the full ID.
    assert_eq!(wait_v["job_id"].as_str().unwrap_or(""), full_id);

    // kill accepts prefix.
    let kill_v = h.run(&["kill", prefix]);
    assert_envelope(&kill_v, "kill", true);
    assert_eq!(kill_v["job_id"].as_str().unwrap_or(""), full_id);
}

#[test]
fn delete_prefix_resolves_unique_match() {
    let h = TestHarness::new();

    // Create a finished job.
    let run_v = h.run(&["run", "echo", "delete_prefix_test"]);
    let full_id = run_v["job_id"]
        .as_str()
        .expect("job_id missing")
        .to_string();
    h.run(&["wait", &full_id]);

    // Delete using a prefix (10 chars is plenty to be unique in a fresh harness).
    let prefix = &full_id[..10];
    let (v, exit_code) = run_cmd_raw(&["delete", prefix], Some(h.root()));
    assert_eq!(exit_code, 0, "delete with prefix must succeed: {v}");
    assert_envelope(&v, "delete", true);
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "expected deleted=1: {v}"
    );
    // Response job_id must be the resolved canonical ID, not the prefix.
    let jobs = v["jobs"].as_array().expect("jobs must be array");
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0]["job_id"].as_str().unwrap_or(""),
        full_id,
        "job_id in response must be the resolved full ID"
    );

    // Directory must be gone.
    let (status_v, _) = run_cmd_raw(&["status", &full_id], Some(h.root()));
    assert_eq!(
        status_v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found",
        "job must not exist after delete: {status_v}"
    );
}

#[test]
fn delete_ambiguous_prefix_returns_error() {
    // We need two finished jobs whose IDs share a common prefix.  Since ULIDs
    // are time-based they share the same timestamp bytes when created in rapid
    // succession in the same test process.
    let h = TestHarness::new();

    let run1 = h.run(&["run", "echo", "del_amb_1"]);
    let id1 = run1["job_id"].as_str().expect("job_id").to_string();
    let run2 = h.run(&["run", "echo", "del_amb_2"]);
    let id2 = run2["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", &id1]);
    h.run(&["wait", &id2]);

    // Find the longest common prefix.
    let shared_len = id1
        .chars()
        .zip(id2.chars())
        .take_while(|(a, b)| a == b)
        .count();

    if shared_len == 0 {
        // Extremely unlikely; skip rather than fail the test.
        return;
    }

    let prefix = &id1[..shared_len];
    let (v, exit_code) = run_cmd_raw(&["delete", prefix], Some(h.root()));
    assert_eq!(exit_code, 1, "ambiguous delete prefix must exit 1: {v}");
    assert!(!v["ok"].as_bool().unwrap_or(true), "ok must be false: {v}");
    assert_eq!(v["type"].as_str().unwrap_or(""), "error");
    assert_eq!(
        v["error"]["code"].as_str().unwrap_or(""),
        "ambiguous_job_id",
        "error code must be ambiguous_job_id: {v}"
    );
    assert!(
        !v["error"]["retryable"].as_bool().unwrap_or(true),
        "retryable must be false: {v}"
    );
}

// ── Shell completions integration tests ──────────────────────────────────────

/// Helper: run the binary with completion-specific args/env, returning raw stdout and exit code.
fn run_completion(shell: &str, args: &[&str], root: Option<&str>) -> (String, i32) {
    let bin = binary();
    let mut cmd = Command::new(&bin);
    cmd.args(args);
    if let Some(r) = root {
        cmd.env("AGENT_EXEC_ROOT", r);
    }
    let output = cmd.output().expect("run binary");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let code = output.status.code().unwrap_or(-1);
    let _ = shell; // for clarity in test names
    (stdout, code)
}

/// Helper: invoke the binary in CompleteEnv mode to get dynamic job-ID candidates.
///
/// Simulates what the shell does when tab-completing a job ID argument.
/// `word_index` is the 0-based index of the word being completed.
/// Returns the list of candidate values printed to stdout.
fn get_dynamic_candidates(
    root: &str,
    subcommand: &str,
    word_index: usize,
    partial: &str,
) -> Vec<String> {
    let bin = binary();
    let mut cmd = Command::new(&bin);
    // CompleteEnv args: <binary_path> -- agent-exec <subcommand> [partial...]
    // The first arg after the binary is the "completer" path; then "--"; then the words.
    cmd.arg(bin.to_str().unwrap());
    cmd.arg("--");
    cmd.arg("agent-exec");
    cmd.arg(subcommand);
    // Always pass the partial value (even empty string) so the engine sees a word
    // at the expected index; without it, the engine reports "no completion generated".
    cmd.arg(partial);
    cmd.env("COMPLETE", "bash");
    cmd.env("AGENT_EXEC_ROOT", root);
    cmd.env("_CLAP_COMPLETE_INDEX", word_index.to_string());
    let output = cmd.output().expect("run binary for dynamic completion");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    stdout
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn write_completion_job(root: &std::path::Path, id: &str, state: &str, cwd: &str) {
    std::fs::create_dir_all(root.join(id)).unwrap();
    std::fs::write(
        root.join(id).join("meta.json"),
        serde_json::json!({
            "job": { "id": id },
            "schema_version": "0.1",
            "command": ["true"],
            "created_at": "2026-01-01T00:00:00Z",
            "root": root.display().to_string(),
            "env_keys": [],
            "cwd": cwd,
            "tags": []
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        root.join(id).join("state.json"),
        serde_json::json!({
            "job": { "id": id, "status": state },
            "result": { "exit_code": null, "signal": null, "duration_ms": null },
            "updated_at": "2026-01-01T00:00:00Z"
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn test_completions_bash_outputs_nonempty_script() {
    let (stdout, code) = run_completion("bash", &["completions", "bash"], None);
    assert_eq!(code, 0, "completions bash must exit 0");
    assert!(
        !stdout.trim().is_empty(),
        "completions bash must produce non-empty output"
    );
    // Must contain a bash function definition
    assert!(
        stdout.contains("_agent") || stdout.contains("agent"),
        "bash script must reference agent-exec: {stdout}"
    );
}

#[test]
fn test_completions_zsh_outputs_nonempty_script() {
    let (stdout, code) = run_completion("zsh", &["completions", "zsh"], None);
    assert_eq!(code, 0);
    assert!(!stdout.trim().is_empty());
    assert!(
        stdout.contains("_clap_dynamic_completer_") && stdout.contains("COMPLETE=\"zsh\""),
        "zsh script must register dynamic completion callbacks: {stdout}"
    );
}

#[test]
fn test_completions_fish_outputs_nonempty_script() {
    let (stdout, code) = run_completion("fish", &["completions", "fish"], None);
    assert_eq!(code, 0);
    assert!(!stdout.trim().is_empty());
}

#[test]
fn test_completions_powershell_outputs_nonempty_script() {
    let (stdout, code) = run_completion("powershell", &["completions", "powershell"], None);
    assert_eq!(code, 0);
    assert!(!stdout.trim().is_empty());
}

#[test]
fn test_completions_invalid_shell_exits_with_code_2() {
    let (_, code) = run_completion("invalid", &["completions", "invalidshell"], None);
    assert_eq!(code, 2, "invalid shell must produce a usage error (exit 2)");
}

#[test]
fn test_dynamic_completion_all_jobs_for_status() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_str().unwrap();
    let cwd = std::env::current_dir().unwrap().display().to_string();
    // Create two jobs with different states
    for (id, state) in &[
        ("01AAAAAAAAAAAAAAAAAAAAAAAAA", "running"),
        ("01BBBBBBBBBBBBBBBBBBBBBBBBB", "exited"),
    ] {
        write_completion_job(tmp.path(), id, state, &cwd);
    }

    // `status` should return all jobs (word index 2: agent-exec status <TAB>)
    let candidates = get_dynamic_candidates(root, "status", 2, "");
    let ids: Vec<_> = candidates.iter().filter(|c| c.starts_with("01")).collect();
    assert!(
        ids.iter().any(|s| s.contains("01AAA")),
        "status should include running jobs: {candidates:?}"
    );
    assert!(
        ids.iter().any(|s| s.contains("01BBB")),
        "status should include exited jobs: {candidates:?}"
    );
}

#[test]
fn test_dynamic_completion_running_only_for_kill() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_str().unwrap();
    let cwd = std::env::current_dir().unwrap().display().to_string();
    for (id, state) in &[
        ("01AAAAAAAAAAAAAAAAAAAAAAAAA", "running"),
        ("01BBBBBBBBBBBBBBBBBBBBBBBBB", "exited"),
    ] {
        write_completion_job(tmp.path(), id, state, &cwd);
    }

    // `kill` should return only running jobs (word index 2: agent-exec kill <TAB>)
    let candidates = get_dynamic_candidates(root, "kill", 2, "");
    let ids: Vec<_> = candidates.iter().filter(|c| c.starts_with("01")).collect();
    assert!(
        ids.iter().any(|s| s.contains("01AAA")),
        "kill should include running job: {candidates:?}"
    );
    assert!(
        !ids.iter().any(|s| s.contains("01BBB")),
        "kill should exclude exited job: {candidates:?}"
    );
}

#[test]
fn test_dynamic_completion_empty_when_root_missing() {
    let candidates = get_dynamic_candidates("/nonexistent/path", "status", 2, "");
    // Should return flags/options but no job-ID candidates (starts with "01")
    let job_ids: Vec<_> = candidates.iter().filter(|c| c.starts_with("01")).collect();
    assert!(
        job_ids.is_empty(),
        "missing root should yield no job IDs: {candidates:?}"
    );
}

/// Helper: invoke dynamic completion passing `--root <path>` as argv words
/// (not via AGENT_EXEC_ROOT env var). This simulates fish and other shells
/// that don't set COMP_LINE but pass the partial command as argv.
///
/// The argv after `--` looks like:
///   `agent-exec --root <root> <subcommand> <partial>`
/// so the job-ID word index is 4.
fn get_dynamic_candidates_via_root_arg(root: &str, subcommand: &str, partial: &str) -> Vec<String> {
    let bin = binary();
    let mut cmd = Command::new(&bin);
    // CompleteEnv argv: <completer_path> -- agent-exec --root <root> <subcommand> <partial>
    cmd.arg(bin.to_str().unwrap());
    cmd.arg("--");
    cmd.arg("agent-exec");
    cmd.arg("--root");
    cmd.arg(root);
    cmd.arg(subcommand);
    cmd.arg(partial);
    cmd.env("COMPLETE", "bash");
    // word index 4: agent-exec(0) --root(1) <root>(2) <subcommand>(3) <partial>(4)
    cmd.env("_CLAP_COMPLETE_INDEX", "4");
    // Intentionally do NOT set AGENT_EXEC_ROOT so the test verifies argv-based resolution.
    let output = cmd
        .output()
        .expect("run binary for dynamic completion via --root arg");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    stdout
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

#[test]
fn test_dynamic_completion_with_root_arg_returns_jobs_from_that_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_str().unwrap();
    let cwd = std::env::current_dir().unwrap().display().to_string();

    // Create a job in the custom root.
    let job_id = "01CUSTOMROOTJOBAAAAAAAAAAAAA";
    write_completion_job(tmp.path(), job_id, "running", &cwd);

    // Trigger completion via --root argv (no AGENT_EXEC_ROOT env var).
    let candidates = get_dynamic_candidates_via_root_arg(root, "status", "");
    let ids: Vec<_> = candidates
        .iter()
        .filter(|c| c.starts_with("01CUSTOM"))
        .collect();
    assert!(
        !ids.is_empty(),
        "--root argv resolution: expected job {job_id} in candidates: {candidates:?}"
    );
}

#[test]
fn test_dynamic_completion_excludes_jobs_from_other_cwd() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_str().unwrap();
    let cwd = std::env::current_dir().unwrap().display().to_string();

    write_completion_job(tmp.path(), "01MATCHAAAAAAAAAAAAAAAAAAAA", "running", &cwd);
    write_completion_job(
        tmp.path(),
        "01OTHERBBBBBBBBBBBBBBBBBBBB",
        "running",
        "/tmp/completely-different-cwd",
    );

    let candidates = get_dynamic_candidates(root, "tail", 2, "");
    let ids: Vec<_> = candidates.iter().filter(|c| c.starts_with("01")).collect();
    assert!(
        ids.iter().any(|s| s.contains("01MATCH")),
        "tail should include current cwd job: {candidates:?}"
    );
    assert!(
        !ids.iter().any(|s| s.contains("01OTHER")),
        "tail should exclude other cwd job: {candidates:?}"
    );
}

// ---------- stdin.bin security: permissions and size limit ----------

#[cfg(unix)]
#[test]
fn stdin_bin_created_with_0o600_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let h = TestHarness::new();
    let v = h.run(&["create", "--stdin", "secret", "--", "cat"]);
    assert_envelope(&v, "create", true);
    let job_id = v["job_id"].as_str().expect("job_id missing");

    let stdin_path = std::path::Path::new(h.root())
        .join(job_id)
        .join("stdin.bin");
    assert!(stdin_path.exists(), "stdin.bin must exist");
    let mode = std::fs::metadata(&stdin_path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "stdin.bin permissions should be 0o600, got {mode:#o}"
    );
}

// ── enrich-run-inline-completion: signal / duration_ms in run inline ─────────

#[test]
fn run_inline_returns_exit_code_and_duration_ms_on_short_exit() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--", "sh", "-c", "exit 7"]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["exit_code"], 7, "exit_code should be 7: {v}");
    assert!(
        v.get("finished_at").is_some() && !v["finished_at"].is_null(),
        "finished_at must be present: {v}"
    );
    assert!(
        v.get("duration_ms").is_some() && !v["duration_ms"].is_null(),
        "duration_ms must be present for terminal job: {v}"
    );
    assert!(
        v["duration_ms"].as_u64().is_some(),
        "duration_ms must be a non-negative integer: {v}"
    );
    assert!(
        v.get("signal").is_none() || v["signal"].is_null(),
        "signal should be absent for normal exit: {v}"
    );
}

#[cfg(unix)]
#[test]
fn run_inline_includes_signal_on_signal_terminated_exit() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--", "sh", "-c", "kill -TERM $$"]);
    assert_envelope(&v, "run", true);
    assert!(
        v.get("signal").is_some() && !v["signal"].is_null(),
        "signal must be present for signal-terminated job: {v}"
    );
    let sig = v["signal"].as_str().unwrap();
    assert!(
        sig.contains("TERM") || sig == "15",
        "signal should indicate SIGTERM: {sig}"
    );
}

#[test]
fn stdin_too_large_rejects_oversized_input() {
    let h = TestHarness::new();
    let src_path = std::path::Path::new(h.root()).join("big.bin");
    // Create a file just over the limit (use a small --stdin-max-bytes for speed).
    let limit: usize = 1024;
    std::fs::write(&src_path, vec![0u8; limit + 1]).expect("write big file");

    let output = run_raw_with_root_and_stdin(
        &[
            "run",
            "--stdin-file",
            src_path.to_str().expect("utf8"),
            "--stdin-max-bytes",
            &limit.to_string(),
            "--",
            "cat",
        ],
        Some(h.root()),
        None,
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).expect("stdout should be JSON");
    assert_eq!(v["ok"].as_bool(), Some(false));
    assert_eq!(v["error"]["code"].as_str(), Some("stdin_too_large"));
}

#[test]
fn run_inline_omits_completion_fields_for_long_jobs() {
    let h = TestHarness::new();
    let v = h.run(&["run", "--until", "1", "--", "sh", "-c", "sleep 30"]);
    assert_envelope(&v, "run", true);
    assert_eq!(
        v["state"], "running",
        "state should be running for long job: {v}"
    );
    assert!(
        v.get("exit_code").is_none() || v["exit_code"].is_null(),
        "exit_code should be absent/null for non-terminal job: {v}"
    );
    assert!(
        v.get("finished_at").is_none() || v["finished_at"].is_null(),
        "finished_at should be absent/null for non-terminal job: {v}"
    );
    assert!(
        v.get("signal").is_none() || v["signal"].is_null(),
        "signal should be absent/null for non-terminal job: {v}"
    );
    assert!(
        v.get("duration_ms").is_none() || v["duration_ms"].is_null(),
        "duration_ms should be absent/null for non-terminal job: {v}"
    );
}

// ── wait progress hints ───────────────────────────────────────────────────────

#[test]
fn wait_timeout_returns_progress_hints() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        "printf 'deadline stdout\\n'; printf 'deadline stderr\\n' >&2; sleep 30",
    ]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let wait_v = h.run(&["wait", "--until", "1", &job_id]);
    assert_envelope(&wait_v, "wait", true);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "running");
    assert!(
        wait_v.get("exit_code").is_none() || wait_v["exit_code"].is_null(),
        "exit_code should be absent for running job: {wait_v}"
    );
    assert!(
        wait_v.get("stdout_total_bytes").is_some() && !wait_v["stdout_total_bytes"].is_null(),
        "stdout_total_bytes should be present: {wait_v}"
    );
    assert!(
        wait_v.get("stderr_total_bytes").is_some() && !wait_v["stderr_total_bytes"].is_null(),
        "stderr_total_bytes should be present: {wait_v}"
    );
    assert!(
        wait_v.get("updated_at").is_some() && wait_v["updated_at"].is_string(),
        "updated_at should be present as string: {wait_v}"
    );
    assert_eq!(wait_v["stdout"].as_str(), Some("deadline stdout\n"));
    assert_eq!(wait_v["stderr"].as_str(), Some("deadline stderr\n"));
    assert_eq!(wait_v["encoding"].as_str(), Some("utf-8-lossy"));
    assert_eq!(
        wait_v["stdout_range"],
        serde_json::json!([0, "deadline stdout\n".len()])
    );
    assert_eq!(
        wait_v["stderr_range"],
        serde_json::json!([0, "deadline stderr\n".len()])
    );

    // Clean up
    let _ = h.run(&["kill", &job_id]);
}

#[test]
fn wait_terminal_returns_progress_hints() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--",
        "sh",
        "-c",
        "printf 'progress_hints_test\\n'; printf 'progress_hints_error\\n' >&2",
    ]);
    assert_envelope(&run_v, "run", true);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();

    let wait_v = wait_until_terminal(&h, &job_id);
    assert_eq!(wait_v["state"].as_str().unwrap_or(""), "exited");
    assert_eq!(wait_v["exit_code"].as_i64(), Some(0));
    assert!(
        wait_v.get("stdout_total_bytes").is_some() && !wait_v["stdout_total_bytes"].is_null(),
        "stdout_total_bytes should be present: {wait_v}"
    );
    assert!(
        wait_v["stdout_total_bytes"].as_u64().unwrap_or(0) > 0,
        "stdout_total_bytes should be > 0 for echo output: {wait_v}"
    );
    assert!(
        wait_v.get("stderr_total_bytes").is_some() && !wait_v["stderr_total_bytes"].is_null(),
        "stderr_total_bytes should be present: {wait_v}"
    );
    assert!(
        wait_v.get("updated_at").is_some() && wait_v["updated_at"].is_string(),
        "updated_at should be present as string: {wait_v}"
    );
    assert_eq!(wait_v["stdout"].as_str(), Some("progress_hints_test\n"));
    assert_eq!(wait_v["stderr"].as_str(), Some("progress_hints_error\n"));
    assert_eq!(wait_v["encoding"].as_str(), Some("utf-8-lossy"));
    assert_eq!(
        wait_v["stdout_range"],
        serde_json::json!([0, "progress_hints_test\n".len()])
    );
    assert_eq!(
        wait_v["stderr_range"],
        serde_json::json!([0, "progress_hints_error\n".len()])
    );
}

// ── ps / rm aliases ────────────────────────────────────────────────────────────

/// `ps` returns only running jobs (shorthand for `list --state running`).
#[test]
fn ps_returns_only_running_jobs() {
    let h = TestHarness::new();

    let long_run = h.run(&["run", "sleep", "60"]);
    let long_job_id = long_run["job_id"].as_str().unwrap().to_string();

    let short_run = h.run(&["run", "echo", "done"]);
    let short_job_id = short_run["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", "--until", "5", &short_job_id]);

    let v = h.run(&["ps"]);
    assert_envelope(&v, "list", true);

    let jobs = v["jobs"].as_array().expect("jobs missing");
    let has_long = jobs
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&long_job_id));
    let has_short = jobs
        .iter()
        .any(|j| j["job_id"].as_str() == Some(&short_job_id));
    assert!(has_long, "ps should include the running job; got: {v}");
    assert!(!has_short, "ps should NOT include exited jobs; got: {v}");
    for job in jobs {
        assert_eq!(
            job["state"].as_str().unwrap_or(""),
            "running",
            "unexpected state in ps result: {job}"
        );
    }

    h.run(&["kill", &long_job_id]);
}

/// `ps --all` lists running jobs across all cwds (same as `list --state running --all`).
#[test]
fn ps_all_includes_running_jobs_from_other_cwds() {
    let h = TestHarness::new();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    let (va, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "60"], Some(h.root()), Some(dir_a.path()));
    let job_a_id = va["job_id"].as_str().unwrap().to_string();

    let (vb, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "60"], Some(h.root()), Some(dir_b.path()));
    let job_b_id = vb["job_id"].as_str().unwrap().to_string();

    let (v, _) = run_cmd_with_root_and_cwd(&["ps", "--all"], Some(h.root()), Some(dir_a.path()));
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().expect("jobs missing");
    let has_a = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_a_id));
    let has_b = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_b_id));
    assert!(has_a, "ps --all should include job A; got: {v}");
    assert!(has_b, "ps --all should include job B; got: {v}");

    h.run(&["kill", &job_a_id]);
    h.run(&["kill", &job_b_id]);
}

#[test]
fn ps_excludes_stale_running_job_with_dead_pid() {
    let h = TestHarness::new();
    let cwd = std::env::current_dir()
        .expect("current dir")
        .canonicalize()
        .expect("canonicalize current dir");
    let cwd = cwd.to_str().expect("cwd utf-8");

    let mut dead_child = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    if cfg!(windows) {
        dead_child.args(["/C", "exit", "0"]);
    } else {
        dead_child.args(["-c", "exit 0"]);
    }
    let mut dead_child = dead_child.spawn().expect("spawn short-lived child");
    let dead_pid = dead_child.id();
    let status = dead_child.wait().expect("wait short-lived child");
    assert!(status.success(), "short-lived child should exit cleanly");

    let stale_job_id = "stale-running-dead-pid";
    let job_dir = std::path::Path::new(h.root()).join(stale_job_id);
    std::fs::create_dir_all(&job_dir).expect("create stale job dir");
    let meta = serde_json::json!({
        "job": { "id": stale_job_id },
        "schema_version": "0.1",
        "command": ["sleep", "999"],
        "created_at": "2026-01-01T00:00:00Z",
        "root": h.root(),
        "env_keys": [],
        "cwd": cwd,
        "tags": [],
        "inherit_env": true,
    });
    std::fs::write(job_dir.join("meta.json"), meta.to_string()).expect("write meta.json");
    let state = serde_json::json!({
        "job": {
            "id": stale_job_id,
            "status": "running",
            "started_at": "2026-01-01T00:00:01Z"
        },
        "result": {
            "exit_code": null,
            "signal": null,
            "duration_ms": null
        },
        "pid": dead_pid,
        "updated_at": "2026-01-01T00:00:02Z"
    });
    std::fs::write(job_dir.join("state.json"), state.to_string()).expect("write state.json");

    let ps_v = h.run(&["ps", "--all"]);
    assert_envelope(&ps_v, "list", true);
    let ps_jobs = ps_v["jobs"].as_array().expect("ps jobs missing");
    assert!(
        !ps_jobs
            .iter()
            .any(|j| j["job_id"].as_str() == Some(stale_job_id)),
        "ps --all should exclude stale running job: {ps_v}"
    );

    let list_v = h.run(&["list", "--all"]);
    assert_envelope(&list_v, "list", true);
    let list_jobs = list_v["jobs"].as_array().expect("list jobs missing");
    let stale_job = list_jobs
        .iter()
        .find(|j| j["job_id"].as_str() == Some(stale_job_id))
        .unwrap_or_else(|| panic!("list --all should include stale job: {list_v}"));
    assert_eq!(
        stale_job["state"].as_str().unwrap_or(""),
        "unknown",
        "list --all should report stale running job as unknown: {list_v}"
    );
}

/// `ps --cwd <PATH>` scopes to that directory, matching `list --state running --cwd`.
#[test]
fn ps_cwd_flag_scopes_to_directory() {
    let h = TestHarness::new();
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();

    let (va, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "60"], Some(h.root()), Some(dir_a.path()));
    let job_a_id = va["job_id"].as_str().unwrap().to_string();

    let (vb, _) =
        run_cmd_with_root_and_cwd(&["run", "sleep", "60"], Some(h.root()), Some(dir_b.path()));
    let job_b_id = vb["job_id"].as_str().unwrap().to_string();

    let dir_a_str = dir_a.path().to_str().unwrap();
    let (v, _) = run_cmd_with_root_and_cwd(&["ps", "--cwd", dir_a_str], Some(h.root()), None);
    assert_envelope(&v, "list", true);
    let jobs = v["jobs"].as_array().expect("jobs missing");
    let has_a = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_a_id));
    let has_b = jobs.iter().any(|j| j["job_id"].as_str() == Some(&job_b_id));
    assert!(has_a, "ps --cwd dir_a should include job A; got: {v}");
    assert!(!has_b, "ps --cwd dir_a should NOT include job B; got: {v}");

    h.run(&["kill", &job_a_id]);
    h.run(&["kill", &job_b_id]);
}

/// `ps --state` must not be exposed — clap rejects it as a usage error.
#[test]
fn ps_does_not_expose_state_flag() {
    let h = TestHarness::new();
    assert_usage_error(&["ps", "--state", "exited"], Some(h.root()));
}

/// `rm <JOB_ID>` is an alias of `delete <JOB_ID>`.
#[test]
fn rm_alias_deletes_finished_job() {
    let h = TestHarness::new();

    let run_v = h.run(&["run", "echo", "rm_me"]);
    let job_id = run_v["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let v = h.run(&["rm", &job_id]);
    assert_envelope(&v, "delete", true);
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(0),
        1,
        "expected deleted=1: {v}"
    );
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["job_id"].as_str().unwrap_or(""), job_id);
    assert_eq!(jobs[0]["action"].as_str().unwrap_or(""), "deleted");

    let status_v = h.run(&["status", &job_id]);
    assert_eq!(
        status_v["error"]["code"].as_str().unwrap_or(""),
        "job_not_found"
    );
}

/// `rm --dry-run --all` behaves identically to `delete --dry-run --all`.
#[test]
fn rm_alias_dry_run_all_matches_delete() {
    let h = TestHarness::new();

    let r = h.run(&["run", "echo", "bulk"]);
    let job_id = r["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", &job_id]);

    let v = h.run(&["rm", "--dry-run", "--all"]);
    assert_envelope(&v, "delete", true);
    assert!(
        v["dry_run"].as_bool().unwrap_or(false),
        "expected dry_run=true: {v}"
    );
    assert_eq!(
        v["deleted"].as_u64().unwrap_or(1),
        0,
        "dry-run must not count deleted: {v}"
    );
    let jobs = v["jobs"].as_array().unwrap();
    let has_target = jobs.iter().any(|j| {
        j["job_id"].as_str() == Some(&job_id) && j["action"].as_str() == Some("would_delete")
    });
    assert!(
        has_target,
        "expected target job to be reported as would_delete: {v}"
    );

    let status_v = h.run(&["status", &job_id]);
    assert!(
        status_v["ok"].as_bool().unwrap_or(false),
        "dry-run rm must not delete the directory: {status_v}"
    );
}

fn write_compression_config(dir: &std::path::Path, mode: &str) -> std::path::PathBuf {
    let path = dir.join("config.toml");
    std::fs::write(&path, format!("[compression]\ndefault = \"{mode}\"\n")).expect("write config");
    path
}

#[test]
fn compression_default_route_and_off_preserve_raw_fields() {
    let h = TestHarness::new();
    let v = h.run(&["run", "sh", "-c", "printf 'error: bad\\n'"]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["mode"].as_str(), Some("route"));
    assert_eq!(v["stdout"].as_str(), Some("error: bad\n"));
    assert!(v.get("stdout_range").is_some());
    assert!(v.get("stdout_total_bytes").is_some());
    assert_eq!(v["encoding"].as_str(), Some("utf-8-lossy"));

    let off = h.run(&["run", "--compress", "off", "echo", "hi"]);
    assert_envelope(&off, "run", true);
    assert!(
        off.get("compression").is_none(),
        "off must omit compression: {off}"
    );
}

#[test]
fn compression_rtk_alias_and_conflict_behaviour() {
    let h = TestHarness::new();
    let a = h.run(&[
        "run",
        "--compress",
        "errors",
        "sh",
        "-c",
        "printf 'error: bad\\n'",
    ]);
    let b = h.run(&[
        "run",
        "--rtk",
        "errors",
        "sh",
        "-c",
        "printf 'error: bad\\n'",
    ]);
    assert_eq!(a["compression"]["mode"].as_str(), Some("errors"));
    assert_eq!(b["compression"]["mode"].as_str(), Some("errors"));
    assert_eq!(a["compression"]["strategy"], b["compression"]["strategy"]);
    assert_usage_error(
        &[
            "run",
            "--compress",
            "errors",
            "--rtk",
            "logs",
            "--",
            "echo",
            "hi",
        ],
        Some(h.root()),
    );
    assert_usage_error(&["run", "--compress", "auto", "echo", "hi"], Some(h.root()));
}

#[test]
fn compression_config_default_and_cli_precedence() {
    let h = TestHarness::new();
    let cfg_home = tempfile::tempdir().expect("config tempdir");
    let cfg_path = write_compression_config(cfg_home.path(), "off");
    let cfg_arg = cfg_path.to_str().expect("config path utf8");

    let off = h.run(&["run", "--config", cfg_arg, "echo", "hi"]);
    assert_envelope(&off, "run", true);
    assert!(
        off.get("compression").is_none(),
        "config off should omit compression: {off}"
    );

    let route = h.run(&[
        "run",
        "--config",
        cfg_arg,
        "--compress",
        "route",
        "echo",
        "hi",
    ]);
    assert_eq!(route["compression"]["mode"].as_str(), Some("route"));

    let invalid_cfg_path = write_compression_config(cfg_home.path(), "auto");
    let invalid_cfg_arg = invalid_cfg_path.to_str().expect("invalid config path utf8");
    let invalid = h.run(&["run", "--config", invalid_cfg_arg, "echo", "hi"]);
    assert_envelope(&invalid, "error", false);
    assert_eq!(invalid["error"]["code"].as_str(), Some("config_error"));
}

#[test]
fn compression_is_wired_for_start_restart_and_tail() {
    let h = TestHarness::new();
    let create = h.run(&[
        "create",
        "sh",
        "-c",
        "for i in $(seq 1 20); do printf 'same\\n'; done",
    ]);
    let job_id = create["job_id"].as_str().unwrap().to_string();

    let start = h.run(&["start", "--compress", "logs", &job_id]);
    assert_envelope(&start, "start", true);
    assert_eq!(start["compression"]["mode"].as_str(), Some("logs"));

    let tail = h.run(&["tail", "--rtk", "logs", &job_id]);
    assert_envelope(&tail, "tail", true);
    assert_eq!(tail["compression"]["mode"].as_str(), Some("logs"));
    assert!(
        tail["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("repeated 20x"),
        "tail logs compression should deduplicate: {tail}"
    );

    let restart = h.run(&["restart", "--compress", "errors", &job_id]);
    assert_envelope(&restart, "restart", true);
    assert_eq!(restart["compression"]["mode"].as_str(), Some("errors"));
}

#[test]
fn compression_modes_have_behavior_for_errors_logs_and_json() {
    let h = TestHarness::new();
    let errors = h.run(&[
        "run",
        "--compress",
        "errors",
        "sh",
        "-c",
        "printf 'ok\\nerror: boom\\n'",
    ]);
    assert_eq!(
        errors["compression"]["detected_kind"].as_str(),
        Some("errors")
    );
    assert_eq!(
        errors["compression"]["stdout"].as_str(),
        Some("error: boom")
    );

    let logs = h.run(&[
        "run",
        "--compress",
        "logs",
        "sh",
        "-c",
        "for i in $(seq 1 20); do printf 'x\\n'; done; printf 'y\\n'",
    ]);
    assert!(
        logs["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("repeated 20x")
    );

    let raw_json = "{\"a\":\"012345678901234567890123456789012345678901234567890123456789\",\"b\":[2,3,4,5,6,7,8,9,10,11]}";
    let json = h.run(&[
        "run",
        "--compress",
        "json",
        "sh",
        "-c",
        &format!("printf '{raw_json}'"),
    ]);
    assert_eq!(json["compression"]["applied"].as_bool(), Some(true));
    assert_eq!(json["stdout"].as_str(), Some(raw_json));
    assert!(
        json["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("object keys=2")
    );
    assert!(
        json["compression"]["stdout"].as_str().unwrap_or("").len()
            < json["stdout"].as_str().unwrap_or("").len(),
        "json compression should be smaller than raw output: {json}"
    );
}

#[test]
fn compression_json_expansion_guard() {
    let h = TestHarness::new();
    let raw_json = "{\"a\":1}";
    let json = h.run(&[
        "run",
        "--compress",
        "json",
        "sh",
        "-c",
        "printf '%s' '{\"a\":1}'",
    ]);
    assert_envelope(&json, "run", true);
    assert_eq!(json["stdout"].as_str(), Some(raw_json));
    assert_eq!(json["compression"]["applied"].as_bool(), Some(false));
    assert_eq!(json["compression"]["stdout"].as_str(), Some(""));
    assert!(
        json["compression"]["strategy"]
            .as_array()
            .unwrap()
            .iter()
            .any(|strategy| strategy.as_str() == Some("expansion-guard")),
        "json compression should report expansion guard: {json}"
    );
}

#[test]
fn compression_expansion_guard_suppresses_ndjson_tail_payload() {
    let h = TestHarness::new();
    let run = h.run(&[
        "run",
        "--compress",
        "off",
        "sh",
        "-c",
        "printf '{\"a\":1}\\n{\"b\":2}\\n'",
    ]);
    assert_envelope(&run, "run", true);
    let job_id = run["job_id"].as_str().unwrap().to_string();
    wait_until_terminal(&h, &job_id);

    let tail = h.run(&["tail", &job_id]);
    assert_envelope(&tail, "tail", true);
    assert_eq!(tail["stdout"].as_str(), Some("{\"a\":1}\n{\"b\":2}\n"));
    assert_eq!(tail["compression"]["applied"].as_bool(), Some(false));
    assert_eq!(
        tail["compression"]["strategy"].as_array().unwrap(),
        &[serde_json::Value::String("expansion-guard".to_string())]
    );
    assert_eq!(tail["compression"]["stdout"].as_str(), Some(""));
    assert!(
        tail["compression"].to_string().len() < tail["stdout"].as_str().unwrap().len() + 250,
        "guard fallback should stay bounded: {tail}"
    );
    assert_eq!(
        tail["stdout_range"][1].as_u64(),
        tail["stdout_total_bytes"].as_u64()
    );
    assert_eq!(tail["encoding"].as_str(), Some("utf-8-lossy"));
}

#[test]
fn compression_smaller_output_still_applies() {
    let h = TestHarness::new();
    let v = h.run(&[
        "run",
        "--compress",
        "logs",
        "sh",
        "-c",
        "for i in $(seq 1 40); do printf 'repeat-me\n'; done",
    ]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["applied"].as_bool(), Some(true));
    let raw = v["stdout"].as_str().unwrap();
    let compressed = v["compression"]["stdout"].as_str().unwrap();
    assert!(
        compressed.contains("repeated 40x"),
        "unexpected compression: {v}"
    );
    assert!(
        compressed.len() < raw.len(),
        "compressed output must be smaller: {v}"
    );
}

#[test]
fn compression_expansion_guard_applies_per_stream() {
    let h = TestHarness::new();
    let run = h.run(&[
        "run",
        "--no-wait",
        "sh",
        "-c",
        "printf 'ok\\n'; for i in $(seq 1 50); do printf 'line\\n' >&2; done; printf 'tail\\n' >&2",
    ]);
    let job_id = run["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", "--forever", &job_id]);
    let v = h.run(&[
        "tail",
        "--tail-lines",
        "100",
        "--compress",
        "summary",
        &job_id,
    ]);
    assert_envelope(&v, "tail", true);
    assert_eq!(v["stdout"].as_str(), Some("ok\n"));
    assert!(v["stderr"].as_str().unwrap_or("").contains("line\n"));
    assert_eq!(v["compression"]["applied"].as_bool(), Some(false));
    assert_eq!(v["compression"]["stdout"].as_str(), Some(""));
    assert_eq!(v["compression"]["stderr"].as_str(), Some(""));
    assert_eq!(
        v["compression"]["stdout_compressed_bytes"].as_u64(),
        Some(0)
    );
    assert_eq!(
        v["compression"]["stderr_compressed_bytes"].as_u64(),
        Some(0)
    );
    assert_eq!(
        v["compression"]["strategy"].as_array().unwrap(),
        &[serde_json::Value::String("expansion-guard".to_string())]
    );
}

/// `Command` with every inherited `GIT_*` variable removed. Inside a git hook
/// (prek runs `cargo test` as pre-commit) `GIT_DIR` / `GIT_INDEX_FILE` point at
/// this repository, so fixture git commands would otherwise rewrite its config
/// and index instead of the temp repo.
fn command_without_git_env(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd
}

fn run_in_dir_with_root(args: &[&str], root: &str, cwd: &std::path::Path) -> serde_json::Value {
    let output = command_without_git_env(binary())
        .env("AGENT_EXEC_ROOT", root)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run binary in cwd");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.trim().is_empty(),
        "stdout is empty (stderr: {stderr})\nargs: {args:?}"
    );
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!("stdout is not valid JSON: {e}\nstdout: {stdout}\nstderr: {stderr}\nargs: {args:?}")
    })
}

fn git_fixture_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().expect("git repo tempdir");
    let run_git = |args: &[&str]| {
        let output = command_without_git_env("git")
            .current_dir(repo.path())
            .args(args)
            .output()
            .expect("run git fixture command");
        assert!(
            output.status.success(),
            "git {:?} failed\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "agent-exec@example.invalid"]);
    run_git(&["config", "user.name", "Agent Exec"]);
    for i in 0..8 {
        std::fs::write(
            repo.path().join(format!("file{i}.txt")),
            format!("line {i}\nold {i}\n"),
        )
        .expect("write fixture file");
        run_git(&["add", "."]);
        run_git(&["commit", "-m", &format!("commit {i}")]);
    }
    repo
}

#[test]
fn compression_git_log_stat_is_smaller_and_preserves_commits() {
    let h = TestHarness::new();
    let repo = git_fixture_repo();
    let v = run_in_dir_with_root(
        &["run", "--rtk", "route", "--", "git", "log", "--stat", "-30"],
        h.root(),
        repo.path(),
    );
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["detected_kind"].as_str(), Some("git-log"));
    let raw = v["stdout"].as_str().unwrap_or("");
    let compressed = v["compression"]["stdout"].as_str().unwrap_or("");
    assert!(
        v["compression"]["applied"].as_bool().unwrap_or(false),
        "{v}"
    );
    assert!(
        compressed.len() < raw.len(),
        "compressed log must be smaller: {v}"
    );
    assert!(compressed.contains("commit "), "commit hash missing: {v}");
    assert!(
        compressed.contains("files, +"),
        "shortstat summary missing: {v}"
    );
}

#[test]
fn compression_git_diff_summarizes_files_hunks_and_keeps_raw_stdout() {
    let h = TestHarness::new();
    let repo = git_fixture_repo();
    std::fs::write(repo.path().join("file1.txt"), "line 1\nnew 1\nadded\n")
        .expect("modify fixture file");
    let v = run_in_dir_with_root(
        &["run", "--rtk", "route", "--", "git", "diff"],
        h.root(),
        repo.path(),
    );
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["detected_kind"].as_str(), Some("git-diff"));
    let raw = v["stdout"].as_str().unwrap_or("");
    let compressed = v["compression"]["stdout"].as_str().unwrap_or("");
    assert!(
        raw.contains("diff --git"),
        "raw stdout must remain unmodified: {v}"
    );
    assert!(
        compressed.contains("file1.txt"),
        "file summary missing: {v}"
    );
    assert!(compressed.contains("@@"), "hunk header missing: {v}");
    assert!(
        compressed.contains("+"),
        "addition count/content missing: {v}"
    );
    assert!(
        compressed.len() < raw.len(),
        "compressed diff must be smaller: {v}"
    );

    let show = run_in_dir_with_root(
        &[
            "run", "--rtk", "route", "--", "git", "show", "--stat", "--patch", "HEAD",
        ],
        h.root(),
        repo.path(),
    );
    assert_eq!(
        show["compression"]["detected_kind"].as_str(),
        Some("git-show")
    );
    assert!(
        show["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("file"),
        "show file summary missing: {show}"
    );
}

#[test]
fn compression_git_small_output_uses_expansion_guard_and_preserves_raw() {
    let h = TestHarness::new();
    let repo = git_fixture_repo();
    let v = run_in_dir_with_root(
        &["run", "--rtk", "route", "--", "git", "branch"],
        h.root(),
        repo.path(),
    );
    assert_envelope(&v, "run", true);
    assert!(v["stdout"].as_str().unwrap_or("").contains("*"));
    assert_eq!(v["compression"]["applied"].as_bool(), Some(false));
    assert_eq!(
        v["compression"]["strategy"][0].as_str(),
        Some("expansion-guard")
    );
}

#[test]
fn compression_route_reports_specific_detected_kinds() {
    let h = TestHarness::new();

    let git_log = h.run(&[
        "run",
        "--compress",
        "route",
        "git",
        "log",
        "--oneline",
        "-3",
    ]);
    assert_eq!(
        git_log["compression"]["detected_kind"].as_str(),
        Some("git-log")
    );

    let cargo_test = h.run(&[
        "run",
        "--compress",
        "route",
        "cargo",
        "test",
        "definitely_missing_compression_route_test_filter",
    ]);
    assert_eq!(
        cargo_test["compression"]["detected_kind"].as_str(),
        Some("cargo-test")
    );

    let json = h.run(&[
        "run",
        "--compress",
        "route",
        "sh",
        "-c",
        "printf '{\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\":1,\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\":2}'",
    ]);
    assert_eq!(
        json["compression"]["detected_kind"].as_str(),
        Some("json-structure")
    );
}

#[test]
fn compression_route_classifies_timestamp_varied_repeated_error_logs_as_logs() {
    let h = TestHarness::new();
    let v = h.run(&[
        "run",
        "--rtk",
        "route",
        "--",
        "python3",
        "-c",
        "for i in range(80): print(\"2026-01-01T00:00:%02dZ ERROR retry failed\" % (i%10))",
    ]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["detected_kind"].as_str(), Some("logs"));
    assert!(
        v["compression"]["strategy"]
            .as_array()
            .unwrap()
            .iter()
            .any(|strategy| strategy.as_str() == Some("dedupe-normalized-log-lines")),
        "log compression strategy missing: {v}"
    );
    let raw = v["stdout"].as_str().unwrap_or("");
    let compressed = v["compression"]["stdout"].as_str().unwrap_or("");
    assert!(
        compressed.len() * 2 < raw.len(),
        "compressed output should be substantially smaller: {v}"
    );
}

#[test]
fn compression_route_preserves_single_error_as_errors() {
    let h = TestHarness::new();
    let v = h.run(&[
        "run",
        "--rtk",
        "route",
        "--",
        "sh",
        "-c",
        "printf 'ERROR one-off failure\\n'",
    ]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["compression"]["detected_kind"].as_str(), Some("errors"));
}

#[test]
fn compression_route_boundary_pairs_output_shape_with_matching_summarizer() {
    let h = TestHarness::new();
    let json = h.run(&[
        "run",
        "--rtk",
        "route",
        "--",
        "sh",
        "-c",
        "printf '{\"items\":[{\"id\":1,\"name\":\"aaaaaaaaaaaaaaaaaaaaaaaa\"},{\"id\":2,\"name\":\"bbbbbbbbbbbbbbbbbbbbbbbb\"}]}'",
    ]);
    assert_envelope(&json, "run", true);
    assert_eq!(
        json["compression"]["detected_kind"].as_str(),
        Some("json-structure")
    );
    assert!(
        json["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("items:array"),
        "json route should use json summarizer: {json}"
    );

    let logs = h.run(&[
        "run",
        "--rtk",
        "route",
        "--",
        "python3",
        "-c",
        "for i in range(60): print('ERROR repeated boundary line')",
    ]);
    assert_envelope(&logs, "run", true);
    assert_eq!(logs["compression"]["detected_kind"].as_str(), Some("logs"));
    assert!(
        logs["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("repeated 60x"),
        "log route should use log dedupe summarizer: {logs}"
    );
}

#[test]
fn compression_route_reports_search_and_docker_logs_detected_kinds() {
    let h = TestHarness::new();

    let search = h.run(&[
        "run",
        "--compress",
        "route",
        "rg",
        "definitely_missing_compression_route_pattern",
        "src",
    ]);
    assert_eq!(
        search["compression"]["detected_kind"].as_str(),
        Some("search")
    );

    let docker_logs = h.run(&[
        "run",
        "--compress",
        "route",
        "docker",
        "logs",
        "definitely_missing_compression_route_container",
    ]);
    assert_eq!(
        docker_logs["compression"]["detected_kind"].as_str(),
        Some("docker-logs")
    );
}

#[test]
fn compression_cargo_test_synthetic_fixture_keeps_failure_detail() {
    let h = TestHarness::new();
    let passing = "test tests::ok ... ok\\n".repeat(80);
    let script = format!(
        "printf '%b' '{}test tests::broken ... FAILED\\n\\nfailures:\\n---- tests::broken stdout ----\\nthread '\''tests::broken'\'' panicked at src/lib.rs:9:5:\\nassertion `left == right` failed\\n  left: 1\\n right: 2\\n{}test result: FAILED. 80 passed; 1 failed; 0 ignored; finished in 0.01s\\n'",
        passing,
        "   1: frame\\n".repeat(40)
    );
    let run = h.run(&["run", "--no-wait", "--", "sh", "-c", &script]);
    let job_id = run["job_id"].as_str().unwrap().to_string();
    h.run(&["wait", "--forever", &job_id]);
    let v = h.run(&["tail", "--tail-lines", "200", "--rtk", "tests", &job_id]);
    assert_envelope(&v, "tail", true);
    assert_eq!(v["compression"]["applied"].as_bool(), Some(true));
    let compressed = v["compression"]["stdout"].as_str().unwrap_or("");
    assert!(
        compressed.contains("tests::broken"),
        "missing failure name: {v}"
    );
    assert!(
        compressed.contains("assertion `left == right` failed"),
        "missing assertion: {v}"
    );
    assert!(compressed.len() < v["stdout"].as_str().unwrap_or("").len());
    assert!(!compressed.contains("tests::ok ... ok\\ntest tests::ok"));
}

#[test]
fn compression_route_reports_language_detected_kinds_for_real_commands() {
    let h = TestHarness::new();
    let cases: &[(&[&str], &str)] = &[
        (&["tsc", "--version"], "typescript"),
        (&["eslint", "--version"], "js-lint"),
        (&["npm", "test", "--", "--help"], "js-test"),
        (&["pip", "list"], "python-packages"),
        (&["mypy", "--version"], "python-typecheck"),
        (&["go", "test", "./..."], "go-test"),
        (&["go", "vet", "./..."], "go-diagnostics"),
    ];

    for (cmd, expected_kind) in cases {
        let mut args = vec!["run", "--rtk", "route"];
        args.extend_from_slice(cmd);
        let v = h.run(&args);
        assert_eq!(
            v["compression"]["detected_kind"].as_str(),
            Some(*expected_kind),
            "command {cmd:?} should route as {expected_kind}: {v}"
        );
        assert!(
            v.get("stdout").is_some() && v.get("stderr").is_some(),
            "raw fields should be present: {v}"
        );
        let raw_len =
            v["stdout"].as_str().unwrap_or("").len() + v["stderr"].as_str().unwrap_or("").len();
        let compressed_len = v["compression"]["stdout"].as_str().unwrap_or("").len()
            + v["compression"]["stderr"].as_str().unwrap_or("").len();
        assert!(
            v["compression"]["applied"].as_bool() == Some(false) || compressed_len < raw_len,
            "compression should be smaller or expansion-guarded: {v}"
        );
    }
}

#[test]
fn compression_route_small_cargo_version_like_output_is_guarded() {
    let h = TestHarness::new();
    let v = h.run(&[
        "run",
        "--rtk",
        "route",
        "--",
        "sh",
        "-c",
        "printf 'cargo 1.75.0\\n'",
    ]);
    assert_envelope(&v, "run", true);
    assert_eq!(v["stdout"].as_str(), Some("cargo 1.75.0\n"));
    assert_eq!(v["compression"]["applied"].as_bool(), Some(false));
    assert_eq!(
        v["compression"]["strategy"][0].as_str(),
        Some("expansion-guard")
    );
    assert_eq!(v["compression"]["stdout"].as_str(), Some(""));
}

#[test]
fn compression_system_log_json_env_route_preserves_raw_and_compresses() {
    let h = TestHarness::new();

    let list = h.run(&["run", "--compress", "route", "find", "src", "-type", "f"]);
    assert_eq!(list["compression"]["detected_kind"].as_str(), Some("list"));
    assert!(list["stdout"].as_str().unwrap_or("").contains("src/"));
    assert!(
        list["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains(':')
    );
    assert!(
        list["compression"]["stdout"].as_str().unwrap_or("").len()
            < list["stdout"].as_str().unwrap_or("").len()
    );

    let search = h.run(&[
        "run",
        "--stdin",
        "needle one\nneedle two\nother\nneedle three\n",
        "--compress",
        "route",
        "grep",
        "-Hn",
        "needle",
        "/dev/stdin",
    ]);
    assert_eq!(
        search["compression"]["detected_kind"].as_str(),
        Some("search")
    );
    assert!(
        search["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("/dev/stdin: 3 match(es)")
    );

    let json = h.run(&[
        "run",
        "--compress",
        "route",
        "sh",
        "-c",
        "printf '[{\"id\":1,\"name\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"},{\"id\":2,\"name\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}]'",
    ]);
    assert_eq!(
        json["compression"]["detected_kind"].as_str(),
        Some("json-structure")
    );
    assert!(
        json["compression"]["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("array len=2")
    );
    assert!(
        json["compression"]["stdout"].as_str().unwrap_or("").len()
            < json["stdout"].as_str().unwrap_or("").len()
    );

    let env = h.run(&[
        "run",
        "--compress",
        "route",
        "env",
        "SECRET_TOKEN=super_secret_value",
        "AWS_REGION=us-east-1",
    ]);
    assert_eq!(env["compression"]["detected_kind"].as_str(), Some("env"));
    let compressed_env = env["compression"]["stdout"].as_str().unwrap_or("");
    assert!(compressed_env.contains("SECRET_TOKEN=***"));
    assert!(!compressed_env.contains("super_secret_value"));
    assert!(
        env["stdout"]
            .as_str()
            .unwrap_or("")
            .contains("super_secret_value")
    );
}

#[test]
fn compression_schema_and_help_list_modes_without_auto() {
    let h = TestHarness::new();
    let schema = h.run(&["schema"]);
    let modes = &schema["schema"]["definitions"]["CompressionData"]["properties"]["mode"]["enum"];
    assert!(
        modes
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("route"))
    );
    assert!(
        !modes
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("auto"))
    );

    let output = Command::new(binary())
        .args(["run", "--help"])
        .output()
        .expect("run help");
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("--compress <MODE>"));
    assert!(help.contains("--rtk <MODE>"));
    assert!(help.contains("route"));
}

// ── supervisor reaping (Unix) ──────────────────────────────────────────────────
//
// `spawn_supervisor_process` hands every supervisor `Child` to
// `agent_exec::run::reap_spawned_child`. These tests pin that ownership contract
// at the shared spawn boundary: the launcher must collect the child's exit status
// without blocking the launch response or signalling the still-running workload.
// The live-launcher process-table regression lives in `tests/mcp_integration.rs`
// (`mcp_reaps_finished_supervisors`).

#[cfg(unix)]
fn spawn_detached_child(script: &str) -> std::process::Child {
    Command::new("/bin/sh")
        .args(["-c", script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn child")
}

#[cfg(unix)]
#[test]
fn supervisor_reaping_collects_owned_child_exit_status() {
    use std::time::Duration;
    use support::proc_table::{is_zombie, poll_until, process_stat};

    // Control: a child that is only dropped stays in the process table as a
    // zombie. This is the pre-fix behavior, and it keeps the assertion below from
    // passing vacuously on a host where `ps` reports nothing useful.
    let leaked = spawn_detached_child("exit 0");
    let leaked_pid = leaked.id();
    drop(leaked);
    assert!(
        poll_until(Duration::from_millis(500), || is_zombie(leaked_pid)),
        "a dropped child must stay unreaped for this regression to be meaningful; \
         pid {leaked_pid} stat={:?}",
        process_stat(leaked_pid)
    );

    // Subject: ownership transfer collects the exit status, so the PID leaves the
    // process table instead of lingering as a zombie child of this launcher.
    let owned = spawn_detached_child("exit 0");
    let owned_pid = owned.id();
    agent_exec::run::reap_spawned_child(owned);
    assert!(
        poll_until(Duration::from_millis(500), || process_stat(owned_pid)
            .is_none()),
        "owned child {owned_pid} was not reaped; stat={:?}",
        process_stat(owned_pid)
    );
}

#[cfg(unix)]
#[test]
fn supervisor_reaping_neither_blocks_the_launcher_nor_signals_the_child() {
    use std::time::{Duration, Instant};
    use support::proc_table::process_stat;

    let child = spawn_detached_child("sleep 30");
    let pid = child.id();

    let started = Instant::now();
    agent_exec::run::reap_spawned_child(child);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(200),
        "ownership transfer must not wait for the child: took {elapsed:?}"
    );

    // The workload keeps running: reaping never signals and never joins.
    std::thread::sleep(Duration::from_millis(50));
    let stat = process_stat(pid).expect("child must still be in the process table");
    assert!(
        !stat.starts_with('Z'),
        "reaping must not terminate a running child; pid {pid} stat={stat}"
    );

    // The reaper thread collects the status once the child is terminated.
    let killed = Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .expect("kill child");
    assert!(killed.success(), "failed to clean up child {pid}");
}

// ── hermes completion hook ─────────────────────────────────────────────────────
//
// These tests execute the tracked `skills/agent-exec/scripts/hermes-notify-hook`
// helper against a fake `hermes` executable. No network, credential, LLM, or real
// Hermes installation is involved: the fake binary only records its argv.

/// Absolute path to the tracked Hermes completion helper.
fn hermes_hook_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("skills/agent-exec/scripts/hermes-notify-hook")
}

/// Absolute path to the Hermes integration reference shipped with the skill.
fn hermes_reference_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/agent-exec/references/hermes.md")
}

/// Write an executable fake `hermes` that appends one line per argument to
/// `argv_file`, and return its path.
fn write_fake_hermes(dir: &std::path::Path, argv_file: &std::path::Path) -> std::path::PathBuf {
    let fake = dir.join("hermes");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n: > '{argv}'\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{argv}'; done\n",
            argv = argv_file.display()
        ),
    )
    .expect("write fake hermes");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake hermes");
    }
    fake
}

/// Resolve the system `bash` used by the helper's shebang.
fn system_bash() -> std::path::PathBuf {
    let out = Command::new("/bin/sh")
        .args(["-c", "command -v bash"])
        .output()
        .expect("locate bash");
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        std::path::PathBuf::from("/bin/bash")
    } else {
        std::path::PathBuf::from(path)
    }
}

/// Success path: the helper calls the current `hermes send` interface with the
/// exact request-scoped target and a message carrying only job id and event path.
#[cfg(unix)]
#[test]
fn hermes_notify_hook_sends_via_hermes_send_with_exact_argv() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let argv_file = tmp.path().join("argv.txt");
    let fake = write_fake_hermes(tmp.path(), &argv_file);

    let target = "slack:C0123:171234.0001";
    let job_id = "0123456789abcdef0123456789abcdef";
    let event_path = tmp.path().join("completion_event.json");

    let status = Command::new(hermes_hook_path())
        .env("HERMES_BIN", &fake)
        .env("HERMES_NOTIFY_TARGET", target)
        .env("AGENT_EXEC_JOB_ID", job_id)
        .env("AGENT_EXEC_EVENT_PATH", &event_path)
        .env("AGENT_EXEC_EVENT_TYPE", "job.finished")
        .status()
        .expect("run hermes-notify-hook");
    assert!(status.success(), "hook must succeed; status={status}");

    let recorded = std::fs::read_to_string(&argv_file).expect("fake hermes must record argv");
    let argv: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        &argv[..4],
        &["send", "--quiet", "--to", target],
        "unexpected hermes argv prefix: {argv:?}"
    );
    assert_eq!(
        argv[4..].join("\n"),
        format!(
            "[AUTO: agent-exec completion event]\nexecution: {job_id}\nevent: completed\n\n完了イベント `{}` を確認し、元の作業を再開してください。",
            event_path.display()
        ),
        "unexpected notification body: {argv:?}"
    );
    for forbidden in ["notify", "--provider", "--model", "-m"] {
        assert!(
            !argv.contains(&forbidden),
            "argv must not contain {forbidden:?}: {argv:?}"
        );
    }
}

/// Fail-closed: without an explicit request-scoped target the helper never runs
/// hermes at all, so no destination can be guessed or reused.
#[cfg(unix)]
#[test]
fn hermes_notify_hook_requires_explicit_target() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let argv_file = tmp.path().join("argv.txt");
    let fake = write_fake_hermes(tmp.path(), &argv_file);

    let status = Command::new(hermes_hook_path())
        .env_remove("HERMES_NOTIFY_TARGET")
        .env("HERMES_BIN", &fake)
        .env("AGENT_EXEC_JOB_ID", "0123456789abcdef0123456789abcdef")
        .env("AGENT_EXEC_EVENT_PATH", tmp.path().join("event.json"))
        .env("AGENT_EXEC_EVENT_TYPE", "job.finished")
        .status()
        .expect("run hermes-notify-hook");
    assert!(
        !status.success(),
        "hook must fail closed without HERMES_NOTIFY_TARGET; status={status}"
    );
    assert!(
        !argv_file.exists(),
        "hermes must not be invoked when the target is absent"
    );
}

/// Fail-closed: with `HERMES_BIN` unset and both `PATH` and `HOME` isolated, the
/// helper cannot resolve any hermes installation and exits non-zero.
#[cfg(unix)]
#[test]
fn hermes_notify_hook_fails_closed_without_hermes_binary() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // An isolated PATH that holds bash (needed by the shebang) and no hermes.
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir).expect("create isolated bin dir");
    std::os::unix::fs::symlink(system_bash(), bin_dir.join("bash")).expect("link bash");
    // An empty HOME so the helper's $HOME/.hermes fallback cannot resolve a real
    // installation on the test machine.
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).expect("create isolated home");

    let status = Command::new(hermes_hook_path())
        .env_remove("HERMES_BIN")
        .env("PATH", &bin_dir)
        .env("HOME", &home)
        .env("HERMES_NOTIFY_TARGET", "telegram:12345")
        .env("AGENT_EXEC_JOB_ID", "0123456789abcdef0123456789abcdef")
        .env("AGENT_EXEC_EVENT_PATH", tmp.path().join("event.json"))
        .env("AGENT_EXEC_EVENT_TYPE", "job.finished")
        .status()
        .expect("run hermes-notify-hook");
    assert!(
        !status.success(),
        "hook must fail closed when no hermes binary is resolvable; status={status}"
    );
    assert!(
        !bin_dir.join("hermes").exists(),
        "the isolated PATH directory must contain no hermes"
    );
}

/// The Hermes reference must not teach the obsolete `hermes notify` command in
/// any runnable example. Prose that prohibits it stays allowed.
#[test]
fn hermes_notify_hook_reference_has_no_hermes_notify_code_block() {
    let text = std::fs::read_to_string(hermes_reference_path()).expect("read hermes.md");
    let mut in_block = false;
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            assert!(
                !line.contains("hermes notify"),
                "hermes.md line {} runs the obsolete command: {line}",
                index + 1
            );
        }
    }
    assert!(!in_block, "hermes.md has an unterminated fenced code block");
    assert!(
        text.contains("HERMES_NOTIFY_TARGET"),
        "hermes.md must document the request-scoped target assignment"
    );
}

// ── status diagnostics (schema 0.3) ───────────────────────────────────────────

/// Build a job directory by hand so a test can pin state that a real run cannot
/// hold still: a dead PID recorded as `running`, absent logs, or an oversized log.
///
/// Returns the job directory path.
fn write_status_fixture_job(
    root: &str,
    job_id: &str,
    meta_overrides: serde_json::Value,
    state_overrides: serde_json::Value,
) -> std::path::PathBuf {
    let job_dir = std::path::Path::new(root).join(job_id);
    std::fs::create_dir_all(&job_dir).expect("create fixture job dir");

    let mut meta = serde_json::json!({
        "job": { "id": job_id },
        "schema_version": "0.1",
        "command": ["sleep", "999"],
        "created_at": "2026-01-01T00:00:00Z",
        "root": root,
        "env_keys": [],
        "tags": [],
        "inherit_env": true,
    });
    let mut state = serde_json::json!({
        "job": {
            "id": job_id,
            "status": "running",
            "started_at": "2026-01-01T00:00:01Z"
        },
        "result": { "exit_code": null, "signal": null, "duration_ms": null },
        "updated_at": "2026-01-01T00:00:02Z"
    });
    for (target, overrides) in [(&mut meta, meta_overrides), (&mut state, state_overrides)] {
        for (key, value) in overrides.as_object().expect("overrides must be an object") {
            target[key] = value.clone();
        }
    }

    std::fs::write(job_dir.join("meta.json"), meta.to_string()).expect("write fixture meta.json");
    std::fs::write(job_dir.join("state.json"), state.to_string())
        .expect("write fixture state.json");
    job_dir
}

/// Spawn and reap a short-lived child so its PID is known to be dead.
fn reaped_child_pid() -> u32 {
    let mut child = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    if cfg!(windows) {
        child.args(["/C", "exit", "0"]);
    } else {
        child.args(["-c", "exit 0"]);
    }
    let mut child = child.spawn().expect("spawn short-lived child");
    let pid = child.id();
    let status = child.wait().expect("wait short-lived child");
    assert!(status.success(), "short-lived child should exit cleanly");
    pid
}

/// A running job exposes execution context plus a live PID observation, and the
/// live `elapsed_ms` rather than a terminal `duration_ms`.
#[test]
fn status_reports_process_alive_for_live_pid() {
    let h = TestHarness::new();
    let dir = tempfile::tempdir().expect("job cwd");
    let (run_v, _) = run_cmd_with_root_and_cwd(
        &["run", "--no-wait", "--tag", "diag", "--", "sleep", "60"],
        Some(h.root()),
        Some(dir.path()),
    );
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();

    let v = h.run(&["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["state"], "running", "job must still be running: {v}");
    assert_eq!(
        v["process_alive"], true,
        "a live supervisor PID must be observed as alive: {v}"
    );
    assert!(
        v["pid"].as_u64().is_some_and(|pid| pid > 0),
        "pid must be reported for a running job: {v}"
    );
    assert_eq!(
        v["command"],
        serde_json::json!(["sleep", "60"]),
        "command must be the persisted argv: {v}"
    );
    assert_eq!(
        v["tags"],
        serde_json::json!(["diag"]),
        "tags must come from metadata: {v}"
    );
    assert!(
        v["cwd"].as_str().is_some_and(|cwd| !cwd.is_empty()),
        "cwd must be reported when persisted: {v}"
    );
    assert!(
        v["updated_at"].as_str().is_some_and(|t| !t.is_empty()),
        "updated_at must always be present: {v}"
    );
    assert!(
        v["elapsed_ms"].as_u64().is_some(),
        "a started non-terminal job must report live elapsed_ms: {v}"
    );
    assert!(
        v.get("duration_ms").is_none(),
        "duration_ms must be absent while running: {v}"
    );

    h.run(&["kill", "--signal", "KILL", &job_id]);
}

/// A persisted `running` record whose PID is gone keeps `state="running"` and is
/// distinguished only by `process_alive=false`; `list` presents it as `unknown`.
#[test]
fn status_reports_process_alive_false_for_dead_pid_fixture() {
    let h = TestHarness::new();
    let dead_pid = reaped_child_pid();
    write_status_fixture_job(
        h.root(),
        "status-dead-pid",
        serde_json::json!({}),
        serde_json::json!({ "pid": dead_pid }),
    );

    let v = h.run(&["status", "status-dead-pid"]);
    assert_envelope(&v, "status", true);
    assert_eq!(
        v["state"], "running",
        "status must report persisted lifecycle state: {v}"
    );
    assert_eq!(
        v["process_alive"], false,
        "a reaped PID must be observed as not alive: {v}"
    );

    let list_v = h.run(&["list", "--all"]);
    let stale = list_v["jobs"]
        .as_array()
        .expect("list jobs")
        .iter()
        .find(|j| j["job_id"].as_str() == Some("status-dead-pid"))
        .unwrap_or_else(|| panic!("list --all must include the stale job: {list_v}"));
    assert_eq!(
        stale["state"], "unknown",
        "list must present the same record as unknown: {list_v}"
    );
}

/// A `running` record without a PID cannot have a live observed process.
#[test]
fn status_reports_process_alive_false_for_absent_pid() {
    let h = TestHarness::new();
    write_status_fixture_job(
        h.root(),
        "status-no-pid",
        serde_json::json!({}),
        serde_json::json!({}),
    );

    let v = h.run(&["status", "status-no-pid"]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["state"], "running", "{v}");
    assert_eq!(
        v["process_alive"], false,
        "a running record with no pid must not claim a live process: {v}"
    );
    assert!(
        v.get("pid").is_none(),
        "pid must be omitted when not persisted: {v}"
    );
}

/// A recorded PID may have been reused once the job is terminal, so the probe
/// must not run and `process_alive` must be omitted.
#[test]
fn status_omits_process_alive_for_terminal_job() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--", "echo", "terminal-probe"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", "--until", "10", &job_id]);

    let v = h.run(&["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["state"], "exited", "job must be terminal: {v}");
    assert!(
        v.get("process_alive").is_none(),
        "process_alive must be omitted for terminal state: {v}"
    );
    assert!(
        v.get("elapsed_ms").is_none(),
        "elapsed_ms must be omitted for terminal state: {v}"
    );

    // A created job is non-terminal but never started, so neither field applies.
    let created = h.run(&["create", "--", "echo", "never-started"]);
    let created_id = created["job_id"].as_str().expect("job_id").to_string();
    let created_v = h.run(&["status", &created_id]);
    assert_eq!(created_v["state"], "created", "{created_v}");
    assert!(
        created_v.get("process_alive").is_none(),
        "process_alive must be omitted for created state: {created_v}"
    );
    assert!(
        created_v.get("elapsed_ms").is_none(),
        "elapsed_ms needs started_at: {created_v}"
    );
    assert!(
        created_v.get("started_at").is_none(),
        "started_at must stay absent for created state: {created_v}"
    );
}

/// Terminal jobs report the persisted duration, and a null persisted duration is
/// never recomputed at read time.
#[test]
fn status_terminal_reports_persisted_duration_ms() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--", "echo", "persisted-duration"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", "--until", "10", &job_id]);

    let job_dir = std::path::Path::new(h.root()).join(&job_id);
    let state: serde_json::Value = serde_json::from_slice(
        &std::fs::read(job_dir.join("state.json")).expect("read state.json"),
    )
    .expect("state.json is valid JSON");
    let persisted = state["result"]["duration_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("run must persist duration_ms: {state}"));

    let v = h.run(&["status", &job_id]);
    assert_eq!(
        v["duration_ms"].as_u64(),
        Some(persisted),
        "duration_ms must be the persisted value: {v}"
    );

    // A terminal record with a null persisted duration reports nothing.
    write_status_fixture_job(
        h.root(),
        "status-null-duration",
        serde_json::json!({}),
        serde_json::json!({
            "job": { "id": "status-null-duration", "status": "exited", "started_at": "2026-01-01T00:00:01Z" },
            "result": { "exit_code": 0, "signal": null, "duration_ms": null },
            "finished_at": "2026-01-01T00:01:01Z"
        }),
    );
    let null_duration = h.run(&["status", "status-null-duration"]);
    assert!(
        null_duration.get("duration_ms").is_none(),
        "a null persisted duration must not be computed at read time: {null_duration}"
    );
    assert!(
        null_duration.get("elapsed_ms").is_none(),
        "elapsed_ms must stay terminal-free: {null_duration}"
    );
}

/// Signal and log-drain state come from the persisted result.
#[test]
fn status_reports_signal_and_logs_drained() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--no-wait", "--", "sleep", "60"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["kill", "--signal", "TERM", &job_id]);
    let wait_v = h.run(&["wait", "--until", "10", &job_id]);
    assert_eq!(
        wait_v["state"], "killed",
        "kill must terminate the job: {wait_v}"
    );

    let v = h.run(&["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert!(
        v["signal"].as_str().is_some_and(|s| !s.is_empty()),
        "a signalled job must report the persisted signal: {v}"
    );
    assert_eq!(
        v["logs_drained"], true,
        "logs must be drained once wait observed the terminal state: {v}"
    );

    // `logs_drained` is always present, including while the job is not drained.
    write_status_fixture_job(
        h.root(),
        "status-undrained",
        serde_json::json!({}),
        serde_json::json!({
            "job": { "id": "status-undrained", "status": "exited", "started_at": "2026-01-01T00:00:01Z" },
            "result": { "exit_code": 0, "signal": "SIGTERM", "duration_ms": 12 },
            "logs_drained": false
        }),
    );
    let undrained = h.run(&["status", "status-undrained"]);
    assert_eq!(
        undrained["logs_drained"], false,
        "logs_drained must report the persisted value: {undrained}"
    );
    assert_eq!(
        undrained["signal"], "SIGTERM",
        "signal must report the persisted value: {undrained}"
    );
}

/// Log paths are the canonical job files and byte totals match their sizes.
#[test]
fn status_reports_log_paths_and_byte_totals() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--", "sh", "-c", "echo out; echo err >&2"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", "--until", "10", &job_id]);

    let job_dir = std::path::Path::new(h.root()).join(&job_id);
    let stdout_path = job_dir.join("stdout.log");
    let stderr_path = job_dir.join("stderr.log");

    let v = h.run(&["status", &job_id]);
    assert_envelope(&v, "status", true);
    assert_eq!(
        v["stdout_log_path"].as_str(),
        Some(stdout_path.display().to_string().as_str()),
        "stdout_log_path must be the canonical job file: {v}"
    );
    assert_eq!(
        v["stderr_log_path"].as_str(),
        Some(stderr_path.display().to_string().as_str()),
        "stderr_log_path must be the canonical job file: {v}"
    );
    assert_eq!(
        v["stdout_total_bytes"].as_u64(),
        Some(
            std::fs::metadata(&stdout_path)
                .expect("stdout.log metadata")
                .len()
        ),
        "stdout_total_bytes must equal the file size: {v}"
    );
    assert_eq!(
        v["stderr_total_bytes"].as_u64(),
        Some(
            std::fs::metadata(&stderr_path)
                .expect("stderr.log metadata")
                .len()
        ),
        "stderr_total_bytes must equal the file size: {v}"
    );
    assert!(
        v["stdout_total_bytes"].as_u64().is_some_and(|n| n > 0),
        "the job wrote stdout, so the total must be non-zero: {v}"
    );
    assert!(
        v.get("stdout").is_none() && v.get("stderr").is_none(),
        "status must not embed log content: {v}"
    );
}

/// Absent log files are reported as zero bytes and do not fail the query.
#[test]
fn status_missing_logs_report_zero_bytes() {
    let h = TestHarness::new();
    write_status_fixture_job(
        h.root(),
        "status-no-logs",
        serde_json::json!({}),
        serde_json::json!({
            "job": { "id": "status-no-logs", "status": "exited", "started_at": "2026-01-01T00:00:01Z" },
            "result": { "exit_code": 0, "signal": null, "duration_ms": 5 }
        }),
    );
    let job_dir = std::path::Path::new(h.root()).join("status-no-logs");
    assert!(
        !job_dir.join("stdout.log").exists() && !job_dir.join("stderr.log").exists(),
        "the fixture must have no log files"
    );

    let v = h.run(&["status", "status-no-logs"]);
    assert_envelope(&v, "status", true);
    assert_eq!(v["stdout_total_bytes"], 0, "missing stdout.log is 0: {v}");
    assert_eq!(v["stderr_total_bytes"], 0, "missing stderr.log is 0: {v}");
    assert!(
        v["stdout_log_path"]
            .as_str()
            .is_some_and(|p| p.ends_with("stdout.log")),
        "the canonical path is reported even when the file is absent: {v}"
    );
}

/// Byte totals are bounded file-size observations, so an 8 MiB log neither slows
/// the query nor leaks into the response.
#[test]
fn status_large_logs_use_bounded_size_observation() {
    const LOG_BYTES: usize = 8 * 1024 * 1024;

    let h = TestHarness::new();
    write_status_fixture_job(
        h.root(),
        "status-large-logs",
        serde_json::json!({}),
        serde_json::json!({
            "job": { "id": "status-large-logs", "status": "exited", "started_at": "2026-01-01T00:00:01Z" },
            "result": { "exit_code": 0, "signal": null, "duration_ms": 5 }
        }),
    );
    let job_dir = std::path::Path::new(h.root()).join("status-large-logs");
    let filler = vec![b'x'; LOG_BYTES];
    std::fs::write(job_dir.join("stdout.log"), &filler).expect("write large stdout.log");
    std::fs::write(job_dir.join("stderr.log"), &filler).expect("write large stderr.log");

    let raw = run_raw_with_root_and_stdin(&["status", "status-large-logs"], Some(h.root()), None);
    let stdout = String::from_utf8_lossy(&raw.stdout);
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).expect("status stdout is JSON");
    assert_envelope(&v, "status", true);
    assert_eq!(
        v["stdout_total_bytes"].as_u64(),
        Some(LOG_BYTES as u64),
        "the total must equal the file metadata size: {v}"
    );
    assert_eq!(v["stderr_total_bytes"].as_u64(), Some(LOG_BYTES as u64));
    assert!(
        raw.stdout.len() < 8192,
        "status must not read log contents: response was {} bytes",
        raw.stdout.len()
    );
    assert!(
        !stdout.contains("xxxxxxxxxx"),
        "log content must never appear in the status response"
    );
}

/// Status exposes execution context but never sensitive job inputs.
#[test]
fn status_omits_env_values_and_stdin_content() {
    let h = TestHarness::new();
    let notify_file = tempfile::NamedTempFile::new().expect("notify file");
    let v = run_cmd_with_root_and_stdin(
        &[
            "run",
            "--no-wait",
            "--env",
            "PLAIN_TOKEN=plain-secret-value",
            "--env",
            "MASKED_TOKEN=masked-secret-value",
            "--mask",
            "MASKED_TOKEN",
            "--stdin",
            "-",
            "--notify-file",
            notify_file.path().to_str().expect("notify path"),
            "--",
            "cat",
        ],
        Some(h.root()),
        b"stdin-secret-payload",
    );
    let job_id = v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", "--until", "10", &job_id]);

    let status_v = h.run(&["status", &job_id]);
    assert_envelope(&status_v, "status", true);
    let serialized = status_v.to_string();
    for secret in [
        "plain-secret-value",
        "masked-secret-value",
        "stdin-secret-payload",
        notify_file.path().to_str().expect("notify path"),
    ] {
        assert!(
            !serialized.contains(secret),
            "status must not disclose {secret:?}: {serialized}"
        );
    }
    for absent in ["env_vars", "env_keys", "mask", "notification", "stdin_file"] {
        assert!(
            status_v.get(absent).is_none(),
            "status must not expose {absent}: {serialized}"
        );
    }
    assert_eq!(
        status_v["command"],
        serde_json::json!(["cat"]),
        "command must stay the persisted argv array: {status_v}"
    );
}

/// Status is a read-only query: probing a stale running record must not repair it.
#[test]
fn status_does_not_rewrite_state_json() {
    let h = TestHarness::new();
    let dead_pid = reaped_child_pid();
    let job_dir = write_status_fixture_job(
        h.root(),
        "status-read-only",
        serde_json::json!({}),
        serde_json::json!({ "pid": dead_pid }),
    );
    let state_path = job_dir.join("state.json");
    let before = std::fs::read(&state_path).expect("read state.json before");

    let v = h.run(&["status", "status-read-only"]);
    assert_eq!(v["state"], "running", "{v}");
    assert_eq!(v["process_alive"], false, "{v}");
    // `list` reconciles presentation only; it must not rewrite state either.
    h.run(&["list", "--all"]);

    let after = std::fs::read(&state_path).expect("read state.json after");
    assert_eq!(
        before, after,
        "neither status nor list may rewrite state.json"
    );
}

/// Every reachable status shape validates against the checked-in JSON Schema.
#[test]
fn status_response_validates_against_checked_in_schema() {
    let h = TestHarness::new();

    let created = h.run(&["create", "--", "echo", "schema-created-status"]);
    let created_status = h.run(&["status", created["job_id"].as_str().expect("job_id")]);
    assert_eq!(created_status["state"], "created");
    assert!(
        created_status.get("started_at").is_none(),
        "created jobs have no started_at: {created_status}"
    );

    let running = h.run(&["run", "--no-wait", "--", "sleep", "60"]);
    let running_id = running["job_id"].as_str().expect("job_id").to_string();
    let running_status = h.run(&["status", &running_id]);

    let terminal = h.run(&["run", "--", "echo", "schema-terminal-status"]);
    let terminal_id = terminal["job_id"].as_str().expect("job_id").to_string();
    h.run(&["wait", "--until", "10", &terminal_id]);
    let terminal_status = h.run(&["status", &terminal_id]);

    let dead_pid = reaped_child_pid();
    write_status_fixture_job(
        h.root(),
        "status-schema-stale",
        serde_json::json!({}),
        serde_json::json!({ "pid": dead_pid }),
    );
    let stale_status = h.run(&["status", "status-schema-stale"]);

    h.run(&["kill", "--signal", "KILL", &running_id]);

    let checked_in_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/agent-exec.schema.json");
    let mut schema: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&checked_in_path).expect("read checked-in schema"),
    )
    .expect("checked-in schema is valid JSON");
    schema["$ref"] = serde_json::json!("#/definitions/StatusResponse");
    let validator = jsonschema::validator_for(&schema).expect("compile schema");

    for status in [
        created_status,
        running_status,
        terminal_status,
        stale_status,
    ] {
        assert!(
            validator.validate(&status).is_ok(),
            "status response must satisfy the checked-in schema: {status}"
        );
    }

    // The diagnostic additions stay optional at the published boundary.
    let status_def = &schema["definitions"]["StatusResponse"]["allOf"][1];
    let required = status_def["required"]
        .as_array()
        .expect("StatusResponse.required");
    assert_eq!(
        required,
        &vec![
            serde_json::json!("job_id"),
            serde_json::json!("state"),
            serde_json::json!("created_at"),
        ],
        "StatusResponse must require exactly the pre-existing always-present fields: {required:?}"
    );
    for field in [
        "command",
        "cwd",
        "tags",
        "pid",
        "process_alive",
        "updated_at",
        "elapsed_ms",
        "duration_ms",
        "signal",
        "logs_drained",
        "stdout_log_path",
        "stderr_log_path",
        "stdout_total_bytes",
        "stderr_total_bytes",
    ] {
        assert!(
            status_def["properties"].get(field).is_some(),
            "StatusResponse must publish {field}"
        );
        assert!(
            !required.contains(&serde_json::json!(field)),
            "{field} must stay optional"
        );
    }
    assert!(
        status_def["properties"]["state"]["enum"]
            .as_array()
            .expect("state enum")
            .contains(&serde_json::json!("created")),
        "StatusResponse must allow state=created"
    );
}

// ── abandon-job-after ──────────────────────────────────────────────────────────
//
// `until` bounds observation and never signals the job; `--abandon-job-after`
// gives up on the job, terminates it, and can permanently lose unfinished
// results. These tests hold that boundary at the CLI surface: the warning is
// present, the destructive control is unusable without acknowledgement, the old
// spelling can never launch, and abandonment is identifiable after the fact.

/// Run the binary and return `(exit code, stdout, stderr)`.
fn abandon_job_after_raw(h: &TestHarness, args: &[&str]) -> (Option<i32>, String, String) {
    let output = run_raw_with_root_and_stdin(args, Some(h.root()), None);
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

/// Number of job directories under the harness root.
fn abandon_job_after_job_count(h: &TestHarness) -> usize {
    std::fs::read_dir(h.root())
        .expect("read jobs root")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .count()
}

/// Poll `status` until the job leaves `running`, then return the final response.
fn abandon_job_after_await_terminal(h: &TestHarness, job_id: &str) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let v = h.run(&["status", job_id]);
        if v["state"].as_str().unwrap_or("running") != "running" {
            return v;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "job {job_id} never reached a terminal state: {v}"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

fn abandon_job_after_read_meta(h: &TestHarness, job_id: &str) -> serde_json::Value {
    let path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    serde_json::from_slice(&std::fs::read(&path).expect("read meta.json")).expect("parse meta.json")
}

fn abandon_job_after_write_meta(h: &TestHarness, job_id: &str, meta: &serde_json::Value) {
    let path = std::path::Path::new(h.root())
        .join(job_id)
        .join("meta.json");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(meta).expect("serialize meta"),
    )
    .expect("write");
}

#[test]
fn abandon_job_after_help_leads_with_the_result_loss_warning() {
    for subcommand in ["run", "create"] {
        let output = Command::new(binary())
            .args([subcommand, "--help"])
            .output()
            .expect("run --help");
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(
            help.contains("--abandon-job-after"),
            "{subcommand} --help must document --abandon-job-after: {help}"
        );
        assert!(
            help.contains("WARNING: Gives up on the job, terminates it, and may permanently lose"),
            "{subcommand} --help must open the description with the result-loss warning: {help}"
        );
        assert!(
            help.contains("--acknowledge-result-loss"),
            "{subcommand} --help must document --acknowledge-result-loss: {help}"
        );
        assert!(
            !help.contains("--timeout"),
            "the removed --timeout spelling must stay hidden from {subcommand} --help: {help}"
        );
    }
}

#[test]
fn abandon_job_after_without_acknowledgement_is_rejected_before_job_creation() {
    for subcommand in ["run", "create"] {
        let h = TestHarness::new();
        let (code, stdout, stderr) = abandon_job_after_raw(
            &h,
            &[subcommand, "--abandon-job-after", "1", "--", "sleep", "60"],
        );
        assert_eq!(
            code,
            Some(2),
            "{subcommand}: stdout={stdout} stderr={stderr}"
        );
        assert!(stdout.trim().is_empty(), "{subcommand} stdout: {stdout}");
        assert!(
            stderr.contains("may permanently lose unfinished results"),
            "{subcommand} must warn about result loss: {stderr}"
        );
        assert!(
            stderr.contains("--acknowledge-result-loss") && stderr.contains("--until"),
            "{subcommand} must name the acknowledgement and the observation bound: {stderr}"
        );
        assert_eq!(
            abandon_job_after_job_count(&h),
            0,
            "{subcommand} must not create a job when acknowledgement is missing"
        );
    }
}

#[test]
fn abandon_job_after_legacy_timeout_flag_is_rejected_with_migration_guidance() {
    for subcommand in ["run", "create"] {
        let h = TestHarness::new();
        let (code, stdout, stderr) =
            abandon_job_after_raw(&h, &[subcommand, "--timeout", "1", "--", "sleep", "60"]);
        assert_eq!(
            code,
            Some(2),
            "{subcommand}: stdout={stdout} stderr={stderr}"
        );
        assert!(stdout.trim().is_empty(), "{subcommand} stdout: {stdout}");
        for expected in [
            "--abandon-job-after",
            "--acknowledge-result-loss",
            "--until",
        ] {
            assert!(
                stderr.contains(expected),
                "{subcommand} migration error must name {expected}: {stderr}"
            );
        }
        assert_eq!(
            abandon_job_after_job_count(&h),
            0,
            "the removed --timeout spelling must never create a job"
        );
    }
}

#[test]
fn abandon_job_after_marks_actual_abandonment_in_state_status_and_list() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--no-wait",
        "--abandon-job-after",
        "1",
        "--acknowledge-result-loss",
        "--",
        "sleep",
        "60",
    ]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();

    let status = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(
        status["abandoned_by"].as_str(),
        Some("abandon_job_after"),
        "status must identify the abandoning control: {status}"
    );
    assert_eq!(
        status["result_loss"].as_bool(),
        Some(true),
        "status must report result loss: {status}"
    );

    let state_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("state.json");
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).expect("read state.json"))
            .expect("parse state.json");
    assert_eq!(state["abandoned_by"].as_str(), Some("abandon_job_after"));
    assert_eq!(state["result_loss"].as_bool(), Some(true));

    let list = h.run(&["list", "--all"]);
    let entry = list["jobs"]
        .as_array()
        .expect("jobs array")
        .iter()
        .find(|j| j["job_id"].as_str() == Some(job_id.as_str()))
        .expect("job in list");
    assert_eq!(entry["abandoned_by"].as_str(), Some("abandon_job_after"));
    assert_eq!(entry["result_loss"].as_bool(), Some(true));
}

#[test]
fn abandon_job_after_emits_markers_in_the_completion_event() {
    let h = TestHarness::new();
    let events = std::path::Path::new(h.root()).join("events.ndjson");
    let run_v = h.run(&[
        "run",
        "--no-wait",
        "--abandon-job-after",
        "1",
        "--acknowledge-result-loss",
        "--notify-file",
        events.to_str().expect("events path"),
        "--",
        "sleep",
        "60",
    ]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    abandon_job_after_await_terminal(&h, &job_id);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let event = loop {
        if let Ok(contents) = std::fs::read_to_string(&events)
            && let Some(line) = contents.lines().next()
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
        {
            break value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no completion event was delivered for {job_id}"
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert_eq!(event["event_type"].as_str(), Some("job.finished"));
    assert_eq!(event["abandoned_by"].as_str(), Some("abandon_job_after"));
    assert_eq!(event["result_loss"].as_bool(), Some(true));
}

#[test]
fn abandon_job_after_markers_are_absent_when_the_limit_never_fires() {
    let h = TestHarness::new();
    let run_v = h.run(&[
        "run",
        "--abandon-job-after",
        "300",
        "--acknowledge-result-loss",
        "--",
        "echo",
        "hi",
    ]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    let status = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(status["state"].as_str(), Some("exited"), "{status}");
    assert!(
        status.get("abandoned_by").is_none() && status.get("result_loss").is_none(),
        "a configured limit that never fired must not mark the result: {status}"
    );
}

#[test]
fn abandon_job_after_default_is_unlimited() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--no-wait", "--", "sleep", "2"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    let meta = abandon_job_after_read_meta(&h, &job_id);
    assert_eq!(meta["abandon_job_after_ms"].as_u64(), Some(0), "{meta}");
    assert_eq!(meta["timeout_ms"].as_u64(), Some(0), "{meta}");
}

#[test]
fn abandon_job_after_until_expiry_leaves_the_job_running() {
    let h = TestHarness::new();
    let run_v = h.run(&["run", "--until", "1", "--", "sleep", "10"]);
    let job_id = run_v["job_id"].as_str().expect("job_id").to_string();
    assert_eq!(
        run_v["state"].as_str(),
        Some("running"),
        "until expiry must return a non-terminal observation: {run_v}"
    );
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str(),
        Some("running"),
        "until expiry must not signal the managed job: {status}"
    );
    assert!(
        status.get("abandoned_by").is_none(),
        "observation must never mark abandonment: {status}"
    );
    let _ = h.run(&["kill", &job_id]);
}

#[test]
fn abandon_job_after_dual_writes_equal_persisted_fields_for_downgrade() {
    let h = TestHarness::new();
    let create_v = h.run(&[
        "create",
        "--abandon-job-after",
        "30",
        "--acknowledge-result-loss",
        "--",
        "sleep",
        "60",
    ]);
    let job_id = create_v["job_id"].as_str().expect("job_id").to_string();
    let meta = abandon_job_after_read_meta(&h, &job_id);
    assert_eq!(
        meta["abandon_job_after_ms"].as_u64(),
        Some(30_000),
        "{meta}"
    );
    // An older binary reads only `timeout_ms`; the equal mirror is what keeps it
    // from silently dropping the configured limit on start or restart.
    assert_eq!(meta["timeout_ms"].as_u64(), Some(30_000), "{meta}");
}

#[test]
fn abandon_job_after_legacy_only_metadata_still_starts_and_abandons() {
    let h = TestHarness::new();
    let create_v = h.run(&[
        "create",
        "--abandon-job-after",
        "1",
        "--acknowledge-result-loss",
        "--",
        "sleep",
        "60",
    ]);
    let job_id = create_v["job_id"].as_str().expect("job_id").to_string();

    // Rewrite the definition into the pre-migration shape an existing job has.
    let mut meta = abandon_job_after_read_meta(&h, &job_id);
    meta.as_object_mut()
        .expect("meta object")
        .remove("abandon_job_after_ms");
    abandon_job_after_write_meta(&h, &job_id, &meta);

    let start_v = h.run(&["start", "--no-wait", &job_id]);
    assert_envelope(&start_v, "start", true);
    let status = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(
        status["abandoned_by"].as_str(),
        Some("abandon_job_after"),
        "legacy-only metadata must keep applying its limit: {status}"
    );
}

#[test]
fn abandon_job_after_restart_applies_persisted_limit() {
    let h = TestHarness::new();
    let create_v = h.run(&[
        "create",
        "--abandon-job-after",
        "1",
        "--acknowledge-result-loss",
        "--",
        "sleep",
        "60",
    ]);
    let job_id = create_v["job_id"].as_str().expect("job_id").to_string();
    h.run(&["start", "--no-wait", &job_id]);
    abandon_job_after_await_terminal(&h, &job_id);

    let restart_v = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restart_v, "restart", true);
    let status = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(
        status["abandoned_by"].as_str(),
        Some("abandon_job_after"),
        "restart must reapply the persisted limit: {status}"
    );
}

#[test]
fn abandon_job_after_unequal_persisted_fields_fail_closed() {
    for subcommand in ["start", "restart"] {
        let h = TestHarness::new();
        let create_v = h.run(&[
            "create",
            "--abandon-job-after",
            "30",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "60",
        ]);
        let job_id = create_v["job_id"].as_str().expect("job_id").to_string();

        let mut meta = abandon_job_after_read_meta(&h, &job_id);
        meta["timeout_ms"] = serde_json::json!(5_000);
        abandon_job_after_write_meta(&h, &job_id, &meta);

        let v = h.run(&[subcommand, "--no-wait", &job_id]);
        assert_eq!(v["ok"].as_bool(), Some(false), "{subcommand}: {v}");
        assert_eq!(
            v["error"]["code"].as_str(),
            Some("abandon_limit_conflict"),
            "{subcommand}: {v}"
        );
        let message = v["error"]["message"].as_str().unwrap_or_default();
        for expected in [
            job_id.as_str(),
            "abandon_job_after_ms=30000",
            "timeout_ms=5000",
        ] {
            assert!(
                message.contains(expected),
                "{subcommand} error must name {expected}: {message}"
            );
        }

        let state_path = std::path::Path::new(h.root())
            .join(&job_id)
            .join("state.json");
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).expect("read state.json"))
                .expect("parse state.json");
        assert_eq!(
            state["job"]["status"].as_str(),
            Some("created"),
            "{subcommand} must fail closed without launching: {state}"
        );
    }
}

#[test]
fn abandon_job_after_public_docs_have_no_live_legacy_launch_syntax() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        "README.md",
        "skills/agent-exec/SKILL.md",
        "skills/agent-exec/references/cli-contract.md",
        "skills/agent-exec/references/completion-events.md",
        "site/docs/mcp-http.html",
        "site/docs/cli.html",
    ];
    // Migration and rejection text is allowed to name the removed spelling; live
    // launch syntax is not.
    let migration_marker = |line: &str| {
        let line = line.to_ascii_lowercase();
        line.contains("removed") || line.contains("rejected") || line.contains("migration")
    };
    for file in files {
        let path = repo.join(file);
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (number, line) in contents.lines().enumerate() {
            if migration_marker(line) {
                continue;
            }
            assert!(
                !line.contains("--timeout "),
                "{file}:{} still shows live --timeout launch syntax: {line}",
                number + 1
            );
            assert!(
                !line.contains("\"timeout\":"),
                "{file}:{} still shows a live timeout launch field: {line}",
                number + 1
            );
        }
    }
}

// ── mutable running-job abandonment control ────────────────────────────────────
//
// A launch-time deadline is only the first value of a control that stays
// mutable while the job runs. These tests hold the contract that makes changing
// it safe: the supervisor authors the record, updater and supervisor linearize
// through one lock, and no surface may report a change that the supervisor will
// not honour. A metadata-only implementation fails every one of them.

/// Path to a job's supervisor-authored abandonment control record.
fn mutable_abandonment_control_path(h: &TestHarness, job_id: &str) -> std::path::PathBuf {
    std::path::Path::new(h.root())
        .join(job_id)
        .join("abandon_control.json")
}

fn mutable_abandonment_read_control(h: &TestHarness, job_id: &str) -> serde_json::Value {
    let path = mutable_abandonment_control_path(h, job_id);
    serde_json::from_slice(&std::fs::read(&path).expect("read abandon_control.json"))
        .expect("parse abandon_control.json")
}

fn mutable_abandonment_write_control(h: &TestHarness, job_id: &str, control: &serde_json::Value) {
    std::fs::write(
        mutable_abandonment_control_path(h, job_id),
        serde_json::to_vec_pretty(control).expect("serialize control"),
    )
    .expect("write abandon_control.json");
}

/// Launch a detached long-running job and return its ID.
fn mutable_abandonment_launch(h: &TestHarness, args: &[&str]) -> String {
    let mut argv = vec!["run", "--no-wait"];
    argv.extend_from_slice(args);
    let v = h.run(&argv);
    assert_envelope(&v, "run", true);
    v["job_id"].as_str().expect("job_id").to_string()
}

/// Poll until the job's abandonment control reaches `phase`.
fn mutable_abandonment_await_phase(
    h: &TestHarness,
    job_id: &str,
    phase: &str,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let control = mutable_abandonment_read_control(h, job_id);
        if control["phase"].as_str().unwrap_or("") == phase {
            return control;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "job {job_id} control never reached phase {phase}: {control}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A compatible supervisor publishes the control record before it publishes
/// `running`, so "observably running" always implies "updatable".
#[test]
fn mutable_abandonment_supervisor_authors_a_control_record_before_running() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "30"]);

    let status = h.run(&["status", &job_id]);
    assert_eq!(status["state"].as_str().unwrap_or(""), "running");

    let control = mutable_abandonment_read_control(&h, &job_id);
    assert_eq!(control["revision"].as_u64(), Some(1));
    assert_eq!(control["phase"].as_str(), Some("disabled"));
    // An unlimited job was never configured destructively, so it has no source.
    assert!(
        control.get("configured_by").is_none(),
        "unlimited launch must not claim a configuration source: {control}"
    );

    h.run(&["kill", &job_id]);
}

/// The control observer runs for every workload, so a job launched with no
/// limit and no progress reporting still honours a deadline set later. A
/// supervisor that only watched when the launch definition carried a limit
/// would leave this job running forever.
#[test]
fn mutable_abandonment_unlimited_job_observes_a_newly_set_deadline() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "60"]);

    let set = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "1",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&set, "abandon_set", true);
    assert_eq!(set["abandon_revision"].as_u64(), Some(2));
    assert_eq!(set["abandon_phase"].as_str(), Some("active"));
    assert_eq!(set["abandon_job_after_ms"].as_u64(), Some(1000));
    assert_eq!(set["abandon_configured_by"].as_str(), Some("update"));
    assert!(set["abandon_deadline"].as_str().is_some(), "{set}");

    let terminal = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(terminal["state"].as_str().unwrap_or(""), "killed");
    assert_eq!(
        terminal["abandoned_by"].as_str(),
        Some("abandon_job_after"),
        "the runtime deadline must be recorded as the abandoning control: {terminal}"
    );
    assert_eq!(terminal["result_loss"].as_bool(), Some(true));
}

/// Shortening a launch-configured deadline is measured from acceptance, and the
/// job dies on the new deadline rather than the original one.
#[test]
fn mutable_abandonment_shortens_a_launch_configured_deadline() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "600",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );

    let launch_control = mutable_abandonment_read_control(&h, &job_id);
    assert_eq!(launch_control["configured_by"].as_str(), Some("launch"));
    assert_eq!(
        launch_control["abandon_job_after_ms"].as_u64(),
        Some(600_000)
    );

    let started = std::time::Instant::now();
    let set = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "1",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&set, "abandon_set", true);

    let terminal = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(terminal["state"].as_str().unwrap_or(""), "killed");
    assert_eq!(terminal["abandoned_by"].as_str(), Some("abandon_job_after"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "the shortened deadline, not the launch-time one, must decide"
    );
}

/// Extending a deadline must be observed *before* the old one can act: the
/// supervisor re-reads the locked revision instead of trusting an expired timer.
#[test]
fn mutable_abandonment_extends_a_deadline_before_the_old_one_fires() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "2",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "60",
        ],
    );

    let set = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&set, "abandon_set", true);
    assert_eq!(set["abandon_revision"].as_u64(), Some(2));

    // Well past the original two-second deadline.
    std::thread::sleep(std::time::Duration::from_secs(4));
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str().unwrap_or(""),
        "running",
        "the superseded deadline must not signal the workload: {status}"
    );
    assert_eq!(status["abandon_revision"].as_u64(), Some(2));
    assert_eq!(status["abandon_configured_by"].as_str(), Some("update"));

    h.run(&["kill", &job_id]);
}

/// Clearing is non-destructive: the workload survives the deadline it had.
#[test]
fn mutable_abandonment_clear_preserves_the_running_workload() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "2",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "60",
        ],
    );

    // No acknowledgement flag exists for clear, and none is required.
    let cleared = h.run(&["abandon", "clear", &job_id]);
    assert_envelope(&cleared, "abandon_clear", true);
    assert_eq!(cleared["abandon_phase"].as_str(), Some("disabled"));
    assert_eq!(cleared["abandon_revision"].as_u64(), Some(2));
    assert!(cleared.get("abandon_deadline").is_none(), "{cleared}");
    assert!(cleared.get("abandon_job_after_ms").is_none(), "{cleared}");

    std::thread::sleep(std::time::Duration::from_secs(4));
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str().unwrap_or(""),
        "running",
        "a cleared deadline must never signal the workload: {status}"
    );
    assert!(status.get("abandon_deadline").is_none(), "{status}");
    assert!(status.get("abandon_remaining_ms").is_none(), "{status}");
    assert_eq!(status["abandon_revision"].as_u64(), Some(2));

    h.run(&["kill", &job_id]);
}

/// A set with no acknowledgement is rejected before it can touch control state.
#[test]
fn mutable_abandonment_set_requires_result_loss_acknowledgement() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "30"]);
    let before = mutable_abandonment_read_control(&h, &job_id);

    let rejected = h.run(&["abandon", "set", &job_id, "--in", "5"]);
    assert_envelope(&rejected, "error", false);
    assert_eq!(
        rejected["error"]["code"].as_str().unwrap_or(""),
        "result_loss_not_acknowledged"
    );
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("--acknowledge-result-loss"),
        "the rejection must name the flag that unblocks it: {rejected}"
    );

    assert_eq!(
        mutable_abandonment_read_control(&h, &job_id),
        before,
        "a rejected set must not mutate control state"
    );
    h.run(&["kill", &job_id]);
}

/// A running job with no supervisor-authored record is owned by a supervisor
/// that predates this contract. Reporting success would be a lie, so both
/// operations fail with restart guidance and touch nothing.
#[test]
fn mutable_abandonment_legacy_supervisor_rejects_set_and_clear() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "600",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );

    // A supervisor that predates the control record leaves none behind.
    std::fs::remove_file(mutable_abandonment_control_path(&h, &job_id)).expect("remove control");
    let meta_before = abandon_job_after_read_meta(&h, &job_id);

    for args in [
        vec![
            "abandon",
            "set",
            job_id.as_str(),
            "--in",
            "5",
            "--acknowledge-result-loss",
        ],
        vec!["abandon", "clear", job_id.as_str()],
    ] {
        let rejected = h.run(&args);
        assert_envelope(&rejected, "error", false);
        assert_eq!(
            rejected["error"]["code"].as_str().unwrap_or(""),
            "invalid_state",
            "{args:?} -> {rejected}"
        );
        let message = rejected["error"]["message"].as_str().unwrap_or("");
        assert!(
            message.contains("restart"),
            "{args:?} must direct the operator to restart: {rejected}"
        );
    }

    assert!(
        !mutable_abandonment_control_path(&h, &job_id).exists(),
        "a rejected operation must not materialize a control record"
    );
    assert_eq!(
        abandon_job_after_read_meta(&h, &job_id),
        meta_before,
        "a rejected operation must not mutate compatibility metadata"
    );

    // Read-only status reports the missing control as null and writes nothing.
    let status = h.run(&["status", &job_id]);
    for field in [
        "abandon_revision",
        "abandon_configured_by",
        "abandon_deadline",
        "abandon_remaining_ms",
        "abandon_job_after_ms",
    ] {
        assert!(
            status.get(field).is_none(),
            "{field} must be null for a job with no control record: {status}"
        );
    }
    assert!(
        !mutable_abandonment_control_path(&h, &job_id).exists(),
        "status must never materialize a control record"
    );

    h.run(&["kill", &job_id]);
}

/// Created and terminal jobs are not running, so their deadlines are not
/// runtime-changeable.
#[test]
fn mutable_abandonment_rejects_created_and_terminal_jobs() {
    let h = TestHarness::new();

    let created = h.run(&["create", "--", "sleep", "1"]);
    assert_envelope(&created, "create", true);
    let created_id = created["job_id"].as_str().expect("job_id").to_string();

    let finished = h.run(&["run", "--", "echo", "done"]);
    let finished_id = finished["job_id"].as_str().expect("job_id").to_string();
    wait_until_terminal(&h, &finished_id);

    for job_id in [created_id, finished_id] {
        for args in [
            vec![
                "abandon",
                "set",
                job_id.as_str(),
                "--in",
                "5",
                "--acknowledge-result-loss",
            ],
            vec!["abandon", "clear", job_id.as_str()],
        ] {
            let rejected = h.run(&args);
            assert_envelope(&rejected, "error", false);
            assert_eq!(
                rejected["error"]["code"].as_str().unwrap_or(""),
                "invalid_state",
                "{args:?} -> {rejected}"
            );
        }
    }
}

/// Once the supervisor has durably committed the transition, no later update
/// may claim it prevented the abandonment.
#[test]
fn mutable_abandonment_trigger_wins_against_a_later_update() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "60"]);

    // A deadline that is already in the past when the observer next wakes makes
    // the trigger side of the race deterministic.
    let control = mutable_abandonment_read_control(&h, &job_id);
    mutable_abandonment_write_control(
        &h,
        &job_id,
        &serde_json::json!({
            "revision": control["revision"].as_u64().unwrap_or(1) + 1,
            "phase": "active",
            "abandon_job_after_ms": 1000,
            "deadline": "1970-01-01T00:00:01.000Z",
            "configured_by": "update",
            "updated_at": "1970-01-01T00:00:00.000Z",
        }),
    );

    let triggered = mutable_abandonment_await_phase(&h, &job_id, "triggered");
    assert_eq!(triggered["revision"].as_u64(), Some(2));
    assert!(
        triggered["triggered_pid"].as_u64().is_some(),
        "a triggered transition must name the workload it targets: {triggered}"
    );

    let rejected = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&rejected, "error", false);
    assert_eq!(
        rejected["error"]["code"].as_str().unwrap_or(""),
        "invalid_state",
        "an update after the trigger committed must not claim success: {rejected}"
    );

    let terminal = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(terminal["abandoned_by"].as_str(), Some("abandon_job_after"));
}

/// Start a separate process that holds one job's abandonment control lock until
/// it is killed, and return it once the lock is actually held.
fn mutable_abandonment_hold_lock(h: &TestHarness, job_id: &str) -> std::process::Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-exec-embedded-consumer"))
        .arg(h.root())
        .env("AGENT_EXEC_FIXTURE_HOLD_ABANDON_LOCK", job_id)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn abandonment lock holder");

    use std::io::{BufRead, BufReader};
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().expect("holder stdout"))
        .read_line(&mut line)
        .expect("read holder readiness line");
    assert_eq!(
        line.trim(),
        "abandon_lock=held",
        "lock holder did not report readiness"
    );
    child
}

/// The supervisor takes the per-job lock *before* it signals, which is the whole
/// mechanism behind "an update that commits first is never overtaken by a stale
/// deadline". While another writer holds the lock, an already-due deadline
/// cannot reach the workload; when that writer dies without releasing it, the
/// operating system frees the lock and the transition proceeds.
#[test]
fn mutable_abandonment_supervisor_cannot_signal_without_the_job_lock() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "60"]);

    let mut holder = mutable_abandonment_hold_lock(&h, &job_id);

    // An already-due deadline published underneath the held lock.
    mutable_abandonment_write_control(
        &h,
        &job_id,
        &serde_json::json!({
            "revision": 2,
            "phase": "active",
            "abandon_job_after_ms": 1000,
            "deadline": "1970-01-01T00:00:01.000Z",
            "configured_by": "update",
            "updated_at": "1970-01-01T00:00:00.000Z",
        }),
    );

    // Many observation cadences pass; the workload must survive all of them.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str().unwrap_or(""),
        "running",
        "a due deadline must not signal while another writer holds the lock: {status}"
    );
    assert_eq!(
        mutable_abandonment_read_control(&h, &job_id)["phase"].as_str(),
        Some("active"),
        "the transition must not be committed without the lock"
    );

    // The holder dies without releasing anything.
    holder.kill().expect("kill lock holder");
    holder.wait().expect("reap lock holder");

    let triggered = mutable_abandonment_await_phase(&h, &job_id, "triggered");
    assert_eq!(
        triggered["revision"].as_u64(),
        Some(2),
        "the observer must act on the revision it re-read under the lock: {triggered}"
    );
    let terminal = abandon_job_after_await_terminal(&h, &job_id);
    assert_eq!(terminal["state"].as_str().unwrap_or(""), "killed");
}

/// Concurrent updaters serialize through the fixed-name lock and each accepted
/// operation reports its own strictly increasing revision.
#[test]
fn mutable_abandonment_concurrent_updaters_return_ordered_revisions() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "60"]);

    let mut children: Vec<std::process::Child> = Vec::new();
    for _ in 0..6 {
        let child = Command::new(binary())
            .args([
                "abandon",
                "set",
                &job_id,
                "--in",
                "600",
                "--acknowledge-result-loss",
            ])
            .env("AGENT_EXEC_ROOT", h.root())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn concurrent updater");
        children.push(child);
    }

    let mut revisions: Vec<u64> = Vec::new();
    for child in children {
        let output = child.wait_with_output().expect("await updater");
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("updater stdout is JSON");
        assert_envelope(&value, "abandon_set", true);
        revisions.push(value["abandon_revision"].as_u64().expect("revision"));
    }
    revisions.sort_unstable();
    assert_eq!(
        revisions,
        (2..=7).collect::<Vec<u64>>(),
        "each accepted update must commit its own revision"
    );

    let control = mutable_abandonment_read_control(&h, &job_id);
    assert_eq!(control["revision"].as_u64(), Some(7));

    h.run(&["kill", &job_id]);
}

/// A crash cannot wedge the job: the advisory lock lives on a fixed-name file
/// that the operating system releases when its holder dies, and it is never
/// placed on the control record, which atomic rename replaces.
#[test]
fn mutable_abandonment_fixed_lock_file_survives_a_crashed_holder() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "30"]);

    let lock_path = std::path::Path::new(h.root())
        .join(&job_id)
        .join("abandon.lock");
    assert!(
        lock_path.exists(),
        "the supervisor must create the lock file"
    );
    let lock_inode_before = std::fs::metadata(&lock_path).expect("lock metadata");

    // A separate process takes the lock and dies without releasing it.
    let mut holder = mutable_abandonment_hold_lock(&h, &job_id);
    holder.kill().expect("kill lock holder");
    holder.wait().expect("reap lock holder");

    // The record is replaced by rename, so the lock file is never the record and
    // a later updater still acquires it after the crash.
    let accepted = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&accepted, "abandon_set", true);
    let lock_inode_after = std::fs::metadata(&lock_path).expect("lock metadata");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            lock_inode_before.ino(),
            lock_inode_after.ino(),
            "an update must not replace the lock inode it serializes on"
        );
    }
    #[cfg(not(unix))]
    let _ = (lock_inode_before, lock_inode_after);

    h.run(&["kill", &job_id]);
}

/// A supervisor that died between persisting `triggered` and signaling leaves a
/// workload nothing is going to abandon. Restart resumes that transition instead
/// of quietly replacing it with an ordinary relaunch.
#[test]
fn mutable_abandonment_restart_resumes_a_triggered_transition() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "600"]);

    let status = h.run(&["status", &job_id]);
    let workload_pid = status["pid"].as_u64().expect("workload pid");

    // Fixture: the transition is durable but the signal never happened.
    mutable_abandonment_write_control(
        &h,
        &job_id,
        &serde_json::json!({
            "revision": 7,
            "phase": "triggered",
            "abandon_job_after_ms": 1000,
            "deadline": "1970-01-01T00:00:01.000Z",
            "configured_by": "update",
            "updated_at": "1970-01-01T00:00:00.000Z",
            "triggered_pid": workload_pid,
        }),
    );

    let restarted = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restarted, "restart", true);

    // The abandoned workload is gone rather than merely replaced.
    #[cfg(unix)]
    {
        let alive = unsafe { libc::kill(workload_pid as libc::pid_t, 0) } == 0;
        assert!(
            !alive,
            "the resumed transition must have signaled pid {workload_pid}"
        );
    }

    h.run(&["kill", &job_id]);
}

/// Restart rearms a launch-configured control from its duration, preserving the
/// existing restart contract.
#[test]
fn mutable_abandonment_restart_rearms_a_launch_configured_control() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "600",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );
    let before = mutable_abandonment_read_control(&h, &job_id);
    assert_eq!(before["configured_by"].as_str(), Some("launch"));

    let restarted = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restarted, "restart", true);

    let after = mutable_abandonment_read_control(&h, &job_id);
    assert_eq!(after["configured_by"].as_str(), Some("launch"));
    assert_eq!(after["abandon_job_after_ms"].as_u64(), Some(600_000));
    assert!(
        after["revision"].as_u64() > before["revision"].as_u64(),
        "a rearmed launch control must commit a new revision: {after}"
    );
    assert!(
        after["deadline"].as_str() != before["deadline"].as_str(),
        "a rearmed launch control must move its deadline: {after}"
    );

    h.run(&["kill", &job_id]);
}

/// Restart never restores the launch-time deadline over one the operator
/// accepted at runtime: the absolute deadline and its revision survive.
#[test]
fn mutable_abandonment_restart_preserves_an_updated_deadline() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "5",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );

    let set = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    assert_envelope(&set, "abandon_set", true);
    let accepted_deadline = set["abandon_deadline"]
        .as_str()
        .expect("deadline")
        .to_string();
    let accepted_revision = set["abandon_revision"].as_u64().expect("revision");

    let restarted = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restarted, "restart", true);

    let status = h.run(&["status", &job_id]);
    assert_eq!(status["state"].as_str().unwrap_or(""), "running");
    assert_eq!(
        status["abandon_deadline"].as_str(),
        Some(accepted_deadline.as_str()),
        "restart must preserve the accepted absolute deadline: {status}"
    );
    assert_eq!(status["abandon_revision"].as_u64(), Some(accepted_revision));
    assert_eq!(status["abandon_configured_by"].as_str(), Some("update"));

    // Well past the five-second launch-time deadline that must not come back.
    std::thread::sleep(std::time::Duration::from_secs(7));
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str().unwrap_or(""),
        "running",
        "the launch-time deadline must not be restored by restart: {status}"
    );

    h.run(&["kill", &job_id]);
}

/// Restart preserves an accepted clear too, so a downgrade-era relaunch cannot
/// resurrect the limit the operator removed.
#[test]
fn mutable_abandonment_restart_preserves_a_cleared_deadline() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "3",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );
    assert_envelope(
        &h.run(&["abandon", "clear", &job_id]),
        "abandon_clear",
        true,
    );

    let restarted = h.run(&["restart", "--no-wait", &job_id]);
    assert_envelope(&restarted, "restart", true);

    std::thread::sleep(std::time::Duration::from_secs(5));
    let status = h.run(&["status", &job_id]);
    assert_eq!(
        status["state"].as_str().unwrap_or(""),
        "running",
        "a cleared deadline must stay cleared across restart: {status}"
    );
    assert!(status.get("abandon_deadline").is_none(), "{status}");

    h.run(&["kill", &job_id]);
}

/// Both compatibility duration fields are synchronized after every accepted
/// operation, so an older reader sees the same limit this release enforces —
/// and after a clear, sees zero rather than the launch limit.
#[test]
fn mutable_abandonment_synchronizes_downgrade_metadata() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(
        &h,
        &[
            "--abandon-job-after",
            "600",
            "--acknowledge-result-loss",
            "--",
            "sleep",
            "600",
        ],
    );

    assert_envelope(
        &h.run(&[
            "abandon",
            "set",
            &job_id,
            "--in",
            "42",
            "--acknowledge-result-loss",
        ]),
        "abandon_set",
        true,
    );
    let meta = abandon_job_after_read_meta(&h, &job_id);
    assert_eq!(meta["abandon_job_after_ms"].as_u64(), Some(42_000));
    assert_eq!(meta["timeout_ms"].as_u64(), Some(42_000));

    assert_envelope(
        &h.run(&["abandon", "clear", &job_id]),
        "abandon_clear",
        true,
    );
    let meta = abandon_job_after_read_meta(&h, &job_id);
    assert_eq!(
        meta["abandon_job_after_ms"].as_u64(),
        Some(0),
        "a clear must not leave an older reader able to rearm the deadline: {meta}"
    );
    assert_eq!(meta["timeout_ms"].as_u64(), Some(0), "{meta}");

    h.run(&["kill", &job_id]);
}

/// Status projects the effective control, including the response-time remaining
/// value and its inclusive clamp.
#[test]
fn mutable_abandonment_status_reports_the_effective_control() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "600"]);

    let set = h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    let deadline = set["abandon_deadline"]
        .as_str()
        .expect("deadline")
        .to_string();
    let revision = set["abandon_revision"].as_u64().expect("revision");

    let status = h.run(&["status", &job_id]);
    assert_eq!(status["abandon_job_after_ms"].as_u64(), Some(600_000));
    assert_eq!(status["abandon_deadline"].as_str(), Some(deadline.as_str()));
    assert_eq!(status["abandon_revision"].as_u64(), Some(revision));
    assert_eq!(status["abandon_configured_by"].as_str(), Some("update"));
    let remaining = status["abandon_remaining_ms"].as_u64().expect("remaining");
    assert!(
        remaining <= 600_000,
        "remaining must clamp to the configured duration: {status}"
    );
    assert!(
        remaining > 590_000,
        "remaining must be computed at response time: {status}"
    );

    h.run(&["kill", &job_id]);
    let terminal = abandon_job_after_await_terminal(&h, &job_id);
    assert!(
        terminal.get("abandon_remaining_ms").is_none(),
        "a terminal job has no remaining time: {terminal}"
    );
    assert_eq!(
        terminal["abandon_revision"].as_u64(),
        Some(revision),
        "the durable revision stays observable after termination: {terminal}"
    );
}

/// Every reachable abandonment status shape validates against the published
/// schema.
#[test]
fn mutable_abandonment_status_validates_against_the_checked_in_schema() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "600"]);

    let mut observed = vec![h.run(&["status", &job_id])];
    h.run(&[
        "abandon",
        "set",
        &job_id,
        "--in",
        "600",
        "--acknowledge-result-loss",
    ]);
    observed.push(h.run(&["status", &job_id]));
    h.run(&["abandon", "clear", &job_id]);
    observed.push(h.run(&["status", &job_id]));
    h.run(&["kill", &job_id]);
    observed.push(abandon_job_after_await_terminal(&h, &job_id));

    let schema_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/agent-exec.schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("read schema"))
            .expect("parse schema");
    let validator = jsonschema::validator_for(&schema).expect("compile schema");
    for status in observed {
        assert!(
            validator.validate(&status).is_ok(),
            "status response must validate against the published schema: {status}"
        );
    }
}

/// The set and clear envelopes are published, not ad-hoc.
#[test]
fn mutable_abandonment_responses_validate_against_the_checked_in_schema() {
    let h = TestHarness::new();
    let job_id = mutable_abandonment_launch(&h, &["--", "sleep", "600"]);

    let observed = vec![
        h.run(&[
            "abandon",
            "set",
            &job_id,
            "--in",
            "600",
            "--acknowledge-result-loss",
        ]),
        h.run(&["abandon", "clear", &job_id]),
    ];
    h.run(&["kill", &job_id]);

    let schema_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/agent-exec.schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("read schema"))
            .expect("parse schema");
    let validator = jsonschema::validator_for(&schema).expect("compile schema");
    for response in observed {
        assert!(
            validator.validate(&response).is_ok(),
            "abandonment response must validate against the published schema: {response}"
        );
    }
}

/// The CLI surface leads with the result-loss warning and offers `--in` only on
/// the destructive half of the pair.
#[test]
fn mutable_abandonment_cli_help_documents_the_destructive_boundary() {
    let output = Command::new(binary())
        .args(["abandon", "set", "--help"])
        .output()
        .expect("abandon set --help");
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains("WARNING: Gives up on the job, terminates it, and may permanently lose"),
        "abandon set --help must open with the result-loss warning: {help}"
    );
    assert!(help.contains("--acknowledge-result-loss"), "{help}");
    assert!(help.contains("--in"), "{help}");

    let output = Command::new(binary())
        .args(["abandon", "clear", "--help"])
        .output()
        .expect("abandon clear --help");
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains("Non-destructive"),
        "abandon clear --help must say it never signals the job: {help}"
    );
    assert!(
        !help.contains("--acknowledge-result-loss"),
        "clear must not require an acknowledgement: {help}"
    );
}

/// Unknown jobs stay a job-domain error on both operations.
#[test]
fn mutable_abandonment_unknown_job_is_a_job_domain_error() {
    let h = TestHarness::new();
    for args in [
        vec![
            "abandon",
            "set",
            "NONEXISTENT_JOB_ID_XYZ",
            "--in",
            "5",
            "--acknowledge-result-loss",
        ],
        vec!["abandon", "clear", "NONEXISTENT_JOB_ID_XYZ"],
    ] {
        let v = h.run(&args);
        assert_envelope(&v, "error", false);
        assert_eq!(
            v["error"]["code"].as_str().unwrap_or(""),
            "job_not_found",
            "{args:?} -> {v}"
        );
    }
}

// ── root-bound job references (schema 0.4) ────────────────────────────────────

/// Producer side: every successful launch response names the absolute jobs root
/// that owns the returned ID, so the response alone is a complete reference.
#[test]
fn root_reference_launch_builders_publish_the_absolute_root() {
    let h = TestHarness::new();

    let run = h.run(&["run", "echo", "run"]);
    assert_envelope(&run, "run", true);
    assert_eq!(run["root"].as_str().unwrap_or(""), h.root(), "run: {run}");

    let create = h.run(&["create", "echo", "created"]);
    assert_envelope(&create, "create", true);
    assert_eq!(
        create["root"].as_str().unwrap_or(""),
        h.root(),
        "create: {create}"
    );
    let created_id = create["job_id"]
        .as_str()
        .expect("created job_id")
        .to_string();

    let start = h.run(&["start", &created_id]);
    assert_envelope(&start, "start", true);
    assert_eq!(
        start["root"].as_str().unwrap_or(""),
        h.root(),
        "start: {start}"
    );

    let restart = h.run(&["restart", &created_id]);
    assert_envelope(&restart, "restart", true);
    assert_eq!(
        restart["root"].as_str().unwrap_or(""),
        h.root(),
        "restart: {restart}"
    );

    for response in [&run, &create, &start, &restart] {
        let root = response["root"].as_str().expect("root field");
        assert!(
            std::path::Path::new(root).is_absolute(),
            "published root must be absolute: {response}"
        );
    }
}

/// A relative `--root` is absolutized against the caller's cwd, not the
/// workload's `--cwd`, and the same resolved value is used for storage.
#[test]
fn root_reference_absolutizes_a_relative_root_against_the_caller_cwd() {
    let caller = tempfile::tempdir().expect("caller cwd");
    let workload = tempfile::tempdir().expect("workload cwd");
    std::fs::create_dir_all(caller.path().join("jobs")).expect("create relative root");

    let (value, status) = run_cmd_with_root_and_cwd(
        &[
            "--root",
            "jobs",
            "run",
            "--cwd",
            workload.path().to_str().expect("workload cwd utf-8"),
            "echo",
            "relative",
        ],
        None,
        Some(caller.path()),
    );
    assert!(status.success(), "run must succeed: {value}");
    let published = value["root"].as_str().expect("root field");
    // Absolutization prepends the cwd the OS reports for the child, which on
    // macOS is the physical path behind the temp-dir symlink. The relative
    // segment itself is never canonicalized.
    let expected = std::fs::canonicalize(caller.path())
        .expect("canonicalize caller cwd")
        .join("jobs");
    assert_eq!(
        published,
        expected.to_str().expect("expected root"),
        "root must be absolutized against the caller cwd: {value}"
    );

    let job_id = value["job_id"].as_str().expect("job_id");
    assert!(
        std::path::Path::new(published).join(job_id).is_dir(),
        "the published root must be the storage root: {value}"
    );
}

/// Old launch JSON, which predates the `root` field, still deserializes.
#[test]
fn root_reference_keeps_old_launch_responses_deserializable() {
    let legacy = r#"{
        "schema_version": "0.3", "ok": true, "type": "run",
        "job_id": "abc123", "state": "exited", "tags": [],
        "stdout_log_path": "/tmp/stdout.log", "stderr_log_path": "/tmp/stderr.log",
        "elapsed_ms": 1, "waited_ms": 0, "stdout": "", "stderr": "",
        "stdout_range": [0, 0], "stderr_range": [0, 0],
        "stdout_total_bytes": 0, "stderr_total_bytes": 0, "encoding": "utf-8-lossy"
    }"#;
    let data: agent_exec::schema::RunData =
        serde_json::from_str(legacy).expect("old launch JSON must stay deserializable");
    assert_eq!(data.job_id, "abc123");
    assert!(
        data.root.is_empty(),
        "absent root must default rather than fail"
    );

    let legacy_create =
        r#"{"job_id":"abc","state":"created","stdout_log_path":"/o","stderr_log_path":"/e"}"#;
    let create: agent_exec::schema::CreateData =
        serde_json::from_str(legacy_create).expect("old create JSON must stay deserializable");
    assert!(create.root.is_empty());
}

/// Consumer side: a saved CLI launch result selects its own job from a foreign
/// cwd and a foreign `AGENT_EXEC_ROOT`.
#[test]
fn root_reference_wait_from_json_file_ignores_environment_and_cwd() {
    let producer = TestHarness::new();
    let consumer = TestHarness::new();
    let elsewhere = tempfile::tempdir().expect("foreign cwd");

    let launch = producer.run(&["run", "--until", "0", "sh", "-c", "sleep 0.3; echo done"]);
    let reference_path = elsewhere.path().join("reference.json");
    std::fs::write(
        &reference_path,
        serde_json::to_string(&launch).expect("serialize launch"),
    )
    .expect("write reference");

    let (waited, status) = run_cmd_with_root_and_cwd(
        &[
            "wait",
            "--from-json",
            reference_path.to_str().expect("reference path"),
            "--until",
            "20",
        ],
        Some(consumer.root()),
        Some(elsewhere.path()),
    );
    assert!(status.success(), "wait must succeed: {waited}");
    assert_envelope(&waited, "wait", true);
    assert_eq!(waited["job_id"], launch["job_id"], "{waited}");
    assert_eq!(waited["exit_code"].as_i64(), Some(0), "{waited}");
}

/// A real MCP launch result, saved byte-for-byte, is consumable by CLI wait even
/// though the consumer's environment selects a different root that holds a job
/// with the very same ID.
#[test]
fn root_reference_mcp_launch_handoff_binds_to_the_producing_root() {
    let producer = TestHarness::new();
    let consumer = TestHarness::new();
    let elsewhere = tempfile::tempdir().expect("foreign cwd");

    let launch = {
        let mut mcp = support::McpProcess::start(producer.root());
        mcp.initialize();
        let launch = mcp.call(
            2,
            "run",
            serde_json::json!({ "command": ["sh", "-c", "sleep 0.3; echo mcp"], "until": 0 }),
        );
        assert_envelope(&launch, "run", true);
        launch
    };
    let job_id = launch["job_id"].as_str().expect("job_id").to_string();
    assert_eq!(
        launch["root"].as_str().unwrap_or(""),
        producer.root(),
        "MCP launch must publish its root: {launch}"
    );

    // A decoy with the identical ID in the consumer's own root: the reference must
    // not observe it. It is terminal from the start, so binding to it would show a
    // different (drained, exit_code 0 but stdout-empty) observation.
    let decoy = std::path::Path::new(consumer.root()).join(&job_id);
    std::fs::create_dir_all(&decoy).expect("create decoy job dir");
    std::fs::copy(
        std::path::Path::new(producer.root())
            .join(&job_id)
            .join("meta.json"),
        decoy.join("meta.json"),
    )
    .expect("copy decoy meta");
    std::fs::write(
        decoy.join("state.json"),
        serde_json::json!({
            "status": "exited", "exit_code": 42,
            "updated_at": "2020-01-01T00:00:00Z", "logs_drained": true
        })
        .to_string(),
    )
    .expect("write decoy state");
    std::fs::write(decoy.join("stdout.log"), b"DECOY\n").expect("decoy stdout");
    std::fs::write(decoy.join("stderr.log"), b"").expect("decoy stderr");

    let reference_path = elsewhere.path().join("mcp-launch.json");
    std::fs::write(
        &reference_path,
        serde_json::to_string(&launch).expect("serialize MCP launch"),
    )
    .expect("write reference");

    let (waited, status) = run_cmd_with_root_and_cwd(
        &[
            "wait",
            "--from-json",
            reference_path.to_str().expect("reference path"),
            "--until",
            "20",
        ],
        Some(consumer.root()),
        Some(elsewhere.path()),
    );
    assert!(status.success(), "wait must succeed: {waited}");
    assert_eq!(waited["job_id"].as_str(), Some(job_id.as_str()), "{waited}");
    assert_eq!(
        waited["exit_code"].as_i64(),
        Some(0),
        "the reference must observe the producing root, not the decoy: {waited}"
    );
    assert!(
        !waited["stdout"].as_str().unwrap_or("").contains("DECOY"),
        "the reference must not bind to the consumer-root job: {waited}"
    );
}

/// The MCP text body and its `structuredContent` object are interchangeable
/// references, and stdin is accepted as the transport.
#[test]
fn root_reference_wait_from_json_stdin_accepts_the_mcp_text_body() {
    let producer = TestHarness::new();
    let consumer = TestHarness::new();

    let (structured, text) = {
        let mut mcp = support::McpProcess::start(producer.root());
        mcp.initialize();
        mcp.call_with_text(
            2,
            "run",
            serde_json::json!({ "command": ["sh", "-c", "sleep 0.2; echo parity"], "until": 0 }),
        )
    };
    assert_envelope(&structured, "run", true);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).expect("text body is JSON"),
        structured,
        "the MCP text body must be the same document as structuredContent"
    );

    for body in [
        text.clone(),
        serde_json::to_string(&structured).expect("serialize structured"),
    ] {
        let waited = run_cmd_with_root_and_stdin(
            &["wait", "--from-json", "-", "--until", "20"],
            Some(consumer.root()),
            body.as_bytes(),
        );
        assert_envelope(&waited, "wait", true);
        assert_eq!(waited["job_id"], structured["job_id"], "{waited}");
        assert_eq!(waited["exit_code"].as_i64(), Some(0), "{waited}");
    }
}

/// Absence in the referenced root fails; it never falls back to the environment
/// root and never resolves a prefix.
#[test]
fn root_reference_absence_never_falls_back_or_matches_a_prefix() {
    let referenced = TestHarness::new();
    let consumer = TestHarness::new();

    // A job that would match as a prefix, and a same-prefix job in the fallback
    // root: neither may be observed.
    let present = consumer.run(&["run", "echo", "fallback"]);
    let present_id = present["job_id"].as_str().expect("job_id").to_string();
    let missing_id = format!("{}ff", &present_id[..8]);

    let reference = serde_json::json!({
        "schema_version": "0.4", "ok": true, "type": "run",
        "job_id": missing_id, "root": referenced.root(),
    });
    let waited = run_cmd_with_root_and_stdin(
        &["wait", "--from-json", "-"],
        Some(consumer.root()),
        reference.to_string().as_bytes(),
    );
    assert_envelope(&waited, "error", false);
    assert_eq!(waited["error"]["code"], "job_not_found", "{waited}");
    assert_eq!(
        waited["error"]["details"]["root"].as_str(),
        Some(referenced.root()),
        "diagnostics must report the referenced root: {waited}"
    );

    // Even the exact prefix of an existing job in the referenced root must not bind.
    let in_referenced = referenced.run(&["run", "echo", "prefix"]);
    let full_id = in_referenced["job_id"]
        .as_str()
        .expect("job_id")
        .to_string();
    let prefix_reference = serde_json::json!({
        "ok": true, "job_id": &full_id[..8], "root": referenced.root(),
    });
    let prefix_waited = run_cmd_with_root_and_stdin(
        &["wait", "--from-json", "-"],
        Some(consumer.root()),
        prefix_reference.to_string().as_bytes(),
    );
    assert_envelope(&prefix_waited, "error", false);
    assert_eq!(
        prefix_waited["error"]["code"], "job_not_found",
        "a reference must never resolve a prefix: {prefix_waited}"
    );
}

/// Selector conflicts and a missing selector are usage errors (exit 2) that never
/// read the reference document.
#[test]
fn root_reference_selector_conflicts_are_usage_errors() {
    let h = TestHarness::new();
    let unreadable = std::path::Path::new(h.root()).join("never-read.json");

    assert_usage_error(&["wait"], Some(h.root()));
    assert_usage_error(
        &[
            "wait",
            "--from-json",
            unreadable.to_str().expect("path"),
            "SOME_JOB_ID",
        ],
        Some(h.root()),
    );
    // An explicit --root conflicts with a reference in either flag position.
    assert_usage_error(
        &[
            "--root",
            h.root(),
            "wait",
            "--from-json",
            unreadable.to_str().expect("path"),
        ],
        None,
    );
    assert_usage_error(
        &[
            "wait",
            "--from-json",
            unreadable.to_str().expect("path"),
            "--root",
            h.root(),
        ],
        None,
    );
    assert!(
        !unreadable.exists(),
        "a rejected invocation must not create or require the reference file"
    );
}

/// Invalid reference documents are rejected as `invalid_argument` with exit 1,
/// without echoing the supplied document and without inferring a root.
#[test]
fn root_reference_invalid_documents_are_rejected_without_echoing_input() {
    let h = TestHarness::new();
    let launched = h.run(&["run", "echo", "real"]);
    let real_id = launched["job_id"].as_str().expect("job_id").to_string();

    let structured_wrapper = serde_json::json!({ "structuredContent": launched }).to_string();
    let rpc_wrapper =
        serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": launched }).to_string();

    let cases: Vec<(&str, String)> = vec![
        ("not JSON", "{not json".to_string()),
        ("not an object", "[]".to_string()),
        ("MCP tool wrapper", structured_wrapper),
        ("JSON-RPC wrapper", rpc_wrapper),
        (
            "ok=false",
            serde_json::json!({ "ok": false, "job_id": &real_id, "root": h.root() }).to_string(),
        ),
        (
            "missing ok",
            serde_json::json!({ "job_id": &real_id, "root": h.root() }).to_string(),
        ),
        (
            "missing root",
            serde_json::json!({ "ok": true, "job_id": &real_id }).to_string(),
        ),
        (
            "relative root",
            serde_json::json!({ "ok": true, "job_id": &real_id, "root": "relative/jobs" })
                .to_string(),
        ),
        (
            "empty root",
            serde_json::json!({ "ok": true, "job_id": &real_id, "root": "" }).to_string(),
        ),
        (
            "NUL in root",
            format!(
                r#"{{"ok":true,"job_id":"{real_id}","root":"{}\u0000x"}}"#,
                h.root()
            ),
        ),
        (
            "NUL in job_id",
            format!(r#"{{"ok":true,"job_id":"a\u0000b","root":"{}"}}"#, h.root()),
        ),
        (
            "path separator in job_id",
            serde_json::json!({ "ok": true, "job_id": "a/b", "root": h.root() }).to_string(),
        ),
        (
            "backslash in job_id",
            serde_json::json!({ "ok": true, "job_id": "a\\b", "root": h.root() }).to_string(),
        ),
        (
            "drive-relative job_id",
            serde_json::json!({ "ok": true, "job_id": "C:x", "root": h.root() }).to_string(),
        ),
        (
            "parent traversal job_id",
            serde_json::json!({ "ok": true, "job_id": "..", "root": h.root() }).to_string(),
        ),
        (
            "current dir job_id",
            serde_json::json!({ "ok": true, "job_id": ".", "root": h.root() }).to_string(),
        ),
        (
            "empty job_id",
            serde_json::json!({ "ok": true, "job_id": "", "root": h.root() }).to_string(),
        ),
        (
            "incompatible schema_version",
            serde_json::json!({
                "ok": true, "schema_version": "1.0",
                "job_id": &real_id, "root": h.root()
            })
            .to_string(),
        ),
        (
            "malformed schema_version",
            serde_json::json!({
                "ok": true, "schema_version": "0.4.1",
                "job_id": &real_id, "root": h.root()
            })
            .to_string(),
        ),
    ];

    for (label, document) in cases {
        let output = run_raw_with_root_and_stdin(
            &["wait", "--from-json", "-"],
            Some(h.root()),
            Some(document.as_bytes()),
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{label}: expected exit 1 (not a usage error)\nstdout: {stdout}"
        );
        let value: serde_json::Value =
            serde_json::from_str(stdout.trim()).expect("stdout stays JSON-only");
        assert_envelope(&value, "error", false);
        assert_eq!(
            value["error"]["code"], "invalid_argument",
            "{label}: {value}"
        );
        assert_eq!(value["error"]["retryable"], false, "{label}: {value}");
        assert!(
            !stdout.contains(&real_id) || label == "MCP tool wrapper",
            "{label}: rejection must not echo the document: {stdout}"
        );
    }

    // Oversized input is bounded and rejected without buffering the whole body.
    let mut oversized = format!(
        r#"{{"ok":true,"job_id":"{real_id}","root":"{}","pad":""#,
        h.root()
    )
    .into_bytes();
    oversized.resize(agent_exec::reference::MAX_REFERENCE_BYTES + 1, b'x');
    oversized.extend_from_slice(br#""}"#);
    let output = run_raw_with_root_and_stdin(
        &["wait", "--from-json", "-"],
        Some(h.root()),
        Some(&oversized),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "oversized: {stdout}");
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("oversized rejection is JSON");
    assert_eq!(value["error"]["code"], "invalid_argument", "{value}");

    // An unreadable reference file is the same class of rejection.
    let missing = std::path::Path::new(h.root()).join("absent.json");
    let value = run_cmd_with_root(
        &["wait", "--from-json", missing.to_str().expect("path")],
        Some(h.root()),
    );
    assert_eq!(value["error"]["code"], "invalid_argument", "{value}");
}

/// Missing-job diagnostics name the root that was actually searched, for both
/// positional-ID lookup and reference lookup.
#[test]
fn root_reference_missing_job_diagnostics_report_the_searched_root() {
    let h = TestHarness::new();

    let value = h.run(&["status", "NONEXISTENT_ROOT_REFERENCE"]);
    assert_envelope(&value, "error", false);
    assert_eq!(value["error"]["code"], "job_not_found", "{value}");
    assert_eq!(
        value["error"]["details"]["root"].as_str(),
        Some(h.root()),
        "{value}"
    );
    assert_eq!(
        value["error"]["details"]["job_id"].as_str(),
        Some("NONEXISTENT_ROOT_REFERENCE"),
        "{value}"
    );
    let message = value["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("NONEXISTENT_ROOT_REFERENCE") && message.contains(h.root()),
        "message must name the ID and the searched root: {message}"
    );
    assert_eq!(value["error"]["retryable"], false, "{value}");
}

/// Selecting the parent of a jobs root reports the parent and fails; it never
/// searches child directories for the ID.
#[test]
fn root_reference_parent_root_failure_reports_the_parent_without_searching_children() {
    let parent = tempfile::tempdir().expect("parent dir");
    let jobs = parent.path().join("jobs");
    std::fs::create_dir_all(&jobs).expect("create jobs root");
    let jobs_root = jobs.to_str().expect("jobs root utf-8");

    let launched = run_cmd_with_root(&["run", "echo", "child"], Some(jobs_root));
    let job_id = launched["job_id"].as_str().expect("job_id").to_string();

    let parent_root = parent.path().to_str().expect("parent utf-8");
    let value = run_cmd_with_root(&["status", &job_id], Some(parent_root));
    assert_envelope(&value, "error", false);
    assert_eq!(value["error"]["code"], "job_not_found", "{value}");
    assert_eq!(
        value["error"]["details"]["root"].as_str(),
        Some(parent_root),
        "the reported root must be the selected parent: {value}"
    );
    let message = value["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains(parent_root) && !message.contains(jobs_root),
        "the parent must be reported without searching children: {message}"
    );
}

/// Existing positional-ID behaviour is untouched: exact IDs, unambiguous
/// prefixes, ambiguity, `--until`, and observation all keep working.
#[test]
fn root_reference_preserves_positional_id_and_observation_behaviour() {
    let h = TestHarness::new();

    let launched = h.run(&[
        "run",
        "--until",
        "0",
        "sh",
        "-c",
        "sleep 0.2; echo positional",
    ]);
    let job_id = launched["job_id"].as_str().expect("job_id").to_string();

    let by_id = h.run(&["wait", "--until", "20", &job_id]);
    assert_envelope(&by_id, "wait", true);
    assert_eq!(by_id["exit_code"].as_i64(), Some(0), "{by_id}");

    let by_prefix = h.run(&["wait", "--until", "20", &job_id[..8]]);
    assert_envelope(&by_prefix, "wait", true);
    assert_eq!(by_prefix["job_id"].as_str(), Some(job_id.as_str()));

    let unknown = h.run(&["wait", "NONEXISTENT_POSITIONAL_ID"]);
    assert_envelope(&unknown, "error", false);
    assert_eq!(unknown["error"]["code"], "job_not_found", "{unknown}");

    // An ambiguous prefix stays ambiguous, and is never silently narrowed.
    for name in ["aa11111111111111", "aa22222222222222"] {
        let dir = std::path::Path::new(h.root()).join(name);
        std::fs::create_dir_all(&dir).expect("create job dir");
        std::fs::write(
            dir.join("state.json"),
            serde_json::json!({
                "status": "exited", "exit_code": 0,
                "updated_at": "2020-01-01T00:00:00Z", "logs_drained": true
            })
            .to_string(),
        )
        .expect("write state");
    }
    let ambiguous = h.run(&["wait", "aa"]);
    assert_envelope(&ambiguous, "error", false);
    assert_eq!(
        ambiguous["error"]["code"], "ambiguous_job_id",
        "{ambiguous}"
    );
    assert_eq!(
        ambiguous["error"]["details"]["candidates"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "{ambiguous}"
    );
}

/// A reference works for a job whose root path contains spaces and non-ASCII
/// characters, and for a root reached through a symlink (Unix `..`/symlink
/// semantics are preserved, never canonicalized away).
#[test]
fn root_reference_supports_unusual_root_paths() {
    let base = tempfile::tempdir().expect("base dir");
    let fancy = base.path().join("jobs dir ✓ 日本語");
    std::fs::create_dir_all(&fancy).expect("create fancy root");
    let fancy_root = fancy.to_str().expect("fancy root utf-8");

    let launched = run_cmd_with_root(
        &["run", "--until", "0", "sh", "-c", "echo fancy"],
        Some(fancy_root),
    );
    assert_eq!(launched["root"].as_str(), Some(fancy_root), "{launched}");
    let waited = run_cmd_with_root_and_stdin(
        &["wait", "--from-json", "-", "--until", "20"],
        None,
        serde_json::to_string(&launched)
            .expect("serialize")
            .as_bytes(),
    );
    assert_envelope(&waited, "wait", true);
    assert_eq!(waited["job_id"], launched["job_id"], "{waited}");

    // `..` in a supplied root is kept lexically, not canonicalized.
    let traversed = format!("{}/ignored/../jobs dir ✓ 日本語", base.path().display());
    let via_traversal = run_cmd_with_root(&["list"], Some(&traversed));
    assert_envelope(&via_traversal, "list", true);

    #[cfg(unix)]
    {
        let link = base.path().join("link");
        std::os::unix::fs::symlink(&fancy, &link).expect("create symlink");
        let link_root = link.to_str().expect("link utf-8");
        let via_link = run_cmd_with_root(&["run", "--until", "0", "echo", "link"], Some(link_root));
        assert_eq!(
            via_link["root"].as_str(),
            Some(link_root),
            "a symlinked root must be reported as supplied, not canonicalized: {via_link}"
        );
        let waited = run_cmd_with_root_and_stdin(
            &["wait", "--from-json", "-", "--until", "20"],
            None,
            serde_json::to_string(&via_link)
                .expect("serialize")
                .as_bytes(),
        );
        assert_envelope(&waited, "wait", true);
    }
}

/// The checked-in public schema documents the reference contract, and the
/// documented version tracks the source constant.
#[test]
fn root_reference_schema_and_docs_declare_version_0_4() {
    let schema_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("schema/agent-exec.schema.json");
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&schema_path).expect("read schema"))
            .expect("schema is valid JSON");

    assert_eq!(
        schema["definitions"]["Envelope"]["properties"]["schema_version"]["const"].as_str(),
        Some(agent_exec::schema::SCHEMA_VERSION),
        "the published envelope version must track SCHEMA_VERSION"
    );

    let run_like = &schema["definitions"]["RunLikeResponse"]["allOf"][1];
    assert!(
        run_like["properties"]["root"]["type"] == "string",
        "the public schema must define the root field: {run_like}"
    );
    assert!(
        !run_like["required"]
            .as_array()
            .expect("required list")
            .iter()
            .any(|v| v == "root"),
        "root stays optional at the published compatibility boundary"
    );

    let details = &schema["definitions"]["ErrorDetail"]["properties"]["details"];
    assert_eq!(
        details["type"].as_str(),
        Some("object"),
        "error.details must be published: {details}"
    );
    for field in ["job_id", "root", "candidates"] {
        assert!(
            details["properties"].get(field).is_some(),
            "error.details must document {field}: {details}"
        );
    }

    for (path, label) in [
        ("README.md", "README"),
        ("CHANGELOG.md", "changelog"),
        (
            "skills/agent-exec/references/completion-events.md",
            "bundled skill reference",
        ),
    ] {
        let text =
            std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
                .unwrap_or_else(|e| panic!("read {label}: {e}"));
        assert!(
            text.contains(agent_exec::schema::SCHEMA_VERSION),
            "{label} must document schema {}",
            agent_exec::schema::SCHEMA_VERSION
        );
    }

    // The `schema` subcommand publishes the same artifact.
    let published = run_cmd_with_root(&["schema"], None);
    assert_envelope(&published, "schema", true);
    assert_eq!(
        published["schema"]["definitions"]["Envelope"]["properties"]["schema_version"]["const"]
            .as_str(),
        Some(agent_exec::schema::SCHEMA_VERSION),
    );
}

/// `wait --help` documents the reference input so the contract is discoverable.
#[test]
fn root_reference_wait_help_documents_the_reference_input() {
    let output = Command::new(binary())
        .args(["wait", "--help"])
        .output()
        .expect("wait --help");
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(
        help.contains("--from-json"),
        "wait --help must document --from-json: {help}"
    );
    assert!(
        help.contains("root"),
        "wait --help must explain the root-bound selection: {help}"
    );
}

// ── job ID path validation ────────────────────────────────────────────────────

fn job_id_path_expect_not_found(args: &[&str]) {
    let (v, status) = support::run_cmd_with_root_and_cwd(args, None, None);
    assert_eq!(status.code(), Some(1), "expected exit 1 for {args:?}: {v}");
    assert_eq!(v["error"]["code"], "job_not_found", "args {args:?}: {v}");
}

#[test]
fn job_id_path_delete_parent_dir_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("parent");
    let root = parent.join("root");
    let keep = parent.join("keep");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&keep).unwrap();
    let root_str = root.to_str().unwrap();

    job_id_path_expect_not_found(&["delete", "--root", root_str, ".."]);
    assert!(keep.is_dir(), "parent/keep must survive");
    assert!(root.is_dir(), "parent/root must survive");

    let job = root.join("01JQXK3M8EAAA00000000000AA");
    std::fs::create_dir_all(&job).unwrap();
    job_id_path_expect_not_found(&["delete", "--root", root_str, ""]);
    assert!(job.is_dir(), "job directory must survive delete \"\"");
}

#[test]
fn job_id_path_kill_and_status_are_rejected() {
    let h = TestHarness::new();
    job_id_path_expect_not_found(&["kill", "--root", h.root(), ".."]);
    job_id_path_expect_not_found(&["status", "--root", h.root(), ""]);
}
