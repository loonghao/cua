---
title: Sandbox-aware background routes and browser session reuse
authors:
  - loonghao
created: 2026-12-23
last_updated: 2026-12-23
status: review
discussion: GitHub issue creation is currently unavailable because issues are disabled in loonghao/cua
rfc_pr: https://github.com/loonghao/cua/pull/24
implementation: https://github.com/loonghao/cua/pull/24
supersedes:
superseded_by:
---

# RFC: Sandbox-aware background routes and browser session reuse

## Summary

Add a capability-aware route layer that can detect sandbox availability, reuse safe browser transport and tab bindings, and remember bounded route preferences without caching credentials, page refs, or natural-language plans. The layer makes isolated work eligible for a sandbox when one is already available or can be created under an explicit policy. User-owned browser and DCC actions continue to use exact Cua Driver bindings and preserve no-focus, no-z-order, and no-input-leak guarantees.

This RFC is submitted as a review PR because the repository has GitHub Issues disabled. The issue that normally records the RFC discussion cannot be created through the available GitHub API.

## Motivation

Long workflows spend time repeating capability discovery and browser setup. PyPI publishing exposed three costs.

- Repeated environment and route checks run after the same runtime, origin, browser, and sandbox state were already proven.
- A browser tab can be reused safely only inside its current session, so the caller repeats discovery after a reconnect.
- An isolated sandbox and a user-owned browser are treated as separate paths even when the task is suitable for isolation.

The optimization must preserve Cua's exact-target and truthful-refusal contracts. A warm route may reduce setup work, but it cannot authorize a mutation or revive an old page reference.

## Goals

- Detect local sandbox capability with a bounded read-only probe.
- Cache capability and route facts with explicit TTLs and invalidation.
- Reuse an approved browser transport and exact tab binding inside the owning session.
- Prefer background-safe browser routes without stealing focus or moving the user's pointer.
- Persist stable user preferences and successful route choices without persisting secrets or stale refs.
- Expose timing and cache hit/miss receipts for benchmark comparison.
- Keep sandbox work isolated from user-owned browser profiles and DCC windows.
- Add focused tests and a repeatable cold-versus-warm benchmark.

## Non-goals

- Automatically launching a sandbox for every browser action.
- Reusing a user's authenticated browser profile inside a sandbox.
- Serializing browser_target_id, tab_id, DOM refs, accessibility tokens, process handles, or native window handles across sessions.
- Caching a natural-language action plan or replaying an old selector.
- Replacing exact native binding, mutation revalidation, or platform refusal rules.
- Treating a sandbox as proof that a background route is safe for a host desktop action.

## Terminology

Capability probe is a read-only check that reports whether a route or runtime capability is available.

Route receipt is a bounded record of the route decision, proof class, runtime identity, timing, and expiry. It is not an authorization grant.

Warm route is a route whose capability and transport facts are still valid and can be revalidated without repeating setup.

User-owned browser is a browser profile or native window that was not launched by the driver.

Isolated sandbox is a Cua Sandbox environment that cannot directly control the host machine.

## Current state

The browser contract is session-scoped. Browser target IDs, tab IDs, and page refs are opaque capabilities minted by one Cua Driver session. The browser semantic-state design already requires current capabilities for mutations and forbids caching natural-language plans or replaying old selectors.

get_browser_state is read-only and may reuse an approved cached browser socket. browser_prepare owns setup that can mutate state or require user consent. Mutation tools revalidate the process, native window, endpoint, tab, and frame identity before acting.

The Sandbox SDK supports local containers and VMs, readiness probes, persistent sandboxes, and ephemeral sandboxes. Sandboxes are isolated and do not directly control the host machine. Cua Driver remains the route for the local host.

## Proposal

### Capability and route records

Add an internal route record with these fields.

route_kind
provider
platform
runtime_version
browser_product
profile_kind
origin
sandbox_kind
sandbox_runtime
proof_class
background_safe
checked_at
expires_at
invalidated_by
last_latency_ms

The record contains capability facts only. It never contains credentials, cookies, page refs, opaque tab IDs, process handles, or user data.

