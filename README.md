# Pigeon

**English** | [简体中文](README.zh-CN.md)

**A lightweight, pure-Rust daemonized mail client built for both humans and AI agents.**

Single native binary mail engine + thin CLI + optional Mihomo-style external WebUI (`webui/` source is included in this repository):
- **~5 MB stripped Linux binary**, **~8.7 MB RSS on macOS / ~16–19 MB RSS on Raspberry Pi (`aarch64`)**, and **0.0% idle CPU** in real-world 2-account Gmail `IDLE` testing; zero JS / Python / OpenSSL / `aws-lc-rs` runtime dependencies (pure `rustls` + `ring` + bundled SQLite WAL & FTS5).
- `#![forbid(unsafe_code)]` across the entire workspace, with compile-time isolation between the CLI and daemon.
- **Cross-platform (`Linux`, `macOS`, `Windows`)**: local Unix Domain Socket (`0600`) on Linux/macOS, automatic loopback HTTP (`http://127.0.0.1:7878`) on Windows, remote HTTP JSON-RPC + SSE dual-stack, and ready-to-use `systemd` & `launchd` service templates.

---

## Why Pigeon?

### Built for AI Agents
- **Millisecond Thin CLI + Structured JSON**: Every command supports `--json` and semantic exit codes (e.g., exit code `6` when the daemon is unavailable), including lazy attachment fetch (`pigeon download`) and remote HTTP `--attach` auto-upload. No MCP lock-in—any agent or shell script can drive it directly.
- **Real-Time Event Stream**: `pigeon watch --json` (local Unix socket or remote SSE) streams live `IMAP IDLE` new-mail and account state events.
- **Idempotent Two-Phase Outbox**: Sending requires an `idempotency_key` (`Queued → Sending → Sent → ArchivedInSent`), preventing duplicate sends even if archiving to `Sent` fails.
- **Strict Credential Isolation**: Passwords, App Passwords, and OAuth2 tokens stay strictly inside the daemon (`env`, `0600` file, or shell-free `command`). Agents never touch secrets.
- **Remote API**: Optional `[server] mode = "both" | "http"` exposes `POST /rpc`, `SSE /events`, `GET /healthz`, and streaming attachment endpoints (`/api/attachments`, `/api/attachments/upload`) protected by constant-time Bearer token auth.

### Built for Humans
- **Mihomo-Style External WebUI** (`webui/`, Vite + React 19 + Tailwind CSS v4): Built separately into static files (`webui/dist/`) and served by the daemon at `/ui/` via `--external-ui`, adding zero frontend bloat to the backend process.
- **Unified All Mail & Multi-Account**: First-class unified `All Mail` view, custom per-account display names, an 8-color palette with subtle account-tinted email cards, collapsible folder trees, and a dedicated **Mailbox Config** modal (2-field quick setup with provider auto-detection and hot-updating auth codes / app passwords without restarting the daemon).
- **Instant Cross-Folder Reads**: SQLite body cache reuses message bodies across folders by `(account_id, message_id)` (e.g. `INBOX` ↔ `[Gmail]/All Mail`). Combined with an `IDLE` grace window and redundant `EXAMINE` elimination, cached opens take **1–2 ms**.
- **Safe & Private Rendering**: HTML emails are sanitized with `DOMPurify`, blocking remote tracking images by default (with one-click reveal, vertical searchable trusted-sender allowlist, and global toggle).
- **Complete Drafts Workflow**: Save incomplete drafts without recipients or subject, 2.5s debounced auto-save, in-place `replace_uid` updates (no duplicate drafts), auto-cleanup on send, and one-click discard.
- **Lazy Attachments & Zero Disk Bloat**: Incoming attachments are fetched on demand (download or safe inline preview for images/PDF) with zero SQLite attachment caching; compose uploads (click or drag-and-drop, up to 25 MB) stream to a temp dir and auto-delete right after sending (with periodic orphan cleanup).
- **Per-Account Proxy & Quick Presets**: Optional per-account `socks5h://` / `socks5://` / `http://` proxy lets you route specific mailboxes (e.g. Gmail) through a proxy while keeping domestic or enterprise accounts direct. Includes an **Alibaba Enterprise Mail** preset and instant display-name edits without reconnecting.
- **Ergonomic UI, Auto-Reconnect & Notifications**: Light / Dark / System themes, 4-tab Settings (`Appearance / Accounts / Notifications / Privacy`), self-healing SSE (exponential backoff reconnect, wake-up catch-up sync, and liveness watchdog), new-mail alerts (Web Audio chime, `(N) Pigeon` tab unread count, favicon badge dot, and OS desktop notifications on HTTPS/`localhost`), keyboard shortcuts (`C`, `/`, `J`/`K`, `R`), responsive mobile layout, and `#token=...&name=...` URL fragment auto-configuration.

