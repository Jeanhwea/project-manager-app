//! 读取仓库根目录的 `.pma.json`（本项目关心的版本文件清单）。
//! 只有配置缺失时才允许退回自动探测。

use crate::error::{AppError, Result};
use crate::model::project_config::{PROJECT_CONFIG_FILE, ProjectConfig};
use std::path::{Path, PathBuf};

/// `.pma.json` 在 `work_dir` 下的完整路径
pub fn config_path(work_dir: &Path) -> PathBuf {
    work_dir.join(PROJECT_CONFIG_FILE)
}

/// 已有清单不可读或格式错误时停止，避免意外改写清单外的文件。
pub fn load(work_dir: &Path) -> Result<Option<ProjectConfig>> {
    let path = config_path(work_dir);
    if !path.try_exists()? && !path.is_symlink() {
        return Ok(None);
    }
    if !path.symlink_metadata()?.is_file() {
        return Err(AppError::InvalidInput {
            reason: format!("{} 必须是普通文件", path.display()),
        });
    }
    let invalid = |e: String| AppError::InvalidInput {
        reason: format!("{}: {e}", path.display()),
    };
    let content = std::fs::read_to_string(&path).map_err(|e| invalid(e.to_string()))?;
    serde_json::from_str(&content)
        .map(Some)
        .map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_load_returns_none_when_file_missing() {
        let dir = tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_none());
    }

    #[test]
    fn test_load_parses_files_list() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join(PROJECT_CONFIG_FILE),
            r#"{"files": ["Cargo.toml", "src-tauri/tauri.conf.json"]}"#,
        )
        .unwrap();

        let cfg = load(dir.path()).unwrap().expect("config should load");
        assert_eq!(
            cfg.files,
            vec![
                "Cargo.toml".to_string(),
                "src-tauri/tauri.conf.json".to_string()
            ]
        );
    }

    #[test]
    fn test_load_empty_files_field_is_ok() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(PROJECT_CONFIG_FILE), r#"{}"#).unwrap();
        let cfg = load(dir.path()).unwrap().expect("config should load");
        assert!(cfg.files.is_empty());
    }

    #[test]
    fn test_load_invalid_json_stops_discovery() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(PROJECT_CONFIG_FILE), "{ not json").unwrap();
        assert!(load(dir.path()).is_err());
    }
}
