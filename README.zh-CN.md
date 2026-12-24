# Pigeon

[English](README.md) | **简体中文**

**面向人类与 AI Agent 的超轻量原生 Rust 邮件客户端**  
*A lightweight, pure-Rust daemonized mail client built for both humans and AI agents.*

单二进制常驻邮件引擎 + 极薄 CLI + 可选 Mihomo 式外置 WebUI（`webui/` 源码已随仓库完整提交）：
- **Linux 发行二进制仅 ~5 MB**，实测双 Gmail `IDLE` 常驻内存 **macOS ~8.7 MB / 树莓派（`aarch64`）~16–19 MB RSS**，空闲 CPU **0.0%**，零 JS / Python / OpenSSL / `aws-lc-rs` 运行时依赖（纯 `rustls` + `ring` + 内嵌 SQLite WAL & FTS5）。
- 全工作区强制 `#![forbid(unsafe_code)]`，编译期隔离 CLI 与 Daemon。
- **跨平台（Linux / macOS / Windows）**：Linux/macOS 默认监听本机 Unix Socket (`0600`)，Windows 自动回退本机回环 HTTP（`http://127.0.0.1:7878`）；支持远程 HTTP JSON-RPC + SSE 双栈，并提供 Linux `systemd` 与 macOS `launchd` 后台服务模板。

---

## 为什么选择 Pigeon？

### 给 AI Agent 用
- **毫秒级极薄 CLI + 结构化输出**：所有命令支持 `--json`，配合语义化退出码（如 Daemon 未运行返回 `6`），支持按需拉取附件（`pigeon download`）与远程 HTTP `--attach` 自动上传；不绑定 MCP，任何脚本或 Agent 都能直接调用。
- **实时事件流**：`pigeon watch --json`（本机 Socket / 远程 SSE）基于 `IMAP IDLE` 实时推送新邮件与状态变更。
- **双阶段幂等 Outbox**：发信强制携带 `idempotency_key`，状态机流转 `Queued → Sending → Sent → ArchivedInSent`，即便保存「已发送」目录失败也绝不重复发信。
- **凭证彻底隔离**：密码、App Password 与 OAuth2 Token 只由 Daemon 进程持有（支持 `env` / `0600` 文件 / 无 shell 外部命令），Agent 永远接触不到敏感凭证。
- **远程可调用**：可选 `[server] mode = "both" | "http"` 暴露 `POST /rpc` + `SSE /events` + `GET /healthz` 以及流式附件端点（`/api/attachments`、`/api/attachments/upload`），强制常量时间 Bearer Token 鉴权。

### 给人类用
- **Mihomo 式外置 WebUI**（`webui/`，Vite + React 19 + Tailwind CSS v4）：源码已随仓库提交，独立构建为静态文件 `webui/dist/` 并由 Daemon 的 `--external-ui` 托管在 `/ui/`，零前端依赖污染后端内存。
- **统一收件箱与多账号**：默认「所有邮件」聚合视图、支持自定义每个邮箱显示名、8 色调色板与克制的淡色调邮件卡片、可折叠目录树，并提供独立的**邮箱配置**页面（2 步快速接入与服务商自动识别，热更新授权码 / 应用密码与服务器参数，无需重启 Daemon）。
- **跨目录毫秒级秒开**：本地 SQLite 正文缓存支持按同账号 `message_id` 跨目录复用（如 `INBOX` ↔ `[Gmail]/All Mail`），搭配 `IDLE` 宽限窗口与免重复 `EXAMINE`，打开已缓存邮件仅需 **1–2 ms**。
- **隐私与安全渲染**：`DOMPurify` 清洗 HTML 邮件，默认拦截远程外链图片（支持单封放行、可筛选的纵向信任发件人列表与全局开关）。
- **完整草稿体验**：支持保存无收件人/无主题的半成品草稿、2.5 秒防抖自动保存、原位 `replace_uid` 替换（零重复草稿）、发送后自动清理及一键丢弃。
- **附件懒加载与零盘占用**：收件附件按需实时拉取（支持下载与图片/PDF 安全内联预览），SQLite 不缓存附件内容；写信支持点击/拖拽上传（单文件 ≤ 25 MB），流式落到临时目录并在发送完成后立即自动删除（含定时孤儿清理）。
- **按账号独立代理与快速预设**：每个账号可单独配置 `socks5h://` / `socks5://` / `http://` 代理（例如 Gmail 走代理、阿里企业邮等国内邮箱保持直连）；内置**阿里企业邮箱**预设，且仅修改显示名称时秒级生效、不触发重连与全量重拉。
- **舒适交互、断线重连与通知**：浅色 / 深色 / 跟随系统主题、4 Tab 偏好设置（`外观 / 邮箱 / 通知 / 隐私`）、自愈型 SSE 长连接（指数退避重连、唤醒补拉与前台心跳探活）、新邮件提醒（双音提示音、`(N) Pigeon` 标签页未读数、图标红点及 HTTPS/`localhost` 系统桌面通知）、键盘快捷键（`C` / `/` / `J` / `K` / `R`）、响应式移动端布局，以及 `#token=...&name=...` URL Fragment 一键自动配好节点。

