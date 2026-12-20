# Pigeon

面向 AI Agent 与终端极客的**纯原生 Rust 常驻邮件引擎 + 极薄 CLI**，同时也是老大边做边学 Rust 的**实战教材项目**。

## 项目定位

填补开源生态空白：现有面向 Agent 的终端邮件工具要么基于 JS/Python、要么绑定 MCP、要么是无状态短连接 CLI（如 Himalaya，缺本地缓存、写草稿易漏 `\Draft` flag 且存在发信双写假失败风险）、要么焊死在人类 TUI 中（如 `aerc` / `meli`）。

**核心原则：**
- **纯编译型原生二进制**：零 JS / Python / OpenSSL 依赖（纯 `rustls` + 内嵌 SQLite FTS5）。
- **Linux 优先、兼顾 macOS**：面向无头 Linux 服务器 / SSH / `systemd` 常驻部署优化，Unix Socket 优先使用 `$XDG_RUNTIME_DIR/pigeon/pigeon.sock`，同时支持 macOS 本地开发与调试。
- **不要 MCP**：纯终端 CLI（结构化 JSON 输出 + 语义化退出码）+ 流式事件订阅（`watch --json`）。
- **常驻内存 + 本地缓存**：长连接保活、本地毫秒级检索、实时推送。
- **零妥协现代 Rust 架构**：所有权清晰、无 `Arc<Mutex<>>` 锁竞争、编译期共享协议契约。

---

## 核心功能需求

1. **主流协议与认证方式全支持**
   - **App Password / 授权码 + IMAP/SMTP**（Gmail、QQ、163、Fastmail、自建邮局，M3 已通 IMAP、M4 接通 SMTP）；
   - **OAuth2（`XOAUTH2` SASL + `refresh_token` 后台自动续期）**：完整支持 Google（Gmail / Workspace）与 Microsoft（Outlook / Hotmail / Microsoft 365），并适配无头 Linux 的授权引导与 Token 持久化；
   - **原生 API 后端**：架构基于 `MailBackend` 抽象，原生兼容 **JMAP (RFC 8620/8621)**、**Gmail REST API** 与 **Microsoft Graph API**（不返工）。
2. **标准草稿**
   - 遵循 **RFC 6154 (`SPECIAL-USE`)** 自动发现 `\Drafts` 目录；
   - IMAP `APPEND` 阶段原位写入 `\Draft \Seen` 标记，确保 Apple Mail / Outlook / Gmail 打开即可编辑；支持非交互附件构造。
3. **完整线程回复**
   - 自动解析并延续原邮件的 `Message-ID`、`In-Reply-To`、`References`；
   - 支持 Reply / Reply-All（自动剔除自身地址）及引用正文。
4. **群发与队列**
   - 支持单封多收件人（`To` / `Cc` / `Bcc`）；
   - 支持逐人独立发信（Mail Merge）、限速队列与单条失败断点续发。
5. **目录保存与归档**
   - 支持发信时通过 `--save-to <folder>` 指定保存目录，以及邮件移动、打标、归档。
6. **常驻引擎 + 薄 CLI**
   - 后台常驻守护进程维护连接池、同步本地索引与推送监听；
   - 极薄 CLI 毫秒级通过本地 Unix Domain Socket 连接 daemon 执行读写与事件订阅。

---

## 架构设计（Cargo Workspace）

