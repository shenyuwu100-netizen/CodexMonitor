# Codex app-server 能力矩阵（CLI 0.140.0，2026-08-12）

本文档是 Codex 实时监控的 canonical 协议清单。实现入口是
`src-tauri/src/monitor/app_server.rs`；任何请求白名单、通知投影或协议字段变化都必须
同步更新本文档和对应测试。

## 协议来源

当前基线来自本机 `codex-cli 0.140.0` 的官方生成器实测，不是根据旧项目代码或
记忆推测：

```powershell
codex --version
codex app-server generate-ts --experimental --out $env:TEMP\codex-app-server-ts
codex app-server generate-json-schema --experimental --out $env:TEMP\codex-app-server-schema
```

核对日期为 2026-08-12。该版本生成结果包含：

- 120 个 client request method；
- 1 个 client notification method；
- 67 个 server notification method；
- 10 个 server request method。

本仓库不依赖一个相邻的 `../Codex` 源码副本。更新基线时应重新运行两条生成命令，
以生成结果为准。

## 传输协议

- 子进程：本机 `codex app-server`。
- 传输：stdin/stdout，每行一个 JSON 对象。
- 请求形状：`{ "id": number, "method": string, "params"?: object }`；不添加
  `jsonrpc` 字段。
- 握手：先发 `initialize`，capability 为 `experimentalApi: true`；成功后发
  `initialized` notification。
- 请求超时：初始化 15 秒，普通读取 30 秒；启动前 Codex 检查 5 秒。
- stdout 非法 JSON、EOF、读写失败、请求超时或主动退出会转换成内部断线状态并清理
  子进程；后台随后按 30 秒退避建立全新连接。

## Client requests（监控器发往 app-server）

| Method | 状态 | 参数/用途 |
| --- | --- | --- |
| `initialize` | 生命周期支持 | 仅启动握手；不是业务读取接口 |
| `account/read` | 允许、定期使用 | 始终发送 `{ "refreshToken": false }`，只判断读取是否成功 |
| `account/rateLimits/read` | 允许、定期使用 | 获取真实配额窗口并投影为数值字段 |
| `thread/list` | 允许、当前不自动调用 | 预留的只读线程发现能力 |
| `thread/read` | 允许、当前不自动调用 | 必须提供非空 `threadId` |
| `model/list` | 允许、当前不自动调用 | 预留的只读模型元数据能力 |

传输层白名单只包含后五个业务 method。`initialize` 只能由启动流程调用，前端无法
指定 method，也没有通用 RPC IPC。

生成协议中的其余 114 个 client request 全部拒绝。该规则包括所有写入、执行、
登录和交互方法，例如：

- `thread/start`、`thread/resume`、`thread/fork`、`thread/archive`、
  `thread/delete`、`thread/name/set`、`thread/settings/update`；
- `turn/start`、`turn/steer`、`turn/interrupt`、`review/start`；
- `command/exec`、`process/spawn`、`fs/writeFile`、`fs/remove`；
- `config/value/write`、`config/batchWrite`、`plugin/install`；
- `account/login/start`、`account/logout`、`account/sendAddCreditsNudgeEmail`；
- realtime、remote-control、approval、tool-call、feedback 和 sandbox setup 方法。

拒绝是 fail-closed：不在 `READ_ONLY_METHODS` 常量中的业务 method 无法写入
app-server stdin。

## Client notifications

| Method | 状态 | 用途 |
| --- | --- | --- |
| `initialized` | 生命周期支持 | `initialize` 成功后发送一次 |

没有其他 client notification。

## Server notifications（app-server 发往监控器）

67 个生成 notification 中只接受以下六类。解析器把它们转换成固定 Rust 类型，
无法携带任意 JSON：

| Method | 状态 | 保留字段 |
| --- | --- | --- |
| `account/rateLimits/updated` | 支持 | plan type；窗口的 limit id/name、source、used percent、duration、reset time |
| `thread/tokenUsage/updated` | 支持 | thread id；total/last token 数字；model context window |
| `thread/status/changed` | 支持 | thread id、status |
| `turn/started` | 支持 | thread id、turn id、status |
| `turn/completed` | 支持 | thread id、turn id、status |
| `thread/name/updated` | 支持 | thread id、thread name |

