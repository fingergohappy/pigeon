//! 临时附件上传存储：严格校验 ID 与文件名，发完即删，并定时清理孤儿文件。

use std::collections::HashSet;
use std::collections::hash_map::RandomState;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mail_core::{MailError, OutgoingMessage};
use tracing::{debug, warn};

/// 单个浏览器上传附件最大字节数（25 MiB）。
pub(crate) const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
/// 未被任何待发 Outbox 记录引用的孤儿上传文件存活上限（1 小时）。
pub(crate) const UPLOAD_ORPHAN_TTL: Duration = Duration::from_secs(3600);

static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(1);

/// 清洗外部传入的附件文件名，防路径穿越、控制字符与头注入。
#[must_use]
pub(crate) fn sanitize_filename(raw: &str) -> String {
    let stripped = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = stripped
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\'')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "attachment".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// 校验上传 ID：仅允许 16~64 位 ASCII 十六进制字符，杜绝目录穿越。
#[must_use]
pub(crate) fn is_valid_upload_id(id: &str) -> bool {
    (16..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 生成 32 位小写十六进制随机上传 ID（无额外依赖）。
fn next_upload_id() -> String {
    let seq = UPLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u64(seq);
    h1.write_u128(nanos);
    h1.write_u32(std::process::id());
    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    h2.write_u128(nanos.rotate_left(17));
    format!("{:016x}{:016x}", h1.finish(), h2.finish())
}

/// 基于本地临时目录的附件上传存储。
#[derive(Debug, Clone)]
pub(crate) struct UploadStore {
    dir: PathBuf,
}

impl UploadStore {
    /// 创建上传存储句柄（懒建目录，不提前占盘）。
    #[must_use]
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// 原子创建一个新的临时上传文件（Unix 下目录 `0700`、文件 `0600`）。
    pub(crate) fn create_upload(&self) -> Result<(String, PathBuf, File), MailError> {
        fs::create_dir_all(&self.dir).map_err(|err| {
            MailError::Internal(format!(
                "failed to create upload directory `{}`: {err}",
                self.dir.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }

        for _ in 0..8 {
            let id = next_upload_id();
            let path = self.dir.join(format!("{id}.bin"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&path) {
                Ok(file) => return Ok((id, path, file)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => {
                    return Err(MailError::Internal(format!(
                        "failed to create temp upload file: {err}"
                    )));
                }
            }
        }
        Err(MailError::Internal(
            "failed to allocate unique upload id".to_owned(),
        ))
    }

    /// 将合法的 `upload_id` 解析为磁盘临时文件路径。
    pub(crate) fn resolve_path(&self, upload_id: &str) -> Result<PathBuf, MailError> {
        if !is_valid_upload_id(upload_id) {
            return Err(MailError::InvalidInput {
                field: "upload_id",
                reason: "invalid upload id format".to_owned(),
            });
        }
        let path = self.dir.join(format!("{upload_id}.bin"));
        if !path.is_file() {
            return Err(MailError::InvalidInput {
                field: "upload_id",
                reason: format!("uploaded attachment `{upload_id}` not found or expired"),
            });
        }
        Ok(path)
    }

    /// 删除指定 `upload_id` 对应的临时文件（忽略 `NotFound`）。
    pub(crate) fn delete(&self, upload_id: &str) -> bool {
        if !is_valid_upload_id(upload_id) {
            return false;
        }
        let path = self.dir.join(format!("{upload_id}.bin"));
        match fs::remove_file(&path) {
            Ok(()) => {
                debug!(upload_id, "deleted temp uploaded attachment");
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => {
                warn!(upload_id, error = %err, "failed to delete temp uploaded attachment");
                false
            }
        }
    }

    /// 清理邮件载荷里由上传产生的临时附件（**绝不删除** `upload_id == None` 的本地 CLI 附件）。
    pub(crate) fn cleanup_message_uploads(&self, message: &OutgoingMessage) {
        for att in &message.attachments {
            if let Some(id) = att.upload_id.as_deref() {
                let _ = self.delete(id);
            }
        }
    }

    /// 扫描并删除超时且未被任何待发 Outbox 引用的孤儿上传文件。
    pub(crate) fn purge_orphans(&self, active_ids: &HashSet<String>, max_age: Duration) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(id) = name.strip_suffix(".bin") else {
                continue;
            };
            if !is_valid_upload_id(id) || active_ids.contains(id) {
                continue;
            }
            let expired = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age >= max_age);
            if expired && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        if removed > 0 {
            debug!(removed, "purged orphaned temp upload files");
        }
        removed
    }
}