The cache key includes the runtime version, platform, browser product, profile kind, origin scope, and sandbox runtime. A cached record can reduce discovery work but cannot bypass a current task grant.

### Sandbox probe

Add a read-only probe that checks whether the configured Sandbox SDK/runtime is installed, whether a local sandbox backend can be reached, and whether the daemon and driver capability manifest can be read. It returns available, unavailable, or unknown with a structured reason and completes within a short bounded timeout.

The probe does not create a sandbox, start a daemon, touch a user profile, or change desktop focus. Creation remains an explicit route selected by the caller or product policy.

A sandbox route is eligible for isolated shell, build, preview, or web-service tasks. It is not eligible for existing-profile browser mutation or DCC host control unless an explicit product contract adds that boundary later.

### Background route cache

Cache successful route capability results and transport reuse separately.

- Capability cache stores whether a route was proven.
- Transport cache stores an approved connection owner and its lifecycle.
- Browser session cache stores only session-owned target metadata needed to rediscover a tab.

Every mutation still checks the current task grant and revalidates the native process, HWND, process fingerprint, endpoint owner, browser target, tab URL, and origin. Any mismatch invalidates the receipt and forces a fresh discovery path.

The default TTL is short. Use separate TTLs for local runtime probes, browser endpoint ownership, and sandbox readiness. A daemon restart, process exit, profile change, origin change, runtime upgrade, permission change, or structured refusal invalidates the relevant record immediately.

### Browser tab reuse

Within one live session, the caller may reuse an approved browser transport and tab identity when the current browser state proves the same target.

The reuse path verifies native PID and HWND, process fingerprint, browser product and profile, browser target identity, tab ID and current URL, endpoint ownership, session identity, and current task grant.

Navigation invalidates page refs and DOM snapshots. Reconnects invalidate tab capabilities unless the driver can rebind and reprove the exact browser target. Reusing a tab never reuses a DOM ref or selector.

### Memory and preferences

Persist only stable preferences and capability observations in the existing memory layer or a driver-owned preference store.

Safe examples include preferred browser product, preferred isolated sandbox runtime, successful background route for an origin, last route failure code, bounded timing aggregates, and whether the user prefers isolated work for a task class.

Do not persist passwords, MFA data, cookies, session IDs, tab IDs, page refs, opaque element tokens, or raw page content. Preference entries carry schema version, scope, expiry, source, and invalidation reason.

### Action selection

The route ladder is:

1. Reuse a valid exact background browser route.
2. Use a newly proven background browser route.
3. Use a sandbox route for an isolated task when policy allows.
4. Return a typed refusal when background execution is unsupported.
5. Request foreground execution only when the product contract and user grant allow it.

A sandbox route is never a silent fallback for a user-owned browser action.

## Alternatives considered

### Always create a fresh sandbox

This provides strong isolation but increases latency and resource use for every task. It also creates an unnecessary boundary for browser and DCC work that must remain attached to a user's session.

### Cache browser tab IDs and DOM refs globally

This is unsafe because tab IDs and refs are session-scoped and navigation changes the document identity. The current browser contract already rejects this behavior.

### Cache only in the calling agent

This avoids driver state but repeats transport discovery across clients and loses platform-level capability timing. The driver should own only capability and lifecycle facts. Agent memory should own stable user preferences.

### Use a generic foreground fallback

This can steal focus and leak input into the user's active application. Structured refusal and explicit foreground escalation preserve the existing safety model.

## Compatibility and migration

The proposal is additive. Existing browser tools keep their current session and revalidation requirements. Existing sandbox APIs remain unchanged.

The first implementation can keep the cache internal and expose only structured receipts in diagnostic output. A later release can add public cache controls after cross-platform validation.

A cache miss is always safe and follows the existing cold path. A cache corruption, expired record, or runtime upgrade invalidates the cache and falls back to discovery.

## Security, privacy, and telemetry

