## Requirements

### Requirement: serve サブコマンドの提供

`agent-exec serve` は HTTP サーバを起動し、ジョブ操作を REST API として公開しなければならない（MUST）。

#### Scenario: serve の起動

**Given**: `agent-exec serve` を実行する
**When**: サーバが起動する
**Then**: デフォルトで `127.0.0.1:19263` で HTTP リクエストを受け付ける（外部ネットワークには公開されない）

### Requirement: バインドアドレスの設定

`--bind <ADDR>` オプションでリスンアドレスを上書きできなければならない（MUST）。`--port <PORT>` オプションでポートのみ変更できなければならない（MUST）。デフォルトのポートは `19263` でなければならない（MUST）。

#### Scenario: --bind でアドレスを限定する

**Given**: `agent-exec serve --bind 127.0.0.1:19999` を実行する
**When**: サーバが起動する
**Then**: `127.0.0.1:19999` でリクエストを受け付ける

### Requirement: GET /health

`GET /health` はサーバが正常稼働中に `{"ok":true,"type":"health"}` を含む JSON を HTTP 200 で返さなければならない（MUST）。

#### Scenario: ヘルスチェック

**Given**: `agent-exec serve` が起動している
**When**: `GET /health` をリクエストする
**Then**: HTTP 200 かつ `{"ok":true}` を含む JSON が返る

### Requirement: POST /exec によるジョブ起動

`POST /exec` はリクエストボディの `command` フィールド（必須、string 配列）と任意の `cwd`・`env`・`abandon_job_after`（秒）・`acknowledge_result_loss`（bool）・`wait`（bool、既定 true）・`until`（秒、既定 10）・`max_bytes`（u64、既定 65536）を受け取り、CLI `run` と同じ既定待機・inline 観測契約でジョブを起動して `RunData` を返さなければならない（MUST）。旧 `timeout` / `timeout_ms` は受け付けてはならない（MUST NOT）。`wait`/`until`/`max_bytes` はクライアントが上書きできなければならない（MUST）。

`POST /exec` のレスポンスは CLI `run` と同じ inline output field（`stdout`/`stderr` と range/total bytes、および終端フィールド）を返さなければならない（MUST）。新規 job の `job_id` は hash-like 小文字 hex ID でなければならない（MUST）。

`abandon_job_after` のschema descriptionは、この制御がjobを諦めて未完了成果を永久に失う可能性があり、待機だけを止める場合は `until` を使う旨の警告から始めなければならない（MUST）。non-null `abandon_job_after` は `acknowledge_result_loss=true` を要求し、欠落またはfalseならHTTP 400でjob作成前に拒否しなければならない（MUST）。legacy `timeout` / `timeout_ms` のHTTP 400 errorは `abandon_job_after` と `until` の両方を示さなければならない（MUST）。`until` expiryはmanaged jobへsignalしてはならない（MUST NOT）。

#### Scenario: ジョブ起動成功

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command": ["echo", "hi"]}` を送る
**Then**: HTTP 200 かつ `job_id` を含む JSON が返る

#### Scenario: command フィールド欠落

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{}` を送る
**Then**: HTTP 400 かつ `ok=false` の JSON が返る

#### Scenario: POST /exec は CLI run と同じ output fields を返す

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command": ["echo", "hi"]}` を送る
**Then**: HTTP 200 かつ `job_id`, `stdout`, `stdout_range`, `stdout_total_bytes` を含む JSON が返る
**And**: 削除済み snapshot-era field 名は含まれない

#### Scenario: POST /exec returns a hash-like job ID

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command": ["echo", "hi"]}` を送る
**Then**: HTTP 200 かつ `job_id` を含む JSON が返る
**And**: `job_id` は `[0-9a-f]` のみで構成される固定長文字列である

#### Scenario: POST /exec accepts until override

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command":["sh","-c","exit 7"],"until":1}` を送る
**Then**: HTTP 200 かつ `exit_code=7` を含む JSON が約 1 秒で返る

