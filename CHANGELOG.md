# Changelog

Versioned history of the `schema_version` stdout JSON contract and, from
0.3.0, of `agent-exec` crate releases.

Backward-compatible additions (optional fields, new enum variants) bump MINOR.
Removals, type changes, meaning changes, and newly required fields bump MAJOR.

## agent-exec 0.3.0

`schema_version` stays `0.5`. Minimum supported Rust is now 1.91
(`rust-version` in `Cargo.toml`).

### Breaking changes

- Rust API: removed `skills::LockFile`, `skills::now_rfc3339`, and
  `run::SpawnSupervisorParams.env_vars`.
- HTTP `GET /wait/{id}` is now bounded to 30 seconds by default instead of
  waiting indefinitely. `?until=<SECONDS>` sets the bound and `?forever=true`
  restores the unbounded wait.
- `run`, `start`, and `restart` (including `--forever`) no longer return on the
  first output byte. Inline observation lasts until the job is terminal or the
  `--until` budget (default 10 seconds) runs out, so a command that prints and
  then fails is reported as failed instead of `running`.
- `gc --older-than`, `--auto-gc-older-than`, and the `older_than` setting
  require a unit suffix (`d`, `h`, `m`, `s`). A bare number such as `7` (which
  used to mean 7 seconds) is rejected, and overflowing values are rejected.
- Without `--stdin` or `--stdin-file`, `run` reads its own stdin only from a
  pipe or a regular file. A socket, such as the default stdin of Node's
  `child_process.spawn`, is no longer read, so input written to it is dropped;
  pass `--stdin -` to forward it.
- The launcher no longer passes `--env` to the supervisor on argv; the
  supervisor reads the values from `meta.json`. An embedded setup where a new
  launcher starts an older supervisor through `supervisor_exe` loses the
  `--env` values.
- HTTP `serve`: mutating routes (`POST /exec`, `POST /kill/{id}`,
  `PUT`/`DELETE /abandon/{id}`) reject a request whose `Origin` differs from
  `--allow-origin` with 403 `origin_not_allowed`, even with a valid token;
  without `--allow-origin`, any `Origin` is rejected. On a loopback bind every
  route rejects a `Host` other than `127.0.0.1:<port>`, `localhost:<port>`, or
  `[::1]:<port>` with 403 `host_not_allowed`. Clients that send no `Origin`
  are unaffected.

### Security and behavior

- `run --env` values are stored in `meta.json` (`env_vars_runtime`, mode
  `0600`, kept until `gc` removes the job) instead of the supervisor argv, so
  other users can no longer read them through `ps`. `--mask` still redacts the
  display `env_vars`.
- Path-like job IDs (empty, `.`, `..`, separators, absolute paths) are rejected
  as `job_not_found` on every command and surface before the filesystem is
  touched. `agent-exec delete ..` used to delete the parent of the jobs root.
- Browser pages and DNS-rebinding attacks can no longer run commands or read
  jobs through a token-less loopback `serve` (see the `Origin`/`Host` checks
  above).

### Fixes (ponytail-audit findings 1-20)

- Compression cuts at UTF-8 character boundaries; Japanese output no longer
  panics `run`/`tail`.
- `kill --signal HUP|USR1|USR2|SIGTERM` sends the named signal instead of
  `SIGKILL`; names are case-insensitive with an optional `SIG` prefix, and the
  response reports the normalized name. Unknown names still send `KILL`.
- `run` and HTTP `/exec` persist real `--env` values, so `restart` keeps them.
- The supervisor runs in its own process group, so `timeout(1)` or an agent
  tool that signals the caller's group no longer kills it.
- `install-skills` edits `.skill-lock.json` as JSON, keeps other installers'
  entries, and refuses to overwrite a lock file that is not valid JSON.
- `tail`, `wait`, and `run` read only the returned log window instead of the
  whole file; the supervisor flushes newline-free output at 64 KiB.
- MCP tools run on the blocking pool, so concurrent `wait` calls no longer
  stall the server.
- Compression regexes are compiled once.
- `--progress-every` is applied in seconds (it was used as milliseconds), and
  a progress write can no longer overwrite the terminal state.
- Auto-gc locks a persistent `.gc.lock` with `File::try_lock` (a killed run no
  longer disables auto-gc forever) and scans a random sample of the jobs root.
