## MODIFIED Requirements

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

## ADDED Requirements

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