#### Scenario: POST /exec accepts wait=false

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command":["sleep","60"],"wait":false}` を送る
**Then**: HTTP 200 が即座に返る
**And**: `stdout` は空または省略される

#### Scenario: POST /exec rejects legacy timeout fields

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command":["echo","hi"],"timeout":1}` を送る
**Then**: HTTP 400 が返る

#### Scenario: POST /exec rejects unacknowledged abandonment

**Given**: `agent-exec serve` is running
**When**: `/exec` receives `abandon_job_after=1` without `acknowledge_result_loss=true`
**Then**: the response is HTTP 400 with the result-loss warning
**And**: no job is created

#### Scenario: POST /exec accepts acknowledged abandonment

**Given**: `agent-exec serve` is running
**When**: `/exec` receives a command exceeding `abandon_job_after=1` with `acknowledge_result_loss=true`
**Then**: the managed workload is terminated by the canonical escalation behavior
**And**: result projections identify actual abandonment

#### Scenario: POST /exec until expiry leaves the job running

**Given**: `/exec` receives a workload that runs longer than `until=1`
**When**: inline observation ends
**Then**: the response reports a non-terminal job
**And**: the service has not signaled the workload

### Requirement: GET /status/:id によるジョブ状態取得

`GET /status/:id` は `status` サブコマンドと同等の応答を HTTP 200 で返さなければならない（MUST）。job_id が存在しない場合は HTTP 404 を返さなければならない（MUST）。

#### Scenario: 状態取得

**Given**: `POST /exec` でジョブを起動した
**When**: `GET /status/<job_id>` をリクエストする
**Then**: HTTP 200 かつ `state` フィールドを含む JSON が返る

#### Scenario: 存在しない job_id

**Given**: `agent-exec serve` が起動している
**When**: `GET /status/nonexistent` をリクエストする
**Then**: HTTP 404 かつ `error.code="job_not_found"` を含む JSON が返る

### Requirement: GET /tail/:id によるログ末尾取得

`GET /tail/:id` は `tail` サブコマンドと同等の応答を返さなければならない（MUST）。

#### Scenario: ログ末尾取得

**Given**: 完了したジョブが存在する
**When**: `GET /tail/<job_id>` をリクエストする
**Then**: HTTP 200 かつ `stdout` フィールドを含む JSON が返る
**And**: `stdout_range` と `stdout_total_bytes` が含まれる

### Requirement: GET /wait/:id による完了待機

`GET /wait/:id` は `wait` サブコマンドと同等の動作をしなければならない（MUST）。クエリ `until`（秒、既定 30）で待機の上限を指定でき、上限に達したらその時点の状態を返さなければならない（MUST）。クエリ `forever=true` を明示したときだけ、ジョブが終端状態になるまで待機してから応答しなければならない（MUST）。

#### Scenario: 完了まで待機

**Given**: 実行中のジョブが存在する
**When**: `GET /wait/<job_id>?forever=true` をリクエストする
**Then**: ジョブ終了後に HTTP 200 かつ終端状態を含む JSON が返る

#### Scenario: until で待機を打ち切る

**Given**: 30 秒眠り続けるジョブが存在する
**When**: `GET /wait/<job_id>?until=1` をリクエストする
**Then**: 約 1 秒後に HTTP 200 と `state=running` が返る

### Requirement: POST /kill/:id によるジョブ停止

`POST /kill/:id` は `kill` サブコマンドと同等のシグナル送信を行い、結果を返さなければならない（MUST）。

#### Scenario: ジョブ停止

**Given**: 実行中のジョブが存在する
**When**: `POST /kill/<job_id>` をリクエストする
**Then**: HTTP 200 かつ `ok=true` の JSON が返り、ジョブが停止する

### Requirement: JSON レスポンスのスキーマ準拠

すべてのエンドポイントのレスポンス JSON は `schema_version`, `ok`, `type` の共通フィールドを含まなければならない（MUST）。

#### Scenario: 共通フィールドの存在

