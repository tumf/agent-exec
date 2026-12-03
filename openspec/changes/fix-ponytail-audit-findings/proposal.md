---
change_type: implementation
priority: high
dependencies: []
references:
  - src/compress/language.rs
  - src/compress/generic.rs
  - src/compress/util.rs
  - src/compress/route.rs
  - src/kill.rs
  - src/run.rs
  - src/restart.rs
  - src/start.rs
  - src/embedded.rs
  - src/jobstore.rs
  - src/skills.rs
  - src/install_skills.rs
  - src/mcp.rs
  - src/serve.rs
  - src/wait.rs
  - src/gc.rs
  - src/schema_cmd.rs
  - build.rs
  - Cargo.toml
verifications:
  - id: audit-fix-tests
    requirement: Every audit finding that changes behavior has a regression test, and the full suite, clippy and fmt pass
    phase: pre-integration
    owner: conflux-acceptance
    trigger: pull-request-validation
    automation: tests/integration.rs
    evidence: cargo test --all
    rerun: cargo test --all
    prerequisites: []
    execution_class: repository-local
    completion_role: change-blocking
---

# Change Proposal: fix-ponytail-audit-findings

**Change Type**: implementation

## Problem/Context

A whole-repo audit (ponytail-audit of local `main` 610f18c) reported 20 findings. The ones that change behavior, each reproduced by the audit with agent-exec 0.2.40:

1. The compression view slices strings at byte offsets (180 bytes in `compact_message`, header column offsets in `split_fixed_width_row`). Japanese output makes `run` / `tail` panic (exit 101, no JSON).
2. `kill --signal HUP|USR1|USR2` (all listed in README and completions) and `SIGTERM` send `SIGKILL`.
3. `run` and HTTP `/exec` store `env_vars_runtime: []`, so `restart` drops `--env` values.
4. The supervisor stays in the caller's process group; `timeout(1)` or an agent tool that signals the group kills it, and the job stays `running` with lost output.
5. The initial observation of `run` / `start` / `restart` (also `--forever`) returns as soon as any output byte appears, so a command that prints and then fails is reported as `running`.
6. `install-skills` drops every lock entry it cannot parse and rewrites `.skill-lock.json`, deleting other installers' skills.
7. `tail` / `wait` / `run` read whole log files into memory to return a 64 KiB window.
8. The supervisor buffers newline-free output without limit.
9. MCP tools are sync and run on the async workers, so concurrent `wait` calls stall the server; HTTP `/wait` has no deadline.
10. `--env KEY=VALUE` is handed to the supervisor on argv, readable by every user via `ps`, even with `--mask`.
11. The default compression rebuilds two regexes per log line.
12. `--progress-every` is passed in seconds but used as milliseconds, and the progress write can overwrite the terminal state.
13. Auto-gc's `.gc.lock` is a create/remove file (a killed run disables auto-gc forever) and it always scans the same directory-order prefix.
14. `run` without stdin options reads any non-tty stdin to EOF, so an open socket (Node's default `spawn` stdin) blocks forever.
15. `gc --older-than 7` means 7 seconds; large values overflow.
16. A finite `wait --until` loops forever when a terminal state never gets `logs_drained`.
17. `agent-exec schema` looks for the schema file next to the binary or in the cwd, so installed binaries fail or print another repo's schema.
18. HTTP `/exec` reimplements `run` (~110 lines) and drifted: no auto-gc, no env key validation, finding 3.
19. A huge `--until` panics in `Instant + Duration` after the job was launched.
20. Dead weight: unused `ulid`, `tower` only used by tests, three RFC 3339 formatters, `RouteMatch.family/subcommand` read only by a test, a stray `ACCEPTANCE_REPORT.json`.

## Proposed Solution

- 1: cut at `str::floor_char_boundary`.
- 2: map `HUP`/`USR1`/`USR2`, strip a leading `SIG` before matching (the response reports the normalized name). Unknown names stay `KILL` per design.
- 3 + 10: `run` persists real values in `meta.json.env_vars_runtime` (written 0600 by `write_atomic`), the launcher no longer passes `--env` on argv, and the supervisor reads `env_vars_runtime` from `meta.json` (still accepting a legacy `--env` from an older launcher). `SpawnSupervisorParams.env_vars` is removed.
- 4: spawn the supervisor with `process_group(0)` on Unix.
- 5: drop the output early-exit. Chosen over "document the early exit": the `agent-exec-run` spec only promises observation within the budget, AGENTS.md says the point of the wait is to catch the failure that usually follows launch, and README says `--forever` observes until terminal.
- 6: edit the lock as `serde_json::Value`, touching only `skills.agent-exec` (array or name-keyed map); refuse to overwrite invalid JSON.
- 7: `seek` + `take(max_bytes)`; sizes come from metadata.
- 8: flush the `full.log` line buffer at 64 KiB.
- 9: MCP tools become `async` wrappers that run the unchanged bodies on `spawn_blocking`; HTTP `/wait` takes `?until=` (default 30, like CLI `wait`) and `?forever=true`.
- 11: `static LazyLock<Regex>` for every compression regex.
- 12: `* 1000` in the supervisor, and the progress write holds the child-completion lock and skips once done.
- 13: `File::try_lock` on a persistent `.gc.lock`; shuffle entries before applying the scan limit.
- 14: read implicit stdin only from a FIFO or a regular file.
- 15: require a unit suffix and use `checked_mul`.
- 16: drop `is_non_terminal()` from the deadline check; keep `exit_code` when terminal.
- 17: `include_str!` the schema; delete the lookup code and `build.rs`.
- 18: `/exec` calls `run::run_response` (compression off, env validated with the MCP helper).
- 19: shared `run::observation_deadline` (`Instant::checked_add`; `None` = no deadline), also used by MCP's validation.
- 20: remove `ulid`, move `tower` to dev-dependencies, reuse `run::format_rfc3339_pub` / `now_rfc3339_pub` in `gc` and `skills`, make `route()` return `DetectedKind`, delete `ACCEPTANCE_REPORT.json`.

## Acceptance Criteria

- Each behavior change above has a regression test (see tasks.md), and `cargo test --all`, `cargo clippy --all-targets --all-features -- -D warnings` and `cargo fmt --all -- --check` pass.

## Preserved Contracts

- Exit codes, JSON envelopes and field names. `--mask` still redacts display `env_vars` in `meta.json` and responses.
- Unknown `kill` signal names still send `KILL`.
- Unbounded `wait` (`--forever`) still waits for log drain.

### Intentional changes

- `meta.json` now holds the real `run --env` values (as `create` already did). The old test that asserted the masked value never appears in `meta.json` now asserts it appears only in `env_vars_runtime` and that the file is 0600.
- `run` / `start` / `restart` no longer return on the first output byte.
- HTTP `GET /wait/{id}` defaults to a 30-second bound; `?forever=true` restores the old behavior.
- HTTP `/exec` responses now include `env_vars`, like MCP `run` (the caller's own values; HTTP has no `--mask`).
- `gc --older-than 7` (no suffix) is rejected.
- `kill` responses report `HUP` for `--signal SIGHUP`.

## Out of Scope

- Numeric `kill --signal 15` (still the unknown-name `KILL` fallback; README lists names only).
- Windows paths (not built or tested here).
