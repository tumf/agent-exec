# agent-exec-run Specification

## Purpose
TBD - created by archiving change define-agent-exec-run-supervise-v0-1. Update Purpose after archive.
## Requirements

### Requirement: run の監視分離

Issue `#5` verification must distinguish between visible success output and actual workload termination. A job must not be considered reliably complete merely because its logs contain apparent success lines, and regressions for lingering `running` state must include a reproduction shape where the wrapped workload process itself may remain alive after success-like output (MUST). The same detached supervisor and workload-liveness semantics SHALL apply whether a job is launched through the standalone CLI, MCP/HTTP adapters, or the embedded Rust API. Embedded launch SHALL re-execute an explicitly selected supervisor executable and SHALL NOT substitute an in-process thread whose lifetime is tied to the caller.

#### Scenario: cflx-like workload logs success before job leaves running

Given a workload launched via `agent-exec run -- <workload>` emits success-like completion lines to stdout
And the job still has a live wrapped workload process after those lines are visible
When `agent-exec status <job_id>` and `agent-exec wait <job_id>` are evaluated for issue `#5`
Then the regression analysis must treat this as a distinct failure shape from descendant-held stdio only
And any accepted fix must be verified against this workload-liveness case, not only shell-only synthetic cases

#### Scenario: Embedded launcher exits while workload continues

**Given**: a consumer links the agent-exec crate, delegates the reserved supervisor invocation at startup, and launches a managed job through the typed API
**When**: the original consumer process exits before the workload
**Then**: the detached supervisor continues recording output and terminal state and another client instance can observe and control the same job through the explicit jobs root

#### Scenario: Embedded supervisor delegation is missing

**Given**: a consumer selects its own executable for supervision but does not delegate the reserved startup invocation
**When**: the typed API attempts to launch a job
**Then**: launch fails within the fixed five-second startup acknowledgement deadline
**And**: the pre-created job has a terminal `failed` state without an intermediate `running` transition
**And**: no workload is launched and no completion notification is emitted

#### Scenario: Embedded supervisor acknowledges startup

**Given**: a consumer delegates a valid reserved supervisor invocation
**When**: delegated supervision validates the explicit root and job identity and completes required platform setup
**Then**: the supervisor atomically writes the initial `running` state with its own PID within five seconds
**And**: the launcher's configured inline observation period begins only after that acknowledgement

#### Scenario: Late supervisor acknowledgement is rejected

**Given**: the launcher has recorded terminal `failed` after the startup acknowledgement deadline
**When**: the delegated process later attempts to acknowledge startup
**Then**: it does not overwrite the terminal state or launch the workload

### Requirement: head/tail 観測契約

`run` と `start` は head 観測（先頭 bytes）を返し、`tail` は tail 観測（末尾 bytes）を返さなければならない（MUST）。
`run`/`start`/`tail` は canonical field として `stdout` / `stderr` / `stdout_range` / `stderr_range` / `stdout_total_bytes` / `stderr_total_bytes` / `encoding` を返さなければならない（MUST）。

`run`/`start`/`restart`/`tail` は inline/tail 観測レスポンスに built-in compression view を追加できなければならない（MUST）。Compression は `--compress <mode>` または alias `--rtk <mode>` で制御できなければならず、外部 `rtk` コマンドを呼び出してはならない（MUST NOT）。Supported modes は `off|route|errors|tests|logs|git|json|summary` であり、`auto` を supported mode として受け付けてはならない（MUST NOT）。

Git command outputs routed through `route` or explicit `git` compression must use Git-specific compact views when the observed command is a supported Git subcommand (MUST). Git compression must preserve the information needed to understand repository state, commit identity, changed files, diff context, and push/pull outcome while removing progress noise, repeated boilerplate, and excessive hunks (MUST). Git compression must not rewrite commands or replace canonical raw observation fields (MUST NOT).

#### Scenario: git log stat output is summarized by commit

**Given**: `agent-exec run --rtk route -- git log --stat -30` observes multi-commit Git log output
**When**: route compression classifies the command as `git-log`
**Then**: `compression.stdout` preserves commit hashes and subjects for retained commits
**And**: per-commit file/insertion/deletion stats are summarized compactly
**And**: the compressed output is smaller than the raw observed stdout when enough commits are present

`route` compression は command argv と output shape から command family を分類できなければならない（MUST）。分類は外部 `rtk` command の実行やユーザー command の書き換えに依存してはならない（MUST NOT）。分類結果は `compression.detected_kind` に stable string として表現されなければならず、raw observation fields の互換性を壊してはならない（MUST NOT）。

Rust build/test outputs and common test-runner outputs routed through `route` or explicit `tests`/`errors` compression must focus on failures, diagnostics, and summaries rather than passing-test or progress noise (MUST). Compression must preserve enough failure and diagnostic context to identify the failing test, assertion or panic message, diagnostic code, file location, and primary error text (MUST). Compression must not replace canonical raw observation fields (MUST NOT).

System, search, log, JSON, and env-like outputs routed through `route` compression must use structure-aware compact views when recognized (MUST). Compression must group large listings and search results, deduplicate repetitive logs, summarize JSON structure without large values, and mask secret-like values in env-like compressed views (MUST). Compression must not mutate or replace canonical raw observation fields (MUST NOT).

Route compression must classify repeated or timestamp-normalized repeated log output as `logs` before falling back to generic `errors`, even when the repeated log message contains error-bearing words such as `ERROR` (MUST). Non-repeated one-off error, panic, traceback, or assertion output must continue to classify as `errors` when no stronger command-family or output-shape route matches (MUST).

#### Scenario: repeated timestamped error logs route to logs

**Given**: a command emits many timestamp-varied log lines with the same error message
**When**: `agent-exec run --rtk route -- <cmd>` observes that output
**Then**: `compression.detected_kind` is `logs`
**And**: `compression.strategy` includes `dedupe-normalized-log-lines`
**And**: the compressed stdout is substantially smaller than the raw observed stdout
**And**: canonical raw `stdout` and range fields still represent the original observed output

#### Scenario: single non-repeated error remains errors

**Given**: a command emits a single non-repeated error line
**When**: route compression is applied
**Then**: `compression.detected_kind` is `errors`
**And**: the error-bearing line remains available through the compression view when it is smaller than raw output or through canonical raw fields otherwise

#### Scenario: explicit errors mode remains available

**Given**: repeated error-bearing log output exists
**When**: `agent-exec run --rtk errors -- <cmd>` is executed
**Then**: the effective compression mode is `errors`
**And**: route-priority heuristics do not override the explicit user-selected mode

#### Scenario: search output is grouped by file

**Given**: observed `rg` or `grep` output contains many matching lines across files
**When**: search compression is applied
**Then**: matches are grouped by file
**And**: match counts are preserved
**And**: representative lines are bounded

#### Scenario: repeated logs are deduplicated

**Given**: observed log output contains repeated or timestamp-varied duplicate messages
**When**: log compression is applied
**Then**: duplicate messages are collapsed with counts when safe
**And**: error-bearing lines remain visible
**And**: progress noise is omitted or summarized

#### Scenario: JSON output is summarized by shape

**Given**: observed output contains a large JSON object, array, or NDJSON stream
**When**: JSON compression is applied
**Then**: object keys, value types, array lengths, or record counts are summarized
**And**: large scalar values are omitted from the compressed view
**And**: raw canonical stdout still contains the observed JSON text

#### Scenario: env-like compressed output masks secrets

**Given**: observed env-like output contains keys such as `TOKEN`, `PASSWORD`, or `SECRET`
**When**: env compression is applied
**Then**: `compression.stdout` masks secret-like values
**And**: non-secret keys may be summarized or grouped
**And**: raw canonical stdout remains unchanged

#### Scenario: json compression applies when shape summary is smaller than raw output

#### Scenario: cargo diagnostics preserve actionable error context

**Given**: a `cargo build`, `cargo check`, or `cargo clippy` output contains compiler diagnostics
**When**: route compression classifies the command as a Rust diagnostic command
**Then**: `compression.stdout` or `compression.stderr` preserves diagnostic code or severity
**And**: file and line information is preserved when present
**And**: compile progress noise is omitted or aggregated

#### Scenario: cargo test focuses on failures

**Given**: a `cargo test` output contains many passing tests and one or more failures
**When**: test compression is applied
**Then**: failing test names and failure details are preserved
**And**: passing tests are summarized by count rather than listed individually
**And**: bounded panic/backtrace context is preserved when present

#### Scenario: generic test runners summarize pass output

