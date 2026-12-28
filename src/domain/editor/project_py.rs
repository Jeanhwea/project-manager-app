//! Python 模块中的静态 __version__ 赋值。

use super::{EditorError, FileEditor, Result, VersionLocation};
use regex::Regex;

/// 脚本仅接受一处完整的字符串字面量，保留引号和行尾注释。
pub(super) fn script_version(
    content: &str,
    pattern: &str,
    name: &str,
    indent: usize,
) -> Result<VersionLocation> {
    let pattern = Regex::new(pattern).unwrap();
    let mut matches = pattern
        .captures_iter(content)
        .filter(|caps| {
            let line = caps.get(0).unwrap().as_str();
            line.len() - line.trim_start().len() == indent
        })
        .filter_map(|caps| caps.get(1));
    if let Some(literal) = matches.next()
        && matches.next().is_none()
    {
        let value = &literal.as_str()[1..literal.len() - 1];
        return VersionLocation::literal(content, value, name);
    }
    Err(EditorError::VersionNotFound(format!(
        "{name} 需要唯一的静态版本号"
    )))
}

/// 处理 Python 源码里的 __version__ 赋值。
pub struct PythonVersionEditor;

impl FileEditor for PythonVersionEditor {
    fn name(&self) -> &str {
        "Python version file"
    }

    fn file_patterns(&self) -> &[&str] {
        &["__init__.py", "version.py", "__version__.py"]
    }

    fn candidate_files(&self) -> Vec<&str> {
        // {} 会被展开成任意子目录名，用于定位放在包目录下的 __version__.py
        vec![
            "__init__.py",
            "version.py",
            "__version__.py",
            "{}/__version__.py",
        ]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        // 跳过多行文档字符串中的赋值示例。
        script_version(
            content,
            r#"(?ms)""".*?"""|'''.*?'''|^__version__[ \t]*=[ \t]*("[^"\r\n]+"|'[^'\r\n]+')[ \t]*(?:#[^\r\n]*)?\r?$"#,
            self.name(),
            0,
        )
    }
}
