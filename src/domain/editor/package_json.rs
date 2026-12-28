//! JSON 版本字段使用 serde 直接借用原文，按对象层级定位，重复的目标键会报错。

use super::position::dotted_number;
use super::{EditorError, FileEditor, Result, VersionLocation};
use serde::Deserialize;

#[derive(Deserialize)]
struct VersionField<'a> {
    #[serde(borrow)]
    version: Option<&'a str>,
    // flatten 限定为对象，避免 serde 把单元素数组按结构体字段顺序解码。
    #[serde(flatten)]
    _other: serde::de::IgnoredAny,
}

#[derive(Deserialize)]
struct ExpoApp<'a> {
    #[serde(borrow)]
    expo: Option<VersionField<'a>>,
    #[serde(flatten)]
    _other: serde::de::IgnoredAny,
}

/// package.json 和 Tauri 使用顶层 version，Expo 使用 expo.version。
pub(super) fn json_version(content: &str, file: &str) -> Result<VersionLocation> {
    let field = if file == "app.json" {
        serde_json::from_str::<ExpoApp>(content).map(|app| app.expo)
    } else {
        serde_json::from_str::<VersionField>(content).map(Some)
    }
    .map_err(|e| EditorError::ParseError(format!("{file}: {e}")))?;
    let value = field
        .and_then(|f| f.version)
        .ok_or_else(|| EditorError::VersionNotFound(file.to_owned()))?;
    // Tauri 的 version 也可能指向另一份 JSON 文件。
    let version = value.strip_prefix('v').unwrap_or(value);
    if !dotted_number(version) && semver::Version::parse(version).is_err() {
        return Err(EditorError::VersionNotFound(format!(
            "{file} 缺少静态版本号"
        )));
    }
    VersionLocation::literal(content, value, file)
}

/// 处理 package.json 的顶层 version 字段。
pub struct PackageJsonEditor;

impl FileEditor for PackageJsonEditor {
    fn name(&self) -> &str {
        "package.json"
    }

    fn file_patterns(&self) -> &[&str] {
        &["package.json"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        json_version(content, self.name())
    }
}
