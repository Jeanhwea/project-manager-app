//! 游戏和移动端发布配置。只定位静态字段，在原文中替换数值，保留工程脚本、变量和模板。

#[cfg(test)]
mod tests;

use super::position::{FieldKind, dotted_number, is_number, range_of};
use super::{EditorError, FileEditor, Result, VersionLocation};
use regex::Regex;
use roxmltree::{Document, ParsingOptions};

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

// 单个配置块中的重复赋值具有歧义，拒绝猜测哪一处才是最终生效的值。
fn assign<'a>(slot: &mut Option<&'a str>, value: &'a str) -> Option<()> {
    if slot.replace(value).is_some() {
        return None;
    }
    Some(())
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

impl GameEditor {
    fn fields(&self, content: &str) -> Option<VersionLocation> {
        let (version, android, apple) = match self {
            Self::Gradle => {
                let (name, code) = gradle_fields(content)?;
                (name, code, None)
            }
            Self::AndroidProperties => {
                let (mut name, mut code) = (None, None);
                let mut continued = false;
                for line in content.lines() {
                    // properties 中反斜杠续行的内容属于上一项。
                    let following = continued;
                    continued = (line.len() - line.trim_end_matches('\\').len()) % 2 == 1;
                    if following || continued {
                        continue;
                    }
                    if let Some((key, value)) = line.split_once('=') {
                        match key.trim() {
                            "VERSION_NAME" => assign(&mut name, value.trim())?,
                            "VERSION_CODE" => assign(&mut code, value.trim())?,
                            _ => {}
                        }
                    }
                }
                (name?, code, None)
            }
            Self::AndroidManifest => {
                let doc = Document::parse(content).ok()?;
                let root = doc.root_element();
                if !root.has_tag_name("manifest") {
                    return None;
                }
                let attr = |name| {
                    let attr = root
                        .attribute_node(("http://schemas.android.com/apk/res/android", name))?;
                    content.get(attr.range_value())
                };
                (attr("versionName")?, attr("versionCode"), None)
            }
            Self::Plist => {
                let (version, build) = plist_fields(content)?;
                (version, None, build)
            }
            Self::Xcode => return xcode_fields(content),
            Self::Unity => unity_fields(content)?,
            Self::Godot => {
                let mut application = false;
                let mut version = None;
                for line in content.lines() {
                    let line = line.split(';').next()?.trim();
                    if line.starts_with('[') {
                        application = line == "[application]";
                    } else if application
                        && let Some((key, value)) = line.split_once('=')
                        && key.trim() == "config/version"
                    {
                        assign(
                            &mut version,
                            value.trim().strip_prefix('"')?.strip_suffix('"')?,
                        )?;
                    }
                }
                (version?, None, None)
            }
        };
        // 如 @TENNIS_VERSION@、$(MARKETING_VERSION) 或 Gradle 变量都由上游生成。
        if !dotted_number(version) && semver::Version::parse(version).is_err() {
            return None;
        }
        let mut location = VersionLocation::single(range_of(content, version)?);
        if let Some(code) = android.filter(|s| is_number(s)) {
            location.push(FieldKind::Android, range_of(content, code)?);
        }
        if let Some(code) = apple.filter(|s| dotted_number(s)) {
            location.push(FieldKind::Apple, range_of(content, code)?);
        }
        Some(location)
    }
}

// Apple 的 XML plist 含标准 DOCTYPE。只遍历根字典里的键值对，不下钻到扩展配置。
fn plist_fields(content: &str) -> Option<(&str, Option<&str>)> {
    let doc = Document::parse_with_options(
        content,
        ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let dict = root.first_element_child()?;
    if !root.has_tag_name("plist")
        || !dict.has_tag_name("dict")
        || dict.next_sibling_element().is_some()
    {
        return None;
    }
    let (mut version, mut build) = (None, None);
    let mut children = dict.children().filter(|n| n.is_element());
    while let Some(key) = children.next() {
        if !key.has_tag_name("key") {
            return None;
        }
        let value = children.next()?;
        let slot = match key.text() {
            Some("CFBundleShortVersionString") if value.has_tag_name("string") => &mut version,
            Some("CFBundleVersion")
                if value.has_tag_name("string") || value.has_tag_name("integer") =>
            {
                &mut build
            }
            _ => continue,
        };
        let text = value.first_child()?;
        if !text.is_text() || text.next_sibling().is_some() {
            return None;
        }
        assign(slot, content.get(text.range())?.trim())?;
    }
    Some((version?, build))
}

// Unity 的 iPhone 只能来自 PlayerSettings.buildNumber，不能跨到同级的其他映射。
fn unity_fields(content: &str) -> Option<(&str, Option<&str>, Option<&str>)> {
    let (mut version, mut android, mut apple) = (None, None, None);
    let mut settings = false;
    let mut indent = None;
    let mut in_build = false;
    let mut build_indent = None;
    for line in content.lines() {
        let line = line.split('#').next()?.trim_end();
        if line.is_empty() {
            continue;
        }
        let entry = line.trim_start();
        let level = line.len() - entry.len();
        if level == 0 {
            settings = entry == "PlayerSettings:";
            continue;
        }
        if !settings {
            continue;
        }
        let direct = level == *indent.get_or_insert(level);
        if direct {
            in_build = entry == "buildNumber:";
        }
        let Some((key, raw)) = entry.split_once(':') else {
            continue;
        };
        let value = unquote(raw.trim());
        match key {
            "bundleVersion" if direct => assign(&mut version, value)?,
            "AndroidBundleVersionCode" if direct => assign(&mut android, value)?,
            _ if in_build && !direct => {
                if level == *build_indent.get_or_insert(level) && key == "iPhone" {
                    assign(&mut apple, value)?;
                }
            }
            _ => {}
        }
    }
    Some((version?, android, apple))
}

// 两种工程文件均使用 C 风格注释。保留字符串为单个词，避免把其中的示例当成设置。
fn tokens(content: &str) -> Vec<regex::Match<'_>> {
    let pattern = Regex::new(
        r#"(?s)/\*.*?\*/|//[^\r\n]*|""".*?"""|'''.*?'''|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[\w.]+|\S"#,
    ).unwrap();
    pattern
        .find_iter(content)
        .filter(|m| !m.as_str().starts_with("//") && !m.as_str().starts_with("/*"))
        .collect()
}