---

## Protocols, Auth & Search

- **Protocols & Authentication**
  - **IMAP / SMTP** (App Passwords, pure `rustls` implicit TLS / STARTTLS, native per-account `HTTP CONNECT` & `SOCKS5` proxy tunneling with remote DNS `ATYP=0x03`)
  - **OAuth2 (`XOAUTH2` + automatic `refresh_token` renewal)**: Google (Gmail / Workspace) and Microsoft (Outlook / Hotmail / Microsoft 365)
  - **Native HTTP API Backends**: **Gmail REST API v1**, **Microsoft Graph API v1.0**, and **JMAP (RFC 8620/8621)**
- **Mail Capabilities**
  - RFC 6154 `SPECIAL-USE` folder discovery (`\Drafts`, `\Sent`, `\All`, `\Trash`, etc.) with IMAP Modified `UTF-7` folder decoding
  - Standard `\Draft \Seen` drafts, threaded replies (`Message-ID` / `In-Reply-To` / `References` / Reply-All), lazy on-demand attachment downloads & auto-cleaned streaming uploads, rate-limited Mail Merge, `--save-to` archiving, moving, and `\Seen` / `\Flagged` flag updates
- **Dual-Mode Search**
  - **Local**: SQLite `FTS5` with the `trigram` tokenizer (supports arbitrary CJK substring search) plus a 1–2 char `LIKE` fallback
  - **Remote**: IMAP `UID SEARCH` (automatic `X-GM-RAW` & `LITERAL+` on Gmail), Gmail API, JMAP, and Microsoft Graph

---

## Architecture (Cargo Workspace)

```text
  [ AI Agent / Terminal ]           [ Browser / Phone ]
             │  (Thin CLI)                   │  (External WebUI: /ui/)
             ▼                               ▼
     Unix Socket (0600)           HTTP JSON-RPC + SSE (Bearer Token)
             └──────────────┬────────────────┘
                            ▼
  ┌─────────────────── mail-daemon ────────────────────┐
  │  RPC Router & EventBus (tokio broadcast)           │
  │         │                            ▲             │
  │         ▼  mpsc / oneshot            │             │
  │  AccountActor (× N)  ────────────────┘             │
  │  Owned connection / IDLE push / NOOP / backoff     │
  │         │                            │             │
  │         ▼                            ▼             │
  │  mail-store (SQLite WAL + FTS5)   Protocol Crates  │
  │  Cross-folder cache + Outbox      IMAP/SMTP/JMAP/  │
  │  (Dedicated OS thread, lock-free) Gmail/Graph      │
  └────────────────────────────────────────────────────┘
```

### Workspace Layout

| Path | Responsibility |
| :--- | :--- |
| `crates/mail-core` | Domain models, validated newtypes (`AccountId`, `MessageUid`, `FolderPath`), redacted `SecretValue`, pure-Tokio `HTTP CONNECT` / `SOCKS5` proxy dialer, and `MailBackend` / `MailSender` / `SecretStore` traits |
| `crates/mail-protocol` | Compile-time shared typed RPC & event envelopes (NDJSON / HTTP JSON-RPC) |
| `crates/mail-store` | SQLite WAL, transactional migrations, FTS5 `trigram` search, cross-folder body cache reuse, and idempotent Outbox state machine (dedicated OS thread) |
| `crates/mail-imap` | Pure `rustls` async IMAP client (with optional proxy), gracefully interruptible `IDLE` session reuse, lazy attachment extraction, RFC 6154, Modified `UTF-7`, MIME draft builder/parser, and `X-GM-RAW` search |
| `crates/mail-smtp` | Pure `rustls` async SMTP sender (`lettre` 465/587, proxied Implicit TLS / STARTTLS / Plaintext), threaded reply builder, and Mail Merge |
| `crates/mail-oauth` | Google / Microsoft OAuth2, pure-Rust PKCE (`S256`), `XOAUTH2` SASL, and `0600` token auto-refresh |
| `crates/mail-gmail` | Native Gmail REST API v1 backend and sender |
| `crates/mail-graph` | Native Microsoft Graph REST API v1.0 backend and sender |
| `crates/mail-jmap` | Native JMAP (RFC 8620/8621) backend and sender |
| `crates/mail-daemon` | Daemon engine: Actor-per-Account, Outbox Worker, isolated secret store, Unix/HTTP/SSE dual-stack, lazy attachment download & auto-cleaned temp uploads, hot account config RPCs, and `external_ui` static hosting |
| `crates/mail-cli` | Thin CLI client (zero dependency on `mail-daemon`) with `--json`, `download`, remote HTTP `--attach` auto-upload, and transparent local/remote mode |
| `crates/pigeon` | Single binary entrypoint (`pigeon daemon` and `pigeon <cmd>`) |
| `webui/` | Optional Mihomo-style external WebUI (Vite + React 19 + Tailwind CSS v4 + `DOMPurify`; build output `webui/dist/` is gitignored) |
| `deploy/` | Background service templates: `pigeon.service` (Linux `systemd`) and `com.pigeon.daemon.plist` (macOS `launchd`) |
| `skills/pigeon/` | Standard Agent Skill (`SKILL.md`) for local Unix Socket CLI and remote HTTP JSON-RPC / `curl` workflows |