---

## 协议、认证与搜索支持

- **收发协议**
  - **IMAP / SMTP**（App Password / 授权码，纯 `rustls` 隐式 TLS / STARTTLS，原生按账号 `HTTP CONNECT` / `SOCKS5` 代理隧道，域名由代理远端解析防污染）
  - **OAuth2（`XOAUTH2` + `refresh_token` 后台自动续期）**：Google（Gmail / Workspace）与 Microsoft（Outlook / Hotmail / Microsoft 365）
  - **原生 HTTP API 后端**：**Gmail REST API v1**、**Microsoft Graph API v1.0**、**JMAP (RFC 8620/8621)**
- **邮件能力**
  - RFC 6154 `SPECIAL-USE` 自动发现 `\Drafts` / `\Sent` / `\All` / `\Trash` 等目录，兼容 IMAP Modified `UTF-7` 中文目录解码
  - 标准 `\Draft \Seen` 原位草稿、线程回复（`Message-ID` / `In-Reply-To` / `References` / Reply-All）、附件懒加载下载与流式上传发完即删、群发限速（Mail Merge）、`--save-to` 指定归档、移动与 `\Seen` / `\Flagged` 标星/已读
- **双模搜索**
  - **本地**：SQLite `FTS5`（`trigram` 分词器，原生支持任意中文子串检索）+ 1–2 字 `LIKE` 兜底
  - **远端**：IMAP `UID SEARCH`（Gmail 自动启用 `X-GM-RAW` 网页搜索语法与 `LITERAL+`）、Gmail API、JMAP、Microsoft Graph

---

## 架构概览（Cargo Workspace）

```text
  [ AI Agent / Terminal ]           [ Browser / Phone ]
             │  (CLI: 毫秒启动)              │  (外置 WebUI: /ui/)
             ▼                               ▼
     Unix Socket (0600)           HTTP JSON-RPC + SSE (Bearer Token)
             └──────────────┬────────────────┘
                            ▼
  ┌─────────────────── mail-daemon ────────────────────┐
  │  RPC Router & EventBus (tokio broadcast)           │
  │         │                            ▲             │
  │         ▼  mpsc / oneshot            │             │
  │  AccountActor (× N)  ────────────────┘             │
  │  独占协议连接 / IDLE 推送 / NOOP 心跳 / 退避重连       │
  │         │                            │             │
  │         ▼                            ▼             │
  │  mail-store (SQLite WAL + FTS5)   Protocol Crates  │
  │  跨目录缓存 + 同步游标 + Outbox      IMAP/SMTP/JMAP/  │
  │  (专用 OS 线程，零锁竞争)             Gmail/Graph      │
  └────────────────────────────────────────────────────┘
```

### Crate 与目录说明

| 路径 | 职责 |
| :--- | :--- |
| `crates/mail-core` | 纯领域模型、强类型 Newtype（`AccountId` / `MessageUid` / `FolderPath`）、`SecretValue` 脱敏防泄漏、纯 Tokio `HTTP CONNECT` / `SOCKS5` 代理拨号器、`MailBackend` / `MailSender` / `SecretStore` 抽象 |
| `crates/mail-protocol` | CLI ↔ Daemon 编译期共享的强类型 RPC 与事件协议（NDJSON / HTTP JSON-RPC） |
| `crates/mail-store` | SQLite WAL + Schema 自动迁移 + FTS5 `trigram` 全文索引 + 跨目录正文缓存复用 + Outbox 幂等状态机（专用 OS 线程） |
| `crates/mail-imap` | 纯 `rustls` 异步 IMAP 客户端（支持单账号代理）、`IMAP IDLE` 可优雅打断会话复用、附件按需懒加载解析、RFC 6154、Modified `UTF-7`、MIME 草稿与解析、`X-GM-RAW` 搜索 |
| `crates/mail-smtp` | 纯 `rustls` 异步 SMTP 发信（`lettre` 465/587，支持代理下 Implicit TLS / STARTTLS / Plaintext）、线程回复与群发模板展开 |
| `crates/mail-oauth` | Google / Microsoft OAuth2、纯 Rust PKCE (`S256`)、`XOAUTH2` SASL 与 `0600` Token 自动续期 |
| `crates/mail-gmail` | 原生 Gmail REST API v1 后端与发信器 |
| `crates/mail-graph` | 原生 Microsoft Graph REST API v1.0 后端与发信器 |
| `crates/mail-jmap` | 原生 JMAP (RFC 8620/8621) 后端与发信器 |
| `crates/mail-daemon` | 常驻引擎：Actor-per-Account、Outbox Worker、凭证隔离存储、Unix Socket 与 HTTP/SSE 双栈、附件懒下载与发完即删临时上传、热配账号与 `external_ui` 静态托管 |
| `crates/mail-cli` | 极薄 CLI 客户端（零依赖 `mail-daemon`），支持 `--json`、`download` 附件、远程 HTTP `--attach` 自动上传与本机/远程透明切换 |
| `crates/pigeon` | 单二进制入口（`pigeon daemon` 与 `pigeon <cmd>`） |
| `webui/` | 可选 Mihomo 式外置 WebUI（Vite + React 19 + Tailwind CSS v4 + `DOMPurify`；构建产物 `webui/dist/` 不入库） |
| `deploy/` | 后台常驻服务模板：`pigeon.service`（Linux `systemd`）与 `com.pigeon.daemon.plist`（macOS `launchd`） |
| `skills/pigeon/` | 标准 Agent Skill（`SKILL.md`），覆盖本机 Unix Socket CLI 与远程 HTTP JSON-RPC / `curl` 双模式调用 |