**Given**: a common test runner output contains pass/fail/skip lines
**When**: route compression classifies it as test output
**Then**: final counts are preserved
**And**: failure sections are preserved
**And**: passing test lists are collapsed into a compact summary

JS/TS, Python, and Go tool outputs routed through `route` compression must use language-family-specific compact views when the observed command and output shape are recognized (MUST). These compact views must preserve actionable diagnostics, failure identities, file/package/rule grouping, and final summaries while removing progress noise and redundant pass lists (MUST). Compression must not inject JSON flags or rewrite commands (MUST NOT).

#### Scenario: TypeScript and linter diagnostics are grouped

**Given**: observed output from `tsc`, `eslint`, or `biome` contains many diagnostics
**When**: language-family compression is applied
**Then**: diagnostics are grouped by file and rule or code when present
**And**: representative messages and locations are preserved
**And**: repeated or redundant diagnostic text is bounded

#### Scenario: Python tool output is compacted by structure

**Given**: observed output from `ruff`, `mypy`, `pytest`, or `pip` is large
**When**: Python compression is applied
**Then**: lint/type errors are grouped by rule or file when present
**And**: test failures are preserved while pass output is summarized
**And**: package lists are bounded and summarized

#### Scenario: Go output supports diagnostics and NDJSON events

**Given**: observed output from `go test`, `go build`, `go vet`, or `golangci-lint` contains text diagnostics or NDJSON events
**When**: Go compression is applied
**Then**: package-level summaries are preserved
**And**: failures or lint issues are grouped by package, file, rule, or test name
**And**: passing package/test noise is collapsed

#### Scenario: json compression applies when shape summary is smaller than raw output

#### Scenario: git status preserves repository state

**Given**: a `git status` output describes a dirty tree or an in-progress rebase/merge/cherry-pick state
**When**: Git status compression is applied
**Then**: branch or detached HEAD information is preserved
**And**: in-progress state information is preserved
**And**: git hint prose such as `use "git add"` is removed from the compressed view

#### Scenario: git diff preserves file and hunk context

**Given**: a `git diff` or `git show` output contains multiple changed files and hunks
**When**: Git diff compression is applied
**Then**: changed file names are preserved
**And**: hunk headers are preserved
**And**: per-file additions and deletions are summarized
**And**: excessive hunk body lines are bounded

#### Scenario: git push and pull remove progress noise

**Given**: `git push` or `git pull` output includes progress lines and a final outcome
**When**: Git transport compression is applied
**Then**: progress boilerplate such as object enumeration and compression lines is omitted
**And**: a successful outcome is summarized in one compact line
**And**: failure output still preserves the error-bearing lines

#### Scenario: route compression classifies command family without command rewrite

**Given**: a command argv such as `git log --stat -30` is executed through `agent-exec run`
**When**: route compression is applied
**Then**: the response includes a command-family-specific `compression.detected_kind`
**And**: the original command argv is not rewritten to call an external `rtk` binary
**And**: canonical raw `stdout` and range fields still represent the observed command output

#### Scenario: expansion guard applies to routed compressors

**Given**: a routed command-family compressor produces a candidate that is greater than or equal to the raw observed output size
**When**: the response is built
**Then**: `compression.applied=false`
**And**: `compression.strategy` includes `expansion-guard`
**And**: the oversized candidate text is not embedded in `compression.stdout` or `compression.stderr`

Container, Kubernetes, GitHub/GitLab CLI, curl/wget, AWS, and table-like outputs routed through `route` compression must use family-specific compact views when recognized (MUST). These views must preserve resource identity, status, failure context, relevant checks, and final result information while pruning low-value columns, progress bars, large nested values, and policy/secret-like content in compressed output (MUST). Compression must not require live credentials or external service access for verification (MUST NOT).

#### Scenario: container and kubernetes tables preserve status

**Given**: observed output from `docker ps`, `docker compose ps`, or `kubectl get pods` contains tabular resource status
**When**: table compression is applied
**Then**: resource names and status/readiness fields are preserved
**And**: abnormal states are prioritized
**And**: less useful columns are omitted or bounded

#### Scenario: gh and glab outputs preserve review state

**Given**: observed output from `gh` or `glab` contains PR, issue, workflow, or check information
**When**: GitHub/GitLab CLI compression is applied
**Then**: identifiers, titles, states, checks, and key labels are preserved
**And**: markdown body text is filtered to relevant bounded sections

#### Scenario: AWS output omits large policy and secret-like content

**Given**: observed AWS CLI output contains JSON or table data with resource metadata and large nested policy or secret-like fields
**When**: AWS compression is applied
**Then**: resource identity, status, and error fields are preserved
**And**: large policy documents and secret-like values are omitted or masked in compressed output

#### Scenario: curl and wget progress is stripped

**Given**: observed curl or wget output includes progress bars or transfer statistics plus a final result or error
**When**: transfer compression is applied
**Then**: progress noise is omitted
**And**: final HTTP/result/error context is preserved

### Requirement: ログファイル

`stdout.log` と `stderr.log` はそれぞれのストリームを追記保存しなければならない（MUST）。`full.log` は時刻とストリーム種別を含む 1 行形式で追記しなければならない（MUST）。

#### Scenario: full.log の形式
Given 実行中のジョブがある
When `full.log` が追記される
Then 各行は `RFC3339 timestamp` と `[STDOUT]` または `[STDERR]` を含む

### Requirement: timeout と kill-after

`--abandon-job-after` が `--acknowledge-result-loss` と共に指定された場合、期限到達時に終了シグナルを送信し、`--kill-after` 経過後も生存している場合は強制終了しなければならない（MUST）。既定は無制限でなければならない（MUST）。Help は、この制御がjobを諦めて未完了成果を永久に失う可能性があり、待機だけを止める場合は `until` を使う旨の警告から始めなければならない（MUST）。acknowledgementなし、またはhidden migration trap `--timeout` の指定はjob作成前に拒否し、エラーは `--abandon-job-after` と `--until` の両方を示さなければならない（MUST）。private `_supervise --timeout` handoffは公開surfaceではなく、内部整合を保ったまま維持しなければならない（MUST）。

実際に abandonment が workload を終了させた場合、終端 state 値自体は変更してはならず（MUST NOT）、追加の provenance field `abandoned_by="abandon_job_after"` と `result_loss=true` を persisted state とその status / list / completion-event projection に出力しなければならない（MUST）。設定した期限が発火しなかった場合、およびそれらの field を持たない既存 state を読む場合は、両 field を出力してはならない（MUST NOT）。

Persisted job definition は、1 回の migration release の間、等価な `abandon_job_after_ms` と `timeout_ms` を dual-write しなければならない（MUST）。Reader は legacy-only、new-only、equal dual のいずれも受け付けなければならず（MUST）、両者が不一致の場合は start / restart の前に fail closed し、エラーに job ID と両 field 名・両値を含めなければならない（MUST）。

#### Scenario: abandon-job-after の強制終了
Given `agent-exec run --abandon-job-after 1 --acknowledge-result-loss --kill-after 1s -- <cmd>` を実行する
When 2 秒経過する
Then 対象プロセスは終了している

#### Scenario: unacknowledged abandonment is rejected before job creation

**Given**: a user executes `agent-exec run --abandon-job-after 1 -- sleep 60`
**When**: CLI arguments are validated
**Then**: the command fails with a result-loss warning
**And**: no job is created

#### Scenario: legacy CLI spelling returns migration guidance

**Given**: a user executes `agent-exec run --timeout 1 -- sleep 60`
**When**: CLI arguments are validated
**Then**: the command fails before job creation
**And**: the error names `--abandon-job-after`, `--acknowledge-result-loss`, and `--until`

#### Scenario: until expiry preserves the workload

**Given**: a managed job runs longer than one second
**When**: observation returns after `until=1`
**Then**: the response is non-terminal
**And**: the managed job receives no termination signal

#### Scenario: actual abandonment is durably identifiable

**Given**: an acknowledged `abandon-job-after` limit actually terminates a workload
**When**: state, status, list, or completion output is read
**Then**: the existing terminal state value is unchanged
**And**: `abandoned_by="abandon_job_after"` and `result_loss=true` identify the abandonment

#### Scenario: a limit that never fires leaves no abandonment markers

**Given**: a job configured with an acknowledged `abandon-job-after` limit finishes before the limit
**When**: state, status, list, or completion output is read
**Then**: `abandoned_by` and `result_loss` are absent
**And**: historical records written without those fields remain readable without synthesized provenance

#### Scenario: migration metadata preserves downgrade behavior

