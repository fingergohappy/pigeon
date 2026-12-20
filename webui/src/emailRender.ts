import DOMPurify from 'dompurify';

export interface SanitizedEmailHtml {
  htmlDoc: string;
  blockedImageCount: number;
}

const REMOTE_URL_RE = /^https?:\/\//i;
const CSS_REMOTE_URL_RE = /url\(\s*(['"]?)https?:\/\/[^)]+\1\s*\)/gi;

/**
 * 使用 DOMPurify 清洗邮件 HTML 并注入干净的排版样式：
 * - 强制剥离 script / iframe / object / embed / form / base 与内联事件处理器；
 * - 所有链接强制 `target="_blank" rel="noopener noreferrer"`；
 * - `blockRemoteImages = true` 时拦截外链图片与背景追踪像素，返回拦截数量。
 */
export function sanitizeEmailHtml(
  rawHtml: string,
  blockRemoteImages: boolean,
): SanitizedEmailHtml {
  const clean = DOMPurify.sanitize(rawHtml, {
    WHOLE_DOCUMENT: false,
    FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'form', 'base', 'meta'],
    FORBID_ATTR: ['onerror', 'onload', 'onclick', 'onmouseover', 'onfocus', 'onblur'],
  });

  const parser = new DOMParser();
  const doc = parser.parseFromString(clean, 'text/html');
  let blockedImageCount = 0;

  doc.querySelectorAll('a[href]').forEach((anchor) => {
    anchor.setAttribute('target', '_blank');
    anchor.setAttribute('rel', 'noopener noreferrer');
  });

  if (blockRemoteImages) {
    doc.querySelectorAll('img').forEach((img) => {
      const src = img.getAttribute('src')?.trim() ?? '';
      const srcset = img.getAttribute('srcset')?.trim() ?? '';
      if (REMOTE_URL_RE.test(src) || /https?:\/\//i.test(srcset)) {
        if (src) {
          img.setAttribute('data-blocked-src', src);
          img.removeAttribute('src');
        }
        if (srcset) {
          img.removeAttribute('srcset');
        }
        if (!img.getAttribute('alt')) {
          img.setAttribute('alt', '图片已拦截');
        }
        img.removeAttribute('width');
        img.removeAttribute('height');
        img.setAttribute(
          'style',
          'display:inline-block;padding:2px 8px;border:1px solid #e6e6e1;border-radius:6px;background:#f6f6f4;color:#5c5c57;font-size:11px;line-height:1.4;white-space:nowrap;vertical-align:middle;',
        );
        blockedImageCount += 1;
      }
    });

    doc.querySelectorAll('[style]').forEach((el) => {
      const style = el.getAttribute('style') ?? '';
      if (CSS_REMOTE_URL_RE.test(style)) {
        el.setAttribute('style', style.replace(CSS_REMOTE_URL_RE, 'none'));
        blockedImageCount += 1;
      }
    });

    doc.querySelectorAll('style').forEach((styleTag) => {
      const css = styleTag.textContent ?? '';
      if (CSS_REMOTE_URL_RE.test(css)) {
        styleTag.textContent = css.replace(CSS_REMOTE_URL_RE, 'none');
        blockedImageCount += 1;
      }
    });
  }

  const bodyHtml = doc.body.innerHTML;
  const htmlDoc = `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <style>
    :root { color-scheme: light; }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      padding: clamp(20px, 3vw, 32px) clamp(20px, 3.5vw, 36px);
      background: #ffffff;
      color: #141413;
      font-family: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
      font-size: 14px;
      line-height: 1.68;
      word-break: break-word;
      overflow-wrap: anywhere;
    }
    a { color: #2563eb; text-decoration: none; }
    a:hover { text-decoration: underline; }
    img { max-width: 100%; height: auto; }
    pre, code {
      font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
      font-size: 12.5px;
    }
    pre {
      background: #f6f6f4;
      border: 1px solid #e6e6e1;
      border-radius: 10px;
      padding: 14px 16px;
      overflow-x: auto;
    }
    blockquote {
      margin: 14px 0;
      padding: 6px 0 6px 14px;
      border-left: 3px solid #d4d4cc;
      color: #5c5c57;
    }
    table { max-width: 100%; border-collapse: collapse; }
    hr { border: none; border-top: 1px solid #e6e6e1; margin: 18px 0; }
  </style>
</head>
<body>${bodyHtml}</body>
</html>`;

  return { htmlDoc, blockedImageCount };
}

export interface PlainTextBlock {
  kind: 'text' | 'quote';
  lines: string[];
}

/**
 * 将纯文本邮件拆分为普通段落块与连续 `>` 引用块，方便折叠历史引用。
 */
export function parsePlainTextBlocks(text: string): PlainTextBlock[] {
  const normalized = text.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
  const lines = normalized.split('\n');
  const blocks: PlainTextBlock[] = [];

  for (const line of lines) {
    const isQuote = /^\s*>/.test(line);
    const kind: PlainTextBlock['kind'] = isQuote ? 'quote' : 'text';
    const last = blocks[blocks.length - 1];
    if (last && last.kind === kind) {
      last.lines.push(line);
    } else {
      blocks.push({ kind, lines: [line] });
    }
  }
  return blocks;
}

export const URL_SPLIT_RE = /(https?:\/\/[^\s<>()]+)/gi;
