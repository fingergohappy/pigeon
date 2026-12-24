export interface EmailAddress {
  name: string | null;
  address: string;
}

export type ProtocolKind = 'imap_smtp' | 'gmail_api' | 'microsoft_graph' | 'jmap';

export interface AccountSummary {
  id: string;
  display_name: string;
  email: EmailAddress;
  protocol: ProtocolKind;
}

export type AccountConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'idle'
  | 'syncing'
  | 'error';

export interface AccountRuntimeStatus {
  account: string;
  state: AccountConnectionState;
  last_error: string | null;
}

export interface DaemonStatus {
  pid: number;
  uptime_secs: number;
  socket_path: string;
  accounts: AccountRuntimeStatus[];
}

export type SpecialUse =
  | 'inbox'
  | 'drafts'
  | 'sent'
  | 'trash'
  | 'junk'
  | 'archive'
  | 'all'
  | 'flagged';

export interface Folder {
  path: string;
  name: string;
  special_use: SpecialUse | null;
  delimiter: string | null;
  selectable: boolean;
  unread_count: number | null;
  total_count: number | null;
}

export type MessageFlag =
  | 'seen'
  | 'answered'
  | 'flagged'
  | 'deleted'
  | 'draft'
  | { custom: string };

export interface MessageSummary {
  folder: string;
  uid: number;
  message_id: string | null;
  subject: string;
  from: EmailAddress[];
  to: EmailAddress[];
  date: string | null;
  flags: MessageFlag[];
  has_attachments: boolean;
  size_bytes: number;
  preview: string | null;
}

export interface AttachmentMeta {
  filename: string;
  content_type: string;
  size_bytes: number;
  part_id: string;
}

export interface UploadedAttachment {
  upload_id: string;
  filename: string;
  content_type: string;
  size_bytes: number;
}

export interface MessageDetail {
  summary: MessageSummary;
  cc: EmailAddress[];
  in_reply_to: string | null;
  references: string[];
  text_body: string | null;
  html_body: string | null;
  attachments: AttachmentMeta[];
}

export type OutboxStatus =
  | { status: 'queued' }
  | { status: 'sending' }
  | { status: 'sent' }
  | { status: 'archived_in_sent' }
  | { status: 'failed'; reason: string; retryable: boolean };

export interface OutboxItem {
  id: number;
  account: string;
  idempotency_key: string;
  status: OutboxStatus;
  subject: string;
  to: EmailAddress[];
  attempts: number;
  created_at: string;
  updated_at: string;
}

export interface RpcError {
  code: string;
  message: string;
  exit_code: number;
  retryable: boolean;
}

export interface ResponseEnvelope<T = unknown> {
  id: number;
  protocol_version: number;
  result:
    | { status: 'ok'; data: { type: string; payload?: T } }
    | { status: 'err'; error: RpcError };
}

export interface EventEnvelope {
  seq: number;
  timestamp: string;
  event:
    | { event: 'daemon_ready'; pid: number }
    | { event: 'daemon_shutting_down' }
    | {
        event: 'account_state_changed';
        account: string;
        state: AccountConnectionState;
        detail: string | null;
      }
    | { event: 'new_mail'; account: string; summary: MessageSummary }
    | {
        event: 'sync_completed';
        account: string;
        folder: string;
        updated_count: number;
      }
    | {
        event: 'outbox_updated';
        account: string;
        outbox_id: number;
        status: OutboxStatus;
      };
}

export interface ServerProfile {
  id: string;
  name: string;
  url: string;
  token: string;
}

export function formatEmailAddress(addr: EmailAddress): string {
  return addr.name ? `${addr.name} <${addr.address}>` : addr.address;
}

export function formatShortAddress(addr: EmailAddress | undefined): string {
  if (!addr) return '未知发件人';
  return addr.name || addr.address;
}

export function formatDateShort(iso: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
  }
  return d.toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' });
}

export function formatDateFull(iso: string | null): string {
  if (!iso) return '-';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function isSeen(flags: MessageFlag[]): boolean {
  return flags.includes('seen');
}

export function isFlagged(flags: MessageFlag[]): boolean {
  return flags.includes('flagged');
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

export function formatUptime(secs: number): string {
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  return `${h}h ${m % 60}m`;
}
