# agent-exec Specification

## Purpose
TBD - created by archiving change define-agent-exec-v0-1. Update Purpose after archive.
## Requirements

### Requirement: JSON-only stdout

すべてのサブコマンドは stdout に JSON オブジェクト 1 つのみを出力しなければならない（MUST）。`--help`/`--version` と clap の usage エラーのみ例外とする。stderr は診断ログ専用としなければならない（MUST）。

#### Scenario: status の標準出力
Given `agent-exec status <job_id>` を実行する
When コマンドが完了する
Then stdout は JSON のみで、stderr には任意の診断ログが出力される

### Requirement: 共通 JSON スキーマ

すべての出力 JSON は共通フィールド `schema_version`, `ok`, `type` を持たなければならない（MUST）。`ok=false` の場合は必ず `error` を含まなければならない（MUST）。

#### Scenario: ジョブ未検出
Given 存在しない `job_id` に対して `agent-exec status <job_id>` を実行する
When コマンドが完了する
Then stdout は `ok=false` を含む JSON であり、`error.code` が `job_not_found` である

### Requirement: ジョブ保存先の優先順位

ジョブ保存先は `--root` → `AGENT_EXEC_ROOT` → `$XDG_DATA_HOME/agent-exec/jobs` → 既定パスの順に解決しなければならない（MUST）。既定パスは Unix 系では `~/.local/share/agent-exec/jobs`、Windows では `BaseDirs::data_local_dir()/agent-exec/jobs` としなければならない（MUST）。

#### Scenario: XDG 未設定の Linux/macOS
Given `--root` と `AGENT_EXEC_ROOT` と `XDG_DATA_HOME` が未設定である
When `agent-exec run -- <cmd>` を実行する
Then ジョブは `~/.local/share/agent-exec/jobs/<job_id>` に作成される

#### Scenario: Windows の既定パス
Given Windows 環境で `--root` と `AGENT_EXEC_ROOT` と `XDG_DATA_HOME` が未設定である
When `agent-exec run -- <cmd>` を実行する
Then ジョブは `BaseDirs::data_local_dir()/agent-exec/jobs/<job_id>` に作成される

### Requirement: run/start は既定で inline output を返す

`run` と `start` は既定で最大 10 秒待機し、待機中に観測できた stdout/stderr を inline で返さなければならない（MUST）。`--no-wait` 指定時は待機せず即時返却しなければならない（MUST）。レスポンスには `waited_ms`, `stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` を含めなければならない（MUST）。

`run` と `start` は、成功したジョブ起動パスで bounded auto-GC を best-effort に実行し、既定では 30 日より古い terminal job directory を削除候補にしなければならない（MUST）。auto-GC の失敗、lock 競合、budget 超過、個別 job の読み取り不能、または個別削除失敗は、親 `run` / `start` コマンドを失敗させてはならない（MUST NOT）。auto-GC は `running` と `created` の job directory を削除してはならない（MUST NOT）。

#### Scenario: run は既定で inline output を返す

Given `agent-exec run -- <cmd>` を実行する
When コマンドが返る
Then レスポンスに `job_id` と `state` とログパスが含まれる
And `waited_ms` と `stdout`/`stderr` が含まれる
And `stdout_range`/`stderr_range` と `stdout_total_bytes`/`stderr_total_bytes` が含まれる

#### Scenario: run performs bounded auto-GC without changing response contract

**Given**: root 配下に 30 日より古い terminal job directory が存在する
**When**: `agent-exec run -- echo hi` を実行する
**Then**: run レスポンスは JSON-only で既存の inline output fields を含む
**And**: 古い terminal job directory は削除される
**And**: 新しく起動した job directory は削除されない

#### Scenario: start performs bounded auto-GC without changing response contract

**Given**: root 配下に created job と 30 日より古い terminal job directory が存在する
**When**: `agent-exec start <created-job-id>` を実行する
**Then**: start レスポンスは JSON-only で既存の inline output fields を含む
**And**: 古い terminal job directory は削除される
**And**: start 対象 job は削除されず inspect 可能である

#### Scenario: auto-GC failure does not fail the parent command

**Given**: root 配下に読み取り不能または malformed な job-like directory が存在する
**When**: `agent-exec run -- echo hi` または `agent-exec start <job_id>` を実行する
**Then**: 親コマンドは成功レスポンスを返す
**And**: 問題のある directory は auto-GC によって削除成功として扱われない

### Requirement: head/tail の UTF-8 lossy + range 契約

`run`/`start` の `stdout`/`stderr` はログ先頭（head）を UTF-8 lossy で返さなければならない（MUST）。
`tail` の `stdout`/`stderr` はログ末尾（tail）を UTF-8 lossy で返さなければならない（MUST）。
いずれも `encoding="utf-8-lossy"` と raw byte range `[begin, end)` を返さなければならない（MUST）。

#### Scenario: 非 UTF-8 バイトを含むログ
Given `stdout.log` に非 UTF-8 バイト列が含まれる
When `agent-exec tail <job_id>` を実行する
Then stdout の JSON には `encoding="utf-8-lossy"` が含まれる
And `stdout_range` が含まれる

