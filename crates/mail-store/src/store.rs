//! 同步单所有权 SQLite 仓储（`MailStore`）。
//!
//! 本结构刻意不包装 `Mutex`，而是交给 [`crate::AsyncMailStore`] 启动的专用 OS 线程独占持有，
//! 做到零锁竞争、事务边界清晰、且不阻塞 Tokio 异步工作线程。

use std::fs;
use std::path::Path;

use mail_core::{
    AccountId, AccountSummary, AttachmentMeta, EmailAddress, Folder, FolderPath, IdempotencyKey,
    MailError, MessageDetail, MessageFlag, MessageId, MessageSummary, MessageUid, ModSeq, OutboxId,
    OutboxStatus, OutgoingMessage, ProtocolKind, SpecialUse, SyncCursor, UidValidity,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::migrations::run_migrations;
use crate::outbox::{OutboxRecord, decode_status, encode_status, validate_transition};

/// 每个账号默认保留正文缓存的最新邮件数量上限（仅保留元数据，控制磁盘占用）。
pub const DEFAULT_BODY_CACHE_LIMIT: u32 = 400;

/// 本地 SQLite 存储引擎（单连接独占）。
pub struct MailStore {
    conn: Connection,
}

impl MailStore {
    /// 打开磁盘上的 SQLite 数据库并完成初始化（自动建目录、开启 WAL、执行迁移）。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MailError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| MailError::StorageError {
                reason: format!(
                    "failed to create db directory `{}`: {err}",
                    parent.display()
                ),
            })?;
        }

        let mut conn = Connection::open(path).map_err(|err| storage_err("open db", err))?;
        configure_connection(&conn, true)?;
        run_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// 打开内存 SQLite 数据库（主要用于单元测试与集成测试，测试结束即销毁）。
    pub fn open_in_memory() -> Result<Self, MailError> {
        let mut conn =
            Connection::open_in_memory().map_err(|err| storage_err("open memory", err))?;
        configure_connection(&conn, false)?;
        run_migrations(&mut conn)?;
        Ok(Self { conn })
    }

    /// 返回当前数据库 Schema 版本号（即 `PRAGMA user_version`）。
    pub fn schema_version(&self) -> Result<u32, MailError> {
        self.conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|err| storage_err("read user_version", err))
    }

    /// 返回当前 `journal_mode`（磁盘库应为 `"wal"`）。
    pub fn journal_mode(&self) -> Result<String, MailError> {
        self.conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .map_err(|err| storage_err("read journal_mode", err))
    }

    /// 新增或更新账号摘要信息。
    pub fn upsert_account(&self, account: &AccountSummary) -> Result<(), MailError> {
        let email_json = to_json(&account.email, "account.email")?;
        let protocol = enum_to_sql_str(&account.protocol, "account.protocol")?;
        self.conn
            .execute(
                "INSERT INTO accounts (id, display_name, email_json, protocol)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                     display_name = excluded.display_name,
                     email_json   = excluded.email_json,
                     protocol     = excluded.protocol",
                params![
                    account.id.as_str(),
                    account.display_name,
                    email_json,
                    protocol
                ],
            )
            .map_err(|err| storage_err("upsert_account", err))?;
        Ok(())
    }

    /// 按账号 ID 查询账号摘要。
    pub fn get_account(&self, id: &AccountId) -> Result<Option<AccountSummary>, MailError> {
        self.conn
            .query_row(
                "SELECT id, display_name, email_json, protocol FROM accounts WHERE id = ?1",
                params![id.as_str()],
                row_to_account,
            )
            .optional()
            .map_err(|err| storage_err("get_account", err))?
            .transpose()
    }

    /// 列出全部已保存账号（按 ID 字典序排列）。
    pub fn list_accounts(&self) -> Result<Vec<AccountSummary>, MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, display_name, email_json, protocol FROM accounts ORDER BY id")
            .map_err(|err| storage_err("prepare list_accounts", err))?;
        let rows = stmt
            .query_map([], row_to_account)
            .map_err(|err| storage_err("query list_accounts", err))?;
        collect_decoded_rows(rows, "list_accounts")
    }

    /// 删除指定账号及其级联的文件夹、游标、邮件缓存、FTS5 索引与 Outbox 记录。
    pub fn delete_account(&self, id: &AccountId) -> Result<bool, MailError> {
        let affected = self
            .conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id.as_str()])
            .map_err(|err| storage_err("delete_account", err))?;
        Ok(affected > 0)
    }

    /// 新增或更新指定账号下的文件夹元信息。
    pub fn upsert_folder(&self, account_id: &AccountId, folder: &Folder) -> Result<(), MailError> {
        let special_use = folder
            .special_use
            .as_ref()
            .map(|v| enum_to_sql_str(v, "folder.special_use"))
            .transpose()?;
        let delimiter = folder.delimiter.map(|ch| ch.to_string());
        let unread_count = folder.unread_count.map(i64::from);
        let total_count = folder.total_count.map(i64::from);

        self.conn
            .execute(
                "INSERT INTO folders
                     (account_id, path, name, special_use, delimiter, selectable, unread_count, total_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(account_id, path) DO UPDATE SET
                     name         = excluded.name,
                     special_use  = excluded.special_use,
                     delimiter    = excluded.delimiter,
                     selectable   = excluded.selectable,
                     unread_count = excluded.unread_count,
                     total_count  = excluded.total_count",
                params![
                    account_id.as_str(),
                    folder.path.as_str(),
                    folder.name,
                    special_use,
                    delimiter,
                    i64::from(folder.selectable),
                    unread_count,
                    total_count,
                ],
            )
            .map_err(|err| storage_err("upsert_folder", err))?;
        Ok(())
    }

    /// 列出指定账号下的全部文件夹（按路径排序）。
    pub fn list_folders(&self, account_id: &AccountId) -> Result<Vec<Folder>, MailError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT path, name, special_use, delimiter, selectable, unread_count, total_count
                 FROM folders WHERE account_id = ?1 ORDER BY path",
            )
            .map_err(|err| storage_err("prepare list_folders", err))?;
        let rows = stmt
            .query_map(params![account_id.as_str()], row_to_folder)
            .map_err(|err| storage_err("query list_folders", err))?;
        collect_decoded_rows(rows, "list_folders")
    }

    /// 保存或更新目录增量同步游标。
    pub fn upsert_sync_cursor(
        &self,
        account_id: &AccountId,
        cursor: &SyncCursor,
    ) -> Result<(), MailError> {
        let highest_modseq = cursor
            .highest_modseq
            .map(|m| i64::try_from(m.get()))
            .transpose()
            .map_err(|_| MailError::InvalidInput {
                field: "highest_modseq",
                reason: "exceeds SQLite signed 64-bit integer range".to_owned(),
            })?;

        self.conn
            .execute(
                "INSERT INTO sync_cursors
                     (account_id, folder_path, uid_validity, uid_next, highest_modseq)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account_id, folder_path) DO UPDATE SET
                     uid_validity   = excluded.uid_validity,
                     uid_next       = excluded.uid_next,
                     highest_modseq = excluded.highest_modseq",
                params![
                    account_id.as_str(),
                    cursor.folder.as_str(),
                    i64::from(cursor.uid_validity.get()),
                    i64::from(cursor.uid_next.get()),
                    highest_modseq,
                ],
            )
            .map_err(|err| storage_err("upsert_sync_cursor", err))?;
        Ok(())
    }

    /// 读取指定目录的同步游标。
    pub fn get_sync_cursor(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
    ) -> Result<Option<SyncCursor>, MailError> {
        self.conn
            .query_row(
                "SELECT folder_path, uid_validity, uid_next, highest_modseq
                 FROM sync_cursors WHERE account_id = ?1 AND folder_path = ?2",
                params![account_id.as_str(), folder.as_str()],
                row_to_sync_cursor,
            )
            .optional()
            .map_err(|err| storage_err("get_sync_cursor", err))?
            .transpose()
    }

    /// 清空某个目录下的全部缓存邮件（如远端 `UIDVALIDITY` 发生变化时重建索引）。
    ///
    /// SQLite 的 `AFTER DELETE` 触发器会自动同步删除 `messages_fts` 中对应条目。
    pub fn clear_folder_messages(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
    ) -> Result<u64, MailError> {
        let deleted = self
            .conn
            .execute(
                "DELETE FROM messages WHERE account_id = ?1 AND folder_path = ?2",
                params![account_id.as_str(), folder.as_str()],
            )
            .map_err(|err| storage_err("clear_folder_messages", err))?;
        u64::try_from(deleted).map_err(|_| MailError::StorageError {
            reason: "deleted row count overflow".to_owned(),
        })
    }

    /// 新增或更新一封完整邮件（自动触发 FTS5 全文索引同步）。
    pub fn upsert_message(
        &self,
        account_id: &AccountId,
        detail: &MessageDetail,
    ) -> Result<(), MailError> {
        let s = &detail.summary;
        let from_json = to_json(&s.from, "message.from")?;
        let to_json_str = to_json(&s.to, "message.to")?;
        let cc_json = to_json(&detail.cc, "message.cc")?;
        let flags_json = to_json(&s.flags, "message.flags")?;
        let refs_json = to_json(&detail.references, "message.references")?;
        let attachments_json = to_json(&detail.attachments, "message.attachments")?;
        let date_str = s.date.map(format_datetime).transpose()?;
        let size_bytes = i64::try_from(s.size_bytes).map_err(|_| MailError::InvalidInput {
            field: "message.size_bytes",
            reason: "exceeds SQLite signed 64-bit integer range".to_owned(),
        })?;

        self.conn
            .execute(
                "INSERT INTO messages (
                     account_id, folder_path, uid, message_id, subject,
                     from_json, to_json, cc_json, date_rfc3339, flags_json,
                     has_attachments, size_bytes, preview, in_reply_to,
                     references_json, text_body, html_body, attachments_json
                 ) VALUES (
                     ?1, ?2, ?3, ?4, ?5,
                     ?6, ?7, ?8, ?9, ?10,
                     ?11, ?12, ?13, ?14,
                     ?15, ?16, ?17, ?18
                 )
                 ON CONFLICT(account_id, folder_path, uid) DO UPDATE SET
                     message_id       = excluded.message_id,
                     subject          = excluded.subject,
                     from_json        = excluded.from_json,
                     to_json          = excluded.to_json,
                     cc_json          = excluded.cc_json,
                     date_rfc3339     = excluded.date_rfc3339,
                     flags_json       = excluded.flags_json,
                     has_attachments  = excluded.has_attachments,
                     size_bytes       = excluded.size_bytes,
                     preview          = excluded.preview,
                     in_reply_to      = excluded.in_reply_to,
                     references_json  = excluded.references_json,
                     text_body        = excluded.text_body,
                     html_body        = excluded.html_body,
                     attachments_json = excluded.attachments_json",
                params![
                    account_id.as_str(),
                    s.folder.as_str(),
                    i64::from(s.uid.get()),
                    s.message_id.as_ref().map(MessageId::as_str),
                    s.subject,
                    from_json,
                    to_json_str,
                    cc_json,
                    date_str,
                    flags_json,
                    i64::from(s.has_attachments),
                    size_bytes,
                    s.preview,
                    detail.in_reply_to.as_ref().map(MessageId::as_str),
                    refs_json,
                    detail.text_body,
                    detail.html_body,
                    attachments_json,
                ],
            )
            .map_err(|err| storage_err("upsert_message", err))?;

        if detail.text_body.is_some() || detail.html_body.is_some() {
            let _ = self.prune_old_bodies(account_id, DEFAULT_BODY_CACHE_LIMIT);
        }
        Ok(())
    }

    /// 局部更新本地缓存邮件的 `Seen` / `Flagged` 标记，返回更新后的完整标记列表。
    pub fn update_message_flags(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
        uid: MessageUid,
        seen: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<Option<Vec<MessageFlag>>, MailError> {
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT flags_json FROM messages
                 WHERE account_id = ?1 AND folder_path = ?2 AND uid = ?3",
                params![account_id.as_str(), folder.as_str(), i64::from(uid.get())],
                |row| row.get(0),
            )
            .optional()
            .map_err(|err| storage_err("select flags_json", err))?;
        let Some(raw) = existing else {
            return Ok(None);
        };
        let mut flags: Vec<MessageFlag> = from_json(&raw, "message.flags")?;
        if let Some(is_seen) = seen {
            flags.retain(|f| !matches!(f, MessageFlag::Seen));
            if is_seen {
                flags.push(MessageFlag::Seen);
            }
        }
        if let Some(is_flagged) = flagged {
            flags.retain(|f| !matches!(f, MessageFlag::Flagged));
            if is_flagged {
                flags.push(MessageFlag::Flagged);
            }
        }
        let next_json = to_json(&flags, "message.flags")?;
        self.conn
            .execute(
                "UPDATE messages SET flags_json = ?4
                 WHERE account_id = ?1 AND folder_path = ?2 AND uid = ?3",
                params![
                    account_id.as_str(),
                    folder.as_str(),
                    i64::from(uid.get()),
                    next_json
                ],
            )
            .map_err(|err| storage_err("update_message_flags", err))?;
        Ok(Some(flags))
    }

    /// 清理指定账号超出 `keep_latest` 条的旧邮件正文（保留发件人/主题等轻量摘要）。
    pub fn prune_old_bodies(
        &self,
        account_id: &AccountId,
        keep_latest: u32,
    ) -> Result<u64, MailError> {
        let updated = self
            .conn
            .execute(
                "UPDATE messages
                 SET text_body = NULL, html_body = NULL
                 WHERE account_id = ?1
                   AND (text_body IS NOT NULL OR html_body IS NOT NULL)
                   AND id NOT IN (
                       SELECT id FROM messages
                       WHERE account_id = ?1
                         AND (text_body IS NOT NULL OR html_body IS NOT NULL)
                       ORDER BY id DESC
                       LIMIT ?2
                   )",
                params![account_id.as_str(), i64::from(keep_latest)],
            )
            .map_err(|err| storage_err("prune_old_bodies", err))?;
        u64::try_from(updated).map_err(|_| MailError::StorageError {
            reason: "pruned row count overflow".to_owned(),
        })
    }

    /// 从本地缓存删除单封邮件（自动通过触发器同步 FTS5 索引）。
    pub fn delete_message(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<bool, MailError> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM messages
                 WHERE account_id = ?1 AND folder_path = ?2 AND uid = ?3",
                params![account_id.as_str(), folder.as_str(), i64::from(uid.get())],
            )
            .map_err(|err| storage_err("delete_message", err))?;
        Ok(affected > 0)
    }

    /// 按 UID 倒序分页列出指定目录下的邮件摘要。
    pub fn list_messages(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT folder_path, uid, message_id, subject, from_json, to_json,
                        date_rfc3339, flags_json, has_attachments, size_bytes, preview
                 FROM messages
                 WHERE account_id = ?1 AND folder_path = ?2
                 ORDER BY uid DESC
                 LIMIT ?3 OFFSET ?4",
            )
            .map_err(|err| storage_err("prepare list_messages", err))?;
        let rows = stmt
            .query_map(
                params![
                    account_id.as_str(),
                    folder.as_str(),
                    i64::from(limit),
                    i64::from(offset)
                ],
                row_to_message_summary,
            )
            .map_err(|err| storage_err("query list_messages", err))?;
        collect_decoded_rows(rows, "list_messages")
    }

    /// 批量写入或刷新邮件摘要元数据（不会覆盖已缓存的正文、附件、抄送或引用头）。
    pub fn upsert_message_summaries(
        &self,
        account_id: &AccountId,
        summaries: &[MessageSummary],
    ) -> Result<(), MailError> {
        if summaries.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|err| storage_err("begin upsert_message_summaries tx", err))?;
        {
            let mut ensure_folder = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO folders (
                         account_id, path, name, special_use, delimiter, selectable
                     ) VALUES (?1, ?2, ?2, NULL, NULL, 1)",
                )
                .map_err(|err| storage_err("prepare ensure_folder", err))?;
            let mut upsert = tx
                .prepare_cached(
                    "INSERT INTO messages (
                         account_id, folder_path, uid, message_id, subject,
                         from_json, to_json, cc_json, date_rfc3339, flags_json,
                         has_attachments, size_bytes, preview, in_reply_to,
                         references_json, text_body, html_body, attachments_json
                     ) VALUES (
                         ?1, ?2, ?3, ?4, ?5,
                         ?6, ?7, '[]', ?8, ?9,
                         ?10, ?11, ?12, NULL,
                         '[]', NULL, NULL, '[]'
                     )
                     ON CONFLICT(account_id, folder_path, uid) DO UPDATE SET
                         message_id      = COALESCE(excluded.message_id, messages.message_id),
                         subject         = excluded.subject,
                         from_json       = excluded.from_json,
                         to_json         = excluded.to_json,
                         date_rfc3339    = excluded.date_rfc3339,
                         flags_json      = excluded.flags_json,
                         has_attachments = MAX(messages.has_attachments, excluded.has_attachments),
                         size_bytes      = excluded.size_bytes,
                         preview         = COALESCE(excluded.preview, messages.preview)",
                )
                .map_err(|err| storage_err("prepare upsert_message_summaries", err))?;

            for s in summaries {
                let from_json = to_json(&s.from, "message.from")?;
                let to_json_str = to_json(&s.to, "message.to")?;
                let flags_json = to_json(&s.flags, "message.flags")?;
                let date_str = s.date.map(format_datetime).transpose()?;
                let size_bytes =
                    i64::try_from(s.size_bytes).map_err(|_| MailError::InvalidInput {
                        field: "message.size_bytes",
                        reason: "exceeds SQLite signed 64-bit integer range".to_owned(),
                    })?;

                ensure_folder
                    .execute(params![account_id.as_str(), s.folder.as_str()])
                    .map_err(|err| storage_err("ensure_folder", err))?;
                upsert
                    .execute(params![
                        account_id.as_str(),
                        s.folder.as_str(),
                        i64::from(s.uid.get()),
                        s.message_id.as_ref().map(MessageId::as_str),
                        s.subject,
                        from_json,
                        to_json_str,
                        date_str,
                        flags_json,
                        i64::from(s.has_attachments),
                        size_bytes,
                        s.preview,
                    ])
                    .map_err(|err| storage_err("upsert_message_summary", err))?;
            }
        }
        tx.commit()
            .map_err(|err| storage_err("commit upsert_message_summaries tx", err))
    }

    /// 读取单封缓存邮件的完整详情。
    pub fn get_message(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<Option<MessageDetail>, MailError> {
        self.conn
            .query_row(
                "SELECT folder_path, uid, message_id, subject, from_json, to_json,
                        date_rfc3339, flags_json, has_attachments, size_bytes, preview,
                        cc_json, in_reply_to, references_json, text_body, html_body, attachments_json
                 FROM messages
                 WHERE account_id = ?1 AND folder_path = ?2 AND uid = ?3",
                params![account_id.as_str(), folder.as_str(), i64::from(uid.get())],
                row_to_message_detail,
            )
            .optional()
            .map_err(|err| storage_err("get_message", err))?
            .transpose()
    }

    /// 读取单封缓存邮件详情；若当前目录行仅有摘要但同账号其他目录存在相同 `message_id` 的正文，则直接复用。
    pub fn get_message_with_body_fallback(
        &self,
        account_id: &AccountId,
        folder: &FolderPath,
        uid: MessageUid,
    ) -> Result<Option<MessageDetail>, MailError> {
        let Some(mut detail) = self.get_message(account_id, folder, uid)? else {
            return Ok(None);
        };
        if detail.text_body.is_some() || detail.html_body.is_some() {
            return Ok(Some(detail));
        }
        let Some(ref mid) = detail.summary.message_id else {
            return Ok(Some(detail));
        };

        let sibling = self
            .conn
            .query_row(
                "SELECT cc_json, in_reply_to, references_json, text_body, html_body, attachments_json, preview
                 FROM messages
                 WHERE account_id = ?1 AND message_id = ?2
                   AND (text_body IS NOT NULL OR html_body IS NOT NULL)
                 ORDER BY id DESC
                 LIMIT 1",
                params![account_id.as_str(), mid.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|err| storage_err("get_message sibling body fallback", err))?;

        if let Some((
            cc_json,
            in_reply_to_raw,
            refs_json,
            text_body,
            html_body,
            attachments_json,
            preview,
        )) = sibling
        {
            detail.cc = from_json(&cc_json, "message.cc")?;
            detail.in_reply_to = in_reply_to_raw.map(MessageId::new).transpose()?;
            detail.references = from_json(&refs_json, "message.references")?;
            detail.text_body = text_body;
            detail.html_body = html_body;
            detail.attachments = from_json(&attachments_json, "message.attachments")?;
            if detail.summary.preview.is_none() {
                detail.summary.preview = preview;
            }
            detail.summary.has_attachments |= !detail.attachments.is_empty();
        }
        Ok(Some(detail))
    }

    /// 使用 FTS5 `bm25()` 相关性排序检索指定账号下的邮件。
    ///
    /// - 空白查询或非法 FTS5 语法会映射为 [`MailError::InvalidInput`]；
    /// - 命中结果按相关性得分升序（`bm25` 越小越相关）再按 UID 倒序返回。
    pub fn search_messages(
        &self,
        account_id: &AccountId,
        query: &str,
        limit: u32,
    ) -> Result<Vec<MessageSummary>, MailError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(MailError::InvalidInput {
                field: "query",
                reason: "search query must not be empty".to_owned(),
            });
        }

        if trimmed.chars().count() < 3 {
            // FTS5 `trigram` 仅索引 >=3 字符片段；1~2 字符短词（如中文“提醒”、“密码”）走转义 LIKE 兜底。
            let escaped = trimmed
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pattern = format!("%{escaped}%");
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT folder_path, uid, message_id, subject, from_json, to_json,
                            date_rfc3339, flags_json, has_attachments, size_bytes, preview
                     FROM messages
                     WHERE account_id = ?1
                       AND (subject LIKE ?2 ESCAPE '\\'
                            OR from_json LIKE ?2 ESCAPE '\\'
                            OR to_json LIKE ?2 ESCAPE '\\'
                            OR COALESCE(text_body, '') LIKE ?2 ESCAPE '\\')
                     ORDER BY uid DESC
                     LIMIT ?3",
                )
                .map_err(|err| storage_err("prepare short search_messages", err))?;
            let rows = stmt
                .query_map(
                    params![account_id.as_str(), pattern, i64::from(limit)],
                    row_to_message_summary,
                )
                .map_err(|err| storage_err("short search_messages", err))?;
            return collect_decoded_rows(rows, "short search_messages");
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT m.folder_path, m.uid, m.message_id, m.subject, m.from_json, m.to_json,
                        m.date_rfc3339, m.flags_json, m.has_attachments, m.size_bytes, m.preview
                 FROM messages_fts f
                 JOIN messages m ON m.id = f.rowid
                 WHERE m.account_id = ?1 AND messages_fts MATCH ?2
                 ORDER BY bm25(messages_fts), m.uid DESC
                 LIMIT ?3",
            )
            .map_err(|err| storage_err("prepare search_messages", err))?;

        let rows = stmt
            .query_map(
                params![account_id.as_str(), trimmed, i64::from(limit)],
                row_to_message_summary,
            )
            .map_err(|err| match err {
                // FTS5 语法错误（如未闭合引号）属于用户输入问题，直接返回 InvalidInput。
                rusqlite::Error::SqliteFailure(_, Some(ref msg)) if msg.contains("fts5") => {
                    MailError::InvalidInput {
                        field: "query",
                        reason: msg.clone(),
                    }
                }
                other => storage_err("search_messages", other),
            })?;
        collect_decoded_rows(rows, "search_messages")
    }

    /// 幂等地将一条发信任务写入 Outbox 队列（事务保护）。
    ///
    /// - 若 `(account_id, idempotency_key)` 不存在：插入新记录（初始状态 `Queued`）。
    /// - 若已存在且**载荷完全一致**：直接返回原记录，实现安全幂等重试。
    /// - 若已存在但**载荷不同**：返回 [`MailError::Conflict`]，防止调用方误复用幂等键。
    pub fn enqueue_outbox(
        &mut self,
        account_id: &AccountId,
        idempotency_key: &IdempotencyKey,
        message: &OutgoingMessage,
    ) -> Result<OutboxRecord, MailError> {
        let payload_json = to_json(message, "outbox.message")?;
        let tx = self
            .conn
            .transaction()
            .map_err(|err| storage_err("begin enqueue_outbox tx", err))?;

        // 先查是否已有同账号同幂等键的记录。
        let existing = tx
            .query_row(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox
                 WHERE account_id = ?1 AND idempotency_key = ?2",
                params![account_id.as_str(), idempotency_key.as_str()],
                |row| {
                    let stored_payload: String = row.get(3)?;
                    Ok((stored_payload, row_to_outbox(row)?))
                },
            )
            .optional()
            .map_err(|err| storage_err("query existing outbox", err))?;

        if let Some((stored_payload, record_res)) = existing {
            let record = record_res?;
            if stored_payload == payload_json {
                return Ok(record);
            }
            return Err(MailError::Conflict {
                reason: format!(
                    "idempotency_key `{idempotency_key}` already used with a different message payload"
                ),
            });
        }

        let now = format_datetime(OffsetDateTime::now_utc())?;
        let (state, fail_reason, retryable) = encode_status(&OutboxStatus::Queued);
        tx.execute(
            "INSERT INTO outbox (
                 account_id, idempotency_key, payload_json, state,
                 fail_reason, retryable, attempts, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?7)",
            params![
                account_id.as_str(),
                idempotency_key.as_str(),
                payload_json,
                state,
                fail_reason,
                retryable,
                now,
            ],
        )
        .map_err(|err| storage_err("insert outbox", err))?;

        let new_id = tx.last_insert_rowid();
        let record = tx
            .query_row(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox WHERE id = ?1",
                params![new_id],
                row_to_outbox,
            )
            .map_err(|err| storage_err("reload outbox", err))??;

        tx.commit()
            .map_err(|err| storage_err("commit enqueue_outbox tx", err))?;
        Ok(record)
    }

    /// 按状态机规则推进一条 Outbox 任务的状态（事务保护）。
    ///
    /// 进入 [`OutboxStatus::Sending`] 时自动把 `attempts` 加 1；
    /// 非法流转（例如 `Sent -> Sending`）会立即返回 [`MailError::Conflict`]。
    pub fn transition_outbox_status(
        &mut self,
        id: OutboxId,
        next: &OutboxStatus,
    ) -> Result<OutboxRecord, MailError> {
        let tx = self
            .conn
            .transaction()
            .map_err(|err| storage_err("begin transition_outbox tx", err))?;

        let current = tx
            .query_row(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox WHERE id = ?1",
                params![id.get()],
                row_to_outbox,
            )
            .optional()
            .map_err(|err| storage_err("load outbox for transition", err))?
            .transpose()?
            .ok_or_else(|| MailError::Conflict {
                reason: format!("outbox record not found: {id}"),
            })?;

        // 状态机护栏：任何违背幂等铁律的回退都会在这里被拦下。
        validate_transition(&current.status, next)?;

        let (state, fail_reason, retryable) = encode_status(next);
        let inc_attempts = i64::from(matches!(next, OutboxStatus::Sending));
        let now = format_datetime(OffsetDateTime::now_utc())?;

        tx.execute(
            "UPDATE outbox
             SET state       = ?1,
                 fail_reason = ?2,
                 retryable   = ?3,
                 attempts    = attempts + ?4,
                 updated_at  = ?5
             WHERE id = ?6",
            params![state, fail_reason, retryable, inc_attempts, now, id.get()],
        )
        .map_err(|err| storage_err("update outbox status", err))?;

        let updated = tx
            .query_row(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox WHERE id = ?1",
                params![id.get()],
                row_to_outbox,
            )
            .map_err(|err| storage_err("reload updated outbox", err))??;

        tx.commit()
            .map_err(|err| storage_err("commit transition_outbox tx", err))?;
        Ok(updated)
    }

    /// 按主键查询单条 Outbox 任务。
    pub fn get_outbox(&self, id: OutboxId) -> Result<Option<OutboxRecord>, MailError> {
        self.conn
            .query_row(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox WHERE id = ?1",
                params![id.get()],
                row_to_outbox,
            )
            .optional()
            .map_err(|err| storage_err("get_outbox", err))?
            .transpose()
    }

    /// 列出所有尚未到达终态、需要 Worker 继续推进的 Outbox 任务。
    ///
    /// 包含 `queued`、`sending`、`sent`（等待归档至 `Sent` 目录）和可重试的 `failed`。
    pub fn list_pending_outbox(&self, limit: u32) -> Result<Vec<OutboxRecord>, MailError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox
                 WHERE state IN ('queued', 'sending', 'sent')
                    OR (state = 'failed' AND retryable = 1)
                 ORDER BY id ASC
                 LIMIT ?1",
            )
            .map_err(|err| storage_err("prepare list_pending_outbox", err))?;
        let rows = stmt
            .query_map(params![i64::from(limit)], row_to_outbox)
            .map_err(|err| storage_err("query list_pending_outbox", err))?;
        collect_decoded_rows(rows, "list_pending_outbox")
    }

    /// 列出 Outbox 发信记录（`pending_only` 为 `true` 时仅返回待处理记录，否则按倒序返回最近记录）。
    pub fn list_outbox(
        &self,
        pending_only: bool,
        limit: u32,
    ) -> Result<Vec<OutboxRecord>, MailError> {
        if pending_only {
            return self.list_pending_outbox(limit);
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, account_id, idempotency_key, payload_json, state, fail_reason,
                        retryable, attempts, created_at, updated_at
                 FROM outbox
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(|err| storage_err("prepare list_outbox", err))?;
        let rows = stmt
            .query_map(params![i64::from(limit)], row_to_outbox)
            .map_err(|err| storage_err("query list_outbox", err))?;
        collect_decoded_rows(rows, "list_outbox")
    }
}