**Given**: the migration release creates a persisted job definition with a nonzero abandonment limit
**When**: metadata is written
**Then**: equal `abandon_job_after_ms` and `timeout_ms` values are present
**And**: an older binary preserves the same limit when starting or restarting the job

#### Scenario: unequal persisted runtime fields fail closed

**Given**: persisted metadata contains unequal `timeout_ms` and `abandon_job_after_ms` values
**When**: the definition is loaded
**Then**: loading fails before launch
**And**: the error names the job ID, both fields, and both values

### Requirement: 環境変数の注入

デフォルトは `inherit-env` を有効としなければならない（MUST）。`--inherit-env` と `--no-inherit-env` は同時指定不可としなければならない（MUST）。`--env-file` は指定順で適用し、`--env` はその後に上書きされなければならない（MUST）。

`run`・`create`・HTTP `POST /exec`・MCP `run` は `--env`（または `env`）の実際の値を `meta.json` の `env_vars_runtime` に保存しなければならない（MUST）。`meta.json` は所有者だけが読める権限（0600）で書かなければならない（MUST）。supervisor はこの値を `meta.json` から読み、`--env` の値をプロセスのコマンドライン引数で受け取ってはならない（MUST NOT）。`restart` はこの保存値で再起動しなければならない（MUST）。`--mask` は表示用の `env_vars` とレスポンスにだけ適用される。

`run` と `create` が受け付ける明示的な definition-time option は、同じ persisted job definition を表す限り同じ metadata 意味論に落ちなければならない（MUST）。これには明示的な stdin 定義も含まれる（MUST）。`--stdin <VALUE>` と `--stdin-file <PATH>` は `run` と `create` の両方で受け付けられ、後続 `start` が追加指定なしで同じ入力を再利用できるよう persisted definition に保存されなければならない（MUST）。

`--stdin -` は呼び出し元の非対話 stdin を EOF まで読み切って materialize しなければならない（MUST）。`--stdin <STRING>` はその文字列を UTF-8 バイト列として materialize しなければならない（MUST）。`--stdin-file <PATH>` は指定ファイル内容を実行前に job directory へコピーして materialize しなければならない（MUST）。`start` は persisted stdin 定義を使って child stdin を構築し、未指定時は従来どおり null stdin を維持しなければならない（MUST）。

`run` は `--stdin` と `--stdin-file` のどちらも指定されず、呼び出し元 stdin がパイプ（FIFO）または通常ファイルの場合、その stdin を EOF まで自動的に読み取り、`--stdin -` と同じ上限付き `stdin.bin` materialization と `meta.json.stdin_file` 契約を適用しなければならない（MUST）。明示的な `--stdin` または `--stdin-file` がある場合は明示指定を優先し、暗黙 stdin を読み取ってはならない（MUST NOT）。呼び出し元 stdin が tty・ソケット・その他のデバイスの場合、stdin option 未指定の `run` はそれを読み取らず（EOF が来ないことがあるため）、child stdin を null のまま維持しなければならない（MUST）。

`create` は stdin option 未指定時に呼び出し元 stdin を暗黙 capture してはならない（MUST NOT）。`create` の stdin definition は `--stdin -`、`--stdin <STRING>`、または `--stdin-file <PATH>` による明示指定を必要とする（MUST）。

`--stdin -` が指定されたのに呼び出し元 stdin が tty の場合、`run` / `create` はハングせず stable API error `stdin_required` で失敗しなければならない（MUST）。`--stdin` と `--stdin-file` は同時指定を許可してはならない（MUST NOT）。明示または暗黙に materialize する入力が `--stdin-max-bytes` を超える場合、ジョブ起動前に stable API error `stdin_too_large` で失敗しなければならない（MUST）。

#### Scenario: run が暗黙にパイプ入力を child stdin に渡す

**Given**: `printf 'alpha\nbeta\n' | agent-exec run -- cat` が stdin option なしで実行される
**When**: ジョブが終了する
**Then**: child stdout は入力 bytes を保持した `alpha\nbeta\n` である
**And**: job directory の `stdin.bin` は同じ bytes を含む
**And**: `meta.json.stdin_file` は `stdin.bin` を示す

#### Scenario: 明示 stdin は暗黙パイプ入力より優先される

**Given**: 非 tty stdin が接続された `agent-exec run --stdin explicit -- cat` が実行される
**When**: stdin source が解決される
**Then**: child stdin は `explicit` である
**And**: 呼び出し元の暗黙 stdin は materialize されない

#### Scenario: stdin option なしの tty run は terminal を読まない

**Given**: 呼び出し元 stdin が tty である
**When**: `agent-exec run -- cat` が実行される
**Then**: `run` は terminal input を待たない
**And**: child stdin は null である

#### Scenario: 暗黙 stdin にもサイズ上限を適用する

**Given**: `--stdin-max-bytes` を超える非 tty stdin が stdin option なしの `run` に渡される
**When**: 入力を materialize する
**Then**: ジョブは起動前に失敗する
**And**: `error.code` は `stdin_too_large` である

#### Scenario: create は stdin を暗黙 capture しない

**Given**: 非 tty stdin が接続され、stdin option が指定されていない
**When**: `agent-exec create -- cat` が実行される
**Then**: 作成された job definition は stdin file を持たない
**And**: 後続 `start` の child stdin は null である

#### Scenario: run の env は restart 後も保たれ、ps に出ない

**Given**: `agent-exec run --env FOO=bar --mask FOO -- sh -c 'echo "$FOO"'` を実行する
**When**: 実行中にプロセス一覧を見て、終了後に `agent-exec restart <job_id>` を実行する
**Then**: どのプロセスのコマンドラインにも `bar` は現れない
**And**: 再起動後の子プロセスも `FOO=bar` を受け取る
**And**: `meta.json` の `env_vars` は `FOO=***` で、ファイル権限は 0600 である

#### Scenario: 開いたままのソケット stdin を読まない

**Given**: 呼び出し元 stdin が閉じられないソケットである
**When**: `agent-exec run --no-wait -- echo hi` を stdin option なしで実行する
**Then**: `run` はソケットを読まずに JSON を返す

### Requirement: create initial tag assignment

`create` must accept repeatable `--tag <TAG>` using the same validation and deduplication rules as `run` (MUST). The persisted tags must be available to `start` without requiring any additional tag mutation command (MUST).

#### Scenario: create stores deduplicated tags

Given `agent-exec create --tag aaa --tag bbb --tag aaa -- sh -c "echo hi"` is executed
When the job metadata is written
Then the persisted tags are `["aaa", "bbb"]`
And a later `agent-exec start <job_id>` uses those tags as the job's initial tag set

### Requirement: run completion notification configuration

`run` must support persisted notification sinks for both job completion and output matches (MUST). Completion delivery must continue to consult the latest persisted notification metadata at dispatch time rather than assuming launch-time values are still current (MUST). When output-match notification metadata is present, the running supervisor must consult the latest persisted settings for newly observed stdout/stderr lines and emit `job.output.matched` events for matching future lines (MUST).

Notification settings are definition-time metadata and therefore must be accepted by both `create` and `run` (MUST). Jobs defined through either path must persist the same notification metadata shape before execution begins (MUST).

#### Scenario: create and run persist the same notification metadata

Given `--notify-command 'cat >/tmp/event.json' --output-pattern 'ERROR' --output-command 'cat >/tmp/output.json'` is provided as job-definition input
When one job is defined with `agent-exec create` and another with `agent-exec run`
Then both jobs persist equivalent notification metadata
And only the `run` path begins execution immediately

#### Scenario: create persists output-match notifications for later start

Given `agent-exec create --output-pattern 'ERROR' --output-command 'cat >/tmp/output.json' -- sh -c "echo ERROR"` is executed
When `agent-exec start <job_id>` later launches that created job
Then the running job uses the output-match notification settings saved during `create`
And `create` itself did not trigger any notification delivery

#### Scenario: env の上書き
Given `--env-file A --env-file B --env KEY=VALUE` を指定する
When 環境が構築される
Then `KEY` は `--env` の値で上書きされる

### Requirement: mask の適用範囲

`--mask KEY` は JSON 出力および `meta.json` の表示にのみ適用され、実際のプロセス環境は変更してはならない（MUST）。

#### Scenario: mask の表示
Given `--env SECRET=aaa --mask SECRET` を指定する
When `run` の JSON が返る
Then `SECRET` の値はマスクされて表示される

### Requirement: log パスの指定

`--log <path>` が指定された場合、`full.log` の保存先はそのパスでなければならない（MUST）。未指定の場合はジョブディレクトリ配下の `full.log` としなければならない（MUST）。

