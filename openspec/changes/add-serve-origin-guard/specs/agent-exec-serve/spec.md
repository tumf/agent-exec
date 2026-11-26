## ADDED Requirements

### Requirement: mutating エンドポイントの Origin 検証

serve の mutating エンドポイント（`POST /exec`・`POST /kill/:id`・`PUT /abandon/:id`・`DELETE /abandon/:id`）は、リクエストが `Origin` ヘッダを含み、その値が `--allow-origin` の値と文字列として完全一致しない場合、HTTP 403 と `error.code="origin_not_allowed"` を返さなければならない（MUST）。`--allow-origin` が未指定のときは、`Origin` を含むすべてのリクエストを拒否しなければならない（MUST）。この検証はトークン設定の有無にかかわらず、トークン検証より先に行わなければならない（MUST）。`Origin` を含まないリクエストは、この検証の対象外としなければならない（MUST）。拒否したリクエストでは、ジョブの作成・シグナル送信・期限変更を行ってはならない（MUST NOT）。

#### Scenario: 外部 Origin からの text/plain POST /exec は拒否される

**Given**: `agent-exec serve` が既定設定（トークンなし、loopback）で起動している
**When**: `Content-Type: text/plain` と `Origin: https://evil.example` を付けて `POST /exec` を送る
**Then**: HTTP 403 と `error.code="origin_not_allowed"` が返る
**And**: jobs root にジョブディレクトリは作られない

#### Scenario: 正しいトークンがあっても外部 Origin は拒否される

**Given**: `AGENT_EXEC_SERVE_TOKEN=secret` で serve が起動している
**When**: `Authorization: Bearer secret` と `Origin: https://evil.example` を付けて `POST /exec` を送る
**Then**: HTTP 403 と `error.code="origin_not_allowed"` が返る

#### Scenario: 許可された Origin と Origin なしのリクエストは通る

**Given**: `agent-exec serve --allow-origin https://example.com` で起動している
**When**: `Origin: https://example.com` 付き、または `Origin` なしで `POST /exec` を送る
**Then**: どちらも HTTP 200 が返る