/// 统一配置 SQLite 连接级 PRAGMA 参数。
///
/// - `WAL` 模式允许读/写并发不互相阻塞（磁盘数据库启用；内存库无 WAL 概念）；
/// - `synchronous = NORMAL` 在 WAL 下兼顾高吞吐与掉电一致性；
/// - `foreign_keys = ON` 强制开启外键与 `ON DELETE CASCADE`（SQLite 默认关闭！）；
/// - `busy_timeout = 5000` 遭遇瞬时锁冲突时自动等待最多 5 秒，避免立刻报错。
fn configure_connection(conn: &Connection, enable_wal: bool) -> Result<(), MailError> {
    if enable_wal {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|err| storage_err("pragma journal_mode=WAL", err))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|err| storage_err("pragma synchronous=NORMAL", err))?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|err| storage_err("pragma foreign_keys=ON", err))?;
    conn.pragma_update(None, "busy_timeout", 5000_i64)
        .map_err(|err| storage_err("pragma busy_timeout", err))?;
    Ok(())
}

/// 将 `query_map` 返回的双层 `Result<Result<T, MailError>, rusqlite::Error>` 拍平收集。
fn collect_decoded_rows<T>(
    rows: impl Iterator<Item = rusqlite::Result<Result<T, MailError>>>,
    op: &str,
) -> Result<Vec<T>, MailError> {
    let mut out = Vec::new();
    for item in rows {
        let decoded = item.map_err(|err| storage_err(op, err))??;
        out.push(decoded);
    }
    Ok(out)
}