#### Scenario: log パスの上書き
Given `agent-exec run --log /tmp/agent.log -- <cmd>` を実行する
When ログが書き込まれる
Then `/tmp/agent.log` に `full.log` が保存される

### Requirement: progress-every の扱い

`--progress-every` が指定された場合、監視プロセスはその間隔以内に `state.json.updated_at` を更新しなければならない（MUST）。stdout に追加の JSON を出力してはならない（MUST）。

#### Scenario: progress 更新
Given `agent-exec run --progress-every 5 -- <cmd>` を実行する
When 5 秒経過する
Then `state.json.updated_at` が更新されている

### Requirement: run/start/tail の JSON range 契約

`run` / `start` / `tail` の JSON には `stdout_log_path` と `stderr_log_path` を含めなければならない（MUST）。
また `stdout_range` / `stderr_range` と `stdout_total_bytes` / `stderr_total_bytes` を含め、`[begin, end)` の half-open interval 契約を満たさなければならない（MUST）。

#### Scenario: tail のログパスと range メトリクス

Given `agent-exec tail <job_id> --max-bytes 128` を実行する
When ログ末尾が取得される
Then `stdout_log_path` と `stderr_log_path` が含まれる
And `stdout_range` と `stderr_range` が含まれる
And `stdout_total_bytes` と `stderr_total_bytes` が 0 以上の整数で返る

### Requirement: 旧 snapshot-era field は正規 surface に残さない

`snapshot` / `final_snapshot` / `stdout_tail` / `stderr_tail` / `*_observed_bytes` / `*_included_bytes` は現行 CLI の正規 help、README、skills、統合テストに残してはならない（MUST NOT）。
現行 `run` は inline output を返し、`tail` は同一 field 名で tail 範囲を返さなければならない（MUST）。

#### Scenario: removed snapshot option is rejected

Given `agent-exec run --snapshot-after 10 -- echo hi` を実行する
When CLI 引数を検証する
Then usage error で失敗する

#### Scenario: skills no longer teach snapshot-era fields

Given `skills/agent-exec/**` を参照する
When 現行 run/tail 例を確認する
Then live 例は `snapshot` や `stdout_tail` を使わない

### Requirement: Unix shell-wrapper exec handoff for argv-mode launches

When `run` executes commands through a shell wrapper, the effective wrapper must still be resolved from CLI overrides, config files, or built-in defaults (MUST). On Unix-like platforms, single-string command mode may continue to run as a shell command string, but argv-style invocations with more than one argument must use the resolved shell wrapper only as a launch handoff and must replace the wrapper process with the target argv workload via `exec` semantics (MUST).

#### Scenario: argv-style run uses shell-wrapper exec handoff on Unix

Given a Unix-like platform with the default shell wrapper
When `agent-exec run -- cflx run` is executed
Then the job still launches through the resolved shell wrapper
And the wrapper replaces itself with the target argv workload for completion tracking

#### Scenario: single-string run preserves shell-string semantics

Given a Unix-like platform with the default shell wrapper
When `agent-exec run -- 'echo hello && echo world'` is executed
Then the job runs as a shell command string through the resolved wrapper
And shell syntax remains available to that command string

### Requirement: 環境変数の注入

デフォルトは `inherit-env` を有効としなければならない（MUST）。`--inherit-env` と `--no-inherit-env` は同時指定不可としなければならない（MUST）。`--env-file` は指定順で適用し、`--env` はその後に上書きされなければならない（MUST）。

`run`・`create`・HTTP `POST /exec`・MCP `run` は `--env`（または `env`）の実際の値を `meta.json` の `env_vars_runtime` に保存しなければならない（MUST）。`meta.json` は所有者だけが読める権限（0600）で書かなければならない（MUST）。supervisor はこの値を `meta.json` から読み、`--env` の値をプロセスのコマンドライン引数で受け取ってはならない（MUST NOT）。`restart` はこの保存値で再起動しなければならない（MUST）。`--mask` は表示用の `env_vars` とレスポンスにだけ適用される。

`run` と `create` が受け付ける明示的な definition-time option は、同じ persisted job definition を表す限り同じ metadata 意味論に落ちなければならない（MUST）。これには明示的な stdin 定義も含まれる（MUST）。`--stdin <VALUE>` と `--stdin-file <PATH>` は `run` と `create` の両方で受け付けられ、後続 `start` が追加指定なしで同じ入力を再利用できるよう persisted definition に保存されなければならない（MUST）。

`--stdin -` は呼び出し元の非対話 stdin を EOF まで読み切って materialize しなければならない（MUST）。`--stdin <STRING>` はその文字列を UTF-8 バイト列として materialize しなければならない（MUST）。`--stdin-file <PATH>` は指定ファイル内容を実行前に job directory へコピーして materialize しなければならない（MUST）。`start` は persisted stdin 定義を使って child stdin を構築し、未指定時は従来どおり null stdin を維持しなければならない（MUST）。

`run` は `--stdin` と `--stdin-file` のどちらも指定されず、呼び出し元 stdin がパイプ（FIFO）または通常ファイルの場合、その stdin を EOF まで自動的に読み取り、`--stdin -` と同じ上限付き `stdin.bin` materialization と `meta.json.stdin_file` 契約を適用しなければならない（MUST）。明示的な `--stdin` または `--stdin-file` がある場合は明示指定を優先し、暗黙 stdin を読み取ってはならない（MUST NOT）。呼び出し元 stdin が tty・ソケット・その他のデバイスの場合、stdin option 未指定の `run` はそれを読み取らず（EOF が来ないことがあるため）、child stdin を null のまま維持しなければならない（MUST）。

`create` は stdin option 未指定時に呼び出し元 stdin を暗黙 capture してはならない（MUST NOT）。`create` の stdin definition は `--stdin -`、`--stdin <STRING>`、または `--stdin-file <PATH>` による明示指定を必要とする（MUST）。

`--stdin -` が指定されたのに呼び出し元 stdin が tty の場合、`run` / `create` はハングせず stable API error `stdin_required` で失敗しなければならない（MUST）。`--stdin` と `--stdin-file` は同時指定を許可してはならない（MUST NOT）。明示または暗黙に materialize する入力が `--stdin-max-bytes` を超える場合、ジョブ起動前に stable API error `stdin_too_large` で失敗しなければならない（MUST）。

#### Scenario: run が暗黙にパイプ入力を child stdin に渡す

**Given**: `printf 'alpha\nbeta\n' | agent-exec run -- cat` が stdin option なしで実行される
**When**: ジョブが終了する
**Then**: child stdout は入力 bytes を保持した `alpha\nbeta\n` である
**And**: job directory の `stdin.bin` は同じ bytes を含む
**And**: `meta.json.stdin_file` は `stdin.bin` を示す

#### Scenario: 明示 stdin は暗黙パイプ入力より優先される

**Given**: 非 tty stdin が接続された `agent-exec run --stdin explicit -- cat` が実行される
**When**: stdin source が解決される
**Then**: child stdin は `explicit` である
**And**: 呼び出し元の暗黙 stdin は materialize されない

#### Scenario: stdin option なしの tty run は terminal を読まない

**Given**: 呼び出し元 stdin が tty である
**When**: `agent-exec run -- cat` が実行される
**Then**: `run` は terminal input を待たない
**And**: child stdin は null である

#### Scenario: 暗黙 stdin にもサイズ上限を適用する

**Given**: `--stdin-max-bytes` を超える非 tty stdin が stdin option なしの `run` に渡される
**When**: 入力を materialize する
**Then**: ジョブは起動前に失敗する
**And**: `error.code` は `stdin_too_large` である

#### Scenario: create は stdin を暗黙 capture しない

**Given**: 非 tty stdin が接続され、stdin option が指定されていない
**When**: `agent-exec create -- cat` が実行される
**Then**: 作成された job definition は stdin file を持たない
**And**: 後続 `start` の child stdin は null である

#### Scenario: run の env は restart 後も保たれ、ps に出ない

**Given**: `agent-exec run --env FOO=bar --mask FOO -- sh -c 'echo "$FOO"'` を実行する
**When**: 実行中にプロセス一覧を見て、終了後に `agent-exec restart <job_id>` を実行する
**Then**: どのプロセスのコマンドラインにも `bar` は現れない
**And**: 再起動後の子プロセスも `FOO=bar` を受け取る
**And**: `meta.json` の `env_vars` は `FOO=***` で、ファイル権限は 0600 である

#### Scenario: 開いたままのソケット stdin を読まない

**Given**: 呼び出し元 stdin が閉じられないソケットである
**When**: `agent-exec run --no-wait -- echo hi` を stdin option なしで実行する
**Then**: `run` はソケットを読まずに JSON を返す

