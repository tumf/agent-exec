# agent-exec-jobstore Specification

## Purpose
TBD - created by archiving change define-agent-exec-jobstore-xdg-v0-1. Update Purpose after archive.
## Requirements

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

### Requirement: ジョブディレクトリ構造

各ジョブは `<root>/<job_id>/` に作成し、`meta.json`, `state.json`, `stdout.log`, `stderr.log`, `full.log` を含まなければならない（MUST）。新規 job に対する `job_id` directory 名は小文字 hex ベースの hash-like ID でなければならない（MUST）。既存 ULID directory は互換のため引き続き開けなければならない（MUST）。

jobs root の整理機能は、この `<root>/<job_id>/` layout を維持したまま動作しなければならない（MUST）。auto-GC または manual GC の導入によって既存 job の完全 ID / prefix lookup / ULID 互換を壊してはならない（MUST NOT）。

#### Scenario: new jobs use hash-like directory names

Given `agent-exec run -- <cmd>` を実行する
When ジョブが作成される
Then job directory 名は返却された完全 `job_id` と一致する
And その directory 名は `[0-9a-f]` のみで構成される固定長文字列である

#### Scenario: cleanup preserves flat job directory layout

**Given**: cleanup 対象外の existing job directory が `<root>/<job_id>/` に存在する
**When**: `agent-exec gc`, `agent-exec run`, または `agent-exec start` による cleanup 評価が実行される
**Then**: 対象外 job directory は別階層へ移動されない
**And**: その job は従来通り完全 ID または一意 prefix で参照できる

#### Scenario: cleanup keeps legacy ULID job lookup compatible

**Given**: root 配下に既存 ULID 形式の job directory が存在する
**When**: cleanup 評価後に `agent-exec status <ulid-job-id>` を実行する
**Then**: cleanup 対象外の ULID job は引き続き解決される

### Requirement: meta.json の必須フィールド

`meta.json` は少なくとも `job.id`, `command`, `created_at`, `env_keys`, `cwd` を含まなければならない（MUST）。`env_keys` はキーのみを保持し、値は保存してはならない（MUST）。`cwd` はジョブ作成時の実効カレントディレクトリの絶対パスを保持しなければならない（MUST）。`cwd` の解決に失敗した場合は `null` として保存してよい（MAY）。

`create`/`start` ライフサイクルでは、`meta.json` は `start` に必要な実行定義も保持しなければならない（MUST）。これには少なくとも `inherit_env`, `env_vars`, `env_files`, `mask`, timeout 関連設定, notification 設定, shell wrapper 設定を含めなければならない（MUST）。

definition-time option に由来する persisted metadata は、`create` と `run` のどちらからジョブが作られても同じフィールド構造と意味論で `meta.json` に保存されなければならない（MUST）。仕様で launch-only と明示された option を除き、新しい persisted metadata field を追加する場合は `create` と `run` の両方の job creation path に反映しなければならない（MUST）。

`tags` と `notification` のような定義時メタデータは、この共通 rule の具体例として `create` と `run` の両方から同じ shape で保存されなければならない（MUST）。`create` がそれらを受け取った場合でも、保存時に notification sink を実行してはならない（MUST）。

#### Scenario: shared definition-time metadata shape

Given a persisted metadata field such as `tags` or `notification` is part of job creation
When equivalent jobs are created through `create` and `run`
Then both `meta.json` files contain the same field shape for that metadata
And any difference between the two flows is limited to execution state, not stored job definition

#### Scenario: 環境変数と cwd の保存
- **WHEN** `agent-exec run --cwd /tmp --env FOO=bar -- <cmd>` を実行し `meta.json` が書き込まれる
- **THEN** `env_keys` に `FOO` が含まれ、値は保存されない
- **AND** `cwd` は `/tmp` を絶対パスに正規化した値である