/// 将数据库行解码为 [`AccountSummary`]。
fn row_to_account(row: &Row<'_>) -> rusqlite::Result<Result<AccountSummary, MailError>> {
    let id_raw: String = row.get(0)?;
    let display_name: String = row.get(1)?;
    let email_json: String = row.get(2)?;
    let protocol_raw: String = row.get(3)?;
    Ok((|| {
        let id = AccountId::new(id_raw)?;
        let email: EmailAddress = from_json(&email_json, "account.email")?;
        let protocol: ProtocolKind = sql_str_to_enum(&protocol_raw, "account.protocol")?;
        Ok(AccountSummary {
            id,
            display_name,
            email,
            protocol,
        })
    })())
}

/// 将数据库行解码为 [`Folder`]。
fn row_to_folder(row: &Row<'_>) -> rusqlite::Result<Result<Folder, MailError>> {
    let path_raw: String = row.get(0)?;
    let name: String = row.get(1)?;
    let special_use_raw: Option<String> = row.get(2)?;
    let delimiter_raw: Option<String> = row.get(3)?;
    let selectable_raw: i64 = row.get(4)?;
    let unread_raw: Option<i64> = row.get(5)?;
    let total_raw: Option<i64> = row.get(6)?;
    Ok((|| {
        let path = FolderPath::new(path_raw)?;
        let special_use: Option<SpecialUse> = special_use_raw
            .as_deref()
            .map(|s| sql_str_to_enum(s, "folder.special_use"))
            .transpose()?;
        let delimiter = delimiter_raw.and_then(|s| s.chars().next());
        let unread_count = unread_raw.map(i64_to_u32).transpose()?;
        let total_count = total_raw.map(i64_to_u32).transpose()?;
        Ok(Folder {
            path,
            name,
            special_use,
            delimiter,
            selectable: selectable_raw != 0,
            unread_count,
            total_count,
        })
    })())
}

