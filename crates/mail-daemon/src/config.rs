//! Daemon 运行时配置。

use std::path::PathBuf;

use mail_protocol::default_socket_path;
use mail_store::default_db_path;

use crate::accounts_config::AccountConfig;

/// 默认事件总线缓冲容量。
pub const DEFAULT_EVENT_BUS_CAPACITY: usize = 256;

/// 本地 SQLite 存储位置。
#[derive(Debug, Clone)]
pub enum StoreLocation {
    /// 持久化到磁盘文件（生产环境默认，自动开启 WAL 模式）。
    File(PathBuf),
    /// 纯内存数据库（仅用于单元/集成测试，进程结束即释放）。
    Memory,
}

/// `mail-daemon` 启动配置。
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Unix Domain Socket 监听路径。
    pub socket_path: PathBuf,
    /// `broadcast` 事件总线环形缓冲区容量。
    pub event_bus_capacity: usize,
    /// 本地 SQLite 数据库位置。
    pub store: StoreLocation,
    /// 已加载的邮箱账号配置（不含明文密码）。
    pub accounts: Vec<AccountConfig>,
}

impl DaemonConfig {
    /// 使用指定 Socket 路径构造配置，数据库与缓冲容量取默认值，账号为空。
    #[must_use]
    pub fn with_socket_path(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
            store: StoreLocation::File(default_db_path()),
            accounts: Vec::new(),
        }
    }

    /// 构造使用内存 SQLite 的测试配置（零磁盘残留）。
    #[must_use]
    pub fn in_memory(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
            store: StoreLocation::Memory,
            accounts: Vec::new(),
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self::with_socket_path(default_socket_path())
    }
}