```text
  [ AI Agent / Terminal ]
             │  (薄 CLI: 毫秒启动，零业务逻辑)
             ▼
     Unix Domain Socket (0600, 强类型 Framing JSON)
             │
  ┌──────────┴─────────────────── mail-daemon ────────────────────┐
  │                                                               │
  │  ┌──────────────┐    mpsc/oneshot    ┌─────────────────────┐  │
  │  │  RPC Router  │ ─────────────────► │ AccountActor (x N)  │  │
  │  │  & EventBus  │ ◄─── broadcast ─── │ 独占连接 / IDLE / 心跳 │  │
  │  └──────┬───────┘                    └──────────┬──────────┘  │
  │         │                                       │             │
  │         ▼                                       ▼             │
  │  ┌──────────────┐                      ┌───────────────────┐  │
  │  │  mail-store  │◄────────────────────►│   Protocol Crates │  │
  │  │ SQLite WAL + │  Outbox 发信状态机     │ IMAP / SMTP / JMAP│  │
  │  │ FTS5 + 游标   │  (幂等防重发 / 群发)   └───────────────────┘  │
  │  └──────────────┘                                             │
  └───────────────────────────────────────────────────────────────┘
```

### Workspace Crate 分层

| Crate | 状态 | 职责 | 关键依赖与技术点 |
| :--- | :---: | :--- | :--- |
| `crates/mail-core` | ✅ M0 | 纯领域模型、强类型 Newtype（`AccountId` / `MessageUid` / `FolderPath`）、`thiserror` 错误体系、`MailBackend` & `SecretStore` 抽象 | `thiserror`, `serde`, `time` |
| `crates/mail-protocol` | ✅ M0 | CLI ↔ Daemon 编译期共享的强类型 IPC 协议（`Request` / `Response` / `Event`） | Unix Domain Socket (`0600`), NDJSON Framing |
| `crates/mail-daemon` | ✅ M1 | 常驻引擎（library）：IPC 服务端、`broadcast` EventBus；后续接入 `AccountActor`、Outbox Worker、跨平台 `SecretStore` | `tokio`, `tokio-util` (`CancellationToken`), `tracing` |
| `crates/mail-cli` | ✅ M1 | 极薄 CLI 客户端（library，编译期零依赖 `mail-daemon`，支持 JSON 输出与 `watch --json`） | `clap` (derive), `serde_json` |
| `crates/pigeon` | ✅ M1 | 单二进制入口：串联 `pigeon daemon` 与 `pigeon <cmd>`，保持 CLI 与 Daemon 编译期隔离 | `mail-cli`, `mail-daemon` |
| `crates/mail-store` | ✅ M2 | 本地缓存与持久化：SQLite (WAL + FTS5 全文检索)、Schema 迁移、同步游标（`UIDVALIDITY`/`UIDNEXT`/`MODSEQ`）、Outbox 状态机与专用 DB 线程 | `rusqlite` (`bundled`), `tokio` (`mpsc`/`oneshot`) |
| `crates/mail-imap` | ✅ M3 | 全异步 IMAP 客户端（纯 `rustls` + `ring`）、RFC 6154 `SPECIAL-USE`、原位 `\Draft \Seen` 写入、MIME 构造与解析；M5 接入 `IMAP IDLE` 与 `CONDSTORE` | `async-imap`, `rustls`, `mail-parser` |
| `crates/mail-smtp` | ✅ M4 | 全异步 SMTP 传输（`lettre` 纯 `rustls`，465/587）、完整 MIME/附件/线程回复构造与群发模板展开 | `lettre`, `rustls` |
| `crates/mail-oauth` | ✅ M6 | Google / Microsoft / Custom OAuth2、纯 Rust PKCE (`S256`)、`XOAUTH2` SASL 构造与 `0600` Token 自动续期 | `reqwest`, `sha2`, `url` |
| `crates/mail-gmail` | ✅ M7 | 原生 Gmail REST API v1 后端（纯 HTTPS 443，Label 映射、确定性 ID 映射、增量同步、raw 收发、草稿与移动） | `reqwest`, `sha2`, `mail-imap`, `mail-oauth` |
| `crates/mail-graph` | ✅ M7 | 原生 Microsoft Graph REST API v1.0 后端（纯 HTTPS 443，Outlook / Microsoft 365 全功能收发与移动） | `reqwest`, `sha2`, `mail-imap`, `mail-oauth` |
| `crates/mail-jmap` | ✅ M7 | JMAP (RFC 8620/8621) 原生异步全功能后端与发信器（Session、列表、正文、草稿、移动、同步与 `EmailSubmission/set`） | `reqwest`, `sha2`, `serde_json`, `mail-imap` |

