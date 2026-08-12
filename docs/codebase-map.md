# Codebase Map

本仓库只包含 Windows Codex 实时监控器。若要修改某项能力，从下列最窄入口开始；
不要重新引入旧 CodexMonitor 的 agent 编排、daemon、remote、terminal、dictation 或
移动端层。

## 启动与外壳

| 任务 | 文件 |
| --- | --- |
| React 启动 | `src/main.tsx` |
| Tauri 启动、状态注册、IPC 白名单、关闭到托盘 | `src-tauri/src/lib.rs` |
| Rust 二进制入口 | `src-tauri/src/main.rs` |
| Windows 托盘菜单、双击恢复 | `src-tauri/src/monitor/tray.rs` |
| 主窗口尺寸、安全策略、NSIS bundle | `src-tauri/tauri.conf.json`、`src-tauri/tauri.windows.conf.json` |
| Tauri 权限 | `src-tauri/capabilities/default.json` |

## 前端监控界面

| 任务 | 文件 |
| --- | --- |
| 组合根、初始化订阅 | `src/monitor/MonitorApp.tsx` |
| 配额、上下文、项目、Tibo 重置情报、诊断 UI 与窗口控件 | `src/monitor/MonitorDashboard.tsx` |
| 视觉 tokens、悬浮窗布局和响应式样式 | `src/monitor/monitor.css` |
| 前端快照 contract | `src/monitor/types.ts` |
| 不可信 IPC/event payload 归一化 | `src/monitor/normalize.ts` |
| Tauri invoke 与唯一事件订阅 | `src/monitor/service.ts` |
| 获取/刷新/订阅控制器 | `src/monitor/useMonitor.ts` |
| context 百分比与危险等级 | `src/monitor/context.ts` |
| reset 倒计时、时间戳兼容 | `src/monitor/time.ts` |
| feature 导出 | `src/monitor/index.ts` |

前端只认 `MonitorSnapshot`，不得加入任意 app-server JSON 或通用 method invoke。
新增 IPC 必须先证明属于监控范围，并同步 Rust command、service、类型和测试。

## Rust 数据层

| 任务 | 文件 |
| --- | --- |
| app-server 进程、stdio、五项只读白名单、typed 通知投影 | `src-tauri/src/monitor/app_server.rs` |
| 连接/刷新、last-good、快照合并和 `monitor://snapshot` | `src-tauri/src/monitor/manager.rs` |
| 动态配额窗口归一化 | `src-tauri/src/monitor/quota.rs` |
| sessions/archived_sessions 有界只读扫描、追加字节增量解析与 Git 查询 | `src-tauri/src/monitor/session.rs` |
| Tibo 社区 feed 发现、X oEmbed 复核、typed 投影 | `src-tauri/src/monitor/tibo.rs` |
| 序列化后的快照/诊断类型 | `src-tauri/src/monitor/types.rs` |
| 六个 Tauri commands | `src-tauri/src/monitor/commands.rs` |
| monitor 模块注册 | `src-tauri/src/monitor/mod.rs` |
| Windows 可执行文件解析和子进程树终止 | `src-tauri/src/shared/process_core.rs` |

共享业务逻辑应进入 `src-tauri/src/monitor/*`。`lib.rs` 保持 Tauri adapter；不要在
命令函数中复制配额、session 或连接逻辑。

## 数据流

```text
本机 codex app-server（stdio）
  -> app_server.rs（请求白名单 / typed 六类事件）
  -> manager.rs（快照与数据状态）
  -> monitor://snapshot
  -> service.ts（运行时归一化）
  -> useMonitor.ts
  -> MonitorDashboard.tsx

CODEX_HOME/sessions + archived_sessions
  -> session.rs（只取结构/数字字段）
  -> manager.rs

codex-reset.com 公开社区 feed（发现候选）
  -> publish.x.com/oembed（免认证作者复核）
  -> tibo.rs（上限/清理/typed 投影）
  -> manager.rs
```

## 刷新与状态

- 本地 session 轮询：manager 每 15 秒触发；provider 自身最短间隔 10 秒。
- app-server 断线重连：约每 30 秒。
- 配额读取：约每 5 分钟，并可由手动刷新触发。
- Tibo 情报：启动时、每 2 小时及手动刷新时检查；30 秒内重复请求会被抑制。
- Git 项目信息缓存：5 分钟；两个只读命令共享 3 秒 deadline。
- 数据状态：`fresh`、`last-good`、`stale`、`error`、`unavailable`。
- 置信度：`live`、`recent`、`stale`、`unknown`。

任何时间窗口缺失都必须保持未知。不要把 unknown 转为 0，也不要按产品印象添加
5h/weekly 固定卡片。

## 测试入口

| 覆盖点 | 文件 |
| --- | --- |
| context 计算 | `src/monitor/context.test.ts` |
| 配额/快照归一化 | `src/monitor/normalize.test.ts` |
| 倒计时与 reset | `src/monitor/time.test.ts` |
| Tauri service 边界 | `src/monitor/service.test.ts` |
| Dashboard 行为/渲染 | `src/monitor/MonitorDashboard.test.tsx` |
| RPC 白名单、敏感事件过滤 | `src-tauri/src/monitor/app_server.rs` 内测试 |
| 动态 quota 映射 | `src-tauri/src/monitor/quota.rs` 内测试 |
| session 路径/字段/上限 | `src-tauri/src/monitor/session.rs` 内测试 |
| manager 状态映射 | `src-tauri/src/monitor/manager.rs` 内测试 |

## 常用命令

```powershell
npm run doctor:strict
npm run typecheck
npm run lint
npm run test
npm run tauri:dev:win
npm run tauri:build:win
```

Rust 变更还要运行：

```powershell
Push-Location src-tauri
cargo test --lib
cargo check
Pop-Location
```

协议变化必须同时更新
`docs/app-server-events.md` 和
`.codex/skills/app-server-events-sync/references/quick-commands.md`。