**Given**: `GET /status/<job_id>` をリクエストする
**When**: レスポンスが返る
**Then**: `schema_version`, `ok`, `type` がすべて含まれる

### Requirement: GET /tail/:id によるログ末尾取得

`GET /tail/:id` は CLI の `tail` と同等の応答を返さなければならない（MUST）。末尾本文は `stdout` / `stderr` と range 情報で表現しなければならない（MUST）。

#### Scenario: GET /tail は range 付き tail shape を返す

Given 完了したジョブが存在する
When `GET /tail/<job_id>` をリクエストする
Then HTTP 200 かつ `stdout`, `stdout_range`, `stdout_total_bytes` フィールドを含む JSON が返る
And `stdout_tail` は含まれない

### Requirement: HTTP エンドポイントの job_id 解決は CLI と共通

`GET /status/:id`・`GET /tail/:id`・`GET /wait/:id`・`POST /kill/:id` は `:id` として完全な `job_id` または一意な先頭 prefix を受理しなければならない（MUST）。解決規則（hex/ULID 形式混在時の挙動、prefix 最小長、衝突時の `ambiguous_job_id` エラー形）は canonical `agent-exec` spec の prefix 解決 Requirement に従わなければならない（MUST）。重複定義は置かない（MUST NOT）。

#### Scenario: HTTP follows canonical prefix rules

**Given**: a hash-like job exists and its 7-character prefix is unique
**When**: `GET /status/<prefix>` is requested
**Then**: HTTP 200 with the job's state is returned
**And**: the resolution behavior is identical to `agent-exec status <prefix>`

#### Scenario: HTTP ambiguous prefix returns canonical error code

**Given**: 2 jobs share a prefix
**When**: `GET /status/<shared-prefix>` is requested
**Then**: HTTP 400 with `error.code="ambiguous_job_id"` is returned

## Requirements

### Requirement: 非 loopback bind の明示ガード

`agent-exec serve` の bind アドレスが loopback（`127.0.0.0/8` または `::1`）以外の場合、`--insecure` フラグを明示指定しない限り起動を拒否しなければならない（MUST）。拒否時は stderr に警告を出し、stdout に `{ok:false,error:{code:"serve_unsafe_bind"}}` を書いて exit code 1 で終了しなければならない（MUST）。

非 loopback bind を選択する場合は、`AGENT_EXEC_SERVE_TOKEN` 環境変数の設定を必須とする（MUST）。未設定時は `serve_unsafe_bind` と同様に起動拒否しなければならない（MUST）。

#### Scenario: non-loopback bind without --insecure is rejected

**Given**: a user executes `agent-exec serve --bind 0.0.0.0:19263`
**When**: the server attempts to start
**Then**: the process exits with code 1
**And**: stdout contains `error.code="serve_unsafe_bind"`

#### Scenario: non-loopback bind without token is rejected even with --insecure

**Given**: a user executes `agent-exec serve --bind 0.0.0.0:19263 --insecure`
**And**: `AGENT_EXEC_SERVE_TOKEN` is unset
**When**: the server attempts to start
**Then**: the process exits with code 1

### Requirement: Bearer トークン認証

`AGENT_EXEC_SERVE_TOKEN` 環境変数が設定されている場合、mutating エンドポイント（`POST /exec`・`POST /kill/:id`）は `Authorization: Bearer <token>` ヘッダを検証しなければならない（MUST）。ヘッダ欠落・値不一致は HTTP 401 と `error.code="unauthorized"` を返さなければならない（MUST）。

読み取り専用エンドポイント（`GET /health`・`GET /status/:id`・`GET /tail/:id`・`GET /wait/:id`）はトークン検証を要求しない（MAY）。

#### Scenario: POST /exec requires Bearer token when set

**Given**: `AGENT_EXEC_SERVE_TOKEN=secret` で serve が起動している
**When**: `POST /exec` に `Authorization` ヘッダ無しで送る
**Then**: HTTP 401 と `error.code="unauthorized"` が返る

#### Scenario: POST /exec accepts matching token

