//! 编辑器注册表：按文件名把路径分发到对应的 FileEditor 实现。
//! 注册顺序即匹配优先级，detect_editor 取第一个 matches_file 为真的编辑器。

use super::app_json::AppJsonEditor;
use super::cargo_toml::CargoTomlEditor;
use super::cmake::CMakeListsEditor;
use super::file_editor::FileEditor;
use super::game::GameEditor;
use super::homebrew::HomebrewFormulaEditor;
use super::package_json::PackageJsonEditor;
use super::pom_xml::PomXmlEditor;
use super::project_py::PythonVersionEditor;
use super::pyproject::PyprojectEditor;
use super::tauri_conf::TauriConfEditor;
use super::version_text::VersionTextEditor;
use std::path::Path;

/// 已注册编辑器的集合。
pub struct EditorRegistry {
    editors: Vec<Box<dyn FileEditor>>,
    manifest_names: Vec<String>,
}

impl std::fmt::Debug for EditorRegistry {
    // dyn FileEditor 无法 Debug，只输出数量
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorRegistry")
            .field("editors", &self.editors.len())
            .finish()
    }
}

impl EditorRegistry {
    /// 不含任何编辑器的空注册表。
    pub fn new() -> Self {
        Self {
            editors: Vec::new(),
            manifest_names: Vec::new(),
        }
    }

    /// 注册全部内置编辑器，顺序决定了文件名的匹配优先级。
    pub fn default_with_editors() -> Self {
        Self::new()
            .register_manifest(CargoTomlEditor)
            .register_manifest(PackageJsonEditor)
            .register(VersionTextEditor)
            .register_manifest(CMakeListsEditor)
            .register(GameEditor::Gradle)
            .register(GameEditor::AndroidProperties)
            .register(GameEditor::AndroidManifest)
            .register(GameEditor::Plist)
            .register(GameEditor::Xcode)
            .register(GameEditor::Unity)
            .register(GameEditor::Godot)
            .register(HomebrewFormulaEditor)
            .register_manifest(PomXmlEditor)
            .register(PythonVersionEditor)
            .register_manifest(PyprojectEditor)
            .register_manifest(TauriConfEditor)
            .register_manifest(AppJsonEditor)
    }

    // 只有项目清单能独立标识子项目，平台模板和源码中的版本仍按候选路径查找。
    fn register_manifest(mut self, editor: impl FileEditor + 'static) -> Self {
        self.manifest_names
            .extend(editor.file_patterns().iter().map(|name| name.to_string()));
        self.register(editor)
    }

    /// 按注册顺序返回可在子目录中识别的项目清单文件名。
    pub(super) fn manifest_names(&self) -> &[String] {
        &self.manifest_names
    }

    /// 追加一个编辑器并返回自身，便于链式注册。
    pub fn register(mut self, editor: impl FileEditor + 'static) -> Self {
        self.editors.push(Box::new(editor));
        self
    }

    /// 找出能处理该路径的编辑器，没有任何编辑器匹配时返回 None。
    pub fn detect_editor(&self, path: &Path) -> Option<&dyn FileEditor> {
        self.editors
            .iter()
            .find(|editor| editor.matches_file(path))
            .map(|e| e.as_ref())
    }

    /// 汇总所有编辑器的候选路径，供自动探测时逐个检查是否存在。
    pub fn candidate_files(&self) -> Vec<&str> {
        self.editors
            .iter()
            .flat_map(|editor| editor.candidate_files())
            .collect()
    }
}

impl Default for EditorRegistry {
    /// 默认即内置全部编辑器。
    fn default() -> Self {
        Self::default_with_editors()
    }
}