---

## 快速开始

### 1. 下载预编译包或从源码构建

[GitHub Releases](https://github.com/fingergohappy/pigeon/releases) 已提供预编译的 `linux-amd64`、`linux-arm64`（树莓派可用）、`linux-armv7`、`windows-amd64` 二进制以及外置 WebUI 静态包（`pigeon-webui.tar.gz`）。

也可自行从源码构建：

```bash
cargo build --release --bin pigeon
# 推荐原子安装到内置盘 PATH 目录
cp target/release/pigeon ~/.local/bin/pigeon.new
chmod 755 ~/.local/bin/pigeon.new
mv -f ~/.local/bin/pigeon.new ~/.local/bin/pigeon
```

**Windows 快速运行**（从 Releases 解压 `pigeon-windows-amd64.zip` 与 `pigeon-webui.tar.gz`）：

```powershell
# Windows 无 Unix Socket，自动回退到本机回环 HTTP (http://127.0.0.1:7878)
.\pigeon.exe daemon --external-ui .\webui
# 另一终端直接调用 CLI，同样自动走 http://127.0.0.1:7878
.\pigeon.exe --json status
```

### 2. 配置账号（无明文密码）

默认配置文件路径：`$PIGEON_CONFIG` → `$XDG_CONFIG_HOME/pigeon/config.toml` → `~/.pigeon/config.toml`。

```toml
[[accounts]]
id = "work"
display_name = "Work Mail"
email = { name = "Alice", address = "alice@example.com" }
# 可选按账号独立配置代理（支持 http://、socks5://、socks5h:// 远端 DNS 解析）；留空则直连
# proxy = "socks5h://127.0.0.1:7890"

[accounts.imap]
host = "imap.example.com"
port = 993
tls = true
# 设为 false 可关闭启动同步缓存，仅按需使用 search --remote
# sync_on_start = false

# 支持三种无头友好凭证来源：env / file（强制 0600）/ command（不经 shell）
[accounts.secret]
kind = "file"
path = "/home/user/.config/pigeon/work.secret"
```

更多现成模板：
- Gmail App Password：[examples/config.gmail-app-password.toml](examples/config.gmail-app-password.toml)
- Gmail OAuth2（`XOAUTH2` & 原生 REST API）：[examples/config.gmail-oauth2.toml](examples/config.gmail-oauth2.toml)
- Microsoft Graph（Outlook / M365）：[examples/config.microsoft-graph.toml](examples/config.microsoft-graph.toml)
- JMAP（Fastmail / Stalwart）：[examples/config.jmap.toml](examples/config.jmap.toml)
- 本机 Socket + 远程 HTTP 双栈：[examples/config.remote-http.toml](examples/config.remote-http.toml)

### 3. 启动 Daemon 并使用 CLI

```bash
# 启动常驻 Daemon（默认监听 Unix Socket）
pigeon daemon --config ~/.pigeon/config.toml

# 任意命令支持 --json 输出给 Agent / 脚本消费
pigeon --json ping
pigeon --json status
pigeon --json accounts
pigeon --json folders --account work
pigeon --json list --account work --folder INBOX --limit 20
pigeon --json read --account work --folder INBOX 1
pigeon --json download --account work --folder INBOX 1 --part 1 -o ./
pigeon --json draft --account work --to bob@example.com --subject "Hello" --body "Draft body"
pigeon --json send --account work --idempotency-key "req-001" --to bob@example.com --subject "Hi" --body "Hello" # 支持 --attach file.pdf（HTTP 模式自动上传）
pigeon --json search --account work "关键词" --limit 20
pigeon --json search --account gmail --remote "from:github after:2026/01/01" --limit 10
pigeon --json move --account work --from INBOX --to Archive 1
pigeon --json outbox --pending-only
pigeon --json watch
pigeon --json shutdown
```

### 4. 开启远程 HTTP API 与外置 WebUI（可选）

```bash
# 生成 0600 API Token
mkdir -p ~/.pigeon
openssl rand -hex 32 > ~/.pigeon/api.token
chmod 600 ~/.pigeon/api.token

# 构建外置 WebUI（产物为纯静态文件 webui/dist）
cd webui && pnpm install && pnpm build && cd ..

# 同时开启 Unix Socket + HTTP JSON-RPC/SSE + 外置 WebUI
pigeon daemon --mode both \
  --listen 127.0.0.1:7878 \
  --api-token-file ~/.pigeon/api.token \
  --external-ui "$PWD/webui/dist"
```

浏览器打开 `http://127.0.0.1:7878/ui/`，或直接访问带 Hash 的一键配置链接（前端读取后立即用 `history.replaceState` 清除地址栏参数）：

```text
http://127.0.0.1:7878/ui/#token=<YOUR_TOKEN>&name=MyNode
```

> **提示（远程启用系统桌面通知）：** 浏览器仅在 `https://` 或 `http://localhost` 下允许系统桌面弹窗通知。若部署在树莓派等 Tailscale 内网节点，可在服务端执行 `tailscale serve --bg 7878` 开启仅 Tailnet 内网可见的 HTTPS 反代（原 HTTP `:7878` 端口仍可同时供 CLI / Agent 使用）。

直接用 `curl` 调用：

```bash
curl -s http://127.0.0.1:7878/healthz
curl -s -X POST http://127.0.0.1:7878/rpc \
  -H "Authorization: Bearer $(cat ~/.pigeon/api.token)" \
  -H "Content-Type: application/json" \
  -d '{"method":"status"}'
```

### 5. 无头 OAuth2 授权引导（可选）

```bash
# Google Gmail OAuth2（支持手动粘贴回调 URL，或加 --listen 127.0.0.1:8765 自动捕获）
pigeon auth authorize \
  --provider google \
  --account gmail \
  --client-id "YOUR_CLIENT_ID.apps.googleusercontent.com" \
  --token-file ~/.config/pigeon/gmail-token.json

# Microsoft Graph OAuth2
pigeon auth authorize \
  --provider microsoft-graph \
  --account outlook \
  --client-id "YOUR_AZURE_CLIENT_ID" \
  --token-file ~/.config/pigeon/outlook.token.json \
  --listen 127.0.0.1:8765
```

---

## 后台常驻服务（Service）

### Linux（`systemd --user`）

模板：[deploy/pigeon.service](deploy/pigeon.service)（内置 `NoNewPrivileges`、`PrivateTmp`、`ProtectSystem=strict` 与受限 `ReadWritePaths`）。

```bash
mkdir -p ~/.config/systemd/user
cp deploy/pigeon.service ~/.config/systemd/user/pigeon.service
systemctl --user daemon-reload
systemctl --user enable --now pigeon
systemctl --user status pigeon
journalctl --user -u pigeon -f
```

若希望退出 SSH / 未登录时也保持常驻，执行一次：

```bash
loginctl enable-linger "$USER"
```

### macOS（`launchd` LaunchAgent）

模板：[deploy/com.pigeon.daemon.plist](deploy/com.pigeon.daemon.plist)（开机自启、异常退出自动拉起）。

```bash
mkdir -p ~/Library/LaunchAgents ~/.pigeon
sed "s|YOUR_USER|$USER|g" deploy/com.pigeon.daemon.plist \
  > ~/Library/LaunchAgents/com.pigeon.daemon.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/com.pigeon.daemon.plist
launchctl print "gui/$(id -u)/com.pigeon.daemon"
```

---

## Agent Skill

仓库自带标准技能文件 [skills/pigeon/SKILL.md](skills/pigeon/SKILL.md)（同时覆盖本机 Unix Socket CLI、远程 `--url` / `[client]` HTTP 模式和零依赖 `curl` 远程调用，并内置发信/删信前必须确认、强制幂等键、绝不读取凭证文件等安全护栏）。

软链安装到常用 Agent：

```bash
# Claude Code
ln -sfn "$PWD/skills/pigeon" ~/.claude/skills/pigeon

# Codex
ln -sfn "$PWD/skills/pigeon" ~/.codex/skills/pigeon

# Antigravity (agy)
ln -sfn "$PWD/skills/pigeon" ~/.gemini/config/skills/pigeon
```

---

## 开发与检查

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cd webui && npx tsc --noEmit && npm run build
```

---

## 社区

感谢 [LINUX DO](https://linux.do/) 社区提供的开源分享与技术交流平台。

---

## 开源协议

本项目基于 [MIT 协议](LICENSE) 开源。
