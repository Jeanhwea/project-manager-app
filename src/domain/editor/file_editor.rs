//! 版本编辑器统一接口。各格式只负责识别字段，改写和复核共用一条路径。

use super::error::{EditorError, Result};
use super::position::{Change, VersionLocation};
use std::borrow::Cow;
#[cfg(test)]
use std::ops::Range;
use std::path::Path;

/// 一种配置文件的版本号编辑器，要求可跨线程共享。
pub trait FileEditor: Send + Sync {
    /// 编辑器的显示名，用于日志与错误提示。
    fn name(&self) -> &str;
    /// 该编辑器负责的文件名模式，可含 `{}` / `{parent}` 占位符。
    fn file_patterns(&self) -> &[&str];
    /// 定位静态版本和对应的构建号。
    fn parse(&self, content: &str) -> Result<VersionLocation>;

    /// 探测和改写共用同一份输入，允许首次发布时在内存中补齐版本字段。
    fn parse_for_edit<'a>(&self, content: &'a str) -> Result<(Cow<'a, str>, VersionLocation)> {
        Ok((Cow::Borrowed(content), self.parse(content)?))
    }

    /// 只读取文件中的实际版本，不使用首次发布的初始值。
    #[cfg(test)]
    fn find_version(&self, content: &str) -> Option<Range<usize>> {
        self.parse(content).ok()?.project_version()
    }

    /// 部分平台只能写入三段数字，预发布后缀和构建元数据保留在 Git 标签中。
    fn numeric_only(&self) -> bool {
        false
    }

    /// 自动探测时要去磁盘上找的候选路径，默认等于 file_patterns()。
    fn candidate_files(&self) -> Vec<&str> {
        self.file_patterns().to_vec()
    }

    /// 平台配置可能引用项目版本。只有写明版本号时才自动纳入，并优先用项目版本作为发布基准。
    fn is_platform_config(&self) -> bool {
        false
    }

    fn matches_file(&self, path: &Path) -> bool {
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        self.file_patterns().iter().any(|pattern| {
            // 占位符语义：{parent} 要求文件名与父目录同名，{} 匹配任意父目录名，
            // 前者形如 foo.rb，后者形如 <任意目录>/__version__.py
            if pattern.contains("{parent}") {
                let parent_dir = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("");
                let replaced = pattern.replace("{parent}", parent_dir);
                file_name == replaced || path.ends_with(&replaced)
            } else if pattern.contains("{}") {
                if let Some(parent) = path.parent() {
                    let parent_name = parent.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    let replaced = pattern.replace("{}", parent_name);
                    file_name == replaced || path.ends_with(&replaced)
                } else {
                    false
                }
            } else {
                file_name == *pattern || path.ends_with(pattern)
            }
        })
    }

    /// 先生成允许的改动，再用同一个解析器复查结果。校验通过后才能交给发布计划。
    fn edit(&self, content: &str, new_version: &str) -> Result<String> {
        semver::Version::parse(new_version)
            .map_err(|e| EditorError::VersionFormatError(e.to_string()))?;
        let version = if self.numeric_only() {
            new_version.split(['-', '+']).next().unwrap_or(new_version)
        } else {
            new_version
        };
        let (content, location) = self.parse_for_edit(content)?;
        let changes = location.plan(&content, version)?;
        let edited = Change::apply(&content, &changes);
        self.parse(&edited)?.verify(&content, &edited, &changes)?;
        Ok(edited)
    }
}

/// 写文件：先写 `.tmp` 再 rename 覆盖目标，避免目标文件被写成半截内容。
pub fn write_with_backup(path: &str, content: &str) -> Result<()> {
    let tmp_path = format!("{}.tmp", path);
    std::fs::write(&tmp_path, content).map_err(EditorError::WriteError)?;
    std::fs::rename(&tmp_path, path).map_err(|e| {
        // rename 失败时清理临时文件，避免在工作区留下垃圾
        let _ = std::fs::remove_file(&tmp_path);
        EditorError::WriteError(e)
    })
}

/// 发布文件使用独立的同目录临时文件。已有文件保留权限，新建文件禁止覆盖。
pub fn write_version(path: &str, original: Option<&str>, content: &str) -> std::io::Result<()> {
    use std::io::{Error, Write};
    let target = Path::new(path);
    let mut temp = tempfile::NamedTempFile::new_in(target.parent().unwrap_or(Path::new(".")))?;
    temp.write_all(content.as_bytes())?;
    if let Some(expected) = original {
        let metadata = target.symlink_metadata()?;
        if !metadata.is_file() || std::fs::read_to_string(target)? != expected {
            return Err(Error::other(format!("发布计划生成后文件发生变化：{path}")));
        }
        temp.as_file().set_permissions(metadata.permissions())?;
        temp.persist(target)?;
    } else {
        temp.persist_noclobber(target)?;
    }
    Ok(())
}