---

## Quickstart

### 1. Install or Build the Single Binary

Prebuilt stripped binaries (`linux-amd64`, `linux-arm64` for Raspberry Pi, `linux-armv7`, `windows-amd64`) and the static WebUI bundle (`pigeon-webui.tar.gz`) are published on [GitHub Releases](https://github.com/fingergohappy/pigeon/releases).

Or build from source:

```bash
cargo build --release --bin pigeon
# Install atomically onto your internal disk PATH
cp target/release/pigeon ~/.local/bin/pigeon.new
chmod 755 ~/.local/bin/pigeon.new
mv -f ~/.local/bin/pigeon.new ~/.local/bin/pigeon
```

On **Windows** (extract `pigeon-windows-amd64.zip` and `pigeon-webui.tar.gz` from Releases):

```powershell
# Automatically falls back to loopback HTTP (http://127.0.0.1:7878) when Unix sockets are unavailable
.\pigeon.exe daemon --external-ui .\webui
# In another terminal, CLI commands automatically connect over http://127.0.0.1:7878
.\pigeon.exe --json status
```

### 2. Configure an Account (No Plaintext Secrets)

Config discovery order: `$PIGEON_CONFIG` → `$XDG_CONFIG_HOME/pigeon/config.toml` → `~/.pigeon/config.toml`.

```toml
[[accounts]]
id = "work"
display_name = "Work Mail"
email = { name = "Alice", address = "alice@example.com" }
# Optional per-account proxy (http://, socks5://, or socks5h:// with remote DNS); omit for direct connection
# proxy = "socks5h://127.0.0.1:7890"

[accounts.imap]
host = "imap.example.com"
port = 993
tls = true
# Set to false to skip startup cache sync and rely on `search --remote`
# sync_on_start = false

# Headless-friendly secret sources: env / file (0600 enforced) / command (no shell)
[accounts.secret]
kind = "file"
path = "/home/user/.config/pigeon/work.secret"
```

Ready-to-use config templates:
- Gmail App Password: [examples/config.gmail-app-password.toml](examples/config.gmail-app-password.toml)
- Gmail OAuth2 (`XOAUTH2` & Gmail REST API): [examples/config.gmail-oauth2.toml](examples/config.gmail-oauth2.toml)
- Microsoft Graph (Outlook / M365): [examples/config.microsoft-graph.toml](examples/config.microsoft-graph.toml)
- JMAP (Fastmail / Stalwart): [examples/config.jmap.toml](examples/config.jmap.toml)
- Local socket + remote HTTP dual-stack: [examples/config.remote-http.toml](examples/config.remote-http.toml)

### 3. Run the Daemon & CLI

```bash
# Start the daemon (Unix Domain Socket by default)
pigeon daemon --config ~/.pigeon/config.toml

# Every command supports --json for agents and scripts
pigeon --json ping
pigeon --json status
pigeon --json accounts
pigeon --json folders --account work
pigeon --json list --account work --folder INBOX --limit 20
pigeon --json read --account work --folder INBOX 1
pigeon --json download --account work --folder INBOX 1 --part 1 -o ./
pigeon --json draft --account work --to bob@example.com --subject "Hello" --body "Draft body"
pigeon --json send --account work --idempotency-key "req-001" --to bob@example.com --subject "Hi" --body "Hello" # add --attach file.pdf (auto-uploaded in HTTP mode)
pigeon --json search --account work "keyword" --limit 20
pigeon --json search --account gmail --remote "from:github after:2026/01/01" --limit 10
pigeon --json move --account work --from INBOX --to Archive 1
pigeon --json outbox --pending-only
pigeon --json watch
pigeon --json shutdown
```

### 4. Enable Remote HTTP API & External WebUI (Optional)

```bash
# Generate a 0600 API token
mkdir -p ~/.pigeon
openssl rand -hex 32 > ~/.pigeon/api.token
chmod 600 ~/.pigeon/api.token

# Build the external WebUI (outputs static files to webui/dist)
cd webui && pnpm install && pnpm build && cd ..

# Run dual-stack Unix Socket + HTTP JSON-RPC/SSE + WebUI hosting
pigeon daemon --mode both \
  --listen 127.0.0.1:7878 \
  --api-token-file ~/.pigeon/api.token \
  --external-ui "$PWD/webui/dist"
```

Open `http://127.0.0.1:7878/ui/`, or use a one-click auto-config URL fragment (immediately stripped from the address bar via `history.replaceState`):

```text
http://127.0.0.1:7878/ui/#token=<YOUR_TOKEN>&name=MyNode
```

> **Tip (Desktop Notifications over Remote HTTPS):** Browsers only allow native OS `Notification` popups on `https://` or `http://localhost`. When running on a private Tailscale host (e.g. Raspberry Pi), expose HTTPS inside your tailnet with `tailscale serve --bg 7878` (keeping plain HTTP `:7878` intact for CLI/agents).

Call directly with `curl`:

```bash
curl -s http://127.0.0.1:7878/healthz
curl -s -X POST http://127.0.0.1:7878/rpc \
  -H "Authorization: Bearer $(cat ~/.pigeon/api.token)" \
  -H "Content-Type: application/json" \
  -d '{"method":"status"}'
```

### 5. Headless OAuth2 Authorization (Optional)

```bash
# Google Gmail OAuth2 (paste redirect URL manually, or pass --listen 127.0.0.1:8765)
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

## Running as a Background Service

### Linux (`systemd --user`)

Template: [deploy/pigeon.service](deploy/pigeon.service) (hardened with `NoNewPrivileges`, `PrivateTmp`, `ProtectSystem=strict`, and scoped `ReadWritePaths`).

```bash
mkdir -p ~/.config/systemd/user
cp deploy/pigeon.service ~/.config/systemd/user/pigeon.service
systemctl --user daemon-reload
systemctl --user enable --now pigeon
systemctl --user status pigeon
journalctl --user -u pigeon -f
```

To keep the daemon running after logout on a headless server:

```bash
loginctl enable-linger "$USER"
```

### macOS (`launchd` LaunchAgent)

Template: [deploy/com.pigeon.daemon.plist](deploy/com.pigeon.daemon.plist) (auto-start at login and auto-restart on unexpected exit).

```bash
mkdir -p ~/Library/LaunchAgents ~/.pigeon
sed "s|YOUR_USER|$USER|g" deploy/com.pigeon.daemon.plist \
  > ~/Library/LaunchAgents/com.pigeon.daemon.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/com.pigeon.daemon.plist
launchctl print "gui/$(id -u)/com.pigeon.daemon"
```

---

## Agent Skill

Install the bundled [skills/pigeon/SKILL.md](skills/pigeon/SKILL.md) (covers both local Unix Socket CLI and remote HTTP JSON-RPC / `curl` usage, plus send/delete confirmation and credential-isolation guardrails) into your coding agents:

```bash
# Claude Code
ln -sfn "$PWD/skills/pigeon" ~/.claude/skills/pigeon

# Codex
ln -sfn "$PWD/skills/pigeon" ~/.codex/skills/pigeon

# Antigravity (agy)
ln -sfn "$PWD/skills/pigeon" ~/.gemini/config/skills/pigeon
```

---

## Development & Checks

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings

cd webui && npx tsc --noEmit && npm run build
```

---

## Community

Thanks to [LINUX DO](https://linux.do/) for the open-source sharing spirit and community discussion.

---

## License

Licensed under the [MIT License](LICENSE).
