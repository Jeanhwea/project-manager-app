//! Homebrew formula 的静态 version 声明。

use super::project_py::script_version;
use super::{FileEditor, Result, VersionLocation};
use std::path::Path;

/// 处理 Homebrew formula 的 version 字段。
pub struct HomebrewFormulaEditor;

impl FileEditor for HomebrewFormulaEditor {
    fn name(&self) -> &str {
        "Homebrew formula"
    }

    fn file_patterns(&self) -> &[&str] {
        &["{parent}.rb"]
    }

    // formula 文件名随包名变化（{parent}.rb）无法枚举，这里直接按 .rb 扩展名匹配，
    // 是否真的含 version 字段交给 parse / find_version 判断
    fn matches_file(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e == "rb")
            .unwrap_or(false)
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        // 以第一个正文声明的缩进为准，排除 resource 等嵌套块的版本。
        let indent = content
            .lines()
            .find_map(|line| {
                let entry = line.trim_start();
                if entry.is_empty()
                    || entry.starts_with('#')
                    || entry.starts_with("class ")
                    || entry.starts_with("require ")
                    || entry.starts_with("cask ")
                {
                    return None;
                }
                Some(line.len() - entry.len())
            })
            .unwrap_or_default();
        script_version(
            content,
            r#"(?m)^[ \t]*version[ \t]+("[^"\r\n]+"|'[^'\r\n]+')[ \t]*(?:#[^\r\n]*)?\r?$"#,
            self.name(),
            indent,
        )
    }
}