#### Scenario: cwd 未指定の保存
- **WHEN** `agent-exec run -- <cmd>` を実行し `meta.json` が書き込まれる
- **THEN** `cwd` は `run` 実行プロセスの current_dir を正規化した値である

### Requirement: state.json の必須フィールド

`state.json` は少なくとも `job.id`, `job.status`, `job.started_at`, `result.exit_code`, `result.signal`, `result.duration_ms`, `updated_at` を含まなければならない（MUST）。

#### Scenario: 実行中の state
Given 実行中のジョブが存在する
When `state.json` を読む
Then `job.status` が `running` であり、`updated_at` が含まれる

### Requirement: 原子的な書き込み

`meta.json` と `state.json` は一時ファイルへ書き込んだ後にリネームすることで原子的に更新しなければならない（MUST）。

#### Scenario: state.json の更新
Given 実行中のジョブがある
When `state.json` が更新される
Then 途中で破損した JSON が観測されない


#


#

### Requirement: meta.json の必須フィールド

`meta.json` は少なくとも `job.id`, `command`, `created_at`, `env_keys`, `cwd` を含まなければならない（MUST）。`env_keys` はキーのみを保持し、値は保存してはならない（MUST）。`cwd` はジョブ作成時の実効カレントディレクトリの絶対パスを保持しなければならない（MUST）。`cwd` の解決に失敗した場合は `null` として保存してよい（MAY）。

`create`/`start` ライフサイクルでは、`meta.json` は `start` に必要な実行定義も保持しなければならない（MUST）。これには少なくとも `inherit_env`, `env_vars`, `env_files`, `mask`, timeout 関連設定, notification 設定, shell wrapper 設定を含めなければならない（MUST）。stdin 定義が存在する場合は、`meta.json` に job directory 内で materialize 済み入力を指す `stdin_file` を保持しなければならない（MUST）。

definition-time option に由来する persisted metadata は、`create` と `run` のどちらからジョブが作られても同じフィールド構造と意味論で `meta.json` に保存されなければならない（MUST）。stdin 定義もこの共通 rule に従い、`run` と `create` は同じ `stdin_file` shape を保存しなければならない（MUST）。

#### Scenario: run と create は同じ stdin metadata shape を保存する

Given 同じ stdin 内容を使う 2 つのジョブが `agent-exec run` と `agent-exec create` でそれぞれ作成される
When 両方の `meta.json` を比較する
Then `stdin_file` は同じ意味論とフィールド shape で保存される
And 差分は即時実行の有無に限られる

#### Scenario: stdin materialization file lives in the job directory

Given stdin 定義付きジョブが作成される
When job directory を確認する
Then materialized stdin content を保持するファイルが job directory 配下に存在する
And `meta.json.stdin_file` はそのファイルを参照する

### Requirement: ジョブディレクトリ構造

各ジョブは `<root>/<job_id>/` に作成し、`meta.json`, `state.json`, `stdout.log`, `stderr.log`, `full.log` を含まなければならない（MUST）。新規 job に対する `job_id` directory 名は小文字 hex ベースの hash-like ID でなければならない（MUST）。既存 ULID directory は互換のため引き続き開けなければならない（MUST）。

jobs root の整理機能は、この `<root>/<job_id>/` layout を維持したまま動作しなければならない（MUST）。auto-GC または manual GC の導入によって既存 job の完全 ID / prefix lookup / ULID 互換を壊してはならない（MUST NOT）。

#### Scenario: new jobs use hash-like directory names

Given `agent-exec run -- <cmd>` を実行する
When ジョブが作成される
Then job directory 名は返却された完全 `job_id` と一致する
And その directory 名は `[0-9a-f]` のみで構成される固定長文字列である

#### Scenario: cleanup preserves flat job directory layout

**Given**: cleanup 対象外の existing job directory が `<root>/<job_id>/` に存在する
**When**: `agent-exec gc`, `agent-exec run`, または `agent-exec start` による cleanup 評価が実行される
**Then**: 対象外 job directory は別階層へ移動されない
**And**: その job は従来通り完全 ID または一意 prefix で参照できる

