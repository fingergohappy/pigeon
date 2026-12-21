//! SQLite Schema 版本化迁移（基于 `PRAGMA user_version`）。
//!
//! 相比额外建一张 `schema_migrations` 表，SQLite 原生提供的 `PRAGMA user_version`
//! 是一个存在数据库文件头里的 32 位整数：零额外查询开销、天然随事务提交回滚，
//! 非常适合单机嵌入式数据库做轻量、幂等的增量迁移。

use mail_core::MailError;
use rusqlite::Connection;

/// 当前代码期望的最新 Schema 版本号。
pub const LATEST_SCHEMA_VERSION: u32 = 3;

/// V1 初始 Schema：账号、目录、同步游标、邮件缓存、FTS5 全文索引、Outbox 幂等队列。
const SCHEMA_V1: &str = r"
-- 1. 邮箱账号摘要表（严禁在此表保存明文密码或 OAuth2 Token）
CREATE TABLE accounts (
    id           TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    email_json   TEXT NOT NULL,
    protocol     TEXT NOT NULL
);

-- 2. 文件夹表：使用复合主键 (account_id, path)，并在删除账号时级联清理
CREATE TABLE folders (
    account_id   TEXT    NOT NULL,
    path         TEXT    NOT NULL,
    name         TEXT    NOT NULL,
    special_use  TEXT,
    delimiter    TEXT,
    selectable   INTEGER NOT NULL,
    unread_count INTEGER,
    total_count  INTEGER,
    PRIMARY KEY (account_id, path),
    FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
);

-- 3. 增量同步游标表：记录每个目录的 UIDVALIDITY / UIDNEXT / HIGHESTMODSEQ
CREATE TABLE sync_cursors (
    account_id     TEXT    NOT NULL,
    folder_path    TEXT    NOT NULL,
    uid_validity   INTEGER NOT NULL,
    uid_next       INTEGER NOT NULL,
    highest_modseq INTEGER,
    PRIMARY KEY (account_id, folder_path),
    FOREIGN KEY (account_id, folder_path) REFERENCES folders(account_id, path) ON DELETE CASCADE
);

-- 4. 邮件缓存表：单独保留自增整数主键 `id`，作为下方 FTS5 外部内容表的 rowid
CREATE TABLE messages (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id       TEXT    NOT NULL,
    folder_path      TEXT    NOT NULL,
    uid              INTEGER NOT NULL,
    message_id       TEXT,
    subject          TEXT    NOT NULL,
    from_json        TEXT    NOT NULL,
    to_json          TEXT    NOT NULL,
    cc_json          TEXT    NOT NULL,
    date_rfc3339     TEXT,
    flags_json       TEXT    NOT NULL,
    has_attachments  INTEGER NOT NULL,
    size_bytes       INTEGER NOT NULL,
    preview          TEXT,
    in_reply_to      TEXT,
    references_json  TEXT    NOT NULL,
    text_body        TEXT,
    html_body        TEXT,
    attachments_json TEXT    NOT NULL,
    UNIQUE (account_id, folder_path, uid),
    FOREIGN KEY (account_id, folder_path) REFERENCES folders(account_id, path) ON DELETE CASCADE
);

-- 按目录倒序拉取最新邮件列表的高频复合索引
CREATE INDEX idx_messages_folder_uid ON messages(account_id, folder_path, uid DESC);

-- 5. FTS5 外部内容全文检索表：
-- `content='messages'` 表示不重复存储正文，节省一半磁盘空间；
-- 同步完全交给下方三个触发器（INSERT / DELETE / UPDATE）自动维护。
CREATE VIRTUAL TABLE messages_fts USING fts5(
    subject,
    from_json,
    to_json,
    text_body,
    content='messages',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(rowid, subject, from_json, to_json, text_body)
    VALUES (new.id, new.subject, new.from_json, new.to_json, COALESCE(new.text_body, ''));
END;

CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_json, to_json, text_body)
    VALUES ('delete', old.id, old.subject, old.from_json, old.to_json, COALESCE(old.text_body, ''));
END;

CREATE TRIGGER messages_au AFTER UPDATE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_json, to_json, text_body)
    VALUES ('delete', old.id, old.subject, old.from_json, old.to_json, COALESCE(old.text_body, ''));
    INSERT INTO messages_fts(rowid, subject, from_json, to_json, text_body)
    VALUES (new.id, new.subject, new.from_json, new.to_json, COALESCE(new.text_body, ''));