### 关键架构决策

1. **Actor-per-Account 模型（零共享锁竞争）**
   - 每个邮箱账号由一个独立的异步 `AccountActor` 独占连接、同步状态与心跳；
   - 外部通过 `mpsc::Sender<ActorCmd>` + `oneshot::Sender<Result<T>>` 交互；
   - 内部单 `tokio::select!` 循环统一驱动 CLI 命令响应、`IMAP IDLE` 实时推送、心跳重连（防半开假死）与 `CancellationToken` 优雅退出。
2. **Outbox 事务状态机（根治双写一致性与防重发）**
   - 每次 `send` / 群发强制携带 `idempotency_key`，状态落盘：`Queued → Sending → Sent → ArchivedInSent`（或 `Failed`）；
   - 即使 SMTP 成功而保存 `Sent` 目录失败，后台重试也只补写远端目录，**绝不重复触发 SMTP 发信**；天然支撑群发限速与断点续发。
3. **跨平台凭证与 OAuth2 Token 隔离（适配无头 Linux）**
   - 密码、App Password 与 OAuth2 `access_token` / `refresh_token` 全部隔离在 Daemon 的 `SecretStore` 抽象内，CLI 与 AI Agent 进程永不直接接触敏感凭证；
   - 桌面环境（macOS / Linux Desktop）：支持 OS Keyring；
   - 无头 Linux 服务器（无 DBus / Keyring）：支持 `0600` 受限凭证文件、环境变量与外部命令（`command`，如 `systemd-creds` / `pass`）；
   - OAuth2 场景由 Daemon 在 `access_token` 过期前后台静默刷新并安全回写，支持 Device Code / 手动回调等无头授权引导。
4. **已拍板：单二进制双子命令**
   - 统一编译为单一二进制 `pigeon`，通过子命令区分运行形态：`pigeon daemon` 启动常驻引擎，`pigeon <cmd>` 作为极薄 CLI 客户端连接 Daemon；
   - `mail-cli` 与 `mail-daemon` 均保持为独立 library crate，由 `crates/pigeon` 负责入口串联，确保编译期隔离与零耦合。

---

## AI 时代学习与协作规范

1. **AI 工程节奏推进**：契约与边界先行（类型、错误、协议、安全护栏一次到位），按里程碑推进，减少后期返工。
2. **全中文详细注释**：每个方法（含私有辅助函数）与关键 Rust 惯用法（如 `Arc`、`Drop`、`tokio::select!`、`TryFrom` 等）必须附带通俗中文注释，打开源码就能顺着读懂。
3. **一阶段一 Tag**：每完成一个阶段，通过 `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check` 后提交并打附注标签（`m0`、`m1`、`m2`…），随时用 `git checkout mX` 或 `git diff m0..m1` 回看对比。

---

## 分阶段实施与 Rust 学习路线（M0 ~ M6）