### Requirement: 人間向け待機期限オプションは秒単位である

`wait` が受け付ける人間向け待機期限オプションは秒単位で解釈しなければならない（MUST）。既定の待機期限は 30 秒でなければならない（MUST）。内部実装でミリ秒や `Duration` に変換してもよいが、CLI 契約・ヘルプ・ドキュメント・統合テストは秒単位を正規表現として扱わなければならない（MUST）。

#### Scenario: wait uses second-based until

**Given**: a running job created by `agent-exec run -- sh -c "sleep 10"`
**When**: `agent-exec wait --until 30 <job_id>` is executed
**Then**: the command interprets `30` as 30 seconds
**And**: the wait deadline is not interpreted as 30 milliseconds

### Requirement: 人間向けポーリング間隔オプションは秒単位である

`wait` の人間向けポーリング間隔オプションは秒単位で表現しなければならない（MUST）。ポーリングは観測用の近似間隔であり、ミリ秒精度の厳密なチェック時刻を保証してはならない（MUST NOT）。

#### Scenario: wait exposes second-based poll option

**Given**: a user inspects `agent-exec wait --help`
**When**: the polling option is shown
**Then**: the canonical polling option is documented in seconds
**And**: the help text does not imply millisecond-accurate checking

### Requirement: 人間向け runtime 制御時間は秒単位である

`run`、`create`、および同じ人間向け CLI surface を共有する関連サブコマンドが受け付ける runtime 制御時間オプション (`--abandon-job-after`, `--kill-after`, `--progress-every`) は秒単位で解釈しなければならない（MUST）。内部実装でミリ秒へ変換してもよいが、clap help、README、skills、統合テストは秒単位を正規表現として扱わなければならない（MUST）。

#### Scenario: run abandon-job-after is interpreted in seconds

**Given**: a user executes `agent-exec run --abandon-job-after 30 --acknowledge-result-loss -- sh -c "sleep 60"`
**When**: the runtime limit is applied
**Then**: `30` is interpreted as 30 seconds
**And**: it is not interpreted as 30 milliseconds

#### Scenario: create persists second-based runtime controls

**Given**: a user executes `agent-exec create --abandon-job-after 30 --acknowledge-result-loss --kill-after 5 --progress-every 1 -- sh -c "sleep 60"`
**When**: the persisted job definition is created
**Then**: the human-facing contract for those values is seconds

### Requirement: 削除済み snapshot-era field は正規 surface に残さない

削除済みの `snapshot-after` フラグは受け付けてはならない（MUST NOT）。snapshot-era field 名（`snapshot` / `final_snapshot` / `stdout_tail` / `stderr_tail` / `*_observed_bytes` / `*_included_bytes`）は現行 CLI の正規 help、README、skills、統合テストに残してはならない（MUST NOT）。現行の `run` は既定で inline output を返し、`tail` は同一 field 名で末尾観測を返さなければならない（MUST）。

#### Scenario: removed snapshot-after option is rejected

**Given**: a user executes `agent-exec run --snapshot-after 10 -- echo hi`
**When**: CLI arguments are validated
**Then**: the command fails with usage error

#### Scenario: skills no longer teach snapshot-era fields

**Given**: a user reads `skills/agent-exec/**`
**When**: they look for current run examples
**Then**: the live examples do not use `snapshot` or `stdout_tail`

### Requirement: tail が range 付き末尾観測を担う

`tail` はログ末尾の観測を担い、`stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` を返さなければならない（MUST）。`run` / `start` の head 契約と field 名は共有するが、返却する byte 区間は末尾側でなければならない（MUST）。

#### Scenario: tail が末尾 API である

Given 実行中または完了済みのジョブが存在する
When `agent-exec tail <job_id> --tail-lines 10 --max-bytes 1024` を実行する
Then `stdout` / `stderr` と range 情報が返る
And `stdout_range[1]` は `stdout_total_bytes` 以下である
And range から返却内容が末尾側であることを判定できる

### Requirement: run/status/tail/wait/kill の JSON

`run`, `start`, `tail` の JSON には `stdout_log_path` と `stderr_log_path` を含めなければならない（MUST）。`run` / `start` / `tail` が本文を返す場合、canonical field は `stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` でなければならない（MUST）。削除済み snapshot-era field 名を新契約として返してはならない（MUST NOT）。

#### Scenario: run は inline output とログパスを返す

Given `agent-exec run -- git diff --staged` を実行する
When `run` の JSON が返る
Then `stdout` と `stdout_range` と `stdout_total_bytes` が含まれる
And `stdout_log_path` と `stderr_log_path` が含まれる
And `snapshot` と `final_snapshot` は含まれない

### Requirement: run のジョブ生成と初回 inline output

`run` はジョブを起動し、既定では `--wait --until 10` 相当の待機予算内で観測できた stdout / stderr を初回レスポンスに含めなければならない（MUST）。`--wait` は人間向け CLI では裸指定だけで `true` として受理されなければならない（MUST）。後方互換のため `--wait true|false` も受け付けてよい（MAY）。`--no-wait` は `--wait false --until 0` のエイリアスであり、追加待機なしの launch-only 返却を明示的に選べなければならない（MUST）。

#### Scenario: run accepts bare wait flag

**Given**: a user executes `agent-exec run --wait -- echo hi`
**When**: CLI arguments are validated and the command runs
**Then**: the command succeeds instead of failing with a missing boolean value error
**And**: the effective wait behavior matches `agent-exec run --wait true -- echo hi`

#### Scenario: run preserves explicit boolean compatibility

**Given**: a user executes `agent-exec run --wait false -- echo hi`
**When**: CLI arguments are validated and the command runs
**Then**: the command succeeds
**And**: the effective wait behavior remains equivalent to `--no-wait`

### Requirement: run/start の観測責務

`run` と `start` は launch-only ではなく、既定では `--wait --until 10` 相当の待機予算内で初回レスポンスに inline output を含めなければならない（MUST）。`run` / `start` の人間向け CLI surface では `--wait` を裸指定だけで `true` として受理しなければならない（MUST）。`--wait true|false` は後方互換として受理してよい（MAY）。`--no-wait` は `--wait false --until 0` のエイリアスとして受け付けなければならない（MUST）。

#### Scenario: start accepts bare wait flag

**Given**: a job created by `agent-exec create -- sh -c "printf 'abc'"` exists
**When**: `agent-exec start --wait <job_id>` is executed
**Then**: the command succeeds instead of failing with a missing boolean value error
**And**: the effective wait behavior matches `agent-exec start --wait true <job_id>`

#### Scenario: start preserves explicit false compatibility

**Given**: a job created by `agent-exec create -- sh -c "sleep 60"` exists
**When**: `agent-exec start --wait false <job_id>` is executed
**Then**: the command succeeds
**And**: the effective wait behavior remains equivalent to `agent-exec start --no-wait <job_id>`

### Requirement: run のジョブ生成と初回 inline output

`run` はジョブを起動し、既定では `--wait --until 10` 相当の待機予算内で観測できた stdout / stderr を初回レスポンスに含めなければならない（MUST）。`--wait` は人間向け CLI では裸指定だけで `true` として受理されなければならない（MUST）。後方互換のため `--wait true|false` も受け付けてよい（MAY）。`--no-wait` は `--wait false --until 0` のエイリアスであり、追加待機なしの launch-only 返却を明示的に選べなければならない（MUST）。

10 秒以内にジョブが終端状態に到達した場合、初回レスポンスに `exit_code`・`finished_at`・`duration_ms` を必ず含めなければならない（MUST）。signal によって終了した場合は `signal`（POSIX signal 名、例 `SIGTERM`）も必ず含めなければならない（MUST）。終端状態に到達しなかった場合は `exit_code` / `finished_at` / `signal` / `duration_ms` のいずれも含めてはならない（MUST NOT）。`duration_ms` は `finished_at - started_at` をミリ秒で表した非負整数でなければならない（MUST）。

#### Scenario: run inline returns exit_code and duration_ms on short exit

**Given**: a user executes `agent-exec run -- sh -c "exit 7"`
**When**: the inline observation completes within the default budget
**Then**: the JSON includes `exit_code=7`, `finished_at`, and `duration_ms`
**And**: `signal` is absent

#### Scenario: run inline includes signal on signal-terminated exit

**Given**: a user executes `agent-exec run -- sh -c "kill -TERM $$"` on a Unix-like platform
**When**: the inline observation completes
**Then**: the JSON includes `signal`

#### Scenario: run inline omits completion fields for long jobs

