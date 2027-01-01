//! JSON 版本字段使用 serde 直接借用原文，按对象层级定位，重复的目标键会报错。

use super::position::{dotted_number, range_of};
use super::{EditorError, FileEditor, Result, VersionLocation};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::collections::BTreeMap;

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

    fn parse(&self, content: &str) -> Result<VersionLocation> {
        json_version(content, self.name())
    }

    fn parse_for_edit<'a>(&self, content: &'a str) -> Result<(Cow<'a, str>, VersionLocation)> {
        match self.parse(content) {
            Ok(location) => Ok((Cow::Borrowed(content), location)),
            Err(err @ EditorError::VersionNotFound(_)) => {
                let initialized = init_creator_version(content).ok_or(err)?;
                let location = self.parse(&initialized)?;
                Ok((Cow::Owned(initialized), location))
            }
            Err(err) => Err(err),
        }
    }
}

// Creator 的 version 属于编辑器。仅在项目清单完全缺少顶层 version 时补齐游戏版本。
fn init_creator_version(content: &str) -> Option<String> {
    let doc: BTreeMap<String, &RawValue> = serde_json::from_str(content).ok()?;
    let uuid: String = serde_json::from_str(doc.get("uuid")?.get()).ok()?;
    if doc.contains_key("version") || uuid.trim().is_empty() {
        return None;
    }
    let creator: VersionField = serde_json::from_str(doc.get("creator")?.get()).ok()?;
    semver::Version::parse(creator.version?).ok()?;

    // 按顶层 name 的原文范围插入，保留转义字符、换行和缩进。缺少 name 时放在首位。
    let start = content.find('{')? + 1;
    let first = content[start..].trim_start();
    let indent = &content[start..content.len() - first.len()];
    let space = if indent.is_empty() { "" } else { " " };
    let mut initialized = content.to_owned();
    let field = format!(r#"{indent}"version":{space}"0.0.0""#);
    if let Some(name) = doc.get("name") {
        let end = range_of(content, name.get())?.end;
        initialized.insert_str(end, &format!(",{field}"));
    } else {
        initialized.insert_str(start, &format!("{field},"));
    }
    Some(initialized)
}
