//! Pigeon 极薄终端客户端（library crate，编译期零依赖 `mail-daemon`）。

pub mod client;
pub mod commands;
pub mod error;

pub use client::DaemonClient;
pub use commands::{ClientCommand, execute};
pub use error::CliError;
