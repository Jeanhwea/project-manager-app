//! 验证静态游戏配置的局部改写和派生字段的保留。

use super::*;
use crate::domain::editor::cmake::CMakeListsEditor;
use crate::domain::editor::{
    EditorRegistry, detect_config_files, extract_fallback_version, resolve_config_files,
};
use std::fs;

fn edit(editor: &dyn FileEditor, source: &str, target: &str) -> String {
    let location = editor.parse(source).unwrap();
    let result = editor.edit(source, &location, target).unwrap();
    let updated = editor.parse(&result).unwrap();
    assert_eq!(editor.edit(&result, &updated, target).unwrap(), result);
    result
}

#[test]
fn cmake_bumps_only_the_game_version_and_a_literal_android_code() {
    let source = "cmake_minimum_required(VERSION 3.22)\r\n# project(example VERSION 8.0.0)\r\nproject(${APP_NAME}\r\n VERSION 0.2.1\r\n LANGUAGES C CXX)\r\nset(APP_VERSION_CODE 6)\r\n";
    assert_eq!(
        edit(&CMakeListsEditor, source, "0.2.2-beta"),
        source.replace("0.2.1", "0.2.2").replace("CODE 6", "CODE 7")
    );
    let dynamic = source.replace("CODE 6", "CODE \"${TENNIS_BUILD}\"");
    assert_eq!(
        edit(&CMakeListsEditor, &dynamic, "0.3.0"),
        dynamic.replace("0.2.1", "0.3.0")
    );
}

#[test]
fn gradle_preserves_flavors_sdk_versions_comments_and_expressions() {
    let source = r#"plugins { id 'com.android.application' version '8.11.1' }
android {
    /* defaultConfig { versionName "3.0.0" } */
    defaultConfig {
        // versionCode 100
        minSdkVersion 23
        externalNativeBuild { cmake { version '3.22.1' } }
        versionCode 99 // 当前版本
        versionName '1.0'
    }
    productFlavors { demo { versionName "5.0"; versionCode 5 } }
}"#;
    assert_eq!(
        edit(&GameEditor::Gradle, source, "1.1.0"),
        source
            .replace("Code 99", "Code 100")
            .replace("'1.0'", "'1.1.0'")
    );
    let kotlin =
        r#"android { defaultConfig { versionName = "1.2.3"; versionCode = 1 + offset } }"#;
    assert_eq!(
        edit(&GameEditor::Gradle, kotlin, "1.2.4"),
        kotlin.replace("1.2.3", "1.2.4")
    );
    assert_eq!(
        edit(
            &GameEditor::Gradle,
            &kotlin.replace("1 + offset", "3"),
            "1.2.4"
        ),
        kotlin.replace("1 + offset", "4").replace("1.2.3", "1.2.4")
    );
}

#[test]
fn apk_attributes_are_scoped_to_the_manifest_root() {
    let xml = r#"<manifest xmlns:a="http://schemas.android.com/apk/res/android"
        a:versionName="1.0" a:versionCode="9"><application a:versionCode="1"/></manifest>"#;
    assert_eq!(
        edit(&GameEditor::AndroidManifest, xml, "1.2.0"),
        xml.replace("1.0", "1.2.0").replace("\"9\"", "\"10\"")
    );
    assert!(
        GameEditor::AndroidManifest
            .find_version(&xml.replace("1.0", "@string/name"))
            .is_none()
    );
}

#[test]
fn android_properties_reject_overflow() {
    let source = "VERSION_NAME=1.2.3\r\nVERSION_CODE=8\r\n";
    assert_eq!(
        edit(&GameEditor::AndroidProperties, source, "1.2.4"),
        "VERSION_NAME=1.2.4\r\nVERSION_CODE=9\r\n"
    );
    let source = source.replace("=8", "=2100000000");
    let location = GameEditor::AndroidProperties.parse(&source).unwrap();
    assert!(
        GameEditor::AndroidProperties
            .edit(&source, &location, "1.2.4")
            .is_err()
    );
}

