## ADDED Requirements

### Requirement: schema はバイナリに埋め込まれる

`agent-exec schema` は、ビルド時にバイナリへ埋め込んだ `schema/agent-exec.schema.json` を返さなければならない（MUST）。実行時にバイナリの近くやカレントディレクトリから schema ファイルを探してはならない（MUST NOT）。

#### Scenario: 別の場所に置いたバイナリでも自分の schema を返す

**Given**: バイナリを `schema/` のない場所にコピーし、別の `schema/agent-exec.schema.json` を持つディレクトリをカレントにする
**When**: `agent-exec schema` を実行する
**Then**: 成功し、カレントディレクトリの schema ではなく埋め込まれた schema が返る