- A finite `wait --until` returns at the deadline even when a terminal job's
  logs never drain.
- `agent-exec schema` embeds the schema at build time, so installed binaries no
  longer fail or print another checkout's schema. `build.rs` is gone.
- HTTP `/exec` reuses `run` (auto-gc, `--env` key validation, `env_vars` in the
  response) instead of a drifted copy.
- A huge `--until` no longer panics after the job is launched.
- Removed the unused `ulid` dependency, moved `tower` to dev-dependencies,
  deduplicated the RFC 3339 helpers, and deleted a stray
  `ACCEPTANCE_REPORT.json`.

## schema 0.5

- Added the `job_observation_inconsistent` error code for `wait` on every
  surface (positional and `--from-json` CLI, MCP `wait`, HTTP `GET /wait/{id}`).
  On Unix, when saved state is `running` with a recorded PID and a signal-0
  probe reports that PID explicitly absent (`ESRCH`) for at least three
  consecutive polls spanning at least 10 seconds, and a final re-read still
  shows the same `(pid, started_at)` running and absent, `wait` returns this
  error instead of blocking indefinitely. `retryable` is `true` and
  `error.details` carries `job_id`, the absolute `root`, `state: "running"`,
  `pid`, and `process_observation: "absent"`. The CLI exits 1, MCP returns the
  domain envelope, and HTTP answers 409 Conflict.
- This is an observation failure, not a job outcome: `wait` writes no job file,
  sends no termination signal, and reports no exit code, signal, or finish time.
  A terminal result saved later is still returned by a fresh `status` or `wait`.
- Permission errors, other errno values, `pid: null`, invalid PIDs, PID reuse
  that probes present, and non-Unix platforms never count as absence. A finite
  `--until` deadline still wins, and a terminal state with undrained logs keeps
  waiting for drain. Existing fields and error codes keep their meaning.

## schema 0.4

- Added optional `root` to every successful launch response (`run`, `create`,
  `start`, `restart`, and the `serve` launch endpoint). It is the absolute
  resolved jobs root that owns `job_id`, so the response alone is a complete
  root-bound job reference. Always emitted on a new successful launch, and
  optional at the published compatibility boundary so clients reading older
  responses keep working.
- Added `agent-exec wait --from-json <FILE|->`, which consumes a saved successful
  launch result — a CLI response, an MCP `structuredContent` object, or the
  byte-identical MCP text body — and observes exactly the `job_id` inside the
  document's `root`. Selection uses only those two fields: the ID is matched
  exactly with no prefix resolution, and `--root`, `AGENT_EXEC_ROOT`,
  `XDG_DATA_HOME`, and platform defaults are ignored rather than used as
  fallbacks. Positional `<JOB_ID>` semantics, including prefix resolution, are
  unchanged.
