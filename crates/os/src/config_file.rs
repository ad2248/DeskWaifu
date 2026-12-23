//! 私有配置文件的路径与读写。
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const PRIVATE_MODE: u32 = 0o600;

/// 以绝对 XDG 配置目录为先，否则使用绝对 HOME 路径下的 `.config`。
pub fn config_path() -> Option<PathBuf> {
    let absolute_env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute_env("XDG_CONFIG_HOME")
        .or_else(|| absolute_env("HOME").map(|home| home.join(".config")))
        .map(|root| root.join("deskwaifu/config.jsonc"))
}

/// 读取权限为 0600 的普通 UTF-8 文件，缺失时返回 None。
pub fn read_config(path: &Path, max_bytes: usize) -> io::Result<Option<String>> {
    // 先筛掉显然不是普通文件的节点，再用保护标志打开以防路径在检查后被替换。
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    check_file(&before)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    check_file(&metadata)?;
    if metadata.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "config exceeds 1 MiB",
        ));
    }
    // 即使文件在读取期间增长，也只读上限加一个字节。
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "config exceeds 1 MiB",
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn check_file(metadata: &fs::Metadata) -> io::Result<()> {
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "config must be a regular file",
        ));
    }
    if metadata.permissions().mode() & 0o7777 != PRIVATE_MODE {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "config permissions must be 0600",
        ));
    }
    Ok(())
}

/// 在同目录原子发布配置文件，首次写入不覆盖并发创建的文件。
pub fn write_config(path: &Path, bytes: &[u8], replace_existing: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    // 即使 umask 额外限制了临时文件权限，也以准确的 0600 发布。
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(PRIVATE_MODE))?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    if replace_existing {
        temporary.persist(path)?;
    } else {
        temporary.persist_noclobber(path)?;
    }
    Ok(())
}