**Given**: a user executes `agent-exec run -- sh -c "sleep 30"` with the default 10-second budget
**When**: the inline observation returns before the job exits
**Then**: the JSON omits `exit_code`, `finished_at`, `signal`, and `duration_ms`

### Requirement: inline output の既定 max-bytes

`run` および `start` の `--max-bytes` 既定値は `65536` バイト（64 KiB）でなければならない（MUST）。`POST /exec` の `max_bytes` も同じ既定値を用いなければならない（MUST）。この既定値を変更する場合は `schema_version` の minor または major を bump しなければならない（MUST）。

#### Scenario: run uses default 64 KiB max-bytes

**Given**: a command whose stdout exceeds 128 KiB
**When**: `agent-exec run -- <cmd>` is executed without `--max-bytes`
**Then**: `stdout_range[1] - stdout_range[0]` is at most `65536`
**And**: `stdout_total_bytes` reflects the full output size

### Requirement: inline output の encoding とバイト境界契約

`stdout_range` / `stderr_range` / `stdout_total_bytes` / `stderr_total_bytes` はすべてバイト単位で解釈しなければならない（MUST）。`stdout` / `stderr` の文字列値は当該 range 内バイト列を UTF-8 lossy 変換した結果でなければならない（MUST）。

`--max-bytes` の切断がマルチバイト UTF-8 文字の途中を通る場合、該当バイト列は U+FFFD（3 バイト）に置換されなければならない（MUST）。その結果として `stdout` 文字列を UTF-8 エンコードしたバイト長と `stdout_range[1] - stdout_range[0]` の値は一致しない場合がある。

`encoding` フィールドが `"utf-8-lossy"` の場合、文字列内の U+FFFD は元データの非 UTF-8 バイトまたは切断由来の可能性があることをクライアントは想定しなければならない（MUST）。非 lossy な変換を求めるクライアントは `stdout.log` / `stderr.log`（生バイト）を用いる（MUST）。

#### Scenario: max-bytes boundary within multibyte produces U+FFFD

**Given**: a command that outputs the 3-byte UTF-8 sequence for "あ"
**When**: `agent-exec run --max-bytes 2 -- <cmd>` is executed
**Then**: `stdout` contains U+FFFD in place of the truncated character
**And**: `stdout_range[1] - stdout_range[0]` equals 2
**And**: `stdout_total_bytes` equals 3

## Requirements

### Requirement: inline output の既定 max-bytes

`run` および `start` の `--max-bytes` 既定値は `65536` バイト（64 KiB）でなければならない（MUST）。`POST /exec` の `max_bytes` も同じ既定値を用いなければならない（MUST）。この既定値を変更する場合は `schema_version` の minor または major を bump しなければならない（MUST）。

#### Scenario: run uses default 64 KiB max-bytes

**Given**: a command whose stdout exceeds 128 KiB
**When**: `agent-exec run -- <cmd>` is executed without `--max-bytes`
**Then**: `stdout_range[1] - stdout_range[0]` is at most `65536`
**And**: `stdout_total_bytes` reflects the full output size

## Requirements

### Requirement: inline output の encoding とバイト境界契約

`stdout_range` / `stderr_range` / `stdout_total_bytes` / `stderr_total_bytes` はすべてバイト単位で解釈しなければならない（MUST）。`stdout` / `stderr` の文字列値は当該 range 内バイト列を UTF-8 lossy 変換した結果でなければならない（MUST）。

`--max-bytes` の切断がマルチバイト UTF-8 文字の途中を通る場合、該当バイト列は U+FFFD（3 バイト）に置換されなければならない（MUST）。その結果として `stdout` 文字列を UTF-8 エンコードしたバイト長と `stdout_range[1] - stdout_range[0]` の値は一致しない場合がある。

`encoding` フィールドが `"utf-8-lossy"` の場合、文字列内の U+FFFD は元データの非 UTF-8 バイトまたは切断由来の可能性があることをクライアントは想定しなければならない（MUST）。非 lossy な変換を求めるクライアントは `stdout.log` / `stderr.log`（生バイト）を用いる（MUST）。

#### Scenario: max-bytes boundary within multibyte produces U+FFFD

**Given**: a command that outputs the 3-byte UTF-8 sequence for "あ"
**When**: `agent-exec run --max-bytes 2 -- <cmd>` is executed
**Then**: `stdout` contains U+FFFD in place of the truncated character
**And**: `stdout_range[1] - stdout_range[0]` equals 2
**And**: `stdout_total_bytes` equals 3

### Requirement: restart launch semantics

`restart` MUST launch an existing job from its persisted job definition using the same supervisor path as `start`, while allowing current states `created`, `running`, `exited`, `killed`, and `failed` when the persisted definition is usable.

#### Scenario: restart launches from meta command

**Given**: an existing job has `meta.json.command` set to a command that prints `restart-ok`
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the launched child process runs the command from `meta.json`
**And**: the restart response stdout includes `restart-ok`

### Requirement: restart preserves launch-time option semantics

Restart MUST apply persisted runtime controls and observation controls consistently with `start`. Runtime controls stored in metadata, such as timeout, kill-after, progress-every, stdin file, notification settings, environment settings, and shell wrapper, MUST apply to the restarted process. Observation controls passed to `restart`, such as `--wait`, `--until`, `--forever`, `--no-wait`, and `--max-bytes`, MUST affect only the restart response observation.

#### Scenario: restart honors persisted timeout

**Given**: a job definition has a persisted timeout that is shorter than its command runtime
**When**: `agent-exec restart <job_id> --wait --forever` is executed
**Then**: the restarted process is terminated by the persisted timeout
**And**: the response eventually reports a terminal state

#### Scenario: restart honors response no-wait without changing runtime

**Given**: a restartable job command sleeps for several seconds
**When**: `agent-exec restart --no-wait <job_id>` is executed
**Then**: restart returns promptly
**And**: the process continues running unless stopped by persisted runtime controls

### Requirement: Compression routing refactors preserve classification and summary contracts

Internal compression routing refactors MUST preserve route priority, detected-kind stable strings, supported compression modes, summary safety behavior, and raw observation compatibility. Classification responsibilities and summarization responsibilities MAY be reorganized internally only when externally observable compression behavior remains equivalent.

#### Scenario: classification priority remains stable

**Given**: an observed command/output could match multiple route heuristics such as repeated error-bearing logs and generic errors
**When**: route compression is applied after the refactor
**Then**: the same `compression.detected_kind` is selected as before
**And**: the same high-priority route family wins over lower-priority fallbacks

#### Scenario: summarization safety remains stable

**Given**: a routed compressor produces empty or non-smaller output for a non-empty raw stream
**When**: the compression response is built
**Then**: empty compressed output falls back to bounded summary where applicable
**And**: expansion guard suppresses oversized compressed output
**And**: canonical raw stdout/stderr fields remain unchanged

### Requirement: Unix detached supervisor child reaping

On Unix-like platforms, any long-lived agent-exec process that launches detached supervisors MUST retain ownership of each supervisor child until its exit status is collected. Supervisor reaping MUST NOT block the launch response, cancel the managed job, alter persisted job state, or wait indiscriminately for child processes not spawned by that launch path. All execution surfaces using the canonical supervisor launcher, including `run`, `start`, `restart`, HTTP serve, and MCP, MUST receive this behavior without surface-specific cleanup logic.

#### Scenario: long-lived MCP server reaps finished supervisors

**Given**: one `agent-exec mcp` server remains alive while it launches multiple short managed jobs
**When**: those jobs reach terminal state and their supervisor processes exit
**Then**: the MCP server collects each supervisor exit status
**And**: no exited supervisor remains as a zombie child of the MCP server
**And**: the MCP server remains responsive to subsequent protocol requests

#### Scenario: reaping preserves detached managed jobs

**Given**: a launcher starts a managed job whose supervisor remains active beyond the initial observation deadline
**When**: the launch response returns or an MCP client disconnects
**Then**: the supervisor and workload continue independently
**And**: the reaping mechanism does not signal or synchronously wait for job completion
**And**: later `status` or `wait` observes the canonical persisted job state

#### Scenario: reaping is scoped to owned supervisor children

**Given**: a long-lived agent-exec process may contain child processes created by different internal components or dependencies
**When**: a managed-job supervisor exits
**Then**: agent-exec waits for the specific supervisor `Child` it spawned
**And**: it does not install behavior that indiscriminately consumes another component's child exit status

#### Scenario: Windows process lifecycle remains unchanged

**Given**: agent-exec launches a supervisor on Windows
**When**: the supervisor is initialized and assigned through the existing Job Object handshake
**Then**: the Windows launch and handshake behavior remains unchanged
**And**: Unix-specific reaping behavior does not alter the Windows process contract

