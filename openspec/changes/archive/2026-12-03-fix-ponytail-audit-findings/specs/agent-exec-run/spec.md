## MODIFIED Requirements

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

## ADDED Requirements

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