| 阶段 | 状态 / Tag | 核心交付 | 重点学习的 Rust 实践 | 推荐阅读入口 |
| :--- | :---: | :--- | :--- | :--- |
| **M0 环境与骨架** | ✅ `m0` | 外接 SSD Rust 工具链 + Cargo Workspace + `mail-core` / `mail-protocol` | Workspace 依赖治理、Newtype、`enum` 建模、`thiserror`、`serde` | `error.rs` → `model.rs` → `ids.rs` → `messages.rs` → `mail-protocol/src/lib.rs`（测试） |
| **M1 常驻通讯** | ✅ `m1` | `mail-daemon` + `mail-cli` + 单二进制 `pigeon`（`ping`/`status`/`watch`/`shutdown`）+ 优雅退出 | `tokio`、`select!`、`Arc`、`broadcast`、`CancellationToken`、`Drop` RAII、`clap` | `pigeon/src/main.rs` → `commands.rs` → `client.rs` → `event_bus.rs` → `server.rs` |
| **M2 本地存储与全文检索** | ✅ `m2` | `mail-store`：SQLite WAL + FTS5 全文搜索 + Schema 迁移 + 同步游标与 Outbox 状态表 + 接入 Daemon | `rusqlite` 事务、**异步 Tokio 桥接同步 SQLite（专用线程 + `mpsc`/`oneshot`）** | `migrations.rs` → `outbox.rs` → `store.rs` → `async_store.rs` |
| **M3 账号配置与 IMAP 收信** | ✅ `m3` | TOML 配置 + 跨平台 `SecretStore`（`env` / `0600` 文件 / `command`）+ `AccountActor` + `mail-imap`（RFC 6154、目录/列表/正文、移动、原位 `\Draft \Seen` 草稿）+ CLI 全命令 | Actor 并发模型（`mpsc` + `oneshot` + `watch`）、`&mut self` 无锁独占连接、`rustls`、`mail-parser` MIME 解析 | `accounts_config.rs` → `secret_store.rs` → `actor.rs` → `mail-imap/src/draft.rs` → `mail-imap/src/client.rs` |
| **M4 SMTP 发信与幂等队列** | ✅ `m4` | `mail-smtp`（`lettre` 隐式 TLS `465` / STARTTLS `587`、MIME/附件、线程头 `In-Reply-To`/`References`）+ Outbox Worker 幂等执行 + `--save-to` + 群发限速断点续发 + CLI `send`/`reply`/`bulk-send` | 后台 Worker 调度、`DynSender` 抽象、幂等状态机流转、限速 | `mail-smtp/src/reply.rs` → `merge.rs` → `client.rs` → `outbox_worker.rs` |
| **M5 实时推送与断线自愈** | ✅ `m5` | `IMAP IDLE` 接通 `EventBus`（`watch --json` 推送真实新邮件）+ 心跳 `NOOP` 防半开假死 + 指数退避重连与 `UIDVALIDITY` 游标对账 | 复杂 `tokio::select!` 状态机、`Option::take()` 所有权流转、指数退避 | `backoff.rs` → `actor.rs` → `mail-imap/src/client.rs` |
| **M6 OAuth2 / 多协议与 Linux 发布** | ✅ `m6` | Google / Microsoft OAuth2（`XOAUTH2` + `refresh_token` 自动续期 + 无头 `pigeon auth authorize`）+ 原生 `mail-gmail` (REST API) + `mail-jmap` + `deploy/pigeon.service` + Release LTO 优化 | `OAuth2` PKCE 续期、`reqwest` + `ring`、零成本多后端抽象、`systemd` 安全加固 | `mail-oauth/src/client.rs` → `mail-gmail/src/lib.rs` → `mail-jmap/src/lib.rs` → `deploy/pigeon.service` |
| **M7 全能力补齐与生产加固** | ✅ `m7` | 动态 `AccessTokenProvider`（IMAP/SMTP `XOAUTH2` 自动续期）、IMAP Modified `UTF-7` 中文目录解码、`mail-gmail` 确定性 ID 映射与增量同步、完整 `mail-jmap` 收发、原生 `mail-graph`（Microsoft Graph API）、CLI `search` / `outbox` | 对象安全异步 Trait、RFC 3501 `UTF-7`、SHA-256 确定性映射、Mock HTTP 集成测试 | `mail-core/src/traits.rs` → `mail-imap/src/utf7.rs` → `mail-jmap/src/lib.rs` → `mail-graph/src/lib.rs` |
| **M8 全邮箱远程搜索与中文分词** | ✅ `m8` | 全协议远程搜索（IMAP `UID SEARCH` / Gmail `X-GM-RAW` / Gmail API / `JMAP` / `Graph`）、SQLite `FTS5` 升级 `trigram` + 1–2 字 `LIKE` 兜底、可选 `sync_on_start = false` 零启动缓存开关 | SQLite v2 迁移重建索引、IMAP `X-GM-RAW` / `LITERAL+`、`All Mail` 自动发现 | `mail-store/src/migrations.rs` → `mail-imap/src/client.rs` → `mail-daemon/src/actor.rs` |
| **M9 本机 / 远程 HTTP 双栈传输** | ✅ `m9` | `[server]` 支持 `mode = "local" | "http" | "both"`（`POST /rpc` + `SSE /events` + `GET /healthz` + 常量时间 Bearer Token 鉴权），`[client]` 支持 `mode = "local" | "http"` 全 CLI 命令透明切换 | 纯 Tokio `HTTP/1.1` + `SSE`、非回环强鉴权护栏、CLI 传输抽象 | `mail-daemon/src/http_server.rs` → `mail-cli/src/config.rs` → `mail-cli/src/client.rs` |
| **M10 Mihomo 式外置 WebUI** | ✅ `m10` | `external_ui` 静态托管（`/ui/` + 路径穿越防护 + SPA fallback）、`CORS` 预检、`SSE ?token=` 鉴权、独立 Vite + React 19 + Tailwind CSS v4 外置 `webui/` SPA（多节点切换 / 三栏收发 / 双模搜索 / Outbox 监控） | `fs::canonicalize` 沙箱、零前端依赖污染后端、`base: './'` | `mail-daemon/src/http_server.rs` → `webui/src/App.tsx` |
| **M11 WebUI 热配邮箱与草稿箱** | ✅ `m11` | `UpsertAccount` / `DeleteAccount` 热加载 RPC（`0600` 独立凭证文件 + 保留 `[server]`/`[client]`）、WebUI `DOMPurify` 安全渲染 + 隐私图片拦截 + 全部收件箱 + 邮箱配置弹窗（含预设）+ 独立草稿箱与继续编辑发送 | `RwLock` 热注册 `ActorRegistry`/`SenderRegistry`、SQLite 级联清理、`DOMPurify` | `mail-daemon/src/server.rs` → `webui/src/components/AccountsModal.tsx` |