/// 将数据库行解码为 [`SyncCursor`]。
fn row_to_sync_cursor(row: &Row<'_>) -> rusqlite::Result<Result<SyncCursor, MailError>> {
    let folder_raw: String = row.get(0)?;
    let uid_validity_raw: i64 = row.get(1)?;
    let uid_next_raw: i64 = row.get(2)?;
    let highest_modseq_raw: Option<i64> = row.get(3)?;
    Ok((|| {
        let folder = FolderPath::new(folder_raw)?;
        let uid_validity = UidValidity::new(i64_to_u32(uid_validity_raw)?)?;
        let uid_next = MessageUid::new(i64_to_u32(uid_next_raw)?)?;
        let highest_modseq = highest_modseq_raw
            .map(|v| {
                u64::try_from(v)
                    .map(ModSeq::new)
                    .map_err(|_| MailError::StorageError {
                        reason: format!("negative highest_modseq in database: {v}"),
                    })
            })
            .transpose()?;
        Ok(SyncCursor {
            folder,
            uid_validity,
            uid_next,
            highest_modseq,
        })
    })())
}

/// 将数据库行解码为 [`MessageSummary`]。
fn row_to_message_summary(row: &Row<'_>) -> rusqlite::Result<Result<MessageSummary, MailError>> {
    let folder_raw: String = row.get(0)?;
    let uid_raw: i64 = row.get(1)?;
    let message_id_raw: Option<String> = row.get(2)?;
    let subject: String = row.get(3)?;
    let from_json_str: String = row.get(4)?;
    let to_json_str: String = row.get(5)?;
    let date_raw: Option<String> = row.get(6)?;
    let flags_json: String = row.get(7)?;
    let has_attachments_raw: i64 = row.get(8)?;
    let size_bytes_raw: i64 = row.get(9)?;
    let preview: Option<String> = row.get(10)?;

    Ok((|| {
        let folder = FolderPath::new(folder_raw)?;
        let uid = MessageUid::new(i64_to_u32(uid_raw)?)?;
        let message_id = message_id_raw.map(MessageId::new).transpose()?;
        let from: Vec<EmailAddress> = from_json(&from_json_str, "message.from")?;
        let to: Vec<EmailAddress> = from_json(&to_json_str, "message.to")?;
        let date = date_raw.as_deref().map(parse_datetime).transpose()?;
        let flags: Vec<MessageFlag> = from_json(&flags_json, "message.flags")?;
        let size_bytes = u64::try_from(size_bytes_raw).map_err(|_| MailError::StorageError {
            reason: format!("negative size_bytes in database: {size_bytes_raw}"),
        })?;
        Ok(MessageSummary {
            folder,
            uid,
            message_id,
            subject,
            from,
            to,
            date,
            flags,
            has_attachments: has_attachments_raw != 0,
            size_bytes,
            preview,
        })
    })())
}

