## ADDED Requirements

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
