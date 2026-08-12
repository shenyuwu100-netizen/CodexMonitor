# Codex Realtime Monitor Agent Guide

All docs must be canonical: describe only the live Windows monitor, with no historical
commentary or removed CodexMonitor subsystems.

## Scope

This repository is a lightweight, Windows-only floating monitor for the locally installed
Codex CLI. It was reduced from CodexMonitor commit
`dd61b9abd37de5ded86e82b9fe8a83fd49d46fa5`.

- Frontend: React + Vite (`src/monitor/`)
- Desktop backend: Tauri + Rust (`src-tauri/src/`)
- Protocol: local `codex app-server` over stdio
- Local fallback: bounded, read-only session JSONL scan

Task-oriented navigation is in `docs/codebase-map.md`; protocol capability truth is in
`docs/app-server-events.md`; setup/build/install instructions are in `README.md`.

## Non-Negotiable Safety Rules

1. Never call a model or add `thread/start`, `turn/start`, `turn/steer`, resume, fork,
   interrupt, tool, approval, command, filesystem-write, login, logout, or config-write flows.
2. The business RPC whitelist must remain exactly:
   - `account/read` with `refreshToken: false`
   - `account/rateLimits/read`
   - `thread/list`
   - `thread/read`
   - `model/list`
3. Do not read `auth.json`, API keys, OAuth tokens, browser cookies, credential stores, or
   environment secrets.
4. Do not forward raw app-server JSON to the frontend. Add explicit Rust types and retain only
   fields required by the monitor.
5. Ignore server requests and notifications other than the six documented safe projections.
6. Local session parsing may retain only IDs, cwd, thread name, model, timestamps and numeric
   token/context fields. Never retain prompt, response, reasoning, tool, diff or instruction text.
7. Unknown data is not zero. Missing quota windows remain absent; never synthesize a 5h or
   weekly window.

Any protocol behavior change requires updating `docs/app-server-events.md` and its tests in the
same change.

## Architecture Rules

- Keep `src-tauri/src/lib.rs` as a thin Tauri setup/IPC adapter.
- Put connection, refresh and snapshot orchestration in `src-tauri/src/monitor/manager.rs`.
- Put all app-server wire behavior and filtering in `src-tauri/src/monitor/app_server.rs`.
- Put quota normalization in `src-tauri/src/monitor/quota.rs`.
- Put bounded local session and read-only Git logic in `src-tauri/src/monitor/session.rs`.
- Keep all Tauri calls in `src/monitor/service.ts`; components receive typed snapshots.
- Normalize every IPC/event payload at `src/monitor/normalize.ts` before rendering.
- Use existing CSS variables and Lucide icons. Preserve the compact floating-window layout.

Do not reintroduce daemon, remote workspace, agent orchestration, terminal, dictation, Whisper,
mobile, updater, telemetry or platform-specific code for macOS/Linux.

## Supported Event Projection

Only these app-server notifications may cross into monitor state:

- `account/rateLimits/updated`
- `thread/tokenUsage/updated`
- `thread/status/changed`
- `turn/started`
- `turn/completed`
- `thread/name/updated`

Connection/disconnection are internal transport events. Content delta, raw item, server request
and approval payloads remain ignored.

## Frontend Contract

The only frontend event is `monitor://snapshot`. The only Tauri commands are:

- `monitor_get_snapshot`
- `monitor_refresh`
- `monitor_set_always_on_top`
- `monitor_hide_to_tray`
- `monitor_minimize`
- `monitor_quit`

Do not add a generic invoke or method parameter that could bypass the Rust allowlist.

## Key Files

- Frontend entry: `src/main.tsx`
- UI composition: `src/monitor/MonitorApp.tsx`
- Dashboard: `src/monitor/MonitorDashboard.tsx`
- Frontend transport: `src/monitor/service.ts`
- Frontend contracts: `src/monitor/types.ts`, `src/monitor/normalize.ts`
- Tauri entry/registry: `src-tauri/src/lib.rs`
- Read-only app-server: `src-tauri/src/monitor/app_server.rs`
- Snapshot manager: `src-tauri/src/monitor/manager.rs`
- Session reader: `src-tauri/src/monitor/session.rs`
- Windows tray: `src-tauri/src/monitor/tray.rs`
- Protocol matrix: `docs/app-server-events.md`

## Validation Matrix

Always run:

```powershell
npm run typecheck
npm run lint
npm run test
```

For Rust/backend/config changes, also run:

```powershell
Push-Location src-tauri
cargo test --lib
cargo check
Pop-Location
```

For release or Tauri shell changes, run:

```powershell
npm run doctor:strict
npm run tauri:build:win
```

The NSIS installer is emitted under `src-tauri/target/release/bundle/nsis/`.

## Safety and Git Behavior

- Preserve unrelated user changes in a dirty worktree.
- Prefer `git status --short`, `git diff --stat` and targeted diffs.
- Do not reset, clean, force-push, commit or push unless explicitly requested.
- Keep subprocesses hidden on Windows and terminate the app-server process tree on shutdown.
- Fix the source boundary rather than masking unsafe or unknown data in the UI.