/// 将数据库行解码为 [`MessageDetail`]（复用 [`row_to_message_summary`] 读取前 11 列）。
fn row_to_message_detail(row: &Row<'_>) -> rusqlite::Result<Result<MessageDetail, MailError>> {
    let summary_res = row_to_message_summary(row)?;
    let cc_json: String = row.get(11)?;
    let in_reply_to_raw: Option<String> = row.get(12)?;
    let refs_json: String = row.get(13)?;
    let text_body: Option<String> = row.get(14)?;
    let html_body: Option<String> = row.get(15)?;
    let attachments_json: String = row.get(16)?;

    Ok((|| {
        let summary = summary_res?;
        let cc: Vec<EmailAddress> = from_json(&cc_json, "message.cc")?;
        let in_reply_to = in_reply_to_raw.map(MessageId::new).transpose()?;
        let references: Vec<MessageId> = from_json(&refs_json, "message.references")?;
        let attachments: Vec<AttachmentMeta> = from_json(&attachments_json, "message.attachments")?;
        Ok(MessageDetail {
            summary,
            cc,
            in_reply_to,
            references,
            text_body,
            html_body,
            attachments,
        })
    })())
}

/// 将数据库行解码为 [`OutboxRecord`]。
fn row_to_outbox(row: &Row<'_>) -> rusqlite::Result<Result<OutboxRecord, MailError>> {
    let id_raw: i64 = row.get(0)?;
    let account_raw: String = row.get(1)?;
    let key_raw: String = row.get(2)?;
    let payload_json: String = row.get(3)?;
    let state: String = row.get(4)?;
    let fail_reason: Option<String> = row.get(5)?;
    let retryable: Option<i64> = row.get(6)?;
    let attempts_raw: i64 = row.get(7)?;
    let created_raw: String = row.get(8)?;
    let updated_raw: String = row.get(9)?;

    Ok((|| {
        Ok(OutboxRecord {
            id: OutboxId::new(id_raw),
            account_id: AccountId::new(account_raw)?,
            idempotency_key: IdempotencyKey::new(key_raw)?,
            message: from_json(&payload_json, "outbox.message")?,
            status: decode_status(&state, fail_reason, retryable)?,
            attempts: i64_to_u32(attempts_raw)?,
            created_at: parse_datetime(&created_raw)?,
            updated_at: parse_datetime(&updated_raw)?,
        })
    })())
}