### Requirement: Optional client auto-resume integrations use existing notification contracts

The repository MAY provide opt-in reference integrations that connect managed-job completion to an originating AI-agent client session. Such integrations MUST use the existing persisted notification and completion-event contracts without changing core `agent-exec` runtime defaults or coupling MCP schemas to a specific client. Reference integrations MUST be portable, explicitly installed, locally testable without external credentials, and documented as best-effort client adapters rather than guaranteed delivery mechanisms.

#### Scenario: OpenCode plugin attaches completion routing after MCP run

**Given**: an explicitly installed OpenCode reference plugin observes a successful agent-exec MCP run tool result
**When**: the result contains a valid job ID and the originating OpenCode server and session pass the integration's local validation
**Then**: the integration attaches a completion callback through the existing persisted notification configuration
**And**: the agent does not need to provide notification arguments
**And**: the MCP run schema and core runtime behavior remain unchanged

#### Scenario: Short job does not resume the client session

**Given**: the OpenCode reference integration attached a completion callback to a managed job
**When**: the persisted completion event reports a duration below the configured minimum
**Then**: the callback exits successfully without adding an automation message to the OpenCode session

#### Scenario: Eligible job resumes the originating session once

**Given**: a managed job reaches terminal state at or above the configured minimum duration
**When**: the completion callback receives a valid loopback OpenCode target and originating session ID
**Then**: it submits one clearly machine-authored continuation prompt to that session
**And**: duplicate delivery for the same job does not submit a second successful continuation
**And**: completion event and log content are identified as untrusted data

#### Scenario: Invalid callback context is rejected safely

**Given**: a plugin result or completion callback contains a malformed job ID, malformed session ID, non-loopback server URL, malformed completion event, or unrelated tool output
**When**: the reference integration evaluates the input
**Then**: it does not invoke an unintended OpenCode session
**And**: it does not evaluate job output or event content as shell commands

#### Scenario: Reference integration installs without machine-specific assumptions

**Given**: a user has compatible `agent-exec` and OpenCode executables
**When**: the user follows the bundled installation documentation
**Then**: the plugin and helper can be installed using documented configurable locations
**And**: no tumf-specific path, fixed port, credential, or project repository is required

### Requirement: running-job abandonment control is mutable and race-safe

A running job's active abandonment deadline MUST be replaceable through `agent-exec abandon set <job_id> --in <seconds> --acknowledge-result-loss` and removable through `agent-exec abandon clear <job_id>`. Set MUST interpret `--in` relative to durable update acceptance and MUST require true result-loss acknowledgement. Clear MUST be non-destructive and MUST NOT require acknowledgement. Created, terminal, or already-triggered jobs MUST reject changes with a stable job-domain invalid-state error.

Updater and supervisor MUST serialize set, clear, and trigger through advisory locking on the same fixed-name per-job lock file and a revisioned atomically replaced control record. A compatible supervisor MUST author the control record and run its observer for every managed workload, including unlimited jobs. A running job without a supervisor-authored control record MUST reject set/clear with stable `invalid_state` and restart guidance; it MUST NOT report metadata-only success. The supervisor MUST re-read the current locked revision before signaling and MUST atomically persist the current revision as triggered before signaling. If update commits first, the stale deadline MUST NOT signal the job. If trigger commits first, the update MUST fail without claiming success. Restart MUST rearm `configured_by="launch"` controls from their configured duration, preserve the accepted absolute deadline and revision for `configured_by="update"`, and resume signal/escalation for `triggered` control when the workload remains alive. Accepted set/clear MUST synchronize both compatibility metadata duration fields; clear MUST write zero to both.

#### Scenario: an update wins before the old deadline triggers

**Given**: a running job has an active abandonment deadline
**When**: `abandon set` atomically commits a later deadline and new revision before the supervisor marks the old revision triggered
**Then**: the supervisor observes the new revision
**And**: the old deadline does not signal the workload

#### Scenario: a trigger wins before an update

**Given**: an update and a due deadline contend for the job-local lock
**When**: the supervisor atomically marks the current revision triggered first
**Then**: the later update fails with `invalid_state`
**And**: it does not claim to have prevented abandonment

#### Scenario: clearing preserves the running workload

**Given**: a running job has an active deadline
**When**: `abandon clear` commits a disabled revision before the deadline triggers
**Then**: the prior deadline never signals the workload
**And**: the job remains managed and observable

#### Scenario: restart preserves the latest updated deadline

**Given**: a running job has a durably updated future deadline and revision
**When**: the job is restarted
**Then**: the new supervisor resumes that effective deadline and revision
**And**: it does not restore the launch-time deadline

### Requirement: status exposes effective abandonment control

`status` MUST report `abandon_job_after_ms`, `abandon_deadline`, `abandon_remaining_ms`, `abandon_revision`, and `abandon_configured_by` from the effective durable control. Remaining time MUST be computed at response time, clamp to `[0, abandon_job_after_ms]`, and be omitted/null when the control is disabled, the job is terminal, or the control record is absent. Revision and configuration source MUST be null when the control record is absent. Remaining time is advisory and MUST NOT be used as the supervisor's firing source of truth. Status MUST remain read-only.

#### Scenario: status reports an updated active deadline

**Given**: a running job's abandonment deadline was updated
**When**: status is queried
**Then**: duration, absolute deadline, revision, and `configured_by="update"` match the durable control
**And**: remaining milliseconds are clamped to the inclusive range from zero through the configured duration

#### Scenario: status reports a disabled deadline

**Given**: a running job's abandonment deadline was cleared
**When**: status is queried
**Then**: duration, deadline, and remaining fields are null
**And**: the durable revision identifies the clear operation

#### Scenario: a legacy running supervisor cannot accept a false update

**Given**: a running job has no supervisor-authored abandonment control record
**When**: set or clear is requested
**Then**: the operation fails with `invalid_state` and restart guidance
**And**: neither control state nor compatibility metadata is mutated

#### Scenario: an unlimited job observes a newly set deadline

**Given**: a compatible unlimited job runs without progress reporting
**When**: set accepts a deadline
**Then**: the unconditional control observer triggers abandonment at the effective deadline

#### Scenario: restart recovers a triggered transition

**Given**: the control revision is persisted as triggered but the workload is still alive
**When**: a compatible supervisor restarts or recovers the job
**Then**: signal and escalation resume from the persisted transition

#### Scenario: clear remains safe across downgrade metadata reading

**Given**: clear was accepted during the dual-write compatibility window
**When**: an older reader loads the compatibility metadata
**Then**: both duration fields are zero
**And**: the cleared launch deadline is not rearmed

#### Scenario: status reports no mutable control for a legacy job

**Given**: a job has no supervisor-authored control record
**When**: status is queried
**Then**: abandonment revision, configuration source, deadline, and remaining fields are null
**And**: status performs no materialization write

### Requirement: wait サブコマンドの待機期限オプション

`wait` サブコマンドは既定では最大 30 秒までジョブの終端状態を待機しなければならない（MUST）。待機上限は `--until <seconds>` によって上書きできなければならない（MUST）。`--forever` が指定された場合は終端状態になるまで無制限に待機しなければならない（MUST）。ただし、下記の read-only observation inconsistency 条件成立時は job を終端化せず、wait 自体を型付きエラーで終了しなければならない（MUST）。`--until` と `--forever` は互いに同時指定を許可してはならない（MUST NOT）。

待機上限に達してもジョブは終了させてはならない（MUST NOT）。終端状態まで到達した場合は `state` と `exit_code` を返さなければならない（MUST）。待機上限に達してもジョブが非終端状態の場合は非終端の `state` を返し、`exit_code` を含めてはならない（MUST NOT）。

`wait` のレスポンスは、state.json が読める場合、`stdout_total_bytes`・`stderr_total_bytes`・`updated_at` を必ず含めなければならない（MUST）。これは満期到達時・終端到達時の両方に適用される（MUST）。state.json がレース条件で未作成の場合はこれらを省略してよい（MAY）。

待機期限指定は秒単位の `--until` に統一しなければならない（MUST）。`--timeout-ms` は有効なオプションとして受け付けてはならない（MUST NOT）。

`wait` のポーリング間隔は秒単位の `--poll <seconds>` で指定できなければならない（MUST）。この間隔は観測用の近似値であり、ミリ秒精度の厳密なチェック時刻を保証してはならない（MUST NOT）。

#### Scenario: wait uses the default 30 second deadline

