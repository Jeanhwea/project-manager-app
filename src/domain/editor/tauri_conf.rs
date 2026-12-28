//! tauri.conf.json 的顶层版本。

use super::package_json::json_version;
use super::{FileEditor, Result, VersionLocation};

/// 处理 tauri.conf.json 的顶层 version 字段。
pub struct TauriConfEditor;

impl FileEditor for TauriConfEditor {
    fn name(&self) -> &str {
        "tauri.conf.json"
    }

    fn file_patterns(&self) -> &[&str] {
        &["tauri.conf.json"]
    }

    fn candidate_files(&self) -> Vec<&str> {
        vec!["tauri.conf.json", "src-tauri/tauri.conf.json"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        json_version(content, self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tauri_conf_editor_basic() {
        let content = r#"{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "shared-space-app",
  "version": "0.4.8",
  "identifier": "io.github.jeanhwea.shared-space-app"
}"#;

        let editor = TauriConfEditor;
        let location = editor.parse(content).unwrap();
        assert!(location.project_version().is_some());

        let edited = editor.edit(content, "0.5.0").unwrap();
        assert!(edited.contains("\"version\": \"0.5.0\""));
        assert!(!edited.contains("\"version\": \"0.4.8\""));
        assert!(edited.contains("\"productName\": \"shared-space-app\""));
    }

    #[test]
    fn test_tauri_conf_editor_no_version() {
        let content = r#"{
  "productName": "app"
}"#;
        let editor = TauriConfEditor;
        assert!(editor.parse(content).is_err());
    }

    #[test]
    fn test_tauri_conf_editor_invalid_json() {
        let content = "{ not json";
        let editor = TauriConfEditor;
        assert!(editor.parse(content).is_err());
    }
}
