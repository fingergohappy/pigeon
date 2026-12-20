//! RFC 3501 §5.1.3 IMAP Modified `UTF-7` 文件夹名解码。
//!
//! 许多传统邮局（如 QQ、163、部分 Exchange/Cyrus 实例）在 `LIST` 响应中会把中文文件夹名
//! 编码为 Modified `UTF-7`（例如 `草稿箱` → `&g0l6P3ux-`，`已发送` → `&XfJT0ZAB-`）。
//! 本模块保留原始 wire 名称用于 `SELECT` / `APPEND` / `MOVE`，仅对展示名和兜底匹配执行解码。

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;

/// 将 IMAP Modified `UTF-7` 字符串解码为 UTF-8 显示名称。
///
/// 规则（RFC 3501 §5.1.3）：
/// - `&-` 解码为字面量 `&`；
/// - `&<modified-base64>-`（其中 `,` 代替标准 Base64 的 `/`）解码为大端 UTF-16 码元并转为 UTF-8；
/// - 遇非法序列（缺结尾 `-`、Base64 损坏或奇数字节）时原样保留，绝不 panic。
#[must_use]
pub fn decode_modified_utf7(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx + 1..];

        let Some(dash_idx) = after_amp.find('-') else {
            // 缺少闭合 `-`，剩余部分原样保留。
            out.push('&');
            out.push_str(after_amp);
            return out;
        };

        if dash_idx == 0 {
            // `&-` 表示字面量 `&`。
            out.push('&');
            rest = &after_amp[1..];
            continue;
        }

        let encoded = &after_amp[..dash_idx];
        if let Some(decoded) = decode_utf16_segment(encoded) {
            out.push_str(&decoded);
        } else {
            // 解码失败时原样回退，避免丢失信息或 panic。
            out.push('&');
            out.push_str(encoded);
            out.push('-');
        }
        rest = &after_amp[dash_idx + 1..];
    }

    out.push_str(rest);
    out
}

/// 解码单个 Modified Base64 片段为 UTF-8 字符串（支持 BMP 与代理对）。
fn decode_utf16_segment(encoded: &str) -> Option<String> {
    // RFC 3501 §5.1.3 用 `,` 替换 `/` 且省略 `=` 填充。
    if !encoded
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b',')
    {
        return None;
    }
    let standard = encoded.replace(',', "/");
    let bytes = STANDARD_NO_PAD.decode(standard).ok()?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return None;
    }

    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
        .collect();

    let mut s = String::with_capacity(units.len());
    for ch in char::decode_utf16(units) {
        match ch {
            Ok(c) => s.push(c),
            Err(_) => return None,
        }
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_ascii_ampersand_and_cjk_folder_names() {
        assert_eq!(decode_modified_utf7("INBOX"), "INBOX");
        assert_eq!(decode_modified_utf7("A&-B"), "A&B");
        assert_eq!(decode_modified_utf7("&g0l6P3ux-"), "草稿箱");
        assert_eq!(decode_modified_utf7("&XfJT0ZAB-"), "已发送");
        assert_eq!(
            decode_modified_utf7("Work/&g0l6P3ux--2026"),
            "Work/草稿箱-2026"
        );
        assert_eq!(decode_modified_utf7("Broken&abc"), "Broken&abc");
        assert_eq!(decode_modified_utf7("Invalid&!@#$-ok"), "Invalid&!@#$-ok");
    }
}
