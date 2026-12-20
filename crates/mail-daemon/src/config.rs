//! Daemon 运行时配置。

use std::path::PathBuf;

use mail_core::SecretValue;
use mail_protocol::default_socket_path;
use mail_store::default_db_path;

use crate::accounts_config::{AccountConfig, ServerTransportMode};

/// 默认事件总线缓冲容量。
pub const DEFAULT_EVENT_BUS_CAPACITY: usize = 256;

/// 默认 `HTTP` 监听地址（仅回环）。
pub const DEFAULT_HTTP_LISTEN: &str = "127.0.0.1:7878";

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
    /// 传输监听模式（`local` / `http` / `both`）。
    pub transport_mode: ServerTransportMode,
    /// `HTTP` 监听地址（`http` / `both` 模式生效）。
    pub http_listen: Option<String>,
    /// `HTTP` Bearer API Token（非回环地址强制要求）。
    pub http_token: Option<SecretValue>,
    /// Mihomo 风格外置 `WebUI` 静态文件目录。
    pub external_ui: Option<PathBuf>,
    /// 允许跨域访问的 Origin 列表（留空默认 `*`）。
    pub cors_origins: Vec<String>,
    /// 可选 TOML 配置文件路径（用于 `WebUI` 热增删账号时原子持久化）。
    pub config_path: Option<PathBuf>,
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
            transport_mode: ServerTransportMode::Local,
            http_listen: None,
            http_token: None,
            external_ui: None,
            cors_origins: Vec::new(),
            config_path: None,
        }
    }

    /// 构造使用内存 SQLite 的本地 Socket 测试配置（零磁盘残留）。
    #[must_use]
    pub fn in_memory(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
            store: StoreLocation::Memory,
            accounts: Vec::new(),
            transport_mode: ServerTransportMode::Local,
            http_listen: None,
            http_token: None,
            external_ui: None,
            cors_origins: Vec::new(),
            config_path: None,
        }
    }

    /// 构造仅开启 `HTTP` 端口的内存测试配置。
    #[must_use]
    pub fn in_memory_http(listen: String, token: Option<SecretValue>) -> Self {
        Self {
            socket_path: default_socket_path(),
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
            store: StoreLocation::Memory,
            accounts: Vec::new(),
            transport_mode: ServerTransportMode::Http,
            http_listen: Some(listen),
            http_token: token,
            external_ui: None,
            cors_origins: Vec::new(),
            config_path: None,
        }
    }

    /// 构造同时开启本机 Socket 与 `HTTP` 端口的内存测试配置。
    #[must_use]
    pub fn in_memory_both(
        socket_path: PathBuf,
        listen: String,
        token: Option<SecretValue>,
    ) -> Self {
        Self {
            socket_path,
            event_bus_capacity: DEFAULT_EVENT_BUS_CAPACITY,
            store: StoreLocation::Memory,
            accounts: Vec::new(),
            transport_mode: ServerTransportMode::Both,
            http_listen: Some(listen),
            http_token: token,
            external_ui: None,
            cors_origins: Vec::new(),
            config_path: None,
        }
    }
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self::with_socket_path(default_socket_path())
    }
}
