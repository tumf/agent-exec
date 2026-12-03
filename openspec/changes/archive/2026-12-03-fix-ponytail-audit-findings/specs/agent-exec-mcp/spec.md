## ADDED Requirements

### Requirement: 長い MCP 道具呼び出しは他の呼び出しを止めない

MCP の道具（`run`・`status`・`tail`・`wait`・`set_abandonment`・`clear_abandonment`・`kill`）は、非同期ランタイムの作業スレッドではなく blocking 用のスレッドで処理しなければならない（MUST）。`wait` などの長い呼び出しが進行中でも、他の道具呼び出しには応答しなければならない（MUST）。

#### Scenario: 作業スレッド 1 本でも wait 中に status が返る

**Given**: `TOKIO_WORKER_THREADS=1` で `agent-exec mcp` を起動し、実行中のジョブがある
**When**: `wait`（`until=5`）を送り、その 1 秒後に `status` を送る
**Then**: `status` の応答が `wait` の応答より先に、3 秒以内に返る
