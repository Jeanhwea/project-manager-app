//! Cargo.toml 编辑器。优先读取包版本，支持由 workspace.package 继承的版本。

use super::{EditorError, FileEditor, Result, VersionLocation};
use toml_edit::{ImDocument, Item};

/// 使用 TOML 值自身的字节范围，保留原引号、注释和其他同名字段。
pub(super) fn toml_version(content: &str, item: &Item, file: &str) -> Result<VersionLocation> {
    if let Some(value) = item.as_str()
        && let Some(raw) = item.span().and_then(|span| content.get(span))
        && let Some(inner) = raw.get(1..raw.len() - 1)
        && inner == value
    {
        return VersionLocation::literal(content, inner, file);
    }
    Err(EditorError::VersionNotFound(format!(
        "{file} 缺少静态字符串版本号"
    )))
}

/// 处理 Cargo.toml 的包版本号，能区分普通包与 workspace 成员。
pub struct CargoTomlEditor;

impl FileEditor for CargoTomlEditor {
    fn name(&self) -> &str {
        "Cargo.toml"
    }

    fn file_patterns(&self) -> &[&str] {
        &["Cargo.toml"]
    }

    fn candidate_files(&self) -> Vec<&str> {
        vec!["Cargo.toml", "src-tauri/Cargo.toml"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        let doc = ImDocument::parse(content)
            .map_err(|e| EditorError::ParseError(format!("Cargo.toml: {e}")))?;
        let package = doc.get("package");
        let workspace = doc.get("workspace");
        if let Some(item) = package.and_then(|p| p.get("version"))
            && item.get("workspace").and_then(Item::as_bool) != Some(true)
        {
            return toml_version(content, item, self.name());
        }
        if let Some(item) = workspace.and_then(|w| w.get("package")?.get("version")) {
            return toml_version(content, item, self.name());
        }
        if package.is_none() && workspace.is_some() {
            return Ok(VersionLocation::default());
        }
        Err(EditorError::VersionNotFound(
            "Cargo.toml 缺少包版本号".into(),
        ))
    }
}