### Requirement: Windows の kill 対応

Windows では `kill` がプロセスツリーを終了させなければならない（MUST）。`--signal` は `TERM|INT|KILL` を受け付け、未対応のシグナルは `KILL` 相当で扱わなければならない（MUST）。

#### Scenario: Windows の kill 実行
Given Windows 環境で `agent-exec kill <job_id> --signal TERM` を実行する
When コマンドが成功する
Then JSON の `ok=true` が返り、対象ジョブのプロセスツリーが終了する

### Requirement: list の並び順と制約

`list` は `started_at` の降順で `jobs` を返さなければならない（MUST）。`--limit` が指定された場合は上限件数まで返し、超過した場合は `truncated=true` を返さなければならない（MUST）。

#### Scenario: limit による切り詰め
Given `agent-exec list --limit 2` を実行する
When ジョブが 3 件以上存在する
Then `jobs` の長さは 2 である
And `truncated` は `true` である

### Requirement: root 不在時の挙動

root が存在しない場合、`list` はエラーではなく `jobs=[]` を返さなければならない（MUST）。

#### Scenario: root が存在しない
Given `agent-exec list --root /path/does/not/exist` を実行する
When コマンドが完了する
Then `jobs` は空配列である

### Requirement: list の状態フィルタ

`list` は `--state <state>` を受け付け、指定時は `jobs` を `jobs[].state == <state>` に一致するものだけ返さなければならない（MUST）。
`state` の値は `running|exited|killed|failed|unknown` に限定され、未知の値は usage エラーとする（MUST）。
`--state` 指定時はフィルタ適用後の件数に対して `--limit` を適用し、必要に応じて `truncated=true` としなければならない（MUST）。
`list` は persisted status が `running` の job を表示・フィルタする前に、persisted `pid` の生存を best-effort で確認しなければならない（MUST）。persisted `pid` が存在しない、または存在しないプロセスを指している場合、その job の effective state は `unknown` として扱わなければならず、`list --state running` と `ps` に含めてはならない（MUST）。この reconciliation は `state.json` を書き換えてはならない（MUST NOT）。

#### Scenario: 実行中ジョブのみの取得

Given 実行中ジョブと終了済みジョブが存在する
When `agent-exec list --state running` を実行する
Then `jobs` は `state=running` のジョブのみを含む
And `jobs` の全要素で `state` は `running` である

#### Scenario: stale running job is excluded from ps

**Given**: `state.json` の status が `running` で persisted `pid` が存在しない job がある
**When**: `agent-exec ps --all` を実行する
**Then**: その job は `jobs` に含まれない

#### Scenario: stale running job is visible as unknown in list

**Given**: `state.json` の status が `running` で persisted `pid` が存在しない job がある
**When**: `agent-exec list --all` を実行する
**Then**: その job は `jobs` に含まれる
**And**: その job の `state` は `unknown` である

#### Scenario: live running job remains running

**Given**: `state.json` の status が `running` で persisted `pid` が生存している job がある
**When**: `agent-exec ps --all` を実行する
**Then**: その job は `jobs` に含まれる
**And**: その job の `state` は `running` である

### Requirement: list の cwd フィルタ

`list` は `meta.json.cwd` が対象ディレクトリと一致するジョブのみを返さなければならない（MUST）。既定の対象ディレクトリは `list` 実行プロセスの current_dir とする（MUST）。`--cwd <PATH>` が指定された場合は、そのパスを対象ディレクトリとして扱わなければならない（MUST）。`--all` が指定された場合は cwd フィルタを無効化し、対象ディレクトリ一致の条件を適用してはならない（MUST）。対象ディレクトリと `meta.json.cwd` は同一の正規化規則（可能なら `canonicalize`、失敗時は絶対化）で比較しなければならない（MUST）。

#### Scenario: デフォルトの current_dir 一致
- **WHEN** current_dir が `A` の状態で `agent-exec list` を実行する
- **THEN** `jobs` は `meta.json.cwd == A` のジョブのみを含む

#### Scenario: --cwd 指定のフィルタ
- **WHEN** current_dir が `B` の状態で `agent-exec list --cwd A` を実行する
- **THEN** `jobs` は `meta.json.cwd == A` のジョブのみを含む

#### Scenario: --all による全件表示
- **WHEN** current_dir が `B` の状態で `agent-exec list --all` を実行する
- **THEN** `jobs` は cwd 一致条件で除外されない

### Requirement: list の --all/--cwd 排他

`list` は `--all` と `--cwd` の同時指定を受け付けてはならず、usage エラーとして終了しなければならない（MUST）。

#### Scenario: --all と --cwd の同時指定
- **WHEN** `agent-exec list --all --cwd /tmp` を実行する
- **THEN** コマンドは usage エラーとして終了コード 2 を返す

### Requirement: create and start lifecycle commands

`agent-exec` MUST support a two-step lifecycle in addition to immediate `run`. `create` MUST persist a job definition without launching the command, and `start <job_id>` MUST launch a previously created job using the persisted definition.