END;

-- 6. Outbox 幂等发信队列：
-- `(account_id, idempotency_key)` 唯一约束从数据库层根治重复提交；
-- 状态流转由应用层状态机严格护栏（Sent 后禁止回退为 Sending）。
CREATE TABLE outbox (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      TEXT    NOT NULL,
    idempotency_key TEXT    NOT NULL,
    payload_json    TEXT    NOT NULL,
    state           TEXT    NOT NULL,
    fail_reason     TEXT,
    retryable       INTEGER,
    attempts        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT    NOT NULL,
    updated_at      TEXT    NOT NULL,
    UNIQUE (account_id, idempotency_key),
    FOREIGN KEY (account_id) REFERENCES accounts(id) ON DELETE CASCADE
);

-- 后台 Worker 扫描待处理任务的索引
CREATE INDEX idx_outbox_state ON outbox(state, id);
";

/// V2 迁移：将 `messages_fts` 切换为 `trigram` 分词器以原生支持任意中文子串检索，并重建已有索引。
const SCHEMA_V2: &str = r"
DROP TRIGGER IF EXISTS messages_ai;
DROP TRIGGER IF EXISTS messages_ad;
DROP TRIGGER IF EXISTS messages_au;
DROP TABLE IF EXISTS messages_fts;

CREATE VIRTUAL TABLE messages_fts USING fts5(
    subject,
    from_json,
    to_json,
    text_body,
    content='messages',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(rowid, subject, from_json, to_json, text_body)
    VALUES (new.id, new.subject, new.from_json, new.to_json, COALESCE(new.text_body, ''));
END;

CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_json, to_json, text_body)
    VALUES ('delete', old.id, old.subject, old.from_json, old.to_json, COALESCE(old.text_body, ''));
END;

CREATE TRIGGER messages_au AFTER UPDATE ON messages BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, subject, from_json, to_json, text_body)
    VALUES ('delete', old.id, old.subject, old.from_json, old.to_json, COALESCE(old.text_body, ''));
    INSERT INTO messages_fts(rowid, subject, from_json, to_json, text_body)
    VALUES (new.id, new.subject, new.from_json, new.to_json, COALESCE(new.text_body, ''));
END;

INSERT INTO messages_fts(messages_fts) VALUES('rebuild');
";

/// V3 迁移：为 `(account_id, message_id)` 建立索引，支持跨文件夹（如 `INBOX` ↔ `[Gmail]/All Mail`）复用正文缓存。
const SCHEMA_V3: &str = r"
CREATE INDEX IF NOT EXISTS idx_messages_account_message_id ON messages(account_id, message_id);
";

/// 迁移清单：元组为 `(目标版本号, 对应 DDL SQL)`，必须按版本号严格递增。
const MIGRATIONS: &[(u32, &str)] = &[(1, SCHEMA_V1), (2, SCHEMA_V2), (3, SCHEMA_V3)];

/// 检查当前数据库 `user_version` 并顺序执行所有尚未应用的迁移。
///
/// 天然幂等：重复打开已处于最新版本的数据库时，不会执行任何 DDL。
pub fn run_migrations(conn: &mut Connection) -> Result<(), MailError> {
    let current_version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|err| MailError::StorageError {
            reason: format!("failed to read PRAGMA user_version: {err}"),
        })?;

    for &(target_version, sql) in MIGRATIONS {
        if target_version <= current_version {
            continue;
        }
        // 每一版迁移包在独立事务中：要么 DDL 与版本号同时生效，要么整体回滚。
        let tx = conn.transaction().map_err(|err| MailError::StorageError {
            reason: format!("failed to start migration v{target_version} tx: {err}"),
        })?;
        tx.execute_batch(sql)
            .map_err(|err| MailError::StorageError {
                reason: format!("failed to apply migration v{target_version}: {err}"),
            })?;
        // SQLite 的 `PRAGMA user_version` 不支持 `?1` 占位符，这里是编译期常量 u32，可安全拼接。
        tx.pragma_update(None, "user_version", target_version)
            .map_err(|err| MailError::StorageError {
                reason: format!("failed to update PRAGMA user_version to {target_version}: {err}"),
            })?;
        tx.commit().map_err(|err| MailError::StorageError {
            reason: format!("failed to commit migration v{target_version}: {err}"),
        })?;
    }

    Ok(())
}