#[test]
fn plist_increments_the_last_component_and_keeps_xcode_variables() {
    let xml = r#"<?xml version="1.0"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleVersion</key><string>1.0</string>
<key>CFBundleShortVersionString</key>
<string>1.2.3</string>
<key>meta</key><dict><key>CFBundleVersion</key><string>5</string></dict>
</dict></plist>"#;
    assert_eq!(
        edit(&GameEditor::Plist, xml, "1.3.0-rc.1"),
        xml.replace("1.2.3", "1.3.0").replace(">1.0<", ">1.1<")
    );
    let generated = xml.replace(">1.0<", ">$(CURRENT_PROJECT_VERSION)<");
    assert_eq!(
        edit(&GameEditor::Plist, &generated, "1.3.0"),
        generated.replace("1.2.3", "1.3.0")
    );
    assert!(
        GameEditor::Plist
            .find_version(&generated.replace("1.2.3", "$(MARKETING_VERSION)"))
            .is_none()
    );
}

#[test]
fn xcode_synchronizes_matching_configurations_only() {
    let block =
        "buildSettings = {\n CURRENT_PROJECT_VERSION = 49;\n MARKETING_VERSION = 2.1;\n};\n";
    let configs = block.repeat(2);
    assert_eq!(
        edit(&GameEditor::Xcode, &configs, "2.1.1"),
        configs.replace("49;", "50;").replace("2.1;", "2.1.1;")
    );
    assert!(
        GameEditor::Xcode
            .find_version(&configs.replacen("2.1;", "5.0;", 1))
            .is_none()
    );
}

#[test]
fn unity_and_godot_keep_engine_and_other_settings() {
    let unity = "PlayerSettings:\n  bundleVersion: 0.2\n  buildNumber:\n    iPhone: 39\n    tvOS: 4\n  AndroidBundleVersionCode: 7\n";
    assert_eq!(
        edit(&GameEditor::Unity, unity, "0.3.0"),
        unity
            .replace("0.2", "0.3.0")
            .replace("39", "40")
            .replace("Code: 7", "Code: 8")
    );
    let godot = "config_version=5\n[application]\n\nconfig/name=\"game\"\nconfig/version=\"1.3\"\n[other]\nconfig/version=\"2.0\"\n";
    assert_eq!(
        edit(&GameEditor::Godot, godot, "1.4.0"),
        godot.replace("1.3", "1.4.0")
    );
}

#[test]
fn cocos_discovery_prefers_the_project_version_and_skips_generated_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let registry = EditorRegistry::default_with_editors();
    let write = |path: &str, content: &str| {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    };
    let gradle = "proj.android/app/build.gradle";
    let plist = "proj.ios_mac/ios/Info.plist";
    write(
        gradle,
        "android { defaultConfig { versionName '1.0'; versionCode 1 } }",
    );
    let files = resolve_config_files(&registry, root, &[]).unwrap();
    assert_eq!(
        extract_fallback_version(&registry, &files).as_deref(),
        Some("1.0.0")
    );
    write(
        "CMakeLists.txt",
        "project(app VERSION 0.2.1)\nset(APP_VERSION_CODE 6)",
    );
    write(
        plist,
        "<plist><dict><key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>",
    );
    write(
        "cocos2d/proj.android/app/build.gradle",
        "defaultConfig { versionName '2.0' }",
    );
    assert_eq!(
        detect_config_files(&registry, root).unwrap(),
        ["CMakeLists.txt", gradle, plist]
    );
    let files = resolve_config_files(&registry, root, &[]).unwrap();
    assert_eq!(
        extract_fallback_version(&registry, &files).as_deref(),
        Some("0.2.1")
    );

    write(
        gradle,
        "defaultConfig {\nversionCode appVersion.VERSION_CODE.toInteger()\nversionName appVersion.VERSION_NAME\n}",
    );
    write(
        plist,
        "<plist><dict><key>CFBundleShortVersionString</key><string>@TENNIS_VERSION@</string></dict></plist>",
    );
    write(
        "proj.android/taptap/build.gradle",
        "apply from: 'taptap.gradle'",
    );
    assert_eq!(
        detect_config_files(&registry, root).unwrap(),
        ["CMakeLists.txt"]
    );
}
