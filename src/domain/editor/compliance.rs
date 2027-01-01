//! 对全部编辑器验证目标字段的选择和非版本内容的逐字节保留。

use super::*;
use std::path::Path;

fn check_edit(file: &str, source: &str, expected: &str) {
    let registry = EditorRegistry::default_with_editors();
    let editor = registry.detect_editor(Path::new(file)).unwrap();
    let actual = editor.edit(source, "10.0.0").unwrap();
    assert_eq!(actual, expected, "{file}");
    assert_eq!(editor.edit(&actual, "10.0.0").unwrap(), actual, "{file}");
}

#[test]
fn json_selects_the_exact_path_even_when_versions_repeat() {
    for file in ["package.json", "tauri.conf.json"] {
        let source =
            "{\r\n  \"nested\": {\"version\":\"1.0.0\"},\r\n  \"version\" : \"1.0.0\"\r\n}\r\n";
        check_edit(file, source, &source.replace(": \"1.0.0\"", ": \"10.0.0\""));
    }
    let source = r#"{"version":"3","expo":{"extra":{"version":"2"},"version":"1.0.0"}}"#;
    check_edit("app.json", source, &source.replace("1.0.0", "10.0.0"));
}

#[test]
fn creator_insertion_preserves_json_and_requires_a_missing_game_version() {
    let metadata = r#""uuid":"game","creator":{"version":"3.8.8"}"#;
    let named = format!(r#"{{"meta":{{"name":"other"}},{metadata},"name":"赛车\"A\""}}"#);
    check_edit(
        "package.json",
        &named,
        &format!(r#"{},"version":"10.0.0"}}"#, &named[..named.len() - 1]),
    );
    check_edit(
        "package.json",
        &format!("{{{metadata}}}"),
        &format!(r#"{{"version":"10.0.0",{metadata}}}"#),
    );
    check_edit(
        "package.json",
        &format!("  {{\r\n\t{metadata}\r\n}}\r\n"),
        &format!("  {{\r\n\t\"version\": \"10.0.0\",\r\n\t{metadata}\r\n}}\r\n"),
    );
    let editor = package_json::PackageJsonEditor;
    for source in [
        r#"{"private":true,"workspaces":["packages/*"]}"#,
        r#"{"creator":{"version":"3.8.8"}}"#,
        r#"{"uuid":"game","creator":{"version":"latest"}}"#,
        r#"{"uuid":"game","creator":{"version":"3.8.8"},"version":null}"#,
        r#"{"uuid":"game","creator":{"version":"3.8.8"},"version":"${VERSION}"}"#,
    ] {
        assert!(editor.edit(source, "1.0.0").is_err(), "{source}");
    }
}

#[test]
fn toml_does_not_touch_comments_similar_keys_or_inline_dependencies() {
    for (file, table) in [
        ("Cargo.toml", "package"),
        ("pyproject.toml", "project"),
        ("pyproject.toml", "tool.poetry"),
    ] {
        let source = format!(
            "[{table}]\r\n# version = \"3.0.0\"\r\nrust-version = \"1.80\"\r\nname = \"示例\"\r\nversion = '1.0.0' # 发布\r\n[dependencies]\r\nlib = {{ version = \"1.0.0\" }}\r\n"
        );
        check_edit(file, &source, &source.replace("'1.0.0'", "'10.0.0'"));
    }
}

#[test]
fn pom_edits_only_the_direct_project_version() {
    let source = r#"<project xmlns="urn:test"><parent><version>2.0.0</version></parent>
<!-- <version>3.0.0</version> -->
<version> 1.0.0-SNAPSHOT </version><dependencies><dependency><version>2</version></dependency></dependencies></project>"#;
    check_edit(
        "pom.xml",
        source,
        &source.replace("1.0.0-SNAPSHOT", "10.0.0"),
    );
}

#[test]
fn text_and_scripts_preserve_surrounding_text() {
    check_edit("version.txt", "  v1.2.3-rc.1+build.8\r\n", "  v10.0.0\r\n");
    for (file, source) in [
        (
            "__version__.py",
            "# __version__ = '2'\n__version__ = '1.0.0'  # 保留\n",
        ),
        ("app.rb", "# version \"3\"\n  version \"1.0.0\"\n"),
        (
            "CMakeLists.txt",
            "project(app\n  # VERSION 9.8.7\n  VERSION 1.0.0)\n",
        ),
    ] {
        check_edit(file, source, &source.replace("1.0.0", "10.0.0"));
    }
}

#[test]
fn missing_or_ambiguous_fields_are_rejected() {
    let registry = EditorRegistry::default_with_editors();
    for (file, source) in [
        ("package.json", r#"["1.0.0"]"#),
        ("tauri.conf.json", r#"{"version":"1.json"}"#),
        (
            "app.rb",
            "class App < Formula\n  resource 'dep' do\n    version '2.2.2'\n  end\nend",
        ),
        (
            "version.py",
            "__version__ = '1.0.0'\n__version__ = '2.0.0'\n",
        ),
        ("app.json", r#"{"expo":["1.0.0"]}"#),
        ("package.json", r#"{"nested":{"version":"1.0.0"}}"#),
        ("tauri.conf.json", r#"{"version":"../package.json"}"#),
        ("app.json", r#"{"expo":{},"version":"1.0.0"}"#),
        ("package.json", r#"{"version":"1.0.0","version":"2.0.0"}"#),
        ("Cargo.toml", "[package]\nrust-version = \"1.72\"\n"),
        ("pyproject.toml", "[project]\n# version = \"1.0.0\"\n"),
        (
            "pom.xml",
            "<project><parent><version>3</version></parent></project>",
        ),
        (
            "pom.xml",
            "<project><version>${revision}</version></project>",
        ),
        ("version.py", "other__version__ = '3.0.0'"),
        ("version.txt", "1.0.0\n2.0.0\n"),
    ] {
        let editor = registry.detect_editor(Path::new(file)).unwrap();
        assert!(editor.parse(source).is_err(), "{file} {source}");
    }
}

#[test]
fn verify_rejects_an_unplanned_change_even_when_the_size_is_unchanged() {
    let editor = game::GameEditor::AndroidProperties;
    let source = "# car\r\nVERSION_CODE=9\r\nKEY=a\r\nVERSION_NAME=1.0\r\nEND=1\r\n";
    let changes = editor.parse(source).unwrap().plan(source, "1.0.1").unwrap();
    let edited = editor.edit(source, "1.0.1").unwrap();
    for changed in [
        edited.replace("car", "cat"),
        edited.replace("KEY=a", "KEY=b"),
        edited.replace("END=1", "END=2"),
        edited.replace("\r\n", "\n"),
        edited.replace("CODE=10", "CODE=11"),
        edited.replace("1.0.1", "1.0.2"),
        edited.replace("VERSION_CODE", "OTHER_CODE"),
    ] {
        let result = editor
            .parse(&changed)
            .unwrap()
            .verify(source, &changed, &changes);
        assert!(
            matches!(result, Err(EditorError::FormatPreservationError(_))),
            "{changed:?}"
        );
    }
}

#[test]
fn invalid_ranges_are_rejected_before_replacement() {
    use super::position::FieldKind;
    for range in [0..0, 0..2, 3..9] {
        assert!(
            VersionLocation::single(range)
                .plan("车1.0.0", "1.0.1")
                .is_err()
        );
    }
    let mut location = VersionLocation::single(0..5);
    location.push(FieldKind::Android, 4..5);
    assert!(location.plan("1.0.0", "1.0.1").is_err());
}

#[test]
fn validates_the_full_target_and_allows_long_prereleases() {
    let text = version_text::VersionTextEditor;
    let cmake = cmake::CMakeListsEditor;
    let version = "1.2.3-preview.12345+20260102";
    assert_eq!(text.edit("1.0.0", version).unwrap(), version);
    for bad in ["1.0.0 x", "1.0.0-\nnew", "1.0.0+<tag>", ""] {
        assert!(text.edit("1.0.0", bad).is_err());
        assert!(cmake.edit("project(app VERSION 1.0.0)", bad).is_err());
    }
}

#[test]
fn toml_follows_workspace_inheritance_and_pyproject_priority() {
    for (file, source) in [
        (
            "Cargo.toml",
            "[package]\nversion.workspace = true\n[workspace.package]\nversion = '1.2.3'\n",
        ),
        (
            "pyproject.toml",
            "[tool.poetry]\nversion='2.0'\n[project]\n'version' = '1.2.3'\n",
        ),
    ] {
        check_edit(file, source, &source.replace("1.2.3", "10.0.0"));
    }
}

#[test]
fn never_overwrite_ambiguous_or_computed_platform_versions() {
    let registry = EditorRegistry::default_with_editors();
    for (file, source) in [
        (
            "build.gradle",
            r#"defaultConfig { versionName "1.2"; versionName "2.0" }"#,
        ),
        (
            "build.gradle.kts",
            r#"defaultConfig { other.versionName = "1.2" }"#,
        ),
        (
            "build.gradle",
            r#"defaultConfig { versionName "1.2"; versionName project.version }"#,
        ),
        ("build.gradle", r#"defaultConfig { versionName "1.2" "#),
        ("gradle.properties", "OTHER=string\\\nVERSION_NAME=1.0\n"),
        ("gradle.properties", "VERSION_NAME=1.0\nVERSION_NAME=2.0\n"),
        (
            "Info.plist",
            "<plist><dict><key>CFBundleShortVersionString</key><string>1.0</string><key>CFBundleShortVersionString</key><string>2.0</string></dict></plist>",
        ),
        (
            "Info.plist",
            "<plist><dict><key>CFBundleShortVersionString</key><string>1.0<!-- template -->.5</string></dict></plist>",
        ),
        (
            "project.pbxproj",
            "/* buildSettings = {\nMARKETING_VERSION = 1.2;\n}; */",
        ),
        (
            "project.godot",
            "[application]\nconfig/version=\"1.0\" + suffix\n",
        ),
        (
            "ProjectSettings.asset",
            "PlayerSettings:\n  other:\n    bundleVersion: 1.0\n",
        ),
        (
            "CMakeLists.txt",
            "#[[\nproject(example VERSION 1.2.3)\n]]\n",
        ),
    ] {
        let editor = registry.detect_editor(Path::new(file)).unwrap();
        assert!(editor.edit(source, "2.0.1").is_err(), "{file} {source}");
    }
}

#[test]
fn unity_build_number_is_scoped_to_the_build_number_mapping() {
    let source = "PlayerSettings:\n  bundleVersion: '1.0'\n  buildNumber:\n    tvOS: 1\n  other:\n    iPhone: 39\n    AndroidBundleVersionCode: 9\n";
    check_edit(
        "ProjectSettings.asset",
        source,
        &source.replace("1.0", "10.0.0"),
    );
}

#[test]
fn static_fields_keep_comments_examples_and_nested_resource_versions() {
    for (file, source) in [
        (
            "app.rb",
            "class App < Formula\n  desc 'test'\n  resource 'demo' do\n    version '9.0.0'\n  end\n  version '1.0.0' # keep\nend\n",
        ),
        (
            "version.py",
            "'''\n__version__ = '2.0.0'\n'''\n__version__ = \"1.0.0\"\n",
        ),
        (
            "CMakeLists.txt",
            "#[=[\nproject(example VERSION 9.8.7)\n]=]\nproject(real VERSION \"1.0.0\")\n",
        ),
        (
            "project.pbxproj",
            "/* buildSettings = { MARKETING_VERSION = 4; }; */\nbuildSettings = {\n  MARKETING_VERSION = \"1.0.0\";\n};\n",
        ),
    ] {
        check_edit(file, source, &source.replace("1.0.0", "10.0.0"));
    }
}

#[test]
fn changed_or_unexpected_files_survive_stale_release_plans() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("version.txt");
    let path = file.to_str().unwrap();
    std::fs::write(&file, "manual").unwrap();
    assert!(write_version(path, Some("1.0.0"), "1.0.1").is_err());
    assert!(write_version(path, None, "1.0.1").is_err());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "manual");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
