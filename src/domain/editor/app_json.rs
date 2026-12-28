//! Expo app.json 的 expo.version。

use super::package_json::json_version;
use super::{FileEditor, Result, VersionLocation};

/// 处理 Expo 的 app.json，版本号取自 expo.version 字段。
pub struct AppJsonEditor;

impl FileEditor for AppJsonEditor {
    fn name(&self) -> &str {
        "app.json"
    }

    fn file_patterns(&self) -> &[&str] {
        &["app.json"]
    }

    fn locate(&self, content: &str) -> Result<VersionLocation> {
        json_version(content, self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_json_editor_basic() {
        let content = r#"{
  "expo": {
    "name": "my-room-things",
    "slug": "my-room-things",
    "version": "1.0.0",
    "orientation": "portrait",
    "icon": "./assets/images/icon.png",
    "scheme": "myroomthings",
    "userInterfaceStyle": "automatic"
  }
}"#;

        let editor = AppJsonEditor;
        let location = editor.parse(content).unwrap();
        assert!(location.project_version().is_some());

        let edited = editor.edit(content, "1.1.0").unwrap();
        assert!(edited.contains("\"version\": \"1.1.0\""));
        assert!(!edited.contains("\"version\": \"1.0.0\""));
        assert!(edited.contains("\"name\": \"my-room-things\""));
    }

    #[test]
    fn test_app_json_editor_ignores_outer_version() {
        let content = r#"{
  "version": "9.9.9",
  "expo": {
    "name": "app",
    "version": "1.0.0"
  }
}"#;

        let editor = AppJsonEditor;
        let edited = editor.edit(content, "2.0.0").unwrap();
        assert!(edited.contains("\"version\": \"9.9.9\""));
        assert!(edited.contains("\"version\": \"2.0.0\""));
        assert!(!edited.contains("\"version\": \"1.0.0\""));
    }

    #[test]
    fn test_app_json_editor_no_expo() {
        let content = r#"{
  "name": "app"
}"#;
        let editor = AppJsonEditor;
        assert!(editor.parse(content).is_err());
    }

    #[test]
    fn test_app_json_editor_invalid_json() {
        let content = "{ not json";
        let editor = AppJsonEditor;
        assert!(editor.parse(content).is_err());
    }
}
