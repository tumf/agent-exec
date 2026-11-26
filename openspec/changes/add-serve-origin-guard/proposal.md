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
  - id: serve-origin-tests
    requirement: Mutating serve routes reject browser requests from origins other than --allow-origin, and non-browser clients keep working
    phase: pre-integration
    owner: conflux-acceptance
    trigger: pull-request-validation
    automation: tests/serve_integration.rs
    evidence: cargo test --test serve_integration serve_origin
    rerun: cargo test --test serve_integration serve_origin
    prerequisites: [curl]
    execution_class: repository-local
    completion_role: change-blocking
---

# Change Proposal: add-serve-origin-guard

**Change Type**: implementation

## Problem/Context

`agent-exec serve`'s `POST /exec` runs any command. On the default loopback bind (`127.0.0.1:19263`) there is usually no `AGENT_EXEC_SERVE_TOKEN`, so `auth_middleware` (`src/serve.rs`) lets every request through.

`exec_handler` reads the body as raw bytes and parses it as JSON without checking `Content-Type`. A `Content-Type: text/plain` POST is a CORS "simple request", which a browser sends from any site without a preflight, so the command runs even though the page cannot read the response. Reproduced:

```
curl -X POST -H 'Content-Type: text/plain' -H 'Origin: https://evil.example' \
  --data '{"command":["touch","/tmp/x/pwned"]}' http://127.0.0.1:19777/exec
# => ok:true, and the file was created
```

The same holds for `POST /kill/{id}`, `PUT /abandon/{id}` and `DELETE /abandon/{id}`. Opening a malicious page while `serve` is running allows remote code execution. DNS rebinding (making a site's name point at `127.0.0.1`) leads to the same result.

## Proposed Solution

At the start of `auth_middleware` in `src/serve.rs` (applied only to the mutating routes), add an Origin check that runs before the token check:

- When the request has an `Origin` header and its value does not exactly equal the `--allow-origin` value as a string, return HTTP 403 with `error.code="origin_not_allowed"` (from `err_resp`, `retryable:false`).
- When `--allow-origin` is not set, any request that carries `Origin` is rejected.
- A request without `Origin` (curl, agents, other CLI clients) passes as before and goes on to the token check.
- The check runs whether or not a token is configured.

Browsers always send `Origin` on cross-origin requests and on every POST/PUT/DELETE, even same-origin ones, so this blocks both simple-request CSRF and DNS rebinding. CORS preflight (`OPTIONS`) is still answered by the outer `CorsLayer`, so the behavior for an allowed origin does not change.

### Rejected alternatives

- Requiring `Content-Type: application/json`: blocks simple requests, but after DNS rebinding the page is same-origin and can send `application/json`, so that attack still works. Rejected.
- `Host` header validation: blocks DNS rebinding, but on a non-loopback bind (Docker access through `host.docker.internal`) it would need a list of allowed Host values, which means a new setting. Rejected; the Origin check covers both attacks without one.

## Acceptance Criteria

- A POST to `/exec` with `Origin: https://evil.example` (even with `text/plain`) returns 403 and `origin_not_allowed`, and no job directory is created.
- `POST /kill/{id}` and `PUT /abandon/{id}` with a foreign `Origin` also return 403.
- Even with a token configured, a foreign `Origin` returns 403 when the correct `Authorization` is also sent.
- With `--allow-origin https://example.com`, `POST /exec` with `Origin: https://example.com` succeeds as before (preserves the existing canonical scenario).
- A `POST /exec` without `Origin` succeeds as before (existing tests pass).
- The README security model section documents this rejection.

## Explicit Completion Conditions

- `auth_middleware` in `src/serve.rs` has the Origin check, and `AppState.allow_origin` is the value it compares against.
- New tests in `tests/serve_integration.rs`, each with `serve_origin` in its name, pass under `cargo test --test serve_integration serve_origin`.
- The tracked prek `cargo-test` hook runs `cargo test --all` whenever `.rs` files change, so the existing serve tests are confirmed to still pass there.

## Preserved Contracts

- The CORS behavior (`CorsLayer`, rejection of `*`, preflight responses).
- The token check (401 `unauthorized`) for requests without `Origin`.
- The read-only routes (`/health`, `/status`, `/tail`, `/wait`) are unchanged; they get no Origin check.
- The request and response shapes of `/exec`.

## Failure Behavior

- A disallowed Origin returns 403 before the handler runs. No job is created, and no signal or deadline change happens.
- An `Origin` value that is not valid UTF-8 counts as a mismatch and returns 403.

## Out of Scope

- Origin or Host protection for the read-only routes (they are documented as unauthenticated; follow-up work).
- Changing the token comparison to constant time.
- Path-like job ID validation (separate proposal `fix-job-id-path-traversal`).