- Cache records contain no credentials, cookies, page text, raw DOM, or screenshots.
- Origin scope is stored as an origin or a one-way digest for opaque origins.
- Telemetry contains route kind, proof class, latency bucket, cache hit or miss, refusal code, platform, and runtime version.
- Telemetry does not contain URLs beyond approved origin scope, query strings, fragments, tab titles, page refs, or user data.
- The sandbox cannot inherit a user profile unless a separate explicit contract grants that behavior.
- Background route success requires focus, z-order, cursor, and input-leak evidence where the platform contract advertises those guarantees.

## Implementation and measurement

The Python SDK exposes `cua.background.BackgroundSession`. A caller supplies a
connected client, explicitly approved local sandbox references and a synchronous
policy callback. The session lists only local machines, checks the ready phase
and obtains the spacesd capability manifest within a 750 ms default budget.
It caches ready routes for five seconds and unavailable results for one second.
An unknown result, cancellation or failed revalidation invalidates the cache.
The session checks the current machine, runtime, reported provider generation,
service manifest and authorization before each command. An existing browser
or editor is outside this API. No missing sandbox causes a foreground fallback.

An optional private preference directory records only the successful or chosen
machine kind, source, schema and seven-day expiry. File names scope the choice
to the workspace, platform, SDK version and task class. Users can clear the
preference. A new session always requires fresh approval and discovery.

The driver keeps up to 128 session-local hints for five seconds. A bind still
rechecks the grant, process birth, exact window, approved connection, generation
and live tab inventory. Only an identical binding can reuse the target and tab
identifiers. The index borrows the socket weakly, clears snapshots on reuse
and consumes the hint before discovery. A refused bind cannot re-arm it.
The response reports `route_cache.state`, `revalidated` and `elapsed_us`.

Run `pytest -q -s tests/test_background.py` from the Python SDK with the
native wheel staged. Run `cargo test -p cua-driver-core --lib route_cache
-- --nocapture --test-threads=1` from the Rust driver workspace.
The first benchmark measures mock readiness discovery. The second includes
fresh CDP correlation against a loopback fixture. Neither measures an
authenticated browser operation or guarantees lower end-to-end latency.

## Implementation plan

1. Add the RFC and a route receipt schema with no behavior change.
2. Add a read-only sandbox capability probe and focused unit tests.
3. Add a bounded capability cache with TTL and invalidation tests.
4. Add browser transport and tab reuse receipts inside one session.
5. Add preference persistence with secret and opaque-capability exclusion tests.
6. Add a cold-versus-warm benchmark for browser discovery, route preparation, and first action.
7. Run focused platform tests, then the ordinary cross-platform browser and sandbox lanes.
8. Update the SDK/runtime after the upstream release is available and run generated contract checks.

Each step must preserve a cold-path fallback and must report structured refusal when proof is missing.

## Test and acceptance plan

- Capability probe completes within its configured bound on sandbox-installed, sandbox-missing, and daemon-unavailable hosts.
- Warm capability lookup is faster than the cold probe and reports its cache source.
- Expired, version-mismatched, process-mismatched, origin-mismatched, and daemon-restarted records are rejected.
- Browser tab reuse succeeds only with a current exact binding and current URL.
- Navigation invalidates page refs and does not reuse old selectors.
- Background browser actions do not raise the browser, move the pointer, steal focus, or leak input on qualified platforms.
- Unsupported background routes return the existing typed refusal contract.
- Sandbox-backed tasks do not affect the host browser or DCC window.
- Memory persistence excludes credentials, cookies, tab IDs, page refs, and raw content.
- The benchmark records cold and warm p50 and p95 timings with the tested runtime and commit SHA.

## Unresolved questions

- Should the capability cache live in cua-driver-core or in the daemon session layer?
- What default TTLs are appropriate for local runtime probes on each platform?
- Should sandbox readiness be cached per image digest or only per runtime class?
- Which route receipts should be exposed to MCP callers, and which remain diagnostics-only?
- Can the dcc-cua update path be repaired so the runtime upgrade is safe to automate?

## Decision record

Pending review. GitHub issue creation was unavailable because the repository has Issues disabled. This PR records the proposal and its implementation boundaries until maintainers choose the canonical discussion location.

