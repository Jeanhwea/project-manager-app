//! pyproject.toml 编辑器。优先读取 project.version，其次读取 tool.poetry.version。

use super::cargo_toml::toml_version;
use super::{EditorError, FileEditor, Result, VersionLocation};

/// 处理 pyproject.toml 的项目版本号，兼容 PEP 621 与 Poetry 布局。
pub struct PyprojectEditor;

impl FileEditor for PyprojectEditor {
    fn name(&self) -> &str {
        "pyproject.toml"
    }

    fn file_patterns(&self) -> &[&str] {
        &["pyproject.toml"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        let doc = toml_edit::ImDocument::parse(content)
            .map_err(|e| EditorError::ParseError(format!("pyproject.toml: {e}")))?;
        let item = doc
            .get("project")
            .and_then(|p| p.get("version"))
            .or_else(|| doc.get("tool")?.get("poetry")?.get("version"))
            .ok_or_else(|| {
                EditorError::VersionNotFound("pyproject.toml 缺少项目版本号".into())
            })?;
        toml_version(content, item, self.name())
    }
}
