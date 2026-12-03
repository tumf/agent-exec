## ADDED Requirements

### Requirement: lock ファイルの他の項目を保持する

`install-skills` は `.skill-lock.json` を JSON のまま読み、`skills` の中の `agent-exec` の項目だけを追加または差し替えなければならない（MUST）。他のスキルの項目と他のキー（`version`・`dismissed` など）は変えずに残さなければならない（MUST）。`skills` が配列（agent-exec 自身の形式）でも、名前をキーにしたオブジェクト（他のインストーラの形式）でも扱わなければならない（MUST）。ファイルが JSON として読めない場合、またはどちらの形式でもない場合は、ファイルを上書きせずにエラーを返さなければならない（MUST）。

#### Scenario: 他のインストーラの lock ファイルを壊さない

**Given**: `.agents/.skill-lock.json` が `{"version":3,"skills":{"other-skill":{...},"second":{...}},"dismissed":{...}}` である
**When**: `agent-exec install-skills` を実行する
**Then**: `version`・`dismissed`・`other-skill`・`second` は変わらず、`skills.agent-exec` が追加される

#### Scenario: 読めない lock ファイルは上書きしない

**Given**: `.agents/.skill-lock.json` の中身が JSON として壊れている
**When**: `agent-exec install-skills` を実行する
**Then**: コマンドは失敗し、ファイルの中身は変わらない