---

## 本项目 Rust 知识点实战索引

把学过的 Rust 核心套路直接对应到本项目真实代码，方便随时查回：

- **Workspace 子包与编译期门禁隔离**：[Cargo.toml](Cargo.toml)、[crates/mail-cli/Cargo.toml](crates/mail-cli/Cargo.toml)（CLI 编译期无法直接依赖数据库或 Daemon）
- **`enum` + `match` 穷尽检查（替代 `null` / `try-catch` / 复杂继承）**：[crates/mail-core/src/error.rs](crates/mail-core/src/error.rs)（`MailError` + `exit_code()`）、[crates/mail-core/src/model.rs](crates/mail-core/src/model.rs)（`OutboxStatus` 状态机）
- **Newtype 模式 + `TryFrom` 反序列化自动校验**：[crates/mail-core/src/ids.rs](crates/mail-core/src/ids.rs)（`string_id_newtype!` 宏、`EmailAddress` 防 CRLF 注入）
- **`NonZeroU32` 的 niche 优化与 `#[serde(transparent)]`**：[crates/mail-core/src/ids.rs](crates/mail-core/src/ids.rs)（`MessageUid`、`Option<MessageUid>` 仅占 4 字节）
- **用类型系统防止密钥泄漏**：[crates/mail-core/src/ids.rs](crates/mail-core/src/ids.rs)（`SecretValue` 不实现 `Serialize`/`Display`，`Debug` 输出 `[REDACTED]`）
- **`Box<T>` 降低大枚举分支的栈内存占用**：[crates/mail-protocol/src/messages.rs](crates/mail-protocol/src/messages.rs)（`Box<OutgoingMessage>` / `Box<MessageDetail>`）
- **NDJSON 单行帧编解码与防 OOM 护栏**：[crates/mail-protocol/src/codec.rs](crates/mail-protocol/src/codec.rs)、[crates/mail-daemon/src/server.rs](crates/mail-daemon/src/server.rs)（`take(MAX_FRAME_BYTES + 1).read_until(...)`）
- **`clap` 宏驱动命令行参数解析与扁平子命令**：[crates/pigeon/src/main.rs](crates/pigeon/src/main.rs)（`#[derive(Parser)]`、`#[command(flatten)]`）
- **无锁广播事件总线与原子自增序号**：[crates/mail-daemon/src/event_bus.rs](crates/mail-daemon/src/event_bus.rs)（`tokio::sync::broadcast` + `AtomicU64`）
- **RAII（`Drop`）自动清理资源**：[crates/mail-daemon/src/server.rs](crates/mail-daemon/src/server.rs)（`SocketGuard` 退出时自动删除 `.sock` 文件）
- **异步并发与优雅退出（`Arc::clone`、`tokio::select!`、`CancellationToken`、`TaskTracker`）**：[crates/mail-daemon/src/server.rs](crates/mail-daemon/src/server.rs)（含 `handle_watch` 退出前 `rx.try_recv()` 冲刷防竞态丢事件）
- **单元测试紧贴源码与 Turbofish 泛型调用**：[crates/mail-core/src/lib.rs](crates/mail-core/src/lib.rs)、[crates/mail-protocol/src/lib.rs](crates/mail-protocol/src/lib.rs)
- **SQLite WAL + `PRAGMA user_version` 事务迁移 + FTS5 外部内容触发器**：[crates/mail-store/src/migrations.rs](crates/mail-store/src/migrations.rs)
- **Outbox 幂等发信状态机护栏（`Sent` 后严禁回退 `Sending`）**：[crates/mail-store/src/outbox.rs](crates/mail-store/src/outbox.rs)、[crates/mail-store/src/store.rs](crates/mail-store/src/store.rs)
- **专用 OS 线程独占 SQLite + `mpsc` 闭包队列 / `oneshot` 桥接异步 Tokio**：[crates/mail-store/src/async_store.rs](crates/mail-store/src/async_store.rs)
- **Actor-per-Account（`mpsc` + `oneshot` + `watch` 零锁状态快照 + `&mut self` 独占连接）**：[crates/mail-daemon/src/actor.rs](crates/mail-daemon/src/actor.rs)、[crates/mail-core/src/traits.rs](crates/mail-core/src/traits.rs)
- **跨平台无头 Linux 凭证隔离（`0600` 文件权限校验 + 无 shell 外部命令）**：[crates/mail-daemon/src/secret_store.rs](crates/mail-daemon/src/secret_store.rs)、[crates/mail-daemon/src/accounts_config.rs](crates/mail-daemon/src/accounts_config.rs)
- **纯 `rustls` 异步 IMAP、RFC 6154 目录发现与标准 MIME 草稿构造**：[crates/mail-imap/src/client.rs](crates/mail-imap/src/client.rs)、[crates/mail-imap/src/special_use.rs](crates/mail-imap/src/special_use.rs)、[crates/mail-imap/src/draft.rs](crates/mail-imap/src/draft.rs)
- **异步 SMTP（`lettre`）、线程回复与群发幂等展开**：[crates/mail-smtp/src/client.rs](crates/mail-smtp/src/client.rs)、[crates/mail-smtp/src/reply.rs](crates/mail-smtp/src/reply.rs)、[crates/mail-smtp/src/merge.rs](crates/mail-smtp/src/merge.rs)
- **Outbox 后台 Worker 双阶段幂等防重发与限速**：[crates/mail-daemon/src/outbox_worker.rs](crates/mail-daemon/src/outbox_worker.rs)
- **`IMAP IDLE`（`Option::take()` 所有权流转）、`NOOP` 心跳与指数退避自愈**：[crates/mail-imap/src/client.rs](crates/mail-imap/src/client.rs)、[crates/mail-daemon/src/backoff.rs](crates/mail-daemon/src/backoff.rs)、[crates/mail-daemon/src/actor.rs](crates/mail-daemon/src/actor.rs)
- **Google/Microsoft OAuth2 PKCE、`XOAUTH2` 与原生 Gmail / Graph / JMAP API**：[crates/mail-oauth/src/client.rs](crates/mail-oauth/src/client.rs)、[crates/mail-gmail/src/lib.rs](crates/mail-gmail/src/lib.rs)、[crates/mail-graph/src/lib.rs](crates/mail-graph/src/lib.rs)、[crates/mail-jmap/src/lib.rs](crates/mail-jmap/src/lib.rs)
- **IMAP Modified `UTF-7` 中文目录解码与动态 `AccessTokenProvider`**：[crates/mail-imap/src/utf7.rs](crates/mail-imap/src/utf7.rs)、[crates/mail-core/src/traits.rs](crates/mail-core/src/traits.rs)