- `--from-json` is mutually exclusive with `<JOB_ID>` and with an explicit
  `--root` in any flag position; either combination is a usage error (exit code
  2) that is rejected before the document is read. A document that is oversized
  (over 16 MiB), malformed, not a JSON object, missing `ok: true`, missing a
  non-empty absolute `root` or `job_id`, carrying an unsafe `job_id` (NUL, `/`,
  `\`, `:`, `.`, `..`, or more than one path component), or declaring a
  `schema_version` outside decimal `0.MINOR` is rejected with the new
  `invalid_argument` error code, `retryable=false`, and exit code 1. Unknown
  fields are ignored and never executed, and rejections never echo the document.
  Protocol wrappers (JSON-RPC envelopes, `tools/call` results, `content` arrays)
  are not references.
- Added optional `error.details` to the published schema. `job_not_found` from a
  repository lookup now carries `details.job_id` and `details.root` — the root
  that was actually searched — and names both in `error.message`. The root is
  omitted rather than guessed when the failing lookup did not report one.
  `ambiguous_job_id` continues to carry `details.candidates` and
  `details.truncated`. Error codes, retryability, HTTP status classification, and
  CLI exit codes are unchanged.
- The jobs root is now absolutized against the caller's working directory (never
  a workload's `--cwd`) before it is used for storage or published in a response.
  Selection precedence is unchanged, and absolutization is purely lexical: no
  canonicalization, no symlink resolution, and no appended `jobs` segment, so
  native platform semantics are preserved and a missing root stays a valid
  creation destination. `meta.root` and `list`/`gc` output become absolute
  through the same shared resolution. A jobs root whose path is not valid UTF-8
  is rejected as `invalid_argument` rather than lossy-encoded into a reference.
- Rust API: `RunData` and `CreateData` gained `root: String`. Both are
  `#[serde(default)]`, so older launch JSON still deserializes, but embedded
  callers that build either struct with a struct literal must add the field.
- Scope: a root-bound reference is a same-host, same-filesystem handoff. `root`
  names a path on the producing host and is not a portable URI; the reference
  assumes the named root's contents and symlink mappings are trusted, and offers
  no cross-host or malicious-filesystem identity guarantee.
- Because `schema_version` is a global contract version, completion and
  output-match event envelopes also carry `0.4` with no field-shape changes.

## schema 0.3

- A running job's abandonment deadline is no longer fixed at launch. Added
  `agent-exec abandon set <job_id> --in <seconds> --acknowledge-result-loss` and
  `agent-exec abandon clear <job_id>`, with matching MCP `set_abandonment` /
  `clear_abandonment` tools, HTTP `PUT /abandon/{job_id}` and
  `DELETE /abandon/{job_id}`, and `EmbeddedClient::set_abandonment` /
  `clear_abandonment`. `--in` / `abandon_in` is measured from durable acceptance
  of the update, not from job start. Every set requires result-loss
  acknowledgement because the resulting action is still destructive; clear never
  signals the job and requires none. HTTP CORS preflight now permits `PUT` and
  `DELETE`.
- Added the `abandon_set` and `abandon_clear` response types, carrying the
  durable `abandon_revision` the operation committed, its phase, the accepted
  duration and absolute deadline, and `abandon_configured_by`.
- Added optional `abandon_job_after_ms`, `abandon_deadline`,
  `abandon_remaining_ms`, `abandon_revision`, and `abandon_configured_by` to
  `status` (`StatusResponse`). They project the deadline the supervisor will
  actually act on rather than the one the job was defined with. All five are
  null when no supervisor-authored control record exists; duration, deadline,
  and remaining time are also null when the control is disabled, and remaining
  time is null for terminal jobs. `abandon_remaining_ms` is computed at response
  time, clamped to the inclusive range `[0, abandon_job_after_ms]`, and is
  advisory: firing is decided by the supervisor's locked control transition.
  `status` stays read-only and never creates a control record.
- Jobs now carry a revisioned job-local `abandon_control.json`, authored by the
  supervisor before it publishes `running`. Updater and supervisor serialize
  through advisory locking on a fixed-name `abandon.lock`, and the record is
  replaced atomically. An update that commits first is observed before the old
  deadline can signal; a trigger that commits first makes later updates fail
  with `invalid_state` instead of claiming it prevented the abandonment.
- A running job without a supervisor-authored control record — one launched by a
  release that predates this contract — rejects set and clear with a stable
  `invalid_state` error carrying restart guidance, and mutates nothing. Created,
  terminal, and already-triggered jobs are rejected the same way.
- The supervisor now runs its control observer for every managed workload,
  including unlimited jobs with progress reporting disabled, so a deadline set
  after launch is honoured. It re-reads the current locked revision before
  signaling and never fires because a timer merely expired.
- Restart re-arms a `launch`-configured control from its configured duration and
  preserves the accepted absolute deadline and revision of an `update`-configured
  one, so it never restores a launch-time deadline over a runtime change. A
  transition persisted as `triggered` whose workload is still alive is resumed
  rather than silently replaced.
- Every accepted set/clear synchronizes both dual-written compatibility duration
  fields; a clear writes zero to both, so a downgrade cannot resurrect a deadline
  the operator removed.
- Renamed the destructive launch control from `timeout` to `abandon-job-after`
  (`--abandon-job-after` on the CLI, `abandon_job_after` in MCP, HTTP `/exec`,
  and the public Rust request types). The old name did not say which lifetime it
  limited: `until` only bounds observation and never signals the job, while this
  control gives up on the job, terminates its process tree, and can permanently
  lose unfinished results. Every public description now starts with that
  warning.
- The control now requires an explicit acknowledgement at each public boundary:
  CLI `--acknowledge-result-loss`, MCP/HTTP `acknowledge_result_loss: true`, and
  the equivalent boolean on `run::RunOpts`, `create::CreateOpts`, and
  `embedded::RunRequest`. A nonzero limit without acknowledgement is rejected
  before the job is created.
- Removed the public `timeout` launch input on every surface. CLI `--timeout` is
  kept hidden purely as an always-failing migration trap, and MCP/HTTP `timeout`
  and `timeout_ms` return an actionable migration error before job creation.
  None of them can launch a job. The private `_supervise --timeout` process
  handoff keeps its wire spelling and is unchanged.
- Rust callers get compile-time breakage: `RunOpts::timeout_ms`,
  `SuperviseOpts::timeout_ms`, `CreateOpts::timeout_ms`, and
  `RunRequest::timeout_ms` are now `abandon_job_after_ms`, joined by the new
  `acknowledge_result_loss` boolean on the two launch request types.
- Added optional `abandoned_by` and `result_loss` fields to `state.json`,
  `status` (`StatusResponse`), `list` (`JobSummary`), and the `job.finished`
  completion event. They are written only when a configured limit actually
  terminated a workload; the terminal `state` value is unchanged, and a limit
  that never fired leaves both absent. Historical records without the fields
  stay readable and are never given synthesized provenance.
- Persisted job definitions dual-write equal `abandon_job_after_ms` and
  `timeout_ms` for one migration release, so an older binary that only reads
  `timeout_ms` keeps applying the same limit when it starts or restarts a job.
  Readers accept legacy-only, new-only, and equal dual definitions, and fail
  closed before start/restart when the two disagree, naming the job ID and both
  values. Dropping the legacy write requires a later explicit migration change.
- `--kill-after` is unchanged: it remains the delay between `SIGTERM` and
  `SIGKILL` after abandonment. The default runtime limit remains unlimited.
- Added optional execution-diagnostic fields to `status` responses
  (`StatusResponse`): `command`, `cwd`, `tags`, `pid`, `process_alive`,
  `updated_at`, `elapsed_ms`, `duration_ms`, `signal`, `logs_drained`,
  `stdout_log_path`, `stderr_log_path`, `stdout_total_bytes`, and
  `stderr_total_bytes`. All are derived from already-persisted job metadata,
  state, and log-file metadata.
- `state` keeps its persisted meaning. A stale `running` record is reported as
  `state="running"` with `process_alive=false`; `list` presents the same record
  as `unknown`. Neither read command rewrites `state.json`.
- `elapsed_ms` is live (response time minus `started_at`) and present only for
  non-terminal jobs that have started. `duration_ms` keeps its existing terminal
  wall-clock meaning and is emitted only when persisted.
- `process_alive` is a best-effort, same-user-scoped probe resolved only for
  persisted `running` state. Omission means no live observation was made; it is
  not an authoritative liveness guarantee and does not defend against PID reuse.
- Log byte totals come from bounded file-size metadata queries. `status` never
  reads log contents, and missing or unreadable logs report `0`.
- Corrected pre-existing `StatusResponse` schema drift: `created_at` is now
  defined and required, `started_at` is optional (absent in `created` state),
  and `created` is an allowed `state` value.
- `schema_version` is a global contract version, so completion (`job.finished`)
  and output-match (`job.output.matched`) event envelopes also carry
  `"0.3"`. Their field shapes are unchanged by this release.
- No existing field was removed, retyped, or changed in meaning. Clients that
  ignore unknown optional fields remain compatible.

## schema 0.2

- Added the optional `notification` object to `run` responses
  (`RunLikeResponse`). It is a client-independent completion-notification
  status carrying `state` (`"armed"`), `sinks` (`"command"` / `"file"`),
  `polling_required`, and an agent-readable `message`.
- `notification` is produced by MCP `run`, and only when a completion sink was
  persisted before the managed workload launched and the job is still
  non-terminal. CLI and HTTP responses omit it today. `armed` records
  that terminal dispatch metadata exists; it does not guarantee downstream
  delivery. Responses omit the object entirely when nothing is asserted.
- MCP `run` gained the optional `notify_command` and `notify_file` inputs that
  persist such a sink through the canonical run notification path.
- No existing field was removed, retyped, or changed in meaning. Clients that
  ignore unknown optional fields remain compatible.

## schema 0.1

- Initial published contract: the `schema_version` / `ok` / `type` envelope and
  the `run`, `restart`, `status`, `tail`, `wait`, `kill`, `list`, and `schema`
  response shapes.
