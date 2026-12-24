---
name: pigeon
description: Read, search, list, draft, reply to, send, organize, or watch emails via Pigeon (local Unix Socket CLI or remote HTTP JSON-RPC + SSE daemon). Use whenever the user asks to check inbox/mail, search emails (including Gmail X-GM-RAW), read a specific email, save/update/discard a draft, reply or send an email, move/star/mark-read messages, check outbox status, or watch incoming mail — e.g. "查邮件", "看收件箱", "搜一下邮件", "读这封邮件", "存个草稿", "回复这封邮件", "发邮件", "看发件队列", "盯着新邮件", "check my email", "search my mail", "draft an email", "reply to email".
---

# Pigeon Mail Client

Use Pigeon — a lightweight native Rust daemonized mail client — to operate mailboxes either locally (Unix Domain Socket) or remotely (HTTP JSON-RPC + SSE, with `pigeon` CLI or plain `curl`).

## 1. Mandatory Safety Guardrails

1. **Confirm before sending or deleting**: Never run `send`, `reply`, `bulk-send`, `move` (to Trash), or `delete_message` unless the user explicitly confirmed the recipients, subject, and body. When drafting a message on the user's behalf, **default to `draft` / `save_draft`** so the human can review it first.
2. **Always use idempotency keys**: Every `send` / `reply` / `send_message` requires a deterministic `--idempotency-key` (and `bulk-send` requires `--batch-id`) so retries never double-send.
3. **Never inspect or leak credentials**: Do **not** `cat`, print, or log `*.secret`, `api.token`, or OAuth token JSON files. When calling HTTP with `curl`, pass tokens inline inside the header expression without echoing them.
4. **Use wire folder paths**: Folder names returned by `list_folders` include a raw IMAP wire `path` (e.g. `[Gmail]/&YkBnCZCuTvY-` for localized Gmail All Mail) and a decoded display `name`. Always pass `path` (not `name`) to `--folder` / `folder`.
5. **Resolve mailbox remarks via `accounts` first**: Whenever the user refers to a mailbox by remark or nickname (e.g. "工作邮箱", "企业邮", "个人邮箱"), call `pigeon --json accounts` (or `list_accounts`) first and match against each account's `display_name` and `email.address` to get its `id`.

## 2. Transport Modes (Local & Remote)

Check which mode is available first:

### A. Local Daemon (Unix Socket — default)
Auto-discovers `$PIGEON_SOCKET` → `$XDG_RUNTIME_DIR/pigeon/pigeon.sock` → `~/.pigeon/pigeon.sock`.
```bash
pigeon --json status
```

### B. Remote Daemon via `pigeon` CLI
Pass flags directly, export env vars (`PIGEON_URL`, `PIGEON_TOKEN_FILE`, `PIGEON_CLIENT_MODE=http`), or configure `[client] mode = "http"` in `~/.pigeon/config.toml`:
```bash
pigeon --url "http://<HOST>:7878" --token-file ~/.pigeon/api.token --json status
```

### C. Remote Daemon via `curl` (no `pigeon` binary needed)
Use when running on a host without `pigeon` installed. Requires `PIGEON_URL` and `PIGEON_TOKEN_FILE` (or the token provided in the environment):
```bash
# Health check (no auth required)
curl -sS "${PIGEON_URL%/}/healthz"

# JSON-RPC call (supports bare {"method":"...","params":{...}})
curl -sS -X POST "${PIGEON_URL%/}/rpc" \
  -H "Authorization: Bearer $(cat "${PIGEON_TOKEN_FILE}")" \
  -H "Content-Type: application/json" \
  -d '{"method":"status"}'
```

## 3. CLI Commands (Always pass `--json`)

Use `--json` for structured output and reliable parsing.

### Inspect & Search
```bash
# Daemon health & account states
pigeon --json ping
pigeon --json status

# List configured accounts (includes `display_name` remark!) and folders (use returned `path` as --folder)
pigeon --json accounts
pigeon --json rename --account <acc> --name "<remark>"
pigeon --json folders --account <acc>

# Paginate message summaries (defaults: --folder INBOX --limit 20 --offset 0)
pigeon --json list --account <acc> --folder INBOX --limit 20 --offset 0

# Read full message detail (<uid> is positional! Lists attachments with `part_id`)
pigeon --json read --account <acc> --folder INBOX <uid>

# Lazily download an attachment from the mail server (zero daemon disk caching)
pigeon --json download --account <acc> --folder INBOX <uid> --part 1 -o ./

# Local SQLite FTS5 trigram search (fast, supports CJK substrings)
pigeon --json search --account <acc> "<query>" --limit 20

# Remote full-mailbox search (Gmail automatically uses X-GM-RAW syntax)
pigeon --json search --account <acc> --remote "from:github has:attachment after:2026/01/01" --limit 10
pigeon --json search --account <acc> --remote --folder INBOX "invoice" --limit 10

# Inspect Outbox queue
pigeon --json outbox --pending-only --limit 20

# Stream real-time events (NDJSON; IMAP IDLE push)
pigeon --json watch
pigeon --json watch --account <acc>
```

