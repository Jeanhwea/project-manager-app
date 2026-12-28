//! 游戏和移动端发布配置。只定位静态字段，在原文中替换数值，保留工程脚本、变量和模板。

#[cfg(test)]
mod tests;

use super::{EditorError, FileEditor, Result, VersionLocation, VersionPosition};
use regex::Regex;
use roxmltree::{Document, ParsingOptions};
use std::ops::Range;

/// 每个平台独立维护的构建号在原文中的位置。
pub(super) enum BuildNumber {
    Android(Range<usize>),
    Apple(Range<usize>),
}

impl BuildNumber {
    fn increment(self, content: &str) -> Result<(Range<usize>, String)> {
        let (range, max) = match self {
            Self::Android(range) => (range, 2_100_000_000),
            Self::Apple(range) => (range, u32::MAX),
        };
        let current = &content[range.clone()];
        // Apple 的构建号允许点分数字，例如 1.0 → 1.1。
        let start = current.rfind('.').map_or(0, |pos| pos + 1);
        let next = current[start..]
            .parse::<u32>()
            .ok()
            .and_then(|n| n.checked_add(1))
            .filter(|&n| n <= max)
            .ok_or_else(|| {
                EditorError::VersionFormatError(format!(
                    "构建号 {current} 无法继续递增，请检查发布配置"
                ))
            })?;
        Ok((range.start + start..range.end, next.to_string()))
    }
}

/// CMake 和 Apple 的版本字段只写数字部分，预发布后缀仍保留在 Git 标签中。
pub(super) fn numeric_version(version: &str) -> &str {
    version.split(['-', '+']).next().unwrap_or(version)
}

