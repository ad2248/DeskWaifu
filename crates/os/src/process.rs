//! Unix 进程退出通知。
use std::future::Future;
use tokio::signal::unix::{SignalKind, signal};

/// 注册退出信号，并返回等待第一次退出请求的 future。
pub fn shutdown_signal() -> Result<impl Future<Output = ()>, String> {
    // 启动插件前安装信号监听，保留 SIGINT / SIGTERM 的优雅退出行为。
    let mut interrupt = signal(SignalKind::interrupt())
        .map_err(|error| format!("cannot register shutdown handler: {error}"))?;
    let mut terminate = signal(SignalKind::terminate())
        .map_err(|error| format!("cannot register shutdown handler: {error}"))?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {},
            _ = terminate.recv() => {},
        }
    })
}