### Draft, Move & Send (Mind Guardrails Above)
```bash
# Save a standard \Draft \Seen draft (auto-discovers RFC 6154 \Drafts if --folder omitted)
pigeon --json draft --account <acc> \
  --to bob@example.com \
  --subject "Subject" \
  --body "Draft text"
# Optional flags: --cc, --bcc, --html, --attach <path> (auto-uploaded over HTTP, auto-deleted after send), --folder <path>, --in-reply-to <msgid>

# Move a message (<uid> is positional!)
pigeon --json move --account <acc> --from INBOX --to Archive <uid>

# Reply (auto-chains In-Reply-To / References; confirm with user first!)
pigeon --json reply --account <acc> --folder INBOX <uid> \
  --idempotency-key "reply-<acc>-<uid>-v1" \
  --body "Reply text"
# Optional flags: --all (Reply-All), --quote=false, --save-to <folder>

# Send a new message (confirm with user first!)
pigeon --json send --account <acc> \
  --idempotency-key "send-<unique-deterministic-id>" \
  --to bob@example.com \
  --subject "Subject" \
  --body "Message text"
# Optional flags: --cc, --bcc, --html, --attach <path> (auto-uploaded over HTTP, auto-deleted after send), --save-to <folder>

# Mail merge bulk send (confirm with user first!)
pigeon --json bulk-send --account <acc> \
  --batch-id "batch-2026-01" \
  --recipients recipients.json \
  --subject "Hello {{name}}" \
  --body "Body for {{name}}"
```

## 4. Remote HTTP RPC Reference (`POST /rpc` & `GET /events`)

Use `curl` directly when `pigeon` CLI is absent, or when you need RPC-only operations (`set_flags`, `delete_message`, or `save_draft` with `replace_uid` / empty `to`):

| Method | `params` JSON |
| :--- | :--- |
| `status` | *(omit `params`)* |
| `list_accounts` | *(omit `params` — returns `id`, `display_name`, `email`, `protocol`)* |
| `rename_account` | `{"account":"<acc>","display_name":"<remark>"}` *(instant, no reconnect)* |
| `list_folders` | `{"account":"<acc>"}` |
| `list_messages` | `{"account":"<acc>","folder":"INBOX","limit":20,"offset":0}` |
| `read_message` | `{"account":"<acc>","folder":"INBOX","uid":123}` |
| `search_messages` | `{"account":"<acc>","query":"invoice","limit":20,"remote":true,"folder":null}` |
| `save_draft` | `{"account":"<acc>","folder":null,"replace_uid":null,"message":{"from":null,"to":[],"cc":[],"bcc":[],"subject":"Draft","text_body":"wip","html_body":null,"in_reply_to":null,"references":[],"attachments":[],"save_to":null}}` |
| `set_flags` | `{"account":"<acc>","folder":"INBOX","uid":123,"seen":true,"flagged":false}` |
| `move_message` | `{"account":"<acc>","from":"INBOX","uid":123,"to":"Archive"}` |
| `delete_message` | `{"account":"<acc>","folder":"<drafts_path>","uid":123}` *(confirm first!)* |
| `send_message` | `{"account":"<acc>","idempotency_key":"key-1","message":{...}}` *(confirm first!)* |
| `list_outbox` | `{"pending_only":true,"limit":20}` |

Example SSE watch stream:
```bash
curl -sN -H "Authorization: Bearer $(cat "${PIGEON_TOKEN_FILE}")" \
  "${PIGEON_URL%/}/events?account=<acc>"
```

HTTP attachment endpoints (require `Authorization: Bearer <token>`):
- `GET /api/attachments?account=<acc>&folder=<path>&uid=<uid>&part_id=<id>` — lazy on-demand download (add `&inline=1` for safe image/PDF preview).
- `POST /api/attachments/upload?filename=<name>` — raw binary body (≤ 25 MB), returns `{"upload_id": "..."}` to pass in `attachments[].upload_id`; temp file is auto-deleted after send.
- `DELETE /api/attachments/upload?upload_id=<id>` — discard an unused uploaded temp file.

## 5. Semantic Exit Codes

| Code | Error Code | Meaning / Next Step |
| :---: | :--- | :--- |
| `0` | — | Success |
| `1` | `INTERNAL_ERROR` | Unexpected daemon error |
| `2` | `INVALID_INPUT` | Check flags, email format, non-zero UID, or query syntax |
| `3` | `AUTH_FAILED` | Bad API token or mailbox credentials expired |
| `4` | `*_NOT_FOUND` | Account, folder `path`, or message UID does not exist |
| `5` | `CONNECTION_FAILED` / `PROTOCOL_ERROR` | Network/IMAP/SMTP error (check `retryable` in JSON) |
| `6` | `DAEMON_UNAVAILABLE` | Daemon is not running or wrong socket/URL |
| `7` | `STORAGE_ERROR` / `CONFLICT` | SQLite error or duplicate idempotency key with different payload |