// Xcode 会为 Debug 和 Release 重复配置版本。只同步版本一致的目标。
fn xcode_fields(content: &str) -> Option<VersionLocation> {
    let tokens = tokens(content);
    let mut location = VersionLocation::default();
    for (index, head) in tokens.windows(3).enumerate() {
        if head[0].as_str() != "buildSettings"
            || head[1].as_str() != "="
            || head[2].as_str() != "{"
        {
            continue;
        }
        let rest = &tokens[index + 3..];
        let end = rest.iter().position(|m| m.as_str() == "}")?;
        let (mut version, mut code) = (None, None);
        for line in rest[..end].split(|m| m.as_str() == ";") {
            if let [key, equals, value] = line
                && equals.as_str() == "="
            {
                let value = unquote(value.as_str());
                match key.as_str() {
                    "MARKETING_VERSION" => assign(&mut version, value)?,
                    "CURRENT_PROJECT_VERSION" => assign(&mut code, value)?,
                    _ => {}
                }
            }
        }
        if let Some(version) = version.filter(|s| dotted_number(s)) {
            if let Some(first) = location.project_version()
                && version != &content[first]
            {
                return None;
            }
            location.push(FieldKind::Version, range_of(content, version)?);
            if let Some(code) = code.filter(|s| dotted_number(s)) {
                location.push(FieldKind::Apple, range_of(content, code)?);
            }
        }
    }
    location.project_version()?;
    Some(location)
}

// 只读 defaultConfig 的直接赋值，排除插件版本、注释和渠道覆盖值。
fn gradle_fields(content: &str) -> Option<(&str, Option<&str>)> {
    let tokens = tokens(content);
    let mut depth = 0usize;
    let mut config_depth = None;
    let mut found = false;
    let (mut name, mut code) = (None, None);
    for (index, field) in tokens.iter().enumerate() {
        match field.as_str() {
            "{" => {
                depth += 1;
                if index > 0 && tokens[index - 1].as_str() == "defaultConfig" {
                    if found {
                        return None;
                    }
                    found = true;
                    config_depth = Some(depth);
                }
            }
            "}" => {
                if config_depth == Some(depth) {
                    config_depth = None;
                }
                depth = depth.checked_sub(1)?;
            }
            "versionName" | "versionCode" if config_depth == Some(depth) => {
                let prev = tokens[index - 1];
                if !matches!(prev.as_str(), "{" | ";" | "}")
                    && !content[prev.end()..field.start()].contains('\n')
                {
                    continue;
                }
                let slot = if field.as_str() == "versionCode" {
                    &mut code
                } else {
                    &mut name
                };
                let mut rest = &tokens[index + 1..];
                if rest.first()?.as_str() == "=" {
                    rest = &rest[1..];
                }
                let value = rest.first()?;
                let next = rest.get(1)?;
                if !matches!(next.as_str(), ";" | "}")
                    && (!content[value.end()..next.start()].contains('\n')
                        || matches!(next.as_str(), "+" | "-" | "*" | "/" | "."))
                {
                    // 动态赋值也占用这个键，避免随后误用同名常量。
                    assign(slot, "")?;
                } else if field.as_str() == "versionCode" {
                    assign(slot, value.as_str())?;
                } else if value.len() >= 2 && value.as_str().starts_with(['"', '\'']) {
                    assign(slot, unquote(value.as_str()))?;
                } else {
                    return None;
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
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
                "native/engine/android/app/build.gradle.kts",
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
                "native/engine/android/app/src/main/AndroidManifest.xml",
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
        !matches!(self, Self::Unity | Self::Godot)
    }

    fn parse(&self, content: &str) -> Result<VersionLocation> {
        self.fields(content)
            .ok_or_else(|| EditorError::VersionNotFound(self.name().into()))
    }

    fn numeric_only(&self) -> bool {
        matches!(self, Self::Plist | Self::Xcode | Self::Unity)
    }
}
