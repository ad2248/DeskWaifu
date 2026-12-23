//! 装配应用并在主线程驱动插件、IPC 和退出流程。
use crate::Runtime;
use deskwaifu_os::{PlatformServices, SOCKET_PATH, Server};
use std::{
    cell::RefCell,
    future::{Future, poll_fn},
    rc::Rc,
};
use tokio::time::Instant;

// 仅加载可执行文件旁由同一仓库构建、由用户部署的可信插件。
#[allow(unsafe_code)]
fn load_plugins(runtime: &mut Runtime) -> Result<(), String> {
    let directory = deskwaifu_os::plugin_directory()?;
    // SAFETY: 本项目不承诺跨版本 ABI。部署约定要求插件与宿主同工具链同代码构建，
    // 安装目录只包含可信插件；不能加载下载的任意 .so。
    unsafe { runtime.load_plugins_from(&directory)? };
    Ok(())
}

async fn run_loop(
    runtime: &mut Runtime,
    server: &mut Server,
    shutdown: impl Future<Output = ()>,
) -> Result<(), String> {
    let result = serve(runtime, server, shutdown).await;
    server.disconnect_all(|id| runtime.disconnect_connection(id));
    result
}

async fn serve(
    runtime: &mut Runtime,
    server: &mut Server,
    shutdown: impl Future<Output = ()>,
) -> Result<(), String> {
    let mut previous = Instant::now();
    tokio::pin!(shutdown);
    loop {
        let now = Instant::now();
        runtime.advance_with_shutdown(now.duration_since(previous), |runtime| {
            server.disconnect_all(|id| runtime.disconnect_connection(id));
        })?;
        previous = now;
        let wakeup = runtime.next_wakeup();
        let timer = async {
            match wakeup {
                Some(delay) => tokio::time::sleep_until(previous + delay).await,
                None => std::future::pending::<()>().await,
            }
        };
        // 两个分支只在同步回调或单次 poll 内借用 runtime。
        let runtime = RefCell::new(&mut *runtime);
        tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(()),
            _ = poll_fn(|cx| runtime.borrow_mut().poll_local_task(cx)) => {},
            result = server.poll_ready_connections(
                |id, argv| runtime.borrow_mut().dispatch_connection_command(id, argv),
                |id| runtime.borrow_mut().disconnect_connection(id),
            ) => {
                result.map_err(|error| format!("IPC listener: {error}"))?;
            }
            _ = timer => {},
        }
        // 即使消息持续入队或连接持续就绪，也让同线程的其他异步任务得到执行机会。
        tokio::task::yield_now().await;
    }
}

/// 启动 `deskwaifud`，直到平台报告退出请求或运行失败。
// 不启用工作线程池：平台主循环与所有插件回调始终在进程主线程执行。
#[tokio::main(flavor = "current_thread")]
pub async fn run() -> Result<(), String> {
    if std::env::args_os().nth(1).is_some() {
        return Err("deskwaifud does not accept arguments; use deskwaifucli for commands".into());
    }
    let mut runtime = Runtime::new(1024);
    if let Some(path) = deskwaifu_os::config_path() {
        runtime.load_config(path)?;
    }
    load_plugins(&mut runtime)?;
    let mut server = Server::bind(SOCKET_PATH)
        .map_err(|error| format!("cannot listen on {SOCKET_PATH}: {error}"))?;
    let shutdown = deskwaifu_os::shutdown_signal()?;
    let services = Rc::new(PlatformServices::default());
    runtime.set_os_services(services.clone())?;
    if let Err(error) = runtime.start() {
        services.shutdown().await;
        return Err(error);
    }
    eprintln!("Listening on {SOCKET_PATH}");
    let result = run_loop(&mut runtime, &mut server, shutdown).await;
    let cleanup = runtime.stop();
    services.shutdown().await;
    result.and(cleanup)
}

#[cfg(all(test, unix))]
mod tests;
