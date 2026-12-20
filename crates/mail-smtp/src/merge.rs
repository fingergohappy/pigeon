//! 群发（Mail Merge）模板展开与确定性幂等键生成。

use std::collections::BTreeMap;

use mail_core::{EmailAddress, IdempotencyKey, MailError, OutgoingMessage};
use serde::{Deserialize, Serialize};

/// 群发列表中的单个收件人及其模板变量。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkRecipient {
    /// 收件人邮箱。
    pub email: EmailAddress,
    /// 可选模板变量映射（如 `{"name": "Bob", "company": "Acme"}`）。
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

/// 一条已展开、可直接投入 Outbox 幂等队列的群发任务。
#[derive(Debug, Clone)]
pub struct ExpandedBulkItem {
    /// 确定性幂等键（同一 `batch_id` 重跑时保持完全一致，实现断点续发不重发）。
    pub idempotency_key: IdempotencyKey,
    /// 渲染完成的单人邮件载荷。
    pub message: OutgoingMessage,
}

/// 将 `{{var}}` 占位符替换为变量表中的对应值（未命中变量原样保留）。
#[must_use]
pub fn render_template(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut rendered = template.to_owned();
    for (k, v) in vars {
        let placeholder = format!("{{{{{k}}}}}");
        rendered = rendered.replace(&placeholder, v);
    }
    rendered
}

/// 将群发模板与收件人清单展开为逐人独立邮件。
///
/// 幂等键规则：`<batch_id>:<下标>:<收件人小写邮箱>`。
/// 即使群发中途断网重启，再次使用相同的 `batch_id` 执行也会自动跳过已入队/已发送的收件人。
pub fn expand_mail_merge(
    batch_id: &str,
    subject_template: &str,
    body_template: &str,
    recipients: &[BulkRecipient],
    save_to: Option<&mail_core::FolderPath>,
) -> Result<Vec<ExpandedBulkItem>, MailError> {
    let trimmed_batch = batch_id.trim();
    if trimmed_batch.is_empty() {
        return Err(MailError::InvalidInput {
            field: "batch_id",
            reason: "must not be empty".to_owned(),
        });
    }

    let mut items = Vec::with_capacity(recipients.len());
    for (idx, recipient) in recipients.iter().enumerate() {
        let key_str = format!(
            "{trimmed_batch}:{idx}:{}",
            recipient.email.address().to_ascii_lowercase()
        );
        let idempotency_key = IdempotencyKey::new(key_str)?;
        let message = OutgoingMessage {
            from: None,
            to: vec![recipient.email.clone()],
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: render_template(subject_template, &recipient.vars),
            text_body: Some(render_template(body_template, &recipient.vars)),
            html_body: None,
            in_reply_to: None,
            references: Vec::new(),
            attachments: Vec::new(),
            save_to: save_to.cloned(),
        };
        items.push(ExpandedBulkItem {
            idempotency_key,
            message,
        });
    }
    Ok(items)
}
