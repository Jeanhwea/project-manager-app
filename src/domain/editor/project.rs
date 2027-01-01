//! 结合清单内容和同一项目的配套文件识别工程，标志文件本身不加入写入清单。

use std::path::Path;

/// 从 PEP 621 或 Poetry 的项目名推断单个 Python 包目录。
pub(super) fn python_package(root: &Path) -> Option<String> {
    let path = root.join("pyproject.toml");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let doc = toml_edit::ImDocument::parse(std::fs::read_to_string(path).ok()?).ok()?;
    let name = doc
        .get("project")
        .and_then(|p| p.get("name"))
        .or_else(|| doc.get("tool")?.get("poetry")?.get("name"))?
        .as_str()?;
    let package = name.replace('-', "_");
    (!package.is_empty()
        && package
            .bytes()
            .all(|c| c == b'_' || c.is_ascii_alphanumeric()))
    .then_some(package)
}

/// 只为通过相应编辑器解析的文件说明项目类型和版本来源。
pub(super) fn file_kind(path: &Path, content: &str) -> &'static str {
    let dir = path.parent().unwrap_or(Path::new("."));
    let has = |file: &str| dir.join(file).symlink_metadata().is_ok_and(|m| m.is_file());
    match path.file_name().and_then(|v| v.to_str()).unwrap_or("") {
        "package.json" => {
            let json: serde_json::Value = serde_json::from_str(content).unwrap_or_default();
            if json["uuid"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty())
                && json
                    .pointer("/creator/version")
                    .and_then(|v| v.as_str())
                    .is_some_and(|v| semver::Version::parse(v).is_ok())
            {
                if has("settings/v2/packages/project.json") || has(".creator/default-meta.json") {
                    "Cocos Creator · package.json + 工程配置 · 顶层 version"
                } else {
                    "Cocos Creator · uuid + creator.version · 顶层 version"
                }
            } else if has("src-tauri/tauri.conf.json") && has("src-tauri/Cargo.toml") {
                "Tauri · 前端 package.json + src-tauri · 顶层 version"
            } else if has("app.json")
                && (json["dependencies"].get("expo").is_some()
                    || json["devDependencies"].get("expo").is_some())
            {
                "Expo · package.json + app.json · 顶层 version"
            } else if json.get("workspaces").is_some() || has("pnpm-workspace.yaml") {
                "JavaScript 工作区 · 顶层 version"
            } else {
                "JavaScript · 顶层 version"
            }
        }
        "Cargo.toml" if has("tauri.conf.json") => "Tauri · Cargo.toml + tauri.conf.json",
        "Cargo.toml" => "Rust · Cargo 包或工作区版本",
        "tauri.conf.json" => "Tauri · 顶层 version",
        "app.json" => "Expo · expo.version",
        "pom.xml" => "Maven · project/version",
        "pyproject.toml" => "Python · project 或 tool.poetry 下的 version",
        "CMakeLists.txt"
            if dir.join("cocos2d").is_dir()
                && (dir.join("proj.android").is_dir() || dir.join("proj.ios_mac").is_dir()) =>
        {
            "Cocos2d-x · CMakeLists.txt + cocos2d + 平台工程 · project VERSION"
        }
        "CMakeLists.txt" => "CMake · project VERSION",
        "build.gradle" | "build.gradle.kts" => "Android · defaultConfig.versionName",
        "gradle.properties" | "version.properties" => "Android · VERSION_NAME",
        "AndroidManifest.xml" => "Android · manifest 的 versionName",
        "Info.plist" => "Apple · CFBundleShortVersionString",
        "project.pbxproj" => "Xcode · MARKETING_VERSION",
        "ProjectSettings.asset" => "Unity · PlayerSettings.bundleVersion",
        "project.godot" => "Godot · application 的 config/version",
        "__init__.py" | "version.py" | "__version__.py" => "Python · __version__",
        "version" | "version.txt" => "纯文本 · SemVer",
        _ => "Homebrew · version",
    }
}