#### Scenario: cleanup keeps legacy ULID job lookup compatible

**Given**: root 配下に既存 ULID 形式の job directory が存在する
**When**: cleanup 評価後に `agent-exec status <ulid-job-id>` を実行する
**Then**: cleanup 対象外の ULID job は引き続き解決される

### Requirement: meta.json の必須フィールド

`meta.json` は少なくとも `job.id`, `command`, `created_at`, `env_keys`, `cwd` を含まなければならない（MUST）。`job.id` は job directory 名と一致する完全な canonical ID を保持しなければならない（MUST）。一覧や UI 向けの短縮表示は `meta.json` の canonical ID を置き換えてはならない（MUST NOT）。

#### Scenario: meta.json keeps the full canonical ID

Given 新形式 job が作成される
When `meta.json` を読む
Then `job.id` は short 表示ではなく完全 `job_id` と一致する
And 短縮表示の都合で canonical ID が切り詰められて保存されることはない

## Requirements

### Requirement: stdin.bin の保存仕様

`--stdin <VALUE>` / `--stdin -` / `--stdin-file <PATH>` によって materialize される入力は、job directory 直下のファイル `stdin.bin`（相対パス固定）として保存しなければならない（MUST）。`meta.json.stdin_file` はこの相対ファイル名 `"stdin.bin"` を保持しなければならない（MUST）。

Unix 系プラットフォームでは `stdin.bin` のパーミッションは `0o600` で作成しなければならない（MUST）。umask の影響を受けてはならない（MUST NOT）。Windows では NTFS ACL の既定を維持する（owner のみアクセス可能）。

書き込み時の入力サイズは既定 64 MiB（67108864 bytes）を上限としなければならない（MUST）。`--stdin-max-bytes <N>` で上限を明示指定できなければならない（MUST）。上限超過時は起動前に `error.code="stdin_too_large"` で失敗しなければならない（MUST）。

#### Scenario: stdin.bin is created with 0o600 on Unix

**Given**: a Unix-like platform
**When**: `agent-exec create --stdin "secret" -- cat` is executed
**Then**: `stdin.bin` exists inside the job directory
**And**: the file mode is `0o600`

#### Scenario: oversized stdin fails with stdin_too_large

**Given**: a 65 MiB input via `--stdin-file ./big.bin`
**When**: `agent-exec run --stdin-file ./big.bin -- cat` is executed with default `--stdin-max-bytes`
**Then**: the command fails with `error.code="stdin_too_large"` before launching the workload

## Requirements

### Requirement: job_id の生成仕様

新規生成する `job_id` は 32 文字の小文字 16 進数文字列でなければならない（MUST）。エントロピー源は OS CSPRNG（128 bit 以上）でなければならない（MUST）。`short_job_id` はこの `job_id` の先頭 7 文字でなければならない（MUST）。

衝突検出（同名ディレクトリが既に存在する）時は最大 16 回まで再生成を試行しなければならない（MUST）。16 回連続で衝突した場合は `error.code="io_error"` の構造化エラーを返さなければならない（MUST）。無制限 loop をしてはならない（MUST NOT）。

#### Scenario: generated job_id is 32-char lowercase hex

**Given**: `agent-exec run -- echo hi` is executed
**When**: the JSON response is returned
**Then**: `job_id` matches `^[0-9a-f]{32}$`

#### Scenario: 16 consecutive collisions return io_error

**Given**: a fake RNG produces the same 16 bytes on 16 consecutive draws
**And**: a directory with that `job_id` already exists
**When**: `generate_job_id` is called
**Then**: the call returns an error mapped to `error.code="io_error"`

## Requirements

### Requirement: ULID/hex 併存時の読み取り互換

新規に生成する `job_id` は 32 文字小文字 hex でなければならない（MUST）。ただし過去に ULID 形式（Crockford base32 26 文字）で生成された既存ディレクトリは読み取り可能でなければならない（MUST）。

