//! RFC 6154 (`SPECIAL-USE`) 特殊用途邮箱目录识别。
//!
//! 不同邮箱厂商对草稿箱/已发送的命名五花八门（`Drafts`、`[Gmail]/Drafts`、`草稿箱`）。
//! 按 RFC 6154 读取服务器 `LIST` 响应里的属性（如 `\Drafts`、`\Sent`），
//! 比硬编码目录名可靠得多；仅在服务器未宣告属性时才做名称兜底。

use async_imap::types::NameAttribute;
use mail_core::{Folder, FolderPath, SpecialUse};

/// 从 IMAP `LIST` 目录属性与路径推断 [`SpecialUse`] 标记。
#[must_use]
pub fn detect_special_use(attrs: &[NameAttribute<'_>], path: &str) -> Option<SpecialUse> {
    for attr in attrs {
        match attr {
            NameAttribute::Drafts => return Some(SpecialUse::Drafts),
            NameAttribute::Sent => return Some(SpecialUse::Sent),
            NameAttribute::Trash => return Some(SpecialUse::Trash),
            NameAttribute::Junk => return Some(SpecialUse::Junk),
            NameAttribute::Archive => return Some(SpecialUse::Archive),
            NameAttribute::All => return Some(SpecialUse::All),
            NameAttribute::Flagged => return Some(SpecialUse::Flagged),
            NameAttribute::Extension(name) => {
                if let Some(matched) = match_special_use_name(name) {
                    return Some(matched);
                }
            }
            _ => {}
        }
    }

    // RFC 3501 规定 `INBOX` 大小写不敏感，且服务器通常不会额外标注 `\Inbox`。
    if path.eq_ignore_ascii_case("INBOX") {
        return Some(SpecialUse::Inbox);
    }
    None
}

/// 在目录列表中定位草稿箱：优先 RFC 6154 `SpecialUse::Drafts`，否则按常见名称兜底。
#[must_use]
pub fn find_drafts_folder(folders: &[Folder]) -> Option<FolderPath> {
    const FALLBACK_NAMES: &[&str] = &["Drafts", "[Gmail]/Drafts", "INBOX.Drafts", "草稿箱"];

    if let Some(folder) = folders
        .iter()
        .find(|f| f.selectable && f.special_use == Some(SpecialUse::Drafts))
    {
        return Some(folder.path.clone());
    }

    folders
        .iter()
        .find(|f| {
            f.selectable
                && FALLBACK_NAMES.iter().any(|name| {
                    f.path.as_str().eq_ignore_ascii_case(name) || f.name.eq_ignore_ascii_case(name)
                })
        })
        .map(|f| f.path.clone())
}

/// 在目录列表中定位已发送箱：优先 RFC 6154 `SpecialUse::Sent`，否则按常见名称兜底。
#[must_use]
pub fn find_sent_folder(folders: &[Folder]) -> Option<FolderPath> {
    const FALLBACK_NAMES: &[&str] = &[
        "Sent",
        "Sent Messages",
        "Sent Items",
        "[Gmail]/Sent Mail",
        "INBOX.Sent",
        "已发送",
    ];

    if let Some(folder) = folders
        .iter()
        .find(|f| f.selectable && f.special_use == Some(SpecialUse::Sent))
    {
        return Some(folder.path.clone());
    }

    folders
        .iter()
        .find(|f| {
            f.selectable
                && FALLBACK_NAMES.iter().any(|name| {
                    f.path.as_str().eq_ignore_ascii_case(name) || f.name.eq_ignore_ascii_case(name)
                })
        })
        .map(|f| f.path.clone())
}

/// 兼容部分旧版服务器把 RFC 6154 属性作为自定义字符串返回的场景。
fn match_special_use_name(raw: &str) -> Option<SpecialUse> {
    let lower = raw.trim_start_matches('\\').to_ascii_lowercase();
    match lower.as_str() {
        "inbox" => Some(SpecialUse::Inbox),
        "drafts" => Some(SpecialUse::Drafts),
        "sent" => Some(SpecialUse::Sent),
        "trash" => Some(SpecialUse::Trash),
        "junk" | "spam" => Some(SpecialUse::Junk),
        "archive" => Some(SpecialUse::Archive),
        "all" => Some(SpecialUse::All),
        "flagged" => Some(SpecialUse::Flagged),
        _ => None,
    }
}
