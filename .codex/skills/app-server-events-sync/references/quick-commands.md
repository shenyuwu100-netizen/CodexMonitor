# Quick Commands

从仓库根目录在 PowerShell 中运行。当前项目以已安装 Codex CLI 的官方生成结果为
协议源，不要求 `../Codex` 源码 checkout。

## 生成协议基线

```powershell
codex --version
$stamp = Get-Date -Format yyyyMMdd-HHmmss
$tsOut = Join-Path $env:TEMP "codex-app-server-ts-$stamp"
$schemaOut = Join-Path $env:TEMP "codex-app-server-schema-$stamp"
codex app-server generate-ts --experimental --out $tsOut
codex app-server generate-json-schema --experimental --out $schemaOut
```

## 列出 method 与数量

```powershell
foreach ($name in @(
  'ClientRequest.ts',
  'ClientNotification.ts',
  'ServerNotification.ts',
  'ServerRequest.ts'
)) {
  $text = Get-Content -LiteralPath (Join-Path $tsOut $name) -Raw
  $methods = [regex]::Matches($text, '"method":\s*"([^"]+)"') |
    ForEach-Object { $_.Groups[1].Value } |
    Sort-Object -Unique
  Write-Output "$name : $($methods.Count)"
  $methods
}
```

## 审计只读请求白名单

```powershell
rg -n -C 4 'READ_ONLY_METHODS|account_read|rate_limits_read|thread_list|thread_read|model_list|refreshToken' src-tauri/src/monitor/app_server.rs
rg -n 'thread/start|turn/start|turn/steer|account/login|auth\.json|api[_-]?key|cookie' src-tauri/src src
```

预期业务白名单必须恰好是：

```text
account/read
account/rateLimits/read
thread/list
thread/read
model/list
```

`account/read` 必须固定使用 `{ "refreshToken": false }`。

## 审计 notification 投影

```powershell
rg -n -C 3 'fn project_notification|account/rateLimits/updated|thread/tokenUsage/updated|thread/status/changed|turn/started|turn/completed|thread/name/updated' src-tauri/src/monitor/app_server.rs
rg -n 'rawResponseItem|agentMessage/delta|reasoning/textDelta|outputDelta|patchUpdated' src-tauri/src/monitor/app_server.rs docs/app-server-events.md
```

仅六类 notification 可形成 typed monitor event；所有其他 notification 和全部
server request 必须 fail-closed 忽略。

## 验证

```powershell
npm run typecheck
npm run test
Push-Location src-tauri
cargo test --lib
cargo check
Pop-Location
```

核对完成后更新 `docs/app-server-events.md` 的 CLI 版本、日期、method 数量和能力矩阵。
