## Implementation Tasks

- [x] Change `validate_job_id` in `src/reference.rs` to `pub(crate)` (logic unchanged). At the top of `resolve_matching` and `open_exact` in `src/jobstore.rs`, call `crate::reference::validate_job_id(job_id)`; on `Err`, return `job_not_found(root, job_id)` without touching the filesystem (verification: unit - `cargo test job_id_path`, where the new `job_id_path_*` tests in `src/jobstore.rs` confirm that `JobDir::open`, `open_matching` and `open_exact` return `JobNotFound` for `""`, `.`, `..`, `../x` and an absolute path; verification-id: job-id-path-tests)
- [x] Add `job_id_path_delete_parent_dir_is_rejected` to `tests/integration.rs`. Create `parent/root` and `parent/keep` in a temp directory, run `agent-exec delete --root parent/root ..`, and assert exit 1, `error.code="job_not_found"`, and that both `parent/keep` and `parent/root` still exist. In the same test, create one job directory under `parent/root`, run `agent-exec delete --root parent/root ""`, and assert exit 1, `job_not_found`, and that the job directory survives (verification: integration - `cargo test job_id_path`; this test fails without the fix because the directory is deleted; verification-id: job-id-path-tests)
- [x] Add `job_id_path_kill_and_status_are_rejected` to `tests/integration.rs`. Assert that `agent-exec kill --root <root> ..` and `agent-exec status --root <root> ""` both return exit 1 and `error.code="job_not_found"` (verification: integration - `cargo test job_id_path`; verification-id: job-id-path-tests)
- [x] Add `job_id_path_http_encoded_dotdot_is_rejected` to `tests/serve_integration.rs`. Using the existing serve startup helper and `parse_curl_output` (with `curl --path-as-is`, because plain `get_json` lets curl collapse the dot segment before sending), assert that `GET /status/%2e%2e` returns HTTP 404 and `error.code="job_not_found"` (verification: integration - `cargo test job_id_path`; verification-id: job-id-path-tests)

## Final Validation

Archive validation is the authoritative final OpenSpec gate.
Expected archive gate: `cflx openspec validate fix-job-id-path-traversal --archive-gate`

## Notes

- evidence: `cargo test job_id_path` passed (1 unit, 2 integration, 1 serve integration); `cargo fmt --all`, `cargo clippy --all-targets --all-features -- -D warnings` and `cargo test --all` passed.