/// 安全地将 SQLite `INTEGER`（有符号 `i64`）转为 `u32`，拒绝负数或溢出值。
fn i64_to_u32(value: i64) -> Result<u32, MailError> {
    u32::try_from(value).map_err(|_| MailError::StorageError {
        reason: format!("integer {value} out of u32 range"),
    })
}

/// 将领域对象序列化为紧凑 JSON 字符串写入 SQLite 列。
fn to_json<T: Serialize>(value: &T, field: &str) -> Result<String, MailError> {
    serde_json::to_string(value).map_err(|err| MailError::StorageError {
        reason: format!("failed to serialize {field}: {err}"),
    })
}

/// 从 SQLite 列反序列化 JSON 字符串（自动触发 Newtype 校验）。
fn from_json<T: DeserializeOwned>(raw: &str, field: &str) -> Result<T, MailError> {
    serde_json::from_str(raw).map_err(|err| MailError::StorageError {
        reason: format!("failed to deserialize {field}: {err}"),
    })
}

/// 复用 `serde` 的 `snake_case` 规则将纯枚举转为数据库 TEXT 值（去掉两端引号）。
fn enum_to_sql_str<T: Serialize>(value: &T, field: &str) -> Result<String, MailError> {
    match serde_json::to_value(value).map_err(|err| MailError::StorageError {
        reason: format!("failed to encode {field}: {err}"),
    })? {
        serde_json::Value::String(s) => Ok(s),
        other => Err(MailError::StorageError {
            reason: format!("expected string encoding for {field}, got {other}"),
        }),
    }
}