/// 一次处理同一文件里的版本号和构建号，逆序写入以保持原始字节偏移有效。
pub(super) fn edit_release_fields(
    content: &str,
    versions: &[Range<usize>],
    version: &str,
    builds: impl IntoIterator<Item = BuildNumber>,
) -> Result<String> {
    if versions
        .iter()
        .all(|range| &content[range.clone()] == version)
    {
        return Ok(content.to_owned());
    }
    let mut edits: Vec<_> = versions
        .iter()
        .map(|pos| (pos.clone(), version.to_owned()))
        .collect();
    for build in builds {
        edits.push(build.increment(content)?);
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut edited = content.to_owned();
    for (range, value) in edits {
        edited.replace_range(range, &value);
    }
    Ok(edited)
}

/// 支持自动识别的游戏和移动端配置格式。
pub(super) enum GameEditor {
    Gradle,
    AndroidProperties,
    AndroidManifest,
    Plist,
    Xcode,
    Unity,
    Godot,
}

struct Fields {
    versions: Vec<Range<usize>>,
    builds: Vec<BuildNumber>,
}

fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn dotted_number(value: &str) -> bool {
    value.split('.').count() <= 3 && value.split('.').all(is_number)
}

impl GameEditor {
    fn fields(&self, content: &str) -> Option<Fields> {
        let (version, android, apple) = match self {
            Self::Gradle => {
                let (name, code) = gradle_fields(content)?;
                (name, code, None)
            }
            Self::AndroidProperties => (
                capture(
                    content,
                    r"(?m)^[ \t]*VERSION_NAME[ \t]*=[ \t]*([^\s]+)[ \t]*\r?$",
                )?,
                capture(
                    content,
                    r"(?m)^[ \t]*VERSION_CODE[ \t]*=[ \t]*([0-9]+)[ \t]*\r?$",
                ),
                None,
            ),
            Self::AndroidManifest => {
                let doc = Document::parse(content).ok()?;
                let root = doc.root_element();
                if !root.has_tag_name("manifest") {
                    return None;
                }
                let attr = |name| {
                    root.attribute_node(("http://schemas.android.com/apk/res/android", name))
                        .map(|a| a.range_value())
                };
                (attr("versionName")?, attr("versionCode"), None)
            }
            Self::Plist => {
                // Apple 的 XML plist 含标准 DOCTYPE。仅读取根字典，避免改到嵌套的扩展配置。
                let doc = Document::parse_with_options(
                    content,
                    ParsingOptions {
                        allow_dtd: true,
                        ..Default::default()
                    },
                )
                .ok()?;
                let dict = doc.root_element().first_element_child()?;
                if !doc.root_element().has_tag_name("plist") || !dict.has_tag_name("dict") {
                    return None;
                }
                let value = |key: &str| {
                    let node = dict
                        .children()
                        .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
                        .next_sibling_element()?;
                    if !node.has_tag_name("string") && !node.has_tag_name("integer") {
                        return None;
                    }
                    let text = node.first_child()?.range();
                    let raw = &content[text.clone()];
                    let start = text.start + raw.len() - raw.trim_start().len();
                    Some(start..start + raw.trim().len())
                };
                (
                    value("CFBundleShortVersionString")?,
                    None,
                    value("CFBundleVersion"),
                )
            }
            Self::Xcode => return xcode_fields(content),
            Self::Unity => (
                capture(
                    content,
                    r#"(?m)^[ \t]*bundleVersion:[ \t]*["']?([0-9.]+)["']?[ \t]*\r?$"#,
                )?,
                capture(
                    content,
                    r"(?m)^[ \t]*AndroidBundleVersionCode:[ \t]*([0-9]+)[ \t]*\r?$",
                ),
                capture(
                    content,
                    r#"(?m)^[ \t]*buildNumber:[ \t]*\r?\n(?:[ \t]+[^\r\n]+\r?\n)*?[ \t]+iPhone:[ \t]*["']?([0-9.]+)["']?[ \t]*\r?$"#,
                ),
            ),
            Self::Godot => (
                capture(
                    content,
                    r#"(?m)^\[application\][ \t]*\r?\n(?:[^\[\r\n][^\r\n]*\r?\n|\r?\n)*?config/version[ \t]*=[ \t]*"([^"]+)""#,
                )?,
                None,
                None,
            ),
        };
        // 如 @TENNIS_VERSION@、$(MARKETING_VERSION) 或 Gradle 变量都由上游生成。
        let value = &content[version.clone()];
        if !dotted_number(value) && semver::Version::parse(value).is_err() {
            return None;
        }
        let mut builds = Vec::new();
        if let Some(range) = android.filter(|r| is_number(&content[r.clone()])) {
            builds.push(BuildNumber::Android(range));
        }
        if let Some(range) = apple.filter(|r| dotted_number(&content[r.clone()])) {
            builds.push(BuildNumber::Apple(range));
        }
        Some(Fields {
            versions: vec![version],
            builds,
        })
    }
}

// Xcode 会为 Debug 和 Release 重复配置版本。只同步版本一致的目标，保留不相关的构建设置。
fn xcode_fields(content: &str) -> Option<Fields> {
    let settings = Regex::new(r"(?s)\bbuildSettings\s*=\s*\{(.*?)\};").unwrap();
    let marketing =
        Regex::new(r#"(?m)^[ \t]*MARKETING_VERSION\s*=\s*"?([0-9.]+)"?\s*;"#).unwrap();
    let build =
        Regex::new(r#"(?m)^[ \t]*CURRENT_PROJECT_VERSION\s*=\s*"?([0-9.]+)"?\s*;"#).unwrap();
    let mut versions = Vec::new();
    let mut builds = Vec::new();
    for block in settings.captures_iter(content) {
        let section = block.get(1)?;
        let position = |pattern: &Regex| {
            let m = pattern.captures(section.as_str())?.get(1)?;
            dotted_number(m.as_str())
                .then_some(section.start() + m.start()..section.start() + m.end())
        };
        if let Some(version) = position(&marketing) {
            versions.push(version);
            if let Some(code) = position(&build) {
                builds.push(BuildNumber::Apple(code));
            }
        }
    }
    let first = &content[versions.first()?.clone()];
    if versions.iter().any(|v| &content[v.clone()] != first) {
        return None;
    }
    Some(Fields { versions, builds })
}

fn capture(content: &str, pattern: &str) -> Option<Range<usize>> {
    Some(
        Regex::new(pattern)
            .unwrap()
            .captures(content)?
            .get(1)?
            .range(),
    )
}

// 只读 defaultConfig 的直接赋值，排除插件版本、注释和渠道覆盖值。
fn gradle_fields(content: &str) -> Option<(Range<usize>, Option<Range<usize>>)> {
    let token =
        Regex::new(r#"(?s)/\*.*?\*/|//[^\r\n]*|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\w+|\S"#)
            .unwrap();
    let tokens: Vec<_> = token
        .find_iter(content)
        .filter(|m| !m.as_str().starts_with("//") && !m.as_str().starts_with("/*"))
        .collect();
    let mut depth = 0usize;
    let mut config_depth = None;
    let (mut name, mut code) = (None, None);
    for (index, field) in tokens.iter().enumerate() {
        match field.as_str() {
            "{" => {
                depth += 1;
                if index > 0 && tokens[index - 1].as_str() == "defaultConfig" {
                    config_depth = Some(depth);
                }
            }
            "}" if config_depth == Some(depth) => break,
            "}" => depth = depth.checked_sub(1)?,
            "versionName" | "versionCode" if config_depth == Some(depth) => {
                let mut rest = &tokens[index + 1..];
                if rest.first()?.as_str() == "=" {
                    rest = &rest[1..];
                }
                let value = rest.first()?;
                if let Some(next) = rest.get(1)
                    && !matches!(next.as_str(), ";" | "}")
                    && !content[value.end()..next.start()].contains('\n')
                {
                    continue;
                }
                if field.as_str() == "versionCode" {
                    code = Some(value.range());
                } else if value.len() >= 2 && value.as_str().starts_with(['"', '\'']) {
                    name = Some(value.start() + 1..value.end() - 1);
                }
            }
            _ => {}
        }
    }
    Some((name?, code))
}

impl FileEditor for GameEditor {
    fn name(&self) -> &str {
        self.file_patterns()[0]
    }

    fn file_patterns(&self) -> &[&str] {
        match self {
            Self::Gradle => &["build.gradle", "build.gradle.kts"],
            Self::AndroidProperties => &["gradle.properties", "version.properties"],
            Self::AndroidManifest => &["AndroidManifest.xml"],
            Self::Plist => &["Info.plist"],
            Self::Xcode => &["project.pbxproj"],
            Self::Unity => &["ProjectSettings.asset"],
            Self::Godot => &["project.godot"],
        }
    }

    fn candidate_files(&self) -> Vec<&str> {
        match self {
            Self::Gradle => vec![
                "build.gradle",
                "build.gradle.kts",
                "app/build.gradle",
                "app/build.gradle.kts",
                "android/app/build.gradle",
                "android/app/build.gradle.kts",
                "proj.android/app/build.gradle",
                "proj.android/app/build.gradle.kts",
                "proj.android/taptap/build.gradle",
                "proj.android/taptap/build.gradle.kts",
                "proj.android-studio/app/build.gradle",
                "native/engine/android/app/build.gradle",
            ],
            Self::AndroidProperties => vec![
                "gradle.properties",
                "version.properties",
                "android/gradle.properties",
                "proj.android/gradle.properties",
                "proj.android/version.properties",
            ],
            Self::AndroidManifest => vec![
                "AndroidManifest.xml",
                "src/main/AndroidManifest.xml",
                "app/src/main/AndroidManifest.xml",
                "android/app/src/main/AndroidManifest.xml",
                "proj.android/AndroidManifest.xml",
                "proj.android/app/AndroidManifest.xml",
                "proj.android/app/src/main/AndroidManifest.xml",
                "proj.android/taptap/src/main/AndroidManifest.xml",
                "proj.android-studio/app/AndroidManifest.xml",
                "native/engine/android/app/AndroidManifest.xml",
            ],
            Self::Plist => vec![
                "Info.plist",
                "ios/Info.plist",
                "ios/{}/Info.plist",
                "proj.ios/Info.plist",
                "proj.ios_mac/ios/Info.plist",
                "proj.ios_mac/mac/Info.plist",
                "native/engine/ios/Info.plist",
            ],
            Self::Xcode => vec![
                "{}/project.pbxproj",
                "ios/{}/project.pbxproj",
                "proj.ios/{}/project.pbxproj",
                "proj.ios_mac/{}/project.pbxproj",
            ],
            Self::Unity => vec!["ProjectSettings/ProjectSettings.asset"],
            Self::Godot => vec!["project.godot"],
        }
    }

    fn is_platform_config(&self) -> bool {
        true
    }

    fn find_version(&self, content: &str) -> Option<VersionPosition> {
        let fields = self.fields(content)?;
        let range = fields.versions.first()?;
        Some(VersionPosition {
            start: range.start,
            end: range.end,
        })
    }

    fn edit(
        &self,
        content: &str,
        _location: &VersionLocation,
        new_version: &str,
    ) -> Result<String> {
        let fields = self
            .fields(content)
            .ok_or_else(|| EditorError::VersionNotFound(self.name().into()))?;
        let version = match self {
            Self::Plist | Self::Xcode | Self::Unity => numeric_version(new_version),
            _ => new_version,
        };
        semver::Version::parse(version)
            .map_err(|e| EditorError::VersionFormatError(e.to_string()))?;
        edit_release_fields(content, &fields.versions, version, fields.builds)
    }
}
