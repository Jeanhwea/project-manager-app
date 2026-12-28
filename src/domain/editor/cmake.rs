//! CMake 仅识别 project 的静态 VERSION 和独立维护的 APP_VERSION_CODE。

use super::position::{FieldKind, is_number, range_of};
use super::{EditorError, FileEditor, Result, VersionLocation};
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

    fn numeric_only(&self) -> bool {
        true
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        let mut version = None;
        let mut code = None;
        // 注释、括号参数和引号字符串整体匹配，里面的命令示例不会参与定位。
        let token =
            Regex::new(r#"(?s)#?\[=*\[.*?\]=*\]|#[^\n]*|"(?:\\.|[^"\\])*"|[()]|[^\s#()"]+"#)
                .unwrap();
        let tokens: Vec<_> = token
            .find_iter(content)
            .map(|m| m.as_str())
            .filter(|s| !s.starts_with('#'))
            .collect();
        let missing = || EditorError::VersionNotFound("CMake 需要唯一的 project VERSION".into());
        for (index, pair) in tokens.windows(2).enumerate() {
            let project = pair[0].eq_ignore_ascii_case("project");
            if pair[1] != "(" || !(project || pair[0].eq_ignore_ascii_case("set")) {
                continue;
            }
            let args = &tokens[index + 2..];
            let end = args.iter().position(|s| *s == ")").ok_or_else(missing)?;
            let args = &args[..end];
            if project {
                for field in args.windows(2).skip(1).filter(|a| a[0] == "VERSION") {
                    let value = unquote(field[1]);
                    if value.split('.').count() != 3
                        || !value.split('.').all(is_number)
                        || version.replace(value).is_some()
                    {
                        return Err(missing());
                    }
                }
            } else if let ["APP_VERSION_CODE", value] = args {
                let value = unquote(value);
                if is_number(value) && code.replace(value).is_some() {
                    return Err(EditorError::VersionNotFound(
                        "CMake 存在多个 APP_VERSION_CODE".into(),
                    ));
                }
            }
        }
        let range = version
            .and_then(|v| range_of(content, v))
            .ok_or_else(missing)?;
        let mut location = VersionLocation::single(range);
        if let Some(range) = code.and_then(|v| range_of(content, v)) {
            location.push(FieldKind::Android, range);
        }
        Ok(location)
    }
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value)
}
