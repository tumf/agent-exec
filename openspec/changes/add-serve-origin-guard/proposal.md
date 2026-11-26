---
change_type: implementation
priority: high
dependencies: []
references:
  - src/serve.rs
  - tests/serve_integration.rs
  - openspec/specs/agent-exec-serve/spec.md
  - README.md
verifications:
  - id: serve-guard-tests
    requirement: Mutating routes reject a foreign Origin, every route on a loopback bind rejects a foreign Host, and clients that send no Origin keep working
    phase: pre-integration
    owner: conflux-acceptance
    trigger: pull-request-validation
    automation: tests/serve_integration.rs
    evidence: cargo test serve_guard
    rerun: cargo test serve_guard
    prerequisites: [curl]
    execution_class: repository-local
    completion_role: change-blocking
  - id: serve-guard-readme
    requirement: The README security model documents origin_not_allowed and host_not_allowed and the --allow-origin format
    phase: pre-integration
    owner: conflux-acceptance
    trigger: pull-request-validation
    automation: README.md
    evidence: grep -n -e origin_not_allowed -e host_not_allowed README.md
    rerun: grep -n -e origin_not_allowed -e host_not_allowed README.md
    prerequisites: []
    execution_class: repository-local
    completion_role: change-blocking
---

# Change Proposal: add-serve-origin-guard

**Change Type**: implementation

## Problem/Context

`agent-exec serve`'s `POST /exec` runs any command. On the default loopback bind (`127.0.0.1:19263`) there is usually no `AGENT_EXEC_SERVE_TOKEN`, so `auth_middleware` (`src/serve.rs`) lets every request through.

`exec_handler` reads the body as raw bytes and parses it as JSON without checking `Content-Type`. A `Content-Type: text/plain` POST is a CORS "simple request", which a browser sends from any site without a preflight, so the command runs. Reproduced:

```
curl -X POST -H 'Content-Type: text/plain' -H 'Origin: https://evil.example' \
  --data '{"command":["touch","/tmp/x/pwned"]}' http://127.0.0.1:19777/exec
# => ok:true, and the file was created
```

The same holds for `POST /kill/{id}`, `PUT /abandon/{id}` and `DELETE /abandon/{id}`.

DNS rebinding (making the attacker's domain point at `127.0.0.1`) is a second problem. The page becomes same-origin with the server. A same-origin GET sends no `Origin`, so the read routes are open: prefix resolution (`GET /status/0` through `/status/f` either resolves a job or returns its candidate IDs in `ambiguous_job_id`) lets the page enumerate job IDs and then read output through `/tail/{id}`.

## Proposed Solution

Add two checks to `src/serve.rs`.

### 1. Origin check (mutating routes)

At the start of `auth_middleware` (applied only to the four mutating routes), before the token check:

- When the request has an `Origin` header and its value does not exactly equal the `--allow-origin` value as a string, return HTTP 403 with `error.code="origin_not_allowed"`.
- When `--allow-origin` is not set, any request carrying `Origin` is rejected. An `Origin` value that is not valid UTF-8 counts as a mismatch.
- A request without `Origin` passes and goes on to the token check. The check runs whether or not a token is configured.

### 2. Host check (all routes, loopback bind only)

When the bind address is loopback (`is_loopback`), add a middleware applied to the whole router, every route including `/health`:

- Allowed `Host` values are exactly `127.0.0.1:<port>`, `localhost:<port>` and `[::1]:<port>` (`<port>` is the bound port; `localhost` is compared case-insensitively). Anything else returns HTTP 403 with `error.code="host_not_allowed"`.
- A request without a `Host` header passes. Browsers always send `Host`, so this is not a DNS rebinding path.
- For a non-loopback bind (`--insecure`), the Host check is not added. Docker access through `host.docker.internal` keeps working as before.
- Add `loopback_port: Option<u16>` to `AppState`: `Some(port)` for a loopback bind, otherwise `None`. No new CLI setting is added.

### Rejected alternatives

- Requiring `Content-Type: application/json`: after DNS rebinding the page is same-origin and can send `application/json`, so it does not stop the attack. Rejected.
- An Origin check alone: same-origin GETs after DNS rebinding carry no `Origin`, so the read routes would stay exposed. That is why the Host check is added.
- A Host check on non-loopback binds: the allowed Host values depend on the deployment and would need a new setting. Rejected; that case relies on the existing guidance (token plus network restriction).

## Acceptance Criteria

- A POST to `/exec` with `Origin: https://evil.example` (even with `text/plain`) returns 403 `origin_not_allowed`, and no job directory is created.
- `POST /kill/{id}`, `PUT /abandon/{id}` and `DELETE /abandon/{id}` with a foreign `Origin` return 403, and the job stays `running`.
- Even with a token configured, a foreign `Origin` returns 403 when the correct `Authorization` is also sent.
- With `--allow-origin https://example.com`, `POST /exec` with `Origin: https://example.com` succeeds (preserves the existing canonical scenario).
- A `POST /exec` without `Origin` succeeds as before.
- On a loopback bind, `GET /status/<id>` and `GET /health` with `Host: evil.example:<port>` return 403 `host_not_allowed`. Requests with curl's default `Host: 127.0.0.1:<port>` succeed as before.
- The README security model documents both errors and states that `--allow-origin` is compared by exact string match (format `scheme://host[:port]`, lower case, no trailing slash).

## Explicit Completion Conditions

- `auth_middleware` in `src/serve.rs` has the Origin check, and the Host middleware is applied to the whole router only on a loopback bind.
- Unit and integration tests whose names contain `serve_guard` exist in `src/serve.rs` (the `tests` module) and `tests/serve_integration.rs`, and `cargo test serve_guard` passes.
- `grep -n -e origin_not_allowed -e host_not_allowed README.md` matches inside the security model section.
- The tracked prek `cargo-test` hook runs `cargo test --all` whenever `.rs` files change, so the existing serve tests are confirmed to still pass there.

## Preserved Contracts

- The CORS behavior (`CorsLayer`, rejection of `*`, preflight responses).
- The token check (401 `unauthorized`) for requests without `Origin`.
- The request and response shapes of every route.
- Clients that send no `Origin` (curl, agents, CLI clients) keep working unchanged.

### Intentional breaking changes

- Clients that are not web pages but do send `Origin` get 403 on the mutating routes unless their origin equals `--allow-origin`: browser extensions (`chrome-extension://...`), Electron, Tauri and VS Code webviews, and proxies that add `Origin`. Only one `--allow-origin` value exists, so this change supports one allowed browser origin.
- A sloppy `--allow-origin` value (a trailing slash, upper-case letters) used to only lose CORS headers. After this change every browser call fails with 403. The README states the format.
- On a loopback bind, access through any other host name (for example a custom name mapped to 127.0.0.1 in `/etc/hosts`) gets 403.

## Failure Behavior

- A disallowed Origin or Host returns 403 before the handler runs. No job is created, and no signal or deadline change happens.
- A non-UTF-8 `Origin` or `Host` counts as a mismatch and returns 403.

## Out of Scope

- A Host check on non-loopback binds (needs a new setting).
- Changing the token comparison to constant time.
- Allowing more than one `--allow-origin` value.
- Path-like job ID validation (separate proposal `fix-job-id-path-traversal`).
