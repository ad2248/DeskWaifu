//! 系统动态库的发现与装载。
use deskwaifu_sdk::{PLUGIN_ENTRY_SYMBOL, Plugin, PluginCreate};
use libloading::Library;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 宿主可执行文件相邻的插件目录。
pub fn plugin_directory() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(executable
        .parent()
        .ok_or("cannot locate executable directory")?
        .join("plugins"))
}

/// 返回目录中动态库文件的有序路径。
pub fn plugin_libraries(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(directory)
        .map_err(|error| format!("plugin directory {}: {error}", directory.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == std::env::consts::DLL_EXTENSION)
            && path.is_file()
        {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// 动态库句柄，释放后库中的代码可能卸载。
pub struct PluginLibrary {
    _library: Library,
}

/// 打开动态库并调用插件入口。
///
/// # Safety
/// 调用者必须保证动态库可信且与宿主 ABI 一致。插件、其值和回调的寿命
/// 不得超过返回的库句柄，释放句柄前必须确保插件线程已退出。
pub unsafe fn load_plugin_library(path: &Path) -> Result<(PluginLibrary, Box<dyn Plugin>), String> {
    // SAFETY: 调用者保证动态库可信且 ABI 一致。
    let library = unsafe { Library::new(path) }
        .map_err(|error| format!("load plugin {}: {error}", path.display()))?;
    // SAFETY: 同版宿主和插件使用 SDK 声明的同一入口签名。
    let create = unsafe { library.get::<PluginCreate>(PLUGIN_ENTRY_SYMBOL) }
        .map_err(|error| format!("plugin entry {}: {error}", path.display()))?;
    let plugin = create();
    Ok((PluginLibrary { _library: library }, plugin))
}