连接建立/断开也会形成内部 typed transport event，但它们不是 app-server 的
server notification。

其余 61 个 server notification 全部忽略。默认忽略规则覆盖：

- 所有消息、推理、计划、音频、transcript、命令输出和 patch delta；
- `item/started`、`item/completed` 的原始 item；
- tool/MCP 进度、hook、warning/error、config、plugin/app、filesystem、process；
- realtime、remote-control、thread 生命周期和其他未来新增通知。

典型的敏感内容方法如 `item/agentMessage/delta`、
`item/reasoning/textDelta`、`item/reasoning/summaryTextDelta`、
`item/commandExecution/outputDelta`、`item/fileChange/patchUpdated` 和
`rawResponseItem/completed` 均不会进入监控快照或前端事件。新增 method 在显式加入
六类投影前仍然被忽略。

## Server requests（app-server 发往监控器并带 id）

全部 10 个生成的 server request 都不支持、不响应并直接忽略：

- `item/commandExecution/requestApproval`
- `item/fileChange/requestApproval`
- `item/tool/requestUserInput`
- `item/permissions/requestApproval`
- `item/tool/call`
- `mcpServer/elicitation/request`
- `account/chatgptAuthTokens/refresh`
- `attestation/generate`
- `applyPatchApproval`
- `execCommandApproval`

路由器先检查带 `id` 的消息：只有与本进程已发请求匹配且含 `result`/`error` 的 reply
会被接收；app-server 主动发起的 request 不会被当成 notification 投影。

## 响应与前端边界

- `account/read` 的原始 result 不记录、不打印、不发往前端；仅把 account 是否为空
  投影成登录状态，并设置成功/失败诊断。
- `account/rateLimits/read` 的 result 只保留配额窗口的数值/标签字段。
- `thread/list`、`thread/read` 和 `model/list` 当前没有前端 IPC，也不参与周期刷新。
- Tauri 只广播 `monitor://snapshot`；不存在 app-server raw-event 广播。
- 前端只能调用：`monitor_get_snapshot`、`monitor_refresh`、
  `monitor_set_always_on_top`、`monitor_hide_to_tray`、`monitor_minimize`、
  `monitor_quit`。

## 配额语义

- primary、secondary 和 named 窗口按返回值动态归一化。
- `remainingPercent = clamp(100 - usedPercent, 0, 100)`。
- duration 与 reset 缺失时保持 unknown，不补 0。
- `resetsAt` 接受秒或毫秒时间戳，并归一化为毫秒。
- 实测 Team 账号只返回 `primary` 10080 分钟窗口且 `secondary = null`；因此界面只
  显示 weekly，不伪造 300 分钟/5h 窗口。

## 本地 session 补充源

app-server 通知之外，`src-tauri/src/monitor/session.rs` 只读
`sessions`/`archived_sessions` JSONL。它不保留消息正文，只提取 session/turn context
结构字段与 `token_count.info` 数字。首个 `session_meta.payload.id` 是 canonical ID，
仅在其缺失时才回退 thread/session ID；后续 fork metadata 不得覆盖。Context 使用量
按 CodexMonitor 既有语义优先取 `last_token_usage`，只在它缺失时回退累计
`total_token_usage`，避免把整条任务生命周期累计量误当成当前上下文。该来源的
confidence 会显示为 recent/stale/unknown；archived session 始终是 stale/unknown，
不能冒充活跃会话或 app-server live 数据。

## 更新检查表

1. 记录新的 `codex --version` 和核对日期。
2. 用 `--experimental` 重新生成 TypeScript 与 JSON Schema。
3. 对比生成的 `ClientRequest.ts`、`ClientNotification.ts`、
   `ServerNotification.ts`、`ServerRequest.ts`。
4. 确认 `READ_ONLY_METHODS` 仍只有五项，`account/read` 仍为
   `refreshToken: false`。
5. 只有在产品确需新结构字段时才新增 typed 投影；不要转发原始 params/result。
6. 更新本能力矩阵的版本、数量、support/ignored 条目。
7. 运行：

```powershell
npm run typecheck
npm run test
Push-Location src-tauri
cargo test --lib
cargo check
Pop-Location
```
