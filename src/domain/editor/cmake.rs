//! CMakeLists.txt 编辑器。
//! 版本号定位策略：在 `project(...)` 调用内匹配 `VERSION` 后的三段式版本号，
//! 用 `[^)]*?` 把匹配限制在同一个 project() 括号内，避免命中其他命令里的数字。

use super::game::{BuildNumber, edit_release_fields, numeric_version};
use super::{
    EditorError, FileEditor, Result, VersionLocation, VersionPosition, extract_version_position,
};
use regex::Regex;

/// 处理 CMakeLists.txt 的 project() VERSION 字段。
pub struct CMakeListsEditor;

impl FileEditor for CMakeListsEditor {
    fn name(&self) -> &str {
        "CMakeLists.txt"
    }

    fn file_patterns(&self) -> &[&str] {
        &["CMakeLists.txt"]
    }

    fn find_version(&self, content: &str) -> Option<VersionPosition> {
        let pattern = Regex::new(
            r#"(?im)^[ \t]*project\s*\([^)]*?\bVERSION\s+"?(\d+\.\d+\.\d+)"?(?:\s|\))"#,
        )
        .ok()?;
        extract_version_position(content, &pattern)
    }

    fn edit(
        &self,
        content: &str,
        location: &VersionLocation,
        new_version: &str,
    ) -> Result<String> {
        // 只递增 Cocos 工程中独立维护的数字。由 CMake 表达式计算的构建号仍由项目生成。
        let code =
            Regex::new(r#"(?im)^[ \t]*set\s*\(\s*APP_VERSION_CODE\s+"?([0-9]+)"?\s*\)"#).unwrap();
        let build = code
            .captures(content)
            .and_then(|caps| caps.get(1))
            .map(|m| BuildNumber::Android(m.range()));
        let pos = location
            .project_version
            .as_ref()
            .ok_or_else(|| EditorError::VersionNotFound("CMake project VERSION".into()))?;
        let range = pos.start..pos.end;
        edit_release_fields(
            content,
            std::slice::from_ref(&range),
            numeric_version(new_version),
            build,
        )
    }
}
