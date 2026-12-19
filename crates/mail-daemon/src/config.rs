//! Daemon 运行时配置。

use std::path::PathBuf;

use mail_protocol::default_socket_path;

/// 默认事件总线缓冲容量。
pub const DEFAULT_EVENT_BUS_CAPACITY: usize = 256;

/// `mail-daemon` 启动配置。
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Unix Domain Socket 监听路径。
    pub socket_path: PathBuf,
    /// `broadcast` 事件总线环形缓冲区容量。
    pub event_bus_capacity: usize,
}

impl DaemonConfig {
    /// 使用指定 Socket 路径构造配置，其余字段取默认值。
    #[must_use]
    pub fn with_socket_path(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self::with_socket_path(default_socket_path())
    }
}