For the job-definition portion of the lifecycle, `create` and `run` MUST accept the same definition-time options whenever those options contribute to persisted job metadata (MUST). `run` MAY additionally accept immediate-execution or observation-time options that `create` does not expose (MAY). `start` MUST consume the persisted definition rather than redefining those definition-time options (MUST).

This shared definition-time option surface MUST include persisted tags and persisted notification settings when those metadata families are supported (MUST). `create` MUST save those values without launching notification side effects, and `start` MUST use the saved values when launching the job (MUST).

#### Scenario: run and create share persisted definition inputs

Given a definition-time option contributes to `meta.json`
When that option is supported for `agent-exec run`
Then `agent-exec create` also accepts it unless the spec explicitly documents it as launch-only
And jobs created via `create` and via `run` persist the same metadata shape for that option

#### Scenario: create stores tags and notifications as shared definition metadata

Given `agent-exec create --tag aaa --notify-command 'cat >/tmp/event.json' -- sh -c "echo hi"` is executed
When the command returns
Then the job metadata stores tag `aaa` and the configured notification settings
And no notification command has been executed during `create`

### Requirement: README の利用導線

README は `run/status/tail/wait/kill/list` を対象にしたコピペ可能な使用例を含めなければならない（MUST）。README は stdout が JSON-only であり、stderr が診断ログであることを明記しなければならない（MUST）。

#### Scenario: README のコマンド例

Given リポジトリの `README.md` を読む
When 利用例セクションを確認する
Then `run`/`status`/`tail`/`wait`/`kill`/`list` の例が含まれる
And stdout が JSON-only である旨が明記されている


#


#


#


#


#

### Requirement: run のジョブ生成と inline output

`run` はジョブを起動し、既定で最大 10 秒待機して inline output を返さなければならない（MUST）。
`--no-wait` が指定された場合は即時返却しなければならない（MUST）。
`--wait`、`--until`、`--forever`、`--no-wait`、`--max-bytes` を受け付けなければならない（MUST）。
`run`/`create` の runtime 制御時間オプション（`--abandon-job-after`、`--kill-after`、`--progress-every`）は人間向け契約として秒単位で提示されなければならない（MUST）。private `_supervise` handoff は公開 surface ではなく、その秒単位 `--timeout` wire spelling を維持しなければならない（MUST）。

#### Scenario: run は既定待機で inline output を返す

Given `agent-exec run -- sh -c "sleep 1; echo hi"` を実行する
When `run` の JSON が返る
Then `job_id` が含まれる
And `waited_ms` と `stdout` が含まれる
And `stdout_range[0]` は `0` である

#### Scenario: run --no-wait は即時返却する

Given `agent-exec run --no-wait -- sh -c "sleep 1; echo hi"` を実行する
When `run` の JSON が返る
Then コマンドは追加待機せず返る
And `waited_ms` は短時間である

### Requirement: run のジョブ生成と初回 inline output

`run` はジョブを起動し、既定では bare `--wait`（`--wait true` と同義）と `--until 10` 相当の待機予算内で観測できた stdout / stderr を初回レスポンスに含めなければならない（MUST）。`--no-wait` は `--wait false --until 0` のエイリアスであり、追加待機なしの launch-only 返却を明示的に選べなければならない（MUST）。

`run` の出力は top-level の `stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` で表現しなければならない（MUST）。range は raw byte offset の `[begin, end]` 配列で、意味は half-open interval `[begin, end)` とする（MUST）。

#### Scenario: run 既定は最大 10 秒待機して head を返す

Given `agent-exec run -- sh -c "printf 'hello'"` を実行する
When `run` の JSON が返る
Then `state` は終端状態である
And `stdout` は `hello` を含む
And `stdout_range` は `[0, 5]` である
And `stdout_total_bytes` は `5` である

#### Scenario: run --no-wait は待機なしで返る

Given `agent-exec run --no-wait -- sh -c "sleep 60"` を実行する
When `run` の JSON が返る
Then `waited_ms` は 0 近傍である
And ジョブは継続実行してよい

### Requirement: tail は range 付き末尾観測 API

`tail` はログ末尾の観測を担い、`stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` を返さなければならない（MUST）。`tail` の range は返却した末尾部分の raw byte 区間を示さなければならない（MUST）。

#### Scenario: tail は末尾の range を返す

Given stdout.log が 1000 bytes あり、最後の 120 bytes が取得対象である
When `agent-exec tail <job_id>` を実行する
Then `stdout_range` は `[880, 1000]` である
And `stdout_total_bytes` は `1000` である

### Requirement: run/start/tail は range 契約を共有する

`run`, `start`, `tail` が返す stdout / stderr 本文は、同じ field 名と range 契約を共有しなければならない（MUST）。`snapshot`, `final_snapshot`, `truncated`, `stdout_tail`, `stderr_tail`, `stdout_observed_bytes`, `stderr_observed_bytes`, `stdout_included_bytes`, `stderr_included_bytes` を canonical field 名として返してはならない（MUST NOT）。

#### Scenario: canonical output fields are unified