---

## 快速试跑（Quickstart — 当前 M1 可用）

```zsh
# 构建单二进制 pigeon（产物位于外接 SSD 的 $CARGO_TARGET_DIR）
cargo build --bin pigeon

# 终端 1：启动常驻 Daemon（日志走 stderr，stdout 保持纯净）
cargo run --bin pigeon -- --socket /tmp/pigeon-dev.sock daemon

# 终端 2：体验薄 CLI（加 --json 输出结构化 JSON / NDJSON）
cargo run --bin pigeon -- --socket /tmp/pigeon-dev.sock ping
cargo run --bin pigeon -- --socket /tmp/pigeon-dev.sock --json status
cargo run --bin pigeon -- --socket /tmp/pigeon-dev.sock --json watch

# 终端 3：优雅退出（watch 会收到 daemon_shutting_down 事件，.sock 自动删除）
cargo run --bin pigeon -- --socket /tmp/pigeon-dev.sock --json shutdown
```

> Daemon 未启动时执行客户端命令，会返回语义化退出码 `6`（`DAEMON_UNAVAILABLE`）。

### TOML 账号配置最小示例（无明文密码）

默认路径：`$PIGEON_CONFIG` → `$XDG_CONFIG_HOME/pigeon/config.toml` → `~/.pigeon/config.toml`。