**Given**: `AGENT_EXEC_SERVE_TOKEN=secret` で serve が起動している
**When**: `POST /exec` を `Authorization: Bearer secret` 付きで送る
**Then**: HTTP 200 が返る

### Requirement: CORS の明示的 allow-origin

serve は既定で `Access-Control-Allow-Origin` を含むどの CORS ヘッダも返してはならない（MUST NOT）。`--allow-origin <ORIGIN>` が指定された場合に限り、当該 origin に対してのみ CORS ヘッダを返す（MUST）。wildcard `*` は受け付けてはならない（MUST NOT）。

#### Scenario: CORS headers are absent by default

**Given**: `agent-exec serve` が既定設定で起動している
**When**: `OPTIONS /exec` を preflight として送る
**Then**: `Access-Control-Allow-Origin` ヘッダは含まれない

#### Scenario: explicit allow-origin emits CORS header

**Given**: `agent-exec serve --allow-origin https://example.com` で起動している
**When**: `Origin: https://example.com` ヘッダ付きで `POST /exec` を送る
**Then**: レスポンスに `Access-Control-Allow-Origin: https://example.com` が含まれる

### Requirement: HTTP エンドポイントの job_id 解決は CLI と共通

`GET /status/:id`・`GET /tail/:id`・`GET /wait/:id`・`POST /kill/:id` は `:id` として完全な `job_id` または一意な先頭 prefix を受理しなければならない（MUST）。解決規則（hex/ULID 形式混在時の挙動、prefix 最小長、衝突時の `ambiguous_job_id` エラー形）は canonical `agent-exec` spec の prefix 解決 Requirement に従わなければならない（MUST）。重複定義は置かない（MUST NOT）。

#### Scenario: HTTP follows canonical prefix rules

**Given**: a hash-like job exists and its 7-character prefix is unique
**When**: `GET /status/<prefix>` is requested
**Then**: HTTP 200 with the job's state is returned
**And**: the resolution behavior is identical to `agent-exec status <prefix>`

#### Scenario: HTTP ambiguous prefix returns canonical error code

**Given**: 2 jobs share a prefix
**When**: `GET /status/<shared-prefix>` is requested
**Then**: HTTP 400 with `error.code="ambiguous_job_id"` is returned

### Requirement: HTTP exposes mutable abandonment control

The service MUST expose flat routes `PUT /abandon/{job_id}` with `abandon_in` and true acknowledgement, and `DELETE /abandon/{job_id}` for clearing, consistent with existing job-operation route naming. CORS configuration MUST permit PUT and DELETE. Both routes MUST use the canonical revisioned, fixed-lock-file update/trigger transition and reject running jobs without a compatible supervisor-authored control record and stable job-domain errors. Job status responses MUST expose the canonical effective abandonment status fields.

#### Scenario: HTTP replaces and reports a running deadline

**Given**: a running managed job exists
**When**: PUT abandonment accepts `abandon_in=30` with true acknowledgement
**Then**: the response includes the new revision and absolute deadline
**And**: subsequent status reports the same effective control

#### Scenario: HTTP clears a running deadline

**Given**: a running managed job has an active abandonment deadline
**When**: DELETE abandonment succeeds
**Then**: the durable control becomes disabled at a new revision
**And**: the cleared deadline does not signal the job

#### Scenario: CORS preflight admits abandonment updates

**Given**: serve runs with CORS enabled
**When**: a client sends an OPTIONS preflight for PUT or DELETE on `/abandon/{job_id}`
**Then**: the requested method is permitted

### Requirement: mutating エンドポイントの Origin 検証

serve の mutating エンドポイント（`POST /exec`・`POST /kill/:id`・`PUT /abandon/:id`・`DELETE /abandon/:id`）は、リクエストが `Origin` ヘッダを含み、その値が `--allow-origin` の値と文字列として完全一致しない場合、HTTP 403 と `error.code="origin_not_allowed"` を返さなければならない（MUST）。`--allow-origin` が未指定のときは、`Origin` を含むすべてのリクエストを拒否しなければならない（MUST）。UTF-8 でない `Origin` は不一致として扱わなければならない（MUST）。この検証はトークン設定の有無にかかわらず、トークン検証より先に行わなければならない（MUST）。`Origin` を含まないリクエストは、この検証の対象外としなければならない（MUST）。拒否したリクエストでは、ジョブの作成・シグナル送信・期限変更を行ってはならない（MUST NOT）。