Given `run`, `start`, `tail` の各レスポンスを比較する
When 本文と byte 範囲フィールドを確認する
Then 3 つとも `stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, `encoding` を使う
And 削除済み field 名は含まれない

## Requirements

### Requirement: hash-like job IDs for new jobs

`run`, `create`, および `POST /exec` が新規 job を作成する際の canonical `job_id` は、ULID ではなく固定長の小文字 hex ランダム識別子でなければならない（MUST）。新規 `job_id` は同一 root 配下の既存 job directory 名と衝突してはならず、衝突時は再生成しなければならない（MUST）。

#### Scenario: run creates a hash-like job ID

Given `agent-exec run -- echo hi` を実行する
When ジョブが作成される
Then 返却される `job_id` は `[0-9a-f]` のみで構成される固定長文字列である
And `job_id` は `01` 始まりの ULID 形式を前提にしていない
And `<root>/<job_id>/` が作成される

#### Scenario: create creates a hash-like job ID

Given `agent-exec create -- echo hi` を実行する
When ジョブが作成される
Then 返却される `job_id` は `[0-9a-f]` のみで構成される固定長文字列である
And `meta.json.job.id` はその完全 ID と一致する

### Requirement: short job ID in list output

`list` の各 job summary は完全な `job_id` に加えて、完全 ID の先頭 7 文字を表す `short_job_id` を含まなければならない（MUST）。`short_job_id` は人間向け表示用の省略表現であり、canonical identifier の代替ではない（MUST）。

#### Scenario: list returns short job IDs

Given 少なくとも 1 件の job が存在する
When `agent-exec list` を実行する
Then `jobs` の各要素は `job_id` と `short_job_id` を含む
And `short_job_id` は `job_id` の先頭 7 文字と一致する

### Requirement: list の JSON ペイロード

`list` は `root`, `jobs`, `truncated`, `skipped` を含む JSON を返さなければならない（MUST）。`jobs` の各要素は少なくとも `job_id`, `short_job_id`, `state`, `started_at`, `command` を含まなければならない（MUST）。`command` は当該 job の `meta.json.command` と同じ string array であり、argv の順序を保持しなければならない（MUST）。

state.json が読める場合、各エントリは `updated_at` を必ず含めなければならない（MUST）。ジョブが終端状態（succeeded / failed / killed / timeout）の場合、`finished_at` と `exit_code` を必ず含めなければならない（MUST）。state.json がレース条件で未作成・破損している場合に限り、これらは省略してよい（MAY）。

#### Scenario: list が必須フィールドを返す

Given `agent-exec list` を実行する
When コマンドが完了する
Then JSON に `root`, `jobs`, `truncated`, `skipped` が含まれる
And `jobs` の各要素は `job_id`, `short_job_id`, `state`, `started_at`, `command` を含む

#### Scenario: list includes the persisted command

**Given**: a job was created with command arguments `["sh", "-c", "echo hi"]`
**When**: `agent-exec list` is executed and returns that job
**Then**: the job entry includes `command=["sh", "-c", "echo hi"]`
**And**: the command argument order is unchanged

#### Scenario: list includes progress for running jobs

**Given**: a running job whose state.json is readable
**When**: `agent-exec list` is executed
**Then**: the job entry includes `updated_at`
**And**: `finished_at` and `exit_code` are absent

#### Scenario: list includes terminal fields for finished jobs

**Given**: a finished job
**When**: `agent-exec list` is executed
**Then**: the job entry includes `updated_at`, `finished_at`, and `exit_code`

### Requirement: create and start lifecycle commands

`agent-exec` MUST support a two-step lifecycle in addition to immediate `run`. `create` MUST persist a job definition without launching the command, and `start <job_id>` MUST launch a previously created job using the persisted definition. job lookup は完全一致または一意な先頭 prefix による指定を受け付けなければならない（MUST）。完全一致が存在しない場合に prefix 一致候補が 1 件だけなら、その job を解決しなければならない（MUST）。prefix 一致候補が複数ある場合は `ambiguous_job_id` を返さなければならない（MUST）。

#### Scenario: unique prefix resolves a hash-like job

Given hash-like `job_id` を持つ job が存在する
And その先頭 prefix が root 配下で一意である
When `agent-exec status <prefix>` を実行する
Then コマンドは対応する完全 `job_id` の job を解決して成功する

#### Scenario: ambiguous prefix is rejected

Given 2 件の job が同じ先頭 prefix を共有して存在する
When `agent-exec status <shared-prefix>` を実行する
Then コマンドは `ambiguous_job_id` を返して失敗する

### Requirement: backward compatibility for existing jobs

job lookup は既存の ULID 形式 job directory と新しい hash-like job directory の両方を扱えなければならない（MUST）。新規生成は新形式へ移行してよいが、既存 job の読み取り・待機・停止・削除・開始互換は維持しなければならない（MUST）。

#### Scenario: existing ULID jobs remain addressable

Given root 配下に既存 ULID 形式の job directory が存在する
When `agent-exec status <ulid-job-id>` を実行する
Then コマンドはその job を解決して状態を返す
And 新形式 job の導入によって既存 ULID job の参照は壊れない

## Requirements

### Requirement: kill は既定で post-signal 観測を返す

`agent-exec kill <job_id>` は signal 送信後に最大 3 秒までジョブの状態遷移を観測し、観測した `state`・`exit_code`（終端到達時のみ）・`terminated_signal`（signal 終了時のみ）・`observed_within_ms` を含むレスポンスを返さなければならない（MUST）。`--no-wait` が指定された場合は signal 送信結果のみの従来 shape（`job_id` / `signal`）を返さなければならない（MUST）。

`POST /kill/:id` は同じ観測契約に従わなければならない（MUST）。クエリ `no_wait=true` で opt-out 可能でなければならない（MUST）。

#### Scenario: kill observes termination within budget

**Given**: a running job
**When**: `agent-exec kill <job_id>` is executed
**Then**: the response includes `state=killed` and `exit_code` or `terminated_signal`
**And**: `observed_within_ms` is present

#### Scenario: kill --no-wait preserves legacy shape

**Given**: a running job
**When**: `agent-exec kill --no-wait <job_id>` is executed
**Then**: the response contains `job_id` and `signal` only
**And**: `state` is absent

### Requirement: list の JSON ペイロード

`list` は `root`, `jobs`, `truncated`, `skipped` を含む JSON を返さなければならない（MUST）。`jobs` の各要素は少なくとも `job_id`, `short_job_id`, `state`, `started_at`, `command` を含まなければならない（MUST）。`command` は当該 job の `meta.json.command` と同じ string array であり、argv の順序を保持しなければならない（MUST）。

state.json が読める場合、各エントリは `updated_at` を必ず含めなければならない（MUST）。ジョブが終端状態（succeeded / failed / killed / timeout）の場合、`finished_at` と `exit_code` を必ず含めなければならない（MUST）。state.json がレース条件で未作成・破損している場合に限り、これらは省略してよい（MAY）。

#### Scenario: list が必須フィールドを返す

Given `agent-exec list` を実行する
When コマンドが完了する
Then JSON に `root`, `jobs`, `truncated`, `skipped` が含まれる
And `jobs` の各要素は `job_id`, `short_job_id`, `state`, `started_at`, `command` を含む

#### Scenario: list includes the persisted command

**Given**: a job was created with command arguments `["sh", "-c", "echo hi"]`
**When**: `agent-exec list` is executed and returns that job
**Then**: the job entry includes `command=["sh", "-c", "echo hi"]`
**And**: the command argument order is unchanged

#### Scenario: list includes progress for running jobs

**Given**: a running job whose state.json is readable
**When**: `agent-exec list` is executed
**Then**: the job entry includes `updated_at`
**And**: `finished_at` and `exit_code` are absent

#### Scenario: list includes terminal fields for finished jobs

**Given**: a finished job
**When**: `agent-exec list` is executed
**Then**: the job entry includes `updated_at`, `finished_at`, and `exit_code`

### Requirement: list の件数制限と truncated フラグ

`list` の `--limit <N>` は返却する件数の上限を指定し、既定値は `50` でなければならない（MUST）。`--limit 0` は「明示的無制限」を意味し受理しなければならない（MUST）。

レスポンスには `truncated: bool` を必ず含めなければならない（MUST）。制限に達し未返却のジョブが残っている場合 `truncated=true`、それ以外は `false` でなければならない（MUST）。

#### Scenario: list default returns up to 50 jobs with truncated=true

**Given**: 60 jobs exist under the caller's cwd
**When**: `agent-exec list` is executed
**Then**: `jobs` has length `50`
**And**: `truncated` is `true`

#### Scenario: list --limit 0 returns all jobs

**Given**: 60 jobs exist under the caller's cwd
**When**: `agent-exec list --limit 0` is executed
**Then**: `jobs` has length `60`
**And**: `truncated` is `false`

## Requirements

### Requirement: start は run と同じ inline 観測契約を共有する

`agent-exec start <job_id>` の既定は `run` と同じ inline 観測契約でなければならない（MUST）:
- `--wait` 既定 `true`
- `--until` 既定 `10` 秒
- `--max-bytes` 既定 `65536` バイト
- 返却 field は `stdout`・`stderr`・`stdout_range`・`stderr_range`・`stdout_total_bytes`・`stderr_total_bytes`・`encoding`・`stdout_log_path`・`stderr_log_path`、および短命終了時は `exit_code`・`finished_at`・`signal`（signal 終了時）・`duration_ms`

`create` → `start` の呼び出しフローは、`run` 単独呼び出しと同じ往復回数で起動＋観測を完結できなければならない（MUST）。`start` を launch-only にしてはならない（MUST NOT）。

#### Scenario: start default matches run default

**Given**: `agent-exec create -- sh -c "printf 'abc'"` で作成した job
**When**: `agent-exec start <job_id>` を実行する
**Then**: 返却 JSON の shape は `agent-exec run -- sh -c "printf 'abc'"` と同じ field 集合を持つ

## Requirements

### Requirement: delete と gc の削除結果可観測性

`delete` と `gc` は job directory を削除したと報告する場合、`remove_dir_all` が成功しただけでは不十分であり、コマンド完了時点で対象 job directory が存在しないことを確認してから削除成功として集計しなければならない（MUST）。削除呼び出し後も対象 path が存在する場合は、削除成功として扱ってはならない（MUST NOT）。

`delete --all` は bulk delete の評価に使った effective cwd scope をレスポンスに含めなければならない（MUST）。`delete` のレスポンスは、利用者が少なくとも「削除成功」「対象内だが削除されなかった」「対象外または条件不一致」を識別できるだけの action/reason または集計情報を含まなければならない（MUST）。`gc` のレスポンスは per-job `jobs` details を返してはならず（MUST NOT）、summary counters だけで「削除成功」「対象内だが削除されなかった」「対象外または条件不一致」を識別できなければならない（MUST）。

`gc` は retention window に加えて、terminal job の保持件数上限と root byte 上限を表す cleanup policy を受け付けられなければならない（MUST）。`gc --dry-run` は root summary を返し、filesystem を変更してはならない（MUST NOT）。`gc` は summary として少なくとも `scanned_dirs`, `candidate_count`, `deleted`, `skipped`, `out_of_scope`, `failed`, `freed_bytes` を返さなければならない（MUST）。`gc` は `jobs` field をレスポンスに含めてはならない（MUST NOT）。

#### Scenario: gc returns deleted count only after the directory is gone

**Given**: retention 条件を満たす terminal job directory が存在する
**When**: `agent-exec gc --older-than 7d` を実行する
**Then**: レスポンスの `deleted` は command 完了時点で存在しないことを確認できた directory だけを集計する
**And**: command 完了時点でも directory が存在する場合は `deleted` に集計しない
**And**: レスポンスに `jobs` field は含まれない

#### Scenario: gc dry-run reports summary without deleting

**Given**: root 配下に terminal, running, created, unknown job directory が混在している
**When**: `agent-exec gc --dry-run --older-than 7d` を実行する
**Then**: レスポンスは `scanned_dirs`, `candidate_count`, `deleted`, `skipped`, `out_of_scope`, `failed`, `freed_bytes` を含む
**And**: `deleted` は `0` である
**And**: deletion candidate の job directory は command 完了時点でまだ存在する
**And**: レスポンスに `jobs` field は含まれない

#### Scenario: gc applies max job count cleanup to terminal jobs only

**Given**: root 配下に retention window 内外の terminal jobs と running jobs が存在する
**When**: `agent-exec gc --max-jobs 10 --dry-run` を実行する
**Then**: newest 10 件を超える terminal jobs だけが count pressure の削除候補として `candidate_count` に集計される
**And**: running jobs は件数圧力による削除候補にならない
**And**: レスポンスに `jobs` field は含まれない

#### Scenario: gc applies max byte cleanup to terminal jobs only

**Given**: root 全体の bytes が `--max-bytes` を超えている
**When**: `agent-exec gc --max-bytes <BYTES> --dry-run` を実行する
**Then**: 古い terminal jobs が byte pressure の削除候補として `candidate_count` と `freed_bytes` に集計される
**And**: running jobs と created jobs は byte pressure の削除候補にならない
**And**: レスポンスに `jobs` field は含まれない

### Requirement: common CLI aliases for job inspection and deletion

`agent-exec` は、既存の job inspection / deletion 操作に対して短い CLI alias を提供しなければならない（MUST）。`ps` は `list --state running` の shorthand として振る舞い、running job だけを返さなければならない（MUST）。`rm` は `delete` の alias として振る舞い、明示 job delete と bulk delete の既存契約を変えてはならない（MUST NOT）。

#### Scenario: ps lists only running jobs

**Given**: 実行中ジョブと終了済みジョブが存在する
**When**: `agent-exec ps` を実行する
**Then**: `jobs` は `state=running` のジョブのみを含む
**And**: `agent-exec list --state running` と同じ集合を返す

#### Scenario: ps preserves list filtering knobs except state

**Given**: cwd や tag が異なる複数の running job が存在する
**When**: `agent-exec ps --all` または `agent-exec ps --cwd <PATH>` または `agent-exec ps --tag <PATTERN>` を実行する
**Then**: それぞれ `agent-exec list --state running` に同じ filter option を付けた場合と同じ絞り込み結果を返す

#### Scenario: rm behaves like delete

**Given**: delete 対象となる terminal job が存在する
**When**: `agent-exec rm <job_id>` を実行する
**Then**: `agent-exec delete <job_id>` と同じ削除契約で処理される

#### Scenario: rm preserves bulk delete behavior

**Given**: bulk delete 対象の terminal jobs が存在する
**When**: `agent-exec rm --all` または `agent-exec rm --dry-run --all` を実行する
**Then**: `agent-exec delete --all` または `agent-exec delete --dry-run --all` と同じ bulk delete 契約で処理される

### Requirement: common CLI aliases for job inspection and deletion

`agent-exec` は、既存の job inspection / deletion 操作に対して短い CLI alias を提供しなければならない（MUST）。`ps` は `list --state running` の shorthand として振る舞い、running job だけを返さなければならない（MUST）。`rm` は `delete` の alias として振る舞い、明示 job delete と bulk delete の既存契約を変えてはならない（MUST NOT）。

#### Scenario: ps lists only running jobs

**Given**: 実行中ジョブと終了済みジョブが存在する
**When**: `agent-exec ps` を実行する
**Then**: `jobs` は `state=running` のジョブのみを含む
**And**: `agent-exec list --state running` と同じ集合を返す

#### Scenario: ps preserves list filtering knobs except state

**Given**: cwd や tag が異なる複数の running job が存在する
**When**: `agent-exec ps --all` または `agent-exec ps --cwd <PATH>` または `agent-exec ps --tag <PATTERN>` を実行する
**Then**: それぞれ `agent-exec list --state running` に同じ filter option を付けた場合と同じ絞り込み結果を返す

#### Scenario: rm behaves like delete

**Given**: delete 対象となる terminal job が存在する
**When**: `agent-exec rm <job_id>` を実行する
**Then**: `agent-exec delete <job_id>` と同じ削除契約で処理される

#### Scenario: rm preserves bulk delete behavior

**Given**: bulk delete 対象の terminal jobs が存在する
**When**: `agent-exec rm --all` または `agent-exec rm --dry-run --all` を実行する
**Then**: `agent-exec delete --all` または `agent-exec delete --dry-run --all` と同じ bulk delete 契約で処理される

### Requirement: restart preserves job identity while replacing the process

`agent-exec restart <job_id>` MUST reuse the existing job directory and persisted job definition while launching a fresh process for the same canonical `job_id`. Restart MUST NOT generate a new job id, move the job directory, or rewrite `meta.json.job.id`.

#### Scenario: restarting a terminal job keeps the same job id

**Given**: a job has reached a terminal state after running a persisted command
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the response has `ok=true`
**And**: the response has `type="restart"`
**And**: the response `job_id` equals the original job id
**And**: no additional job directory is created for the restart

#### Scenario: restarting a created job behaves like start

**Given**: a job exists in `created` state with a persisted command definition
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the persisted command is launched
**And**: the response has `type="restart"`
**And**: the response `job_id` equals the created job id

### Requirement: restart terminates running process before relaunch

When the target job is `running`, `agent-exec restart <job_id>` MUST terminate the currently associated process tree before launching the replacement process. Restart MUST NOT intentionally allow two concurrently running process trees for the same job id.

#### Scenario: running job is replaced

**Given**: a job is running a long-lived command
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the previously running process tree is terminated
**And**: a replacement process is launched using the same persisted job definition
**And**: subsequent `agent-exec status <job_id>` refers to the replacement run state

#### Scenario: restart does not relaunch when termination cannot be confirmed

**Given**: a job is running and its process tree cannot be terminated within the restart termination budget
**When**: `agent-exec restart <job_id>` is executed
**Then**: restart fails with a JSON error response
**And**: the command does not launch a second process for the same job id

### Requirement: restart returns run/start-compatible inline observation

`restart` MUST return a single JSON object on stdout and MUST use the same inline observation field contract as `run` and `start`: `job_id`, `state`, `tags`, `stdout_log_path`, `stderr_log_path`, `elapsed_ms`, `waited_ms`, `stdout`, `stderr`, `stdout_range`, `stderr_range`, `stdout_total_bytes`, `stderr_total_bytes`, and `encoding`. Restart MUST support `--wait`, `--until`, `--forever`, `--no-wait`, and `--max-bytes` with semantics aligned to `start`.

#### Scenario: restart returns inline output fields

**Given**: a restartable job whose command prints `hello`
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: stdout is exactly one JSON object
**And**: the object has `type="restart"`
**And**: the object includes `stdout`, `stderr`, range fields, byte-total fields, and `encoding="utf-8-lossy"`
**And**: `stdout` includes `hello`

#### Scenario: restart no-wait returns promptly

**Given**: a restartable job whose command sleeps before producing output
**When**: `agent-exec restart --no-wait <job_id>` is executed
**Then**: the response returns without waiting for command completion
**And**: `waited_ms` is near zero

### Requirement: restart resets per-run output artifacts

Before launching the replacement process, restart MUST clear per-run output artifacts that would otherwise mix old and new run observations. At minimum, restart MUST truncate `stdout.log`, `stderr.log`, and `full.log`, and MUST remove or replace stale completion state for the previous run.

#### Scenario: restart output does not include stale stdout

**Given**: a job's `stdout.log` contains output from a previous run
**When**: `agent-exec restart <job_id> --wait` launches a new run
**Then**: the restart response stdout observation reflects the new run
**And**: `agent-exec tail <job_id>` does not include stale bytes from before restart

### Requirement: restart reuses persisted execution definition

Restart MUST launch from the persisted execution definition in `meta.json`, including command, cwd, env-file references, durable runtime env values, inherit-env setting, stdin file reference, tags, notification configuration, timeout settings, progress interval, and shell wrapper resolution. Restart MUST NOT require the caller to restate the command.

#### Scenario: restart reuses created job metadata

**Given**: a job was created with persisted stdin and environment metadata
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the child process receives the persisted stdin and environment configuration
**And**: masked values remain redacted in the JSON response

#### Scenario: restart rereads env files at launch time

**Given**: a job was created with an `--env-file` reference
**And**: the env file content changes after the original job definition was created
**When**: `agent-exec restart <job_id> --wait` is executed
**Then**: the restarted process observes the current env file content

### Requirement: CLI option groups preserve public command contracts

Internal refactoring of CLI option handling MUST preserve existing public flags, aliases, defaults, conflicts, completions, response schemas, and persisted metadata contracts. Shared option group helpers MUST NOT weaken the requirement that `run` and `create` share persisted definition-time inputs.

#### Scenario: shared definition metadata remains aligned

**Given**: `agent-exec create` and `agent-exec run` accept a persisted definition-time option such as tags, notification settings, environment settings, stdin settings, cwd, timeout, or shell wrapper
**When**: internal command dispatch is refactored through shared option group helpers
**Then**: both commands still accept the same persisted definition-time option where required
**And**: both commands persist equivalent metadata shape for that option
**And**: no stdout JSON envelope or persisted field name changes as a result of the refactor

#### Scenario: observation options remain command-specific where appropriate

**Given**: `run`, `start`, and `restart` support inline observation and compression options
**When**: those options are mapped through shared internal structures
**Then**: the existing defaults for waiting, byte limits, compression mode, and `--no-wait` behavior are preserved
**And**: commands that do not expose those options do not gain new public flags

### Requirement: wait returns bounded job output

The `wait` command MUST return the job output available when the wait observation ends. The response MUST use bounded `stdout` and `stderr` excerpts with the existing range, total-byte, and encoding metadata contract. Complete output MUST remain persisted in the job logs. CLI, HTTP `GET /wait/:id`, and MCP `wait` MUST expose equivalent behavior through the shared wait response path.

#### Scenario: terminal wait returns final output

**Given**: A managed job writes to stdout and stderr and then exits
**When**: The caller waits until the job reaches a terminal state
**Then**: The successful wait response includes the final bounded stdout and stderr excerpts
**And**: The response includes range, total-byte, and encoding metadata
**And**: The response includes the terminal state and exit code

#### Scenario: deadline wait returns current output

**Given**: A managed job writes output and remains running beyond the wait observation deadline
**When**: The wait deadline expires
**Then**: The successful wait response includes the bounded output available at that time
**And**: The response reports a non-terminal state without inventing an exit code

#### Scenario: large output remains bounded

**Given**: A managed job produces output larger than the inline-output ceiling
**When**: The caller waits for completion
**Then**: The wait response contains only a bounded excerpt and accurate range and total-byte metadata
**And**: The complete output remains available in the persisted logs and through `tail`

### Requirement: kill の Unix シグナル名

Unix の `kill --signal` は `TERM`・`INT`・`KILL`・`HUP`・`USR1`・`USR2` をそれぞれ対応するシグナルとして送らなければならない（MUST）。名前は大文字小文字を区別せず、先頭の `SIG` を外してから照合しなければならない（MUST）。それ以外の名前は従来どおり `KILL` として扱う。レスポンスの `signal` は正規化した名前（例: `HUP`）を返さなければならない（MUST）。

#### Scenario: SIGHUP はジョブの HUP trap に届く

**Given**: `trap 'echo got-hup; exit 0' HUP` を仕掛けて待ち続けるジョブ
**When**: `agent-exec kill --signal SIGHUP <job_id>` を実行する
**Then**: レスポンスの `signal` は `HUP` である
**And**: ジョブは `exited`（`exit_code=0`）で終わり、stdout に `got-hup` が出る

### Requirement: gc の期間指定は単位必須

`gc --older-than`・`--auto-gc-older-than`・設定の `older_than` は `d`・`h`・`m`・`s` のいずれかの接尾辞を必須としなければならない（MUST）。接尾辞のない数字（例: `7`）や、秒に直すと桁あふれする値は、無効な期間として拒否しなければならない（MUST）。

#### Scenario: 接尾辞のない数字は拒否される

**Given**: 任意の jobs root
**When**: `agent-exec gc --older-than 7` を実行する
**Then**: ジョブは削除されず、無効な期間としてエラーが返る

### Requirement: 自動 gc はロックの残骸で止まらず、走査範囲を固定しない

自動 gc の排他は `.gc.lock` の有無ではなく OS のファイルロックで行わなければならない（MUST）。途中で殺された実行が `.gc.lock` を残しても、以降の自動 gc を止めてはならない（MUST NOT）。1 回の走査件数に上限がある場合、ディレクトリを並べた先頭の同じ範囲だけを毎回調べてはならず、無作為に選んだ範囲を調べなければならない（MUST）。

#### Scenario: 残った .gc.lock があっても期限切れジョブは消える

**Given**: jobs root に `.gc.lock` ファイルが残り、走査上限 1 件で、実行中ジョブ 4 件と期限切れジョブ 1 件がある
**When**: 自動 gc を繰り返す
**Then**: 期限切れジョブは削除され、実行中ジョブは残る
