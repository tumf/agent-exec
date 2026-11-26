---
change_type: implementation
priority: high
dependencies: []
references:
  - src/jobstore.rs
  - src/reference.rs
  - openspec/specs/agent-exec-jobstore/spec.md
verifications:
  - id: job-id-path-tests
    requirement: Path-like job IDs never resolve to a directory outside the jobs root, and delete/kill/status reject them as job_not_found
    phase: pre-integration
    owner: conflux-acceptance
    trigger: pull-request-validation
    automation: tests/integration.rs
    evidence: cargo test job_id_path
    rerun: cargo test job_id_path
    prerequisites: []
    execution_class: repository-local
    completion_role: change-blocking
---

# Change Proposal: fix-job-id-path-traversal

**Change Type**: implementation

## Problem/Context

`JobDir::open` / `JobDir::open_matching` (`src/jobstore.rs` `resolve_matching`) and `JobDir::open_exact` build the job directory with `root.join(job_id)` and never validate `job_id`. Every command that takes a job ID (`delete`, `kill`, `status`, `tail`, `wait`, `start`, `restart`, `tag`, `notify`, `abandon`, the HTTP `serve` routes and the MCP tools) goes through these functions.

As a result, an empty string, `.`, `..`, a value with a path separator, or an absolute path resolves to a directory outside the job. Reproduced in a temp directory:

```
agent-exec delete --root X/parent/root ..
# => {"ok":true,"deleted":1,...}  and every file under X/parent was removed
```

With the default root, `agent-exec delete ..` removes `~/.local/share/agent-exec`. This is unrecoverable data loss caused by one wrong argument.

`src/reference.rs` already has `validate_job_id`, which rejects exactly these values (its tests cover `""`, `.`, `..`, `a/b`, `a\b`, `C:x`, `/abs`, `a:b`), but it is only used for `--from-json` references.

## Proposed Solution

At the top of `resolve_matching` and `open_exact` in `src/jobstore.rs`, call `crate::reference::validate_job_id(job_id)`. If it fails, return the existing `job_not_found(root, job_id)` error without touching the filesystem.

- Change `validate_job_id` in `src/reference.rs` from private to `pub(crate)`. Its logic is unchanged.
- Report the rejection as `job_not_found`: a path-like value is never a valid job ID, so "no such job" is accurate. The CLI (exit 1, `error.code="job_not_found"`), HTTP (404) and MCP already map `JobNotFound`, so no adapter changes.

### Rejected alternative

- A new `invalid_job_id` error code was rejected. It would need new mappings in `src/main.rs`, `src/serve.rs`, `src/mcp.rs` and `src/embedded.rs`, plus schema and test updates, which widens the scope. Callers gain nothing they can act on beyond `job_not_found`.

## Acceptance Criteria

- `agent-exec delete <id>` for `""`, `.`, `..`, `../x` or an absolute path returns exit 1 with `error.code="job_not_found"`, and the jobs root, its parent and unrelated files are not deleted.
- `agent-exec delete ""` returns `job_not_found` and existing jobs under the jobs root remain (`root.join("")` is the root itself, so this is as dangerous as `..`).
- `kill` and `status` for the same values return `job_not_found` too. No signal is sent: validation happens before `state.json` is read, so this holds by construction and is not asserted separately by a test.
- HTTP `GET /status/%2e%2e` (axum `Path` decodes it to `..`) also returns 404 `job_not_found`.
- Existing full-ID matches, unique-prefix matches, `ambiguous_job_id` and ULID/hex coexistence behave as before.

## Explicit Completion Conditions

- `resolve_matching` and `open_exact` in `src/jobstore.rs` call `validate_job_id` before any `root.join(job_id)`.
- New unit tests in `src/jobstore.rs` and integration tests in `tests/integration.rs` exist, each with `job_id_path` in its name, and `cargo test job_id_path` passes.
- Existing tests (`cargo test --all`) still pass (the tracked prek `cargo-test` hook runs it whenever `.rs` files change).

## Preserved Contracts

- The prefix-resolution rules (exact match first, a unique prefix resolves, `ambiguous_job_id` when several match).
  - Intentional change: before, the empty string `""` resolved as a prefix when the root held exactly one job. After this change it returns `job_not_found`.
- The `job_not_found` error shape (`job_not_found_error`) and the exit codes 0/1/2.
- The `InvalidJobReference` behavior of `--from-json` references (it already validates before calling `open_exact`, so the result does not change).

## Failure Behavior

- An invalid ID returns `job_not_found` before any filesystem access (`read_dir`, `is_dir`, `remove_dir_all`, signals).
- The `InvalidJobReference` text from `validate_job_id` ("reference field job_id ...") is discarded and never appears in the `job_not_found` message.

## Out of Scope

- A new error code (see Rejected alternative).
- `serve` cross-origin protection (separate proposal `add-serve-origin-guard`).
- Stale-PID handling and the other audit findings.