#### Scenario: 外部 Origin からの text/plain POST /exec は拒否される

**Given**: `agent-exec serve` が既定設定（トークンなし、loopback）で起動している
**When**: `Content-Type: text/plain` と `Origin: https://evil.example` を付けて `POST /exec` を送る
**Then**: HTTP 403 と `error.code="origin_not_allowed"` が返る
**And**: jobs root にジョブディレクトリは作られない

#### Scenario: 外部 Origin からの kill と abandon は拒否される

**Given**: 実行中のジョブがある
**When**: `Origin: https://evil.example` を付けて `POST /kill/:id`・`PUT /abandon/:id`・`DELETE /abandon/:id` を送る
**Then**: すべて HTTP 403 が返り、ジョブは `running` のままである

#### Scenario: 正しいトークンがあっても外部 Origin は拒否される

**Given**: `AGENT_EXEC_SERVE_TOKEN=secret` で serve が起動している
**When**: `Authorization: Bearer secret` と `Origin: https://evil.example` を付けて `POST /exec` を送る
**Then**: HTTP 403 と `error.code="origin_not_allowed"` が返る

#### Scenario: 許可された Origin と Origin なしのリクエストは通る

**Given**: `agent-exec serve --allow-origin https://example.com` で起動している
**When**: `Origin: https://example.com` 付き、または `Origin` なしで `POST /exec` を送る
**Then**: どちらも HTTP 200 が返る

### Requirement: loopback bind 時の Host 検証

serve が loopback アドレスに bind しているとき、すべてのエンドポイントは、`Host` ヘッダが `127.0.0.1:<port>`・`localhost:<port>`（大文字小文字を区別しない）・`[::1]:<port>` のいずれでもない場合、HTTP 403 と `error.code="host_not_allowed"` を返さなければならない（MUST）。`<port>` は bind しているポートである。`Host` ヘッダがないリクエストは通さなければならない（MUST）。非 loopback bind では、この検証を行ってはならない（MUST NOT）。

#### Scenario: DNS リバインディングされた Host は拒否される

**Given**: `agent-exec serve` が `127.0.0.1:<port>` で起動している
**When**: `Host: evil.example:<port>` を付けて `GET /status/<prefix>` または `GET /health` を送る
**Then**: HTTP 403 と `error.code="host_not_allowed"` が返る

#### Scenario: 既定の Host は通る

**Given**: `agent-exec serve` が `127.0.0.1:<port>` で起動している
**When**: `Host: 127.0.0.1:<port>` で `GET /health` を送る
**Then**: HTTP 200 が返る

### Requirement: POST /exec は CLI run と同じ起動処理を使う

`POST /exec` は CLI `run` と MCP `run` が使う共通の起動処理（`run::run_response`）でジョブを起動しなければならない（MUST）。そのため、起動後の自動 gc、`env` キーの検証（空文字・`=`・NUL を含むキーは HTTP 400 `invalid_request`）、`env` の実際の値の `meta.json.env_vars_runtime` への保存は CLI `run` と同じでなければならない（MUST）。HTTP のレスポンスに圧縮ビューは付けない。

#### Scenario: 不正な env キーは拒否される

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command":["true"],"env":{"A=B":"x"}}` を送る
**Then**: HTTP 400 と `error.code="invalid_request"` が返り、ジョブは作られない

#### Scenario: env の値は restart 用に保存される

**Given**: `agent-exec serve` が起動している
**When**: `POST /exec` に `{"command":["true"],"env":{"FOO":"bar"}}` を送る
**Then**: そのジョブの `meta.json` の `env_vars_runtime` は `["FOO=bar"]` である