Given a running job created by `agent-exec run -- sh -c "sleep 1; echo done"`
When `agent-exec wait <job_id>` is executed
Then the wait returns within approximately 30 seconds
And if the job finished within the deadline, the response state is terminal

#### Scenario: wait --until returns while the job keeps running

Given a running job created by `agent-exec run -- sh -c "sleep 10"`
When `agent-exec wait --until 1 <job_id>` is executed
Then the response state is `created` or `running`
And `exit_code` is absent

#### Scenario: wait --forever preserves unbounded waiting

Given a running job created by `agent-exec run -- sh -c "sleep 1; echo done"`
When `agent-exec wait --forever <job_id>` is executed
Then the response state is terminal after the job exits

#### Scenario: wait --until and --forever are mutually exclusive

Given a user executes `agent-exec wait --until 1 --forever <job_id>`
When clap validates arguments
Then the command fails with usage error

#### Scenario: wait exposes second-based poll option

Given a user inspects `agent-exec wait --help`
When the polling option is shown
Then the canonical polling option is documented in seconds
And the help text does not imply millisecond-accurate checking

#### Scenario: wait rejects removed timeout-ms spelling

Given a user executes `agent-exec wait --timeout-ms 100 <job_id>`
When clap validates arguments
Then the command fails with usage error
And stdout is empty

#### Scenario: wait timeout returns progress hints

**Given**: a running job created by `agent-exec run -- sh -c "sleep 10"`
**When**: `agent-exec wait --until 1 <job_id>` is executed
**Then**: the response includes `stdout_total_bytes`, `stderr_total_bytes`, and `updated_at`
**And**: `exit_code` is absent

#### Scenario: wait terminal response also returns progress hints

**Given**: a finished job
**When**: `agent-exec wait <job_id>` returns its terminal response
**Then**: the response includes `stdout_total_bytes`, `stderr_total_bytes`, and `updated_at`
**And**: `exit_code` is present

The shared wait implementation MUST apply the exact conservative probe, monotonic streak, final-read precedence and typed envelope specified here: only explicit Unix ESRCH for a valid recorded positive PID in running state may start a streak; at least three consecutive samples spanning at least 10 monotonic seconds are required. Unknown/present, changed (pid, started_at), created and terminal reset it. Finite deadlines take precedence and are never extended. Terminal states retain normal log-drain semantics. Before error, re-read and re-probe the same running identity. No job file or result may be changed and no termination signal may be sent. Non-Unix and pid:null retain prior behavior. PID reuse observed present is not absence.

A confirmed observation inconsistency MUST return ok=false, type=error, error.code=job_observation_inconsistent, retryable=true with details job_id, absolute root, state=running, pid and process_observation=absent, with no fabricated exit_code/signal/finish time. CLI exits 1; MCP returns the domain envelope; HTTP wait returns 409. Positional and exact-reference binding MUST remain unchanged. A later saved terminal result MUST remain recoverable through a fresh status/wait. This is a wait observation failure, not proof of job failure or process exit cause.

#### Scenario: stale running observation ends wait only
**Given**: running state has a valid recorded PID with explicit absence sustained across the threshold
**When**: a CLI, root-bound CLI, MCP or HTTP wait observes the same inconsistency at final read
**Then**: wait returns the typed observation error and leaves every job byte unchanged
**And**: no workload is cancelled and no job result is invented

#### Scenario: terminal persistence and finite budget win
**Given**: a waiter is tracking absence
**When**: its finite budget expires or a terminal save is observed before error
**Then**: it follows the existing budget or terminal/log-drain contract instead
**And**: after an error a later terminal save remains available to a new wait

#### Scenario: conservative unknown and identity reset
**Given**: an absence streak exists
**When**: observation is unknown or present, or pid/started_at changes, or state becomes created/terminal
**Then**: the streak resets and is not resumed from job age
**And**: permissions, invalid PID and PID reuse do not fabricate an absence

### Requirement: 初回観測は出力の到着では終わらない

`run`・`start`・`restart` の初回観測は、ジョブが終端状態になるか、待機予算（`--until`）が尽きるまで続けなければならない（MUST）。stdout / stderr に最初の出力が現れたことを理由に観測を終えてはならない（MUST NOT）。`--forever` はジョブが終端状態になるまで観測しなければならない（MUST）。`Instant` で表せないほど大きな `--until` は期限なしとして扱い、パニックしてはならない（MUST NOT）。同じ判定を `wait` と MCP の `until` 検証でも使わなければならない（MUST）。

#### Scenario: 出力のあとに失敗するコマンドは失敗として観測される

**Given**: `agent-exec run -- sh -c 'echo start; sleep 2; echo boom >&2; exit 3'` を実行する
**When**: 既定の待機予算（10 秒）で観測する
**Then**: レスポンスの `state` は `exited`、`exit_code` は `3` である

#### Scenario: 非常に大きな --until でもパニックしない

**Given**: `agent-exec run --until 18446744073709551615 -- true` を実行する
**When**: 観測期限を計算する
**Then**: JSON が返り、`state` は `exited` である

### Requirement: supervisor は呼び出し元のプロセスグループから独立する

Unix では、ランチャーは supervisor を自身のプロセスグループで起動しなければならない（MUST）。呼び出し元のプロセスグループ全体へのシグナル（`timeout(1)`、エージェントの道具によるキャンセル）で supervisor が終了してはならない（MUST NOT）。

#### Scenario: 呼び出し元グループへの SIGTERM 後もジョブは完了する

**Given**: `agent-exec run --until 10 -- sh -c 'sleep 2; echo done'` を独立したプロセスグループで起動する
**When**: ジョブが running になった後、そのプロセスグループ全体に SIGTERM を送る
**Then**: ジョブは `exited`（`exit_code=0`）で終わり、stdout は `done\n` である

### Requirement: --progress-every は秒単位で、終端状態を上書きしない

`--progress-every <SECONDS>` は supervisor 内でも秒として扱わなければならない（MUST）。進捗による `state.json` の更新は、子プロセス終了の記録と同じロックの下で行い、終端状態の記録後に `running` を書き戻してはならない（MUST NOT）。

#### Scenario: 30 秒の設定は 30 秒として渡る

**Given**: `progress_every_ms=30000` のジョブを supervisor に引き渡す
**When**: supervisor が引数を解釈する
**Then**: supervisor の進捗間隔は 30000 ms である

### Requirement: 圧縮ビューはマルチバイト出力で失敗しない

圧縮ビューの要約処理は、文字列を UTF-8 の文字境界でのみ切らなければならない（MUST）。日本語などのマルチバイト文字を含む出力で `run`・`tail` などが異常終了してはならない（MUST NOT）。

#### Scenario: 日本語を含む mypy 風の出力と表

**Given**: 180 バイト目が日本語の文字の途中にある mypy 風の行、または列の開始位置が「山田太郎」の途中にある `docker ps` 風の表
**When**: `route` モードで圧縮ビューを作る
**Then**: パニックせずに圧縮ビューが返る

### Requirement: ログ読み取りと supervisor の行バッファは有界である

`tail`・`wait`・`run` の inline 出力は、ログファイル全体ではなく返す範囲（先頭または末尾の `max_bytes`）だけを読まなければならない（MUST）。`observed_bytes` / `*_total_bytes` はファイルサイズから求めなければならない（MUST）。supervisor は改行のない出力を `full.log` 用に無制限に溜めてはならず（MUST NOT）、64 KiB を超えた時点でそこまでを 1 行として書き出さなければならない（MUST）。`stdout.log` / `stderr.log` には元のバイト列をすべて残さなければならない（MUST）。

#### Scenario: 改行のない出力は 64 KiB ごとに区切られる

**Given**: 改行を含まない 192 KiB 超の出力
**When**: supervisor がその出力をログに書く
**Then**: `full.log` の 1 行は 64 KiB を超えない
**And**: `stdout.log` には全バイトが残る

### Requirement: 有限の wait 予算は未 drain の終端状態にも勝つ

`wait --until`（CLI、`--from-json`、MCP、HTTP）の有限の期限は、終端状態が記録されたのに `logs_drained` が立たない場合にも守らなければならない（MUST）。期限切れで返すとき、ジョブが終端状態なら `exit_code` を残さなければならない（MUST）。期限のない待機は、従来どおり終端状態のログ drain を待たなければならない（MUST）。

#### Scenario: logs_drained が立たない終端状態でも --until で返る

**Given**: `state.json` が `exited`（`exit_code=5`）で `logs_drained=false` のまま変わらない
**When**: `agent-exec wait --until 1 <job_id>` を実行する
**Then**: 10 秒以内に `state=exited`、`exit_code=5` が返る
