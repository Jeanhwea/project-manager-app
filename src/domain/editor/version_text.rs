//! 纯文本只接受一个完整版本，保留可选的 v 前缀和首尾空白。

use super::{EditorError, FileEditor, Result, VersionLocation};

/// 处理只含一个版本号的纯文本文件。
pub struct VersionTextEditor;

impl FileEditor for VersionTextEditor {
    fn name(&self) -> &str {
        "version text file"
    }

    fn file_patterns(&self) -> &[&str] {
        &["version.txt", "version"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        let trimmed = content.trim();
        let version = trimmed.strip_prefix('v').unwrap_or(trimmed);
        semver::Version::parse(version)
            .map_err(|e| EditorError::VersionFormatError(format!("version.txt: {e}")))?;
        VersionLocation::literal(content, version, self.name())
    }
}