/// 将数据库 TEXT 值还原为纯枚举。
fn sql_str_to_enum<T: DeserializeOwned>(raw: &str, field: &str) -> Result<T, MailError> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned())).map_err(|err| {
        MailError::StorageError {
            reason: format!("failed to decode {field} `{raw}`: {err}"),
        }
    })
}

/// 将 `OffsetDateTime` 格式化为 RFC 3339 字符串。
fn format_datetime(dt: OffsetDateTime) -> Result<String, MailError> {
    dt.format(&Rfc3339).map_err(|err| MailError::StorageError {
        reason: format!("failed to format datetime: {err}"),
    })
}

/// 将 RFC 3339 字符串解析回 `OffsetDateTime`。
fn parse_datetime(raw: &str) -> Result<OffsetDateTime, MailError> {
    OffsetDateTime::parse(raw, &Rfc3339).map_err(|err| MailError::StorageError {
        reason: format!("failed to parse datetime `{raw}`: {err}"),
    })
}

/// 将 `rusqlite::Error` 统一包装为 [`MailError::StorageError`]。
#[allow(clippy::needless_pass_by_value)]
fn storage_err(op: &str, err: rusqlite::Error) -> MailError {
    MailError::StorageError {
        reason: format!("{op}: {err}"),
    }
}