`JobDir::open` は指定された prefix を文字列として解釈し、`0-9a-zA-Z` の範囲で一致するすべての job ディレクトリを候補とする（MUST）。hex と ULID のどちらに一致するかで暗黙の優先順位を付けてはならない（MUST NOT）。prefix が 2 件以上にマッチする場合は `ambiguous_job_id` エラーを返し、候補にはマッチした hex / ULID を両方含めなければならない（MUST）。

#### Scenario: ULID-format legacy job is readable

**Given**: a legacy job directory whose `job_id` is 26-char Crockford base32
**When**: `agent-exec status <legacy-id>` is executed
**Then**: HTTP 200 / exit 0 with the job's state is returned

#### Scenario: prefix matching both hex and ULID returns ambiguous

**Given**: a hex job `01abc...` and a ULID job `01ABC...` (case-insensitive overlap)
**When**: `agent-exec status 01` is executed
**Then**: `error.code="ambiguous_job_id"` is returned
**And**: `error.details.candidates` contains both job ids

### Requirement: restart keeps job directory identity and definition files

Restart MUST preserve the existing `<root>/<job_id>/` directory and the job's canonical identity files. It MUST NOT delete or recreate the job directory as a different id. Restart MAY update `state.json` for the fresh run and MUST preserve `meta.json` identity and persisted execution definition.

#### Scenario: restart keeps the same job directory

**Given**: a job directory exists at `<root>/<job_id>/`
**When**: `agent-exec restart <job_id>` succeeds
**Then**: the same directory path remains the authoritative job directory
**And**: `meta.json.job.id` still equals `<job_id>`
**And**: `state.json.job.id` still equals `<job_id>`

### Requirement: restart clears per-run log files in place

Restart MUST clear per-run log files in place before launching the replacement process. The cleared files MUST remain at the canonical job directory paths so existing `tail`, `status`, and file path references continue to work.

#### Scenario: canonical log paths survive restart

**Given**: a job directory contains `stdout.log`, `stderr.log`, and `full.log`
**When**: `agent-exec restart <job_id>` succeeds
**Then**: those files still exist under the same job directory paths
**And**: their contents after restart correspond to the replacement run, not the previous run

### Requirement: job_id はジョブ保存先の外を指してはならない

ジョブ ID を受け取るすべての解決処理（`JobDir::open`・`open_matching`・`open_exact`）は、ファイルシステムに触れる前に `job_id` を検証しなければならない（MUST）。空文字、`.`、`..`、パス区切り（`/`・`\`）、`:` を含む値、または単一の通常パス要素でない値は、`job_not_found` として拒否しなければならない（MUST）。このとき、ディレクトリの走査・削除・シグナル送信を行ってはならない（MUST NOT）。

#### Scenario: delete .. は親ディレクトリを削除しない

**Given**: `parent/root` を jobs root とし、`parent/keep` が存在する
**When**: `agent-exec delete --root parent/root ..` を実行する
**Then**: exit code 1 と `error.code="job_not_found"` が返る
**And**: `parent/keep` と `parent/root` は残っている

#### Scenario: kill と status もパス形式の ID を拒否する

**Given**: 任意の jobs root
**When**: `agent-exec kill ..` または `agent-exec status ""` を実行する
**Then**: exit code 1 と `error.code="job_not_found"` が返る

#### Scenario: delete "" はジョブを削除しない

**Given**: jobs root にジョブが1件ある
**When**: `agent-exec delete ""` を実行する
**Then**: exit code 1 と `error.code="job_not_found"` が返り、そのジョブディレクトリは残っている

#### Scenario: 正しい ID と prefix は従来どおり解決される

**Given**: hex 形式のジョブが1件あり、その先頭 7 文字は一意である
**When**: 完全な ID または先頭 7 文字で `agent-exec status` を実行する
**Then**: 従来どおりそのジョブが返る
