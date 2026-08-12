# Codex 实时监控

一个轻量、Windows-only 的 Codex 桌面悬浮监控器。项目基于
[CodexMonitor](https://github.com/Dimillian/CodexMonitor) `dd61b9abd37de5ded86e82b9fe8a83fd49d46fa5`
精简改造，保留其 Tauri + React 基础，不是从零重建。

当前版本：`1.0.0`。

## 能看到什么

- Codex 配额的动态窗口、剩余比例和真实重置倒计时。
- 当前线程的上下文占用、模型与活动状态。
- 当前工作目录、Git 仓库与分支。
- Tibo（`@thsottiaux`）公开动态中的额度重置确认或预告。
- app-server 连接状态、最后成功 RPC、最后安全事件与数据新鲜度。
- 无边框悬浮窗、始终置顶、最小化、托盘隐藏/恢复和退出。

配额窗口完全由 Codex 返回的数据决定。若账号只返回 weekly 窗口，界面只显示
weekly；不会补造不存在的 5h 窗口。缺失值显示为未知，不按 0 处理。临时断线时，
运行期内已有数据会明确标记为 last-good/stale，而不会伪装成实时值。

## 安全边界

应用不调用模型，不启动、续写或修改任务，也不管理 Codex 登录或直连
OpenAI/ChatGPT HTTP API。

后端只启动本机 `codex app-server` 并通过 stdio 使用以下只读白名单：

- `account/read`，固定参数 `{ "refreshToken": false }`
- `account/rateLimits/read`
- `thread/list`
- `thread/read`
- `model/list`

除初始化握手外，其他 app-server 请求在传输层被拒绝。前端没有任意 RPC 入口，
只能调用六个 `monitor_*` 窗口/快照命令。应用不会读取 `auth.json`、浏览器
Cookie、API Key 或 OAuth token，也不会把 app-server 原始 JSON、提示词、回复、
推理、工具输入输出、diff 或审批请求发给前端。

本地会以只读方式扫描 `CODEX_HOME/sessions` 与
`CODEX_HOME/archived_sessions`（未设置时为 `%USERPROFILE%/.codex`），只提取：

- 首个 `session_meta` 的线程 ID，以及结构化的 cwd、线程名、模型字段；
- 最新 `turn_context` 的 cwd 和模型；
- `event_msg.token_count.info` 的数字 token/context 字段；
- 时间戳或文件修改时间。

扫描有候选数、打开文件数、单行大小和刷新频率上限；选中持续增长的 JSONL 后按
已读字节偏移增量解析，并有界缓存尚未写完的末行，不会每次从头重读整段历史。Git 只执行
`rev-parse --show-toplevel` 与 `branch --show-current`，并带超时。
当前上下文占用优先取该会话的 `last_token_usage`；累计的
`total_token_usage` 仅在 last 缺失时回退使用。`archived_sessions` 只能作为过期后备，
不会被显示为当前活跃会话。

完整协议能力矩阵见 [docs/app-server-events.md](docs/app-server-events.md)。

## Tibo 重置情报

该卡片不调用模型，也不消耗 Codex token。应用启动、手动刷新以及每 2 小时会做一次
普通的只读 HTTPS 检查：先从 `codex-reset.com/api/feed` 的社区公开 feed 发现候选，
再通过 X 官方免认证 `publish.x.com/oembed` 逐条核对作者确为 `@thsottiaux`。
它不登录 X，不读取或保存浏览器 Cookie，不发送 Authorization、Bearer token、API Key，
也不会执行第三方返回的 HTML/脚本。前端只收到最多两条经过长度、URL、作者和控制字符
校验的 typed 结果；原始响应不落盘、不写日志。

“已确认重置”和“疑似即将重置”严格分开；社区源可能延迟、误判或漏报，卡片仅作情报
提示，真实剩余额度仍以本机 `account/rateLimits/read` 为准。检查失败时保留运行期内上次
成功结果并标明 last-good/stale，不会高频重试，也不会影响 Codex 本地监控。

## 环境要求

- Windows 10/11 x64
- Node.js 与 npm
- Rust stable MSVC toolchain
- Visual Studio 2022 Build Tools，含 Desktop development with C++ 与 Windows SDK
- 已安装并正常登录的 Codex CLI；`codex` 必须在 `PATH`

诊断脚本只检查 Node 与 Codex CLI。项目没有 CMake、LLVM、Whisper、音频、远程
daemon、移动端或 updater 依赖。

## 开发

```powershell
npm ci
npm run doctor:strict
npm run tauri:dev:win
```

单独启动 `npm run dev` 只会得到浏览器前端；实时数据和窗口行为依赖 Tauri 后端。

## 验证

```powershell
npm run typecheck
npm run lint
npm run test
Push-Location src-tauri
cargo test --lib
cargo check
Pop-Location
```

协议更新时还应按 [docs/app-server-events.md](docs/app-server-events.md) 的生成与核对
流程重新审计白名单和事件投影。

## 构建与安装

```powershell
npm ci
npm run tauri:build:win
```

构建产物位于：

- NSIS 安装包：`src-tauri/target/release/bundle/nsis/*-setup.exe`
- 当前版本的预期文件名：
  `src-tauri/target/release/bundle/nsis/Codex 实时监控_1.0.0_x64-setup.exe`
- 未打包可执行文件：`src-tauri/target/release/codex-monitor.exe`

运行 NSIS 安装包即可安装。关闭主窗口只会隐藏到托盘；请使用托盘菜单或界面退出
按钮彻底结束 app-server 子进程和监控器。

## 代码入口

- 前端入口：`src/main.tsx`
- 监控界面：`src/monitor/`
- Tauri 入口与 IPC 注册：`src-tauri/src/lib.rs`
- app-server 只读传输：`src-tauri/src/monitor/app_server.rs`
- 快照与刷新编排：`src-tauri/src/monitor/manager.rs`
- 本地 session 读取：`src-tauri/src/monitor/session.rs`
- Windows 托盘：`src-tauri/src/monitor/tray.rs`

更细的任务导航见 [docs/codebase-map.md](docs/codebase-map.md)。

## 协议基线与来源

协议已在 2026-08-12 使用 `codex-cli 0.140.0` 的官方生成命令
`generate-ts --experimental` 与 `generate-json-schema --experimental` 实测核对。
当前账号实测只返回 10080 分钟（weekly）配额窗口，因此动态窗口逻辑和
weekly-only 行为都有专门测试。

## 来源与许可

本项目延续 CodexMonitor 的 MIT 许可。配额语义参考了 CodexBar 的动态窗口与
unknown/last-good 处理，但未引入其 OAuth、Cookie 或 API 采集路径。完整第三方
声明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
