# Pigeon

面向 AI Agent 与终端极客的**纯原生 Rust 常驻邮件引擎 + 极薄 CLI**。

## 项目定位

填补开源生态空白：现有面向 Agent 的终端邮件工具要么基于 JS/Python、要么绑定 MCP、要么是无状态短连接 CLI（如 Himalaya，缺本地缓存、写草稿易漏 `\Draft` flag 且存在发信双写假失败风险）、要么焊死在人类 TUI 中（如 `aerc` / `meli`）。

**核心原则：**
- **纯编译型原生二进制**：零 JS / Python / OpenSSL 依赖（纯 `rustls` + 内嵌 SQLite FTS5）。
- **不要 MCP**：纯终端 CLI（结构化 JSON 输出 + 语义化退出码）+ 流式事件订阅（`watch --json`）。
- **常驻内存 + 本地缓存**：长连接保活、本地毫秒级检索、实时推送。
- **零妥协现代 Rust 架构**：所有权清晰、无 `Arc<Mutex<>>` 锁竞争、编译期共享协议契约。

---

## 核心功能需求

1. **主流协议全支持**
   - 一期优先 **IMAP + SMTP**（覆盖绝大多数邮箱，支持 App Password 起步）；
   - 架构原生兼容 **JMAP (RFC 8620/8621)**、Gmail API / Microsoft Graph 及 OAuth2（不返工）。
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

| Crate | 职责 | 关键依赖与技术点 |
| :--- | :--- | :--- |
| `crates/mail-core` | 纯领域模型、强类型 Newtype（`AccountId` / `MessageUid` / `FolderPath`）、`thiserror` 错误体系、`MailBackend` 抽象 | `thiserror`, `serde`, `time` |
| `crates/mail-protocol` | CLI ↔ Daemon 编译期共享的强类型 IPC 协议（`Request` / `Response` / `Event`） | Unix Domain Socket (`0600`), Framing JSON / NDJSON |
| `crates/mail-store` | 本地缓存与持久化：SQLite (WAL + FTS5 全文检索)、Schema 迁移、同步游标（`UIDVALIDITY`/`UIDNEXT`/`MODSEQ`）、Outbox 状态机 | `rusqlite` (`bundled` + `fts5`) |
| `crates/mail-imap` | 全异步 IMAP 客户端、`IMAP IDLE`、`CONDSTORE`、RFC 6154 `SPECIAL-USE`、原位 `\Draft` 写入 | `async-imap`, `rustls`, `mail-parser` |
| `crates/mail-smtp` | 全异步 SMTP 传输、完整 MIME / 附件 / 线程头构造 | `lettre`, `rustls` |
| `crates/mail-jmap` | JMAP (RFC 8620/8621) 原生异步实现（后续扩展） | `reqwest` (`rustls`) / SSE EventSource |
| `crates/mail-daemon` | 常驻引擎（library）：`AccountActor` 调度、Outbox Worker、`broadcast` Event Bus、Keychain 凭证隔离、OAuth2 续期 | `tokio`, `tokio-util` (`CancellationToken`), `tracing` |
| `crates/mail-cli` | 极薄 CLI 客户端（library，支持 JSON 输出与 `watch --json` 流式事件订阅） | `clap` (derive), `serde_json` |
| `crates/pigeon` | 单二进制入口：串联 `pigeon daemon` 与 `pigeon <cmd>`，保持 CLI 与 Daemon 编译期隔离 | `mail-cli`, `mail-daemon` |

### 关键架构决策

1. **Actor-per-Account 模型（零共享锁竞争）**
   - 每个邮箱账号由一个独立的异步 `AccountActor` 独占连接、同步状态与心跳；
   - 外部通过 `mpsc::Sender<ActorCmd>` + `oneshot::Sender<Result<T>>` 交互；
   - 内部单 `tokio::select!` 循环统一驱动 CLI 命令响应、`IMAP IDLE` 实时推送、心跳重连（防半开假死）与 `CancellationToken` 优雅退出。
2. **Outbox 事务状态机（根治双写一致性与防重发）**
   - 每次 `send` / 群发强制携带 `idempotency_key`，状态落盘：`Queued → Sending → Sent → ArchivedInSent`（或 `Failed`）；
   - 即使 SMTP 成功而保存 `Sent` 目录失败，后台重试也只补写远端目录，**绝不重复触发 SMTP 发信**；天然支撑群发限速与断点续发。
3. **凭证隔离**
   - 密码与 OAuth2 Token 全部隔离在 Daemon + OS Keychain (`SecretStore`) 内，CLI 与 Agent 进程永不直接接触敏感凭证。
4. **已拍板：单二进制双子命令**
   - 统一编译为单一二进制 `pigeon`，通过子命令区分运行形态：`pigeon daemon` 启动常驻引擎，`pigeon <cmd>` 作为极薄 CLI 客户端连接 Daemon；
   - `mail-cli` 与 `mail-daemon` 均保持为独立 library crate，由 `crates/pigeon` 负责入口串联，确保编译期隔离与零耦合。

---

## 分阶段实施与 Rust 学习路线

> **协作方式**：AI 主导编写生产级地道 Rust 代码，老大按模块阅读代码、随时提问底层原理与设计取舍，边看边学。  
> **前置环境**：当前本机尚未安装 `rustup` / `rustc` / `cargo`，M0 第一步先安装 Rust `stable` 工具链。

| 阶段 | 交付目标 | 重点学习的 Rust 实践 |
| :--- | :--- | :--- |
| **M0 环境与骨架** | 安装 `rustup` stable 工具链；搭建 Cargo Workspace；完成 `mail-core` 与 `mail-protocol` | Workspace 依赖治理、Newtype 模式、`enum` 建模、`thiserror` |
| **M1 常驻通讯** | Daemon Unix Socket 监听 + CLI `ping` / `status` / `watch` + 优雅退出 | `tokio` 异步运行时、Length-prefixed / NDJSON Framing、`broadcast`、`CancellationToken` |
| **M2 存储引擎** | SQLite WAL + FTS5 全文表 + Schema 迁移 + Outbox 表设计 | `rusqlite` 事务封装、类型安全的仓储层抽象 |
| **M3 IMAP/SMTP 闭环** | `AccountActor`、RFC 6154 目录发现、列表/阅读/标准草稿/线程回复/群发/移动 | Actor 并发模型（`mpsc` + `oneshot`）、`rustls`、`mail-parser`、`lettre` |
| **M4 实时同步与护栏** | `IMAP IDLE` 推送、断线重连与对账、Outbox Worker 幂等执行、Keychain 凭证隔离 | `tokio::select!` 状态机、分布式幂等、安全边界控制 |
| **M5 多协议扩展** | 接入 JMAP / OAuth2（Gmail & Outlook）+ 开源文档与交叉编译发布 | 零成本多后端抽象、Release 优化与打包 |