```toml
[[accounts]]
id = "work"
display_name = "Work Mail"
email = { name = "Alice", address = "alice@example.com" }

[accounts.imap]
host = "imap.example.com"
port = 993
tls = true
# 设为 false 可关闭启动同步缓存，仅按需使用 `search --remote`
# sync_on_start = false

# 支持三种无头 Linux 友好来源：env / file (强制 0600) / command (不经 shell)
[accounts.secret]
kind = "file"
path = "/home/finger/.config/pigeon/work.secret"
```

```zsh
# 启动带配置的 Daemon 并操作邮箱
cargo run --bin pigeon -- daemon --config ~/.config/pigeon/config.toml
cargo run --bin pigeon -- --json accounts
cargo run --bin pigeon -- --json folders --account work
cargo run --bin pigeon -- --json list --account work --folder INBOX --limit 20
cargo run --bin pigeon -- --json read --account work --folder INBOX 1
cargo run --bin pigeon -- --json draft --account work --to bob@example.com --subject "Hello" --body "Draft body"
cargo run --bin pigeon -- --json move --account work --from INBOX --to Archive 1
cargo run --bin pigeon -- --json search --account work "Rust" --limit 20
cargo run --bin pigeon -- --json search --account gmail --remote "from:thunes after:2026/01/01" --limit 10
cargo run --bin pigeon -- --json outbox --pending-only
```

### Google Gmail、Microsoft Graph 与 Linux `systemd` 部署模板

