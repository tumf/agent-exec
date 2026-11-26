## ADDED Requirements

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
