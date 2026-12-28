//! Maven 仅改写 project 直接声明的版本，排除 parent、依赖和插件。

use super::{EditorError, FileEditor, Result, VersionLocation};
use roxmltree::Document;

/// 处理 pom.xml 的 <version> 标签。
pub struct PomXmlEditor;

impl FileEditor for PomXmlEditor {
    fn name(&self) -> &str {
        "pom.xml"
    }

    fn file_patterns(&self) -> &[&str] {
        &["pom.xml"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        let doc = Document::parse(content)
            .map_err(|e| EditorError::ParseError(format!("pom.xml: {e}")))?;
        let root = doc.root_element();
        let mut versions = root.children().filter(|node| {
            node.has_tag_name("version")
                && node.tag_name().namespace() == root.tag_name().namespace()
        });
        if root.has_tag_name("project")
            && let Some(node) = versions.next()
            && versions.next().is_none()
            && let Some(text) = node.first_child()
            && text.is_text()
            && text.next_sibling().is_none()
            && let Some(raw) = content.get(text.range())
        {
            return VersionLocation::literal(content, raw.trim(), self.name());
        }
        Err(EditorError::VersionNotFound(
            "pom.xml 需要唯一的 project/version 文本".into(),
        ))
    }
}