- Gmail App Password（1 分钟上手）：[examples/config.gmail-app-password.toml](examples/config.gmail-app-password.toml)
- Gmail OAuth2（`XOAUTH2` & 原生 Gmail REST API 双模式）：[examples/config.gmail-oauth2.toml](examples/config.gmail-oauth2.toml)
- Microsoft Graph REST API（Outlook / Microsoft 365）：[examples/config.microsoft-graph.toml](examples/config.microsoft-graph.toml)
- JMAP（Fastmail / Stalwart）：[examples/config.jmap.toml](examples/config.jmap.toml)
- 本机 Socket / 远程 `HTTP` 双栈配置：[examples/config.remote-http.toml](examples/config.remote-http.toml)
- 无头 Linux 用户级服务：[deploy/pigeon.service](deploy/pigeon.service)

```zsh
# 双栈模式启动（同时监听本机 Socket 与 127.0.0.1:7878）
pigeon daemon --mode both --listen 127.0.0.1:7878 --api-token-file ~/.pigeon/api.token

# 任意 CLI 命令远程调用（或在 config.toml 里配 [client] mode = "http" 后省略参数）
pigeon --url http://127.0.0.1:7878 --token-file ~/.pigeon/api.token --json status
pigeon --url http://127.0.0.1:7878 --token-file ~/.pigeon/api.token --json watch

# 直接 curl 调用（支持裸 Request JSON）
curl -s http://127.0.0.1:7878/healthz
curl -s -X POST http://127.0.0.1:7878/rpc \
  -H "Authorization: Bearer $(cat ~/.pigeon/api.token)" \
  -H "Content-Type: application/json" \
  -d '{"method":"ping"}'

# Mihomo 风格外置 WebUI 构建与托管（Vite + React + Tailwind v4）
cd webui && pnpm install && pnpm build && cd ..
pigeon daemon --mode both --listen 127.0.0.1:7878 \
  --api-token-file ~/.pigeon/api.token \
  --external-ui "$PWD/webui/dist"
# 浏览器打开 http://127.0.0.1:7878/ui/ 并填入 Token
```

```zsh
# 无头 Linux Google OAuth2 授权引导（支持手动粘贴或加 --listen 127.0.0.1:8765 自动捕获）
pigeon auth authorize \
  --provider google \
  --account gmail \
  --client-id "YOUR_CLIENT_ID.apps.googleusercontent.com" \
  --token-file ~/.config/pigeon/gmail-token.json

# Microsoft Graph REST API 授权引导
pigeon auth authorize \
  --provider microsoft-graph \
  --account outlook \
  --client-id "YOUR_AZURE_CLIENT_ID" \
  --token-file ~/.config/pigeon/outlook.token.json \
  --listen 127.0.0.1:8765

# 发布构建（开启 thin LTO + strip）
cargo build --release --bin pigeon
```

---

## 当前开发机环境备忘

- **Rust 工具链**：`stable`（`minimal` + `clippy` + `rustfmt`），全部存放在外接 APFS 硬盘 `/Volumes/finger-ssd/rust/`：
  - `RUSTUP_HOME=/Volumes/finger-ssd/rust/rustup`
  - `CARGO_HOME=/Volumes/finger-ssd/rust/cargo`
  - `CARGO_TARGET_DIR=/Volumes/finger-ssd/rust/target`（项目目录下不生成 `./target`）
- **环境变量配置位置**：`/Users/finger/.zshenv`（未修改指向 dotfiles 的 `~/.zshrc`）。
- **常用命令**：
  ```zsh
  cargo test --workspace                               # 运行全部单元测试
  cargo clippy --workspace --all-targets -- -D warnings # 严格静态检查
  cargo fmt --all -- --check                           # 格式校验
  git tag -l -n1                                       # 查看各阶段 Tag
  git diff m0..m1                                      # 对比相邻阶段改动
  ```
