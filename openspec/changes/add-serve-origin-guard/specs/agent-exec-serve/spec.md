## ADDED Requirements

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
