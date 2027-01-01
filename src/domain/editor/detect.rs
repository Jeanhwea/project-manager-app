//! 配置文件的发现、读取与改写编排：决定 release 要改哪些文件、怎么改，
//! 以及在改完配置文件后再顺带更新哪些 lockfile 并把它们加入 git。

use super::{EditorError, EditorRegistry, FileEditor};
use crate::domain::git::release::{is_gitignored, subproject_files};
use crate::domain::git::{GitOperation, ReleaseError};
use crate::error::{AppError, Result};
use crate::model::operation::ShellOperation;
use crate::model::plan::{AddOperation, DisplayMessage};
use crate::utils;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 从同一个项目根目录解析命令行、.pma.json 和自动发现的路径。
pub fn resolve_config_files(
    registry: &EditorRegistry,
    root: &Path,
    files: &[String],
) -> Result<Vec<String>> {
    let detected;
    let files = if files.is_empty() {
        detected = discover(registry, root, Discovery::Release)?;
        &detected
    } else {
        files
    };
    let mut paths = Vec::new();
    for file in files {
        let path = root.join(file);
        if registry.detect_editor(&path).is_none() {
            return Err(ReleaseError::UnknownFileType { path: file.clone() }.into());
        }
        let path = path.to_string_lossy().replace('\\', "/");
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

/// 生成 .pma.json 时列出全部候选，便于用户选择需要同步的项目。
pub fn detect_config_files(registry: &EditorRegistry, root: &Path) -> Result<Vec<String>> {
    discover(registry, root, Discovery::Init)
}

enum Discovery {
    Init,
    Release,
}

fn discover(registry: &EditorRegistry, root: &Path, mode: Discovery) -> Result<Vec<String>> {
    let mut files = Vec::new();
    for candidate in registry.candidate_files() {
        for relative in expand_glob_pattern(root, candidate) {
            let path = root.join(&relative);
            if path.is_file() && static_version(registry, root, &relative)?.is_some() {
                files.push(relative);
            }
        }
    }
    // 根项目有版本时保留原发布范围，不把其他项目顺带升级。
    if !files.is_empty() {
        return Ok(files);
    }

    let mut baseline = None;
    for file in subproject_files(root, registry.manifest_names())? {
        let Some(version) = static_version(registry, root, &file)? else {
            continue;
        };
        // 初始化时列出全部候选，自动发布时才要求子项目共用同一版本。
        if matches!(mode, Discovery::Release) {
            let (first, expected) =
                baseline.get_or_insert_with(|| (file.clone(), version.clone()));
            if version != *expected {
                return Err(AppError::InvalidInput {
                    reason: format!(
                        "{first} 的版本 {expected} 与 {file} 的版本 {version} 不一致，请在 .pma.json 或命令行指定要一起发布的文件"
                    ),
                });
            }
        }
        files.push(file);
    }
    Ok(files)
}

fn static_version(
    registry: &EditorRegistry,
    root: &Path,
    relative: &str,
) -> Result<Option<String>> {
    let path = root.join(relative);
    let Some(editor) = registry.detect_editor(&path) else {
        return Ok(None);
    };
    let content = std::fs::read_to_string(path).map_err(|source| ReleaseError::ReadFile {
        path: relative.to_owned(),
        source,
    })?;
    // 自动探测跳过继承、引用和动态版本，语法错误仍须报告，避免只发布一部分文件。
    let (content, location) = match editor.parse_for_edit(&content) {
        Ok(parsed) => parsed,
        Err(EditorError::VersionNotFound(_)) => return Ok(None),
        Err(source) => {
            return Err(EditorError::ConfigFile {
                path: relative.to_owned(),
                source: Box::new(source),
            }
            .into());
        }
    };
    Ok(location
        .project_version()
        .and_then(|range| content.get(range))
        .map(str::to_owned))
}

/// 把形如 `{}/package.json` 的候选模板展开成目录中各子目录下的实际路径。
fn expand_glob_pattern(root: &Path, pattern: &str) -> Vec<String> {
    let mut results = Vec::new();
    let (prefix, suffix) = match pattern.split_once("{}") {
        Some(pair) => pair,
        None => return vec![pattern.to_string()],
    };

    // 模板以 {} 开头时扫当前目录，否则扫前缀指定的目录
    let scan_dir = if prefix.is_empty() {
        ".".to_string()
    } else {
        prefix.trim_end_matches('/').to_string()
    };

    let entries = match std::fs::read_dir(root.join(scan_dir)) {
        Ok(e) => e,
        Err(_) => return results,
    };

    for entry in entries.flatten() {
        if entry.path().is_dir() {
            let dir_name = entry.file_name().to_string_lossy().to_string();
            // 隐藏目录与 node_modules 里的包不是本项目成员，跳过以免误改依赖的版本号
            if dir_name.starts_with('.') || dir_name == "node_modules" {
                continue;
            }
            results.push(format!("{}{}{}", prefix, dir_name, suffix));
        }
    }

    results.sort();
    results
}

/// 所有清单写入后，每个包或工作区的锁文件只刷新一次。
pub fn add_lockfile_operations(plan: &mut impl AddOperation, root: &Path, files: &[&str]) {
    let mut handled = HashSet::new();
    for file in files {
        let path = Path::new(file);
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let dir = parent_dir(path);
        let owner = lockfile_owner(root, dir, name);
        if !handled.insert((owner, name)) {
            continue;
        }
        match name {
            "Cargo.toml" => add_cargo_lock_operations(plan, owner),
            "package.json" => add_js_lockfile_operations(plan, owner),
            "pyproject.toml" => add_uv_lock_operations(plan, owner),
            _ => {}
        }
    }
}

const JS_LOCKFILES: &[(&str, &str, &[&str])] = &[
    ("pnpm-lock.yaml", "pnpm", &["install", "--lockfile-only"]),
    (
        "yarn.lock",
        "yarn",
        &["install", "--mode", "update-lockfile"],
    ),
    (
        "package-lock.json",
        "npm",
        &["install", "--package-lock-only"],
    ),
    ("bun.lock", "bun", &["install"]),
];

fn lockfile_owner<'a>(root: &Path, dir: &'a Path, name: &str) -> &'a Path {
    // 独立锁文件优先。向上查找时只认声明了工作区的目录，且不越过 --no-root 边界。
    let local = match name {
        "Cargo.toml" => dir.join("Cargo.lock").is_file(),
        "package.json" => JS_LOCKFILES
            .iter()
            .any(|(lock, ..)| dir.join(lock).is_file()),
        "pyproject.toml" => dir.join("uv.lock").is_file(),
        _ => return dir,
    };
    if local {
        return dir;
    }
    dir.ancestors()
        .take_while(|p| p.starts_with(root))
        .find(|p| declares_workspace(p, name))
        .unwrap_or(dir)
}

fn declares_workspace(dir: &Path, name: &str) -> bool {
    if name == "package.json" && dir.join("pnpm-workspace.yaml").is_file() {
        return true;
    }
    let Ok(content) = std::fs::read_to_string(dir.join(name)) else {
        return false;
    };
    match name {
        "package.json" => serde_json::from_str::<serde_json::Value>(&content).is_ok_and(|doc| {
            doc.get("workspaces")
                .is_some_and(|w| w.is_array() || w.is_object())
        }),
        "Cargo.toml" => content
            .parse::<toml_edit::DocumentMut>()
            .is_ok_and(|doc| doc.contains_key("workspace")),
        "pyproject.toml" => content.parse::<toml_edit::DocumentMut>().is_ok_and(|doc| {
            doc.get("tool")
                .and_then(|tool| tool.get("uv")?.get("workspace"))
                .is_some()
        }),
        _ => false,
    }
}

fn add_uv_lock_operations(plan: &mut impl AddOperation, dir: &Path) {
    let lock_path = dir.join("uv.lock");
    // lockfile 不存在或被 gitignore 时不处理：无需更新，也不该被 git add
    if !lock_path.exists() || is_gitignored(&lock_path) {
        return;
    }

    if !utils::is_command_available("uv") {
        plan.add_msg(DisplayMessage::Warning {
            msg: "未检测到 uv 命令，跳过 uv.lock 更新".to_string(),
        });
        return;
    }

    plan.add_op(ShellOperation::Run {
        program: "uv".to_string(),
        args: vec!["lock".to_string()],
        dir: Some(dir.to_path_buf()),
        description: "uv lock".to_string(),
        optional: true,
    });

    let path_str = lock_path.to_string_lossy().replace('\\', "/");
    plan.add_op(GitOperation::Add {
        path: path_str,
        working_dir: PathBuf::from("."),
    });
}

fn add_cargo_lock_operations(plan: &mut impl AddOperation, dir: &Path) {
    let cargo_toml_path = dir.join("Cargo.toml");
    let lock_path = dir.join("Cargo.lock");

    if !lock_path.exists() || is_gitignored(&lock_path) {
        return;
    }

    // 能拿到包名就精确更新该包；workspace 根文件没有包名，退化为整体更新
    if let Ok(package_name) = read_cargo_package_name(&cargo_toml_path.to_string_lossy()) {
        plan.add_op(ShellOperation::Run {
            program: "cargo".to_string(),
            args: vec![
                "update".to_string(),
                "--package".to_string(),
                package_name.clone(),
            ],
            dir: Some(dir.to_path_buf()),
            description: format!("cargo update --package {}", package_name),
            optional: true,
        });
    } else if declares_workspace(dir, "Cargo.toml") {
        plan.add_op(ShellOperation::Run {
            program: "cargo".to_string(),
            args: vec!["update".to_string(), "--workspace".to_string()],
            dir: Some(dir.to_path_buf()),
            description: "cargo update --workspace".to_string(),
            optional: true,
        });
    } else {
        return;
    }

    let path_str = lock_path.to_string_lossy().replace('\\', "/");
    plan.add_op(GitOperation::Add {
        path: path_str,
        working_dir: PathBuf::from("."),
    });
}

fn add_js_lockfile_operations(plan: &mut impl AddOperation, pkg_dir: &Path) {
    // 按 lockfile 类型挑工具；命中第一个真实存在的 lockfile 后就不再考虑其它
    for (lock_name, cmd, args) in JS_LOCKFILES {
        let lock_path = pkg_dir.join(lock_name);
        if !lock_path.exists() || is_gitignored(&lock_path) {
            continue;
        }
        if !utils::is_command_available(cmd) {
            plan.add_msg(DisplayMessage::Warning {
                msg: format!("未检测到 {} 命令，跳过 {} 更新", cmd, lock_name),
            });
            return;
        }
        let args_vec: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        plan.add_op(ShellOperation::Run {
            program: cmd.to_string(),
            args: args_vec,
            dir: Some(pkg_dir.to_path_buf()),
            description: format!("{} {}", cmd, args.join(" ")),
            optional: true,
        });

        let path_str = lock_path.to_string_lossy().replace('\\', "/");
        plan.add_op(GitOperation::Add {
            path: path_str,
            working_dir: PathBuf::from("."),
        });
        return;
    }
}

/// 解析 tag、读取文件、改版本号并校验结果，返回改写前后的完整内容。
pub fn compute_edited_content(
    editor: &dyn FileEditor,
    tag: &str,
    config_file: &str,
) -> Result<(String, String)> {
    // tag 可能带 v 前缀，配置文件里的版本号不带
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let content = std::fs::read_to_string(config_file).map_err(|e| ReleaseError::ReadFile {
        path: config_file.to_string(),
        source: e,
    })?;

    let edited =
        editor
            .edit(&content, version)
            .map_err(|source| super::EditorError::ConfigFile {
                path: config_file.to_owned(),
                source: Box::new(source),
            })?;

    Ok((content, edited))
}

/// 读取某个配置文件里当前的版本号字符串（原文切片，未做规范化）。
pub fn read_file_version(editor: &dyn FileEditor, config_file: &str) -> Result<String> {
    let content = std::fs::read_to_string(config_file).map_err(|e| ReleaseError::ReadFile {
        path: config_file.to_string(),
        source: e,
    })?;
    let version = editor
        .find_version(&content)
        .and_then(|pos| content.get(pos))
        .ok_or_else(|| ReleaseError::VersionFieldNotFound {
            path: config_file.to_string(),
        })?;
    Ok(version.to_owned())
}

/// 没有标签时优先采用项目版本，避免旧平台模板里的 1.0 盖过 CMake 的 0.x.y。
pub fn extract_fallback_version(
    registry: &EditorRegistry,
    config_files: &[String],
) -> Option<String> {
    use super::Version;

    let mut best: Option<(bool, Version)> = None;
    for file_path in config_files {
        let editor = registry.detect_editor(Path::new(file_path))?;
        let Ok(mut value) = read_file_version(editor, file_path) else {
            continue;
        };
        if editor.is_platform_config() {
            match value.matches('.').count() {
                0 => value.push_str(".0.0"),
                1 => value.push_str(".0"),
                _ => {}
            }
        }
        if let Ok(version) = Version::parse(&value) {
            best = best.max(Some((!editor.is_platform_config(), version)));
        }
    }
    best.map(|(_, v)| v.to_string())
}

/// 从 Cargo.toml 的 [package] 段读取包名，供 cargo update --package 使用。
pub fn read_cargo_package_name(cargo_toml_path: &str) -> Result<String> {
    let content =
        std::fs::read_to_string(cargo_toml_path).map_err(|e| ReleaseError::ReadFile {
            path: cargo_toml_path.to_string(),
            source: e,
        })?;
    let doc = toml_edit::ImDocument::parse(&content)
        .map_err(|e| super::EditorError::ParseError(format!("{cargo_toml_path}: {e}")))?;
    doc.get("package")
        .and_then(|p| p.get("name"))
        .and_then(|name| name.as_str())
        .map(str::to_owned)
        .ok_or_else(|| {
            ReleaseError::PackageNameNotFound {
                path: cargo_toml_path.to_owned(),
            }
            .into()
        })
}

fn parent_dir(path: &Path) -> &Path {
    // 形如 "Cargo.toml" 的相对路径没有 parent，退回到当前目录
    let parent = path.parent().unwrap_or(Path::new("."));
    if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_expand_glob_pattern() {
        let temp_dir = tempdir().unwrap();
        let dir1 = temp_dir.path().join("dir1");
        let dir2 = temp_dir.path().join("dir2");
        std::fs::create_dir(&dir1).unwrap();
        std::fs::create_dir(&dir2).unwrap();

        let expanded = expand_glob_pattern(temp_dir.path(), "{}/package.json");

        assert!(expanded.contains(&"dir1/package.json".to_string()));
        assert!(expanded.contains(&"dir2/package.json".to_string()));
    }

    #[test]
    fn test_read_cargo_package_name() {
        let temp_dir = tempdir().unwrap();
        let cargo_toml_path = temp_dir.path().join("Cargo.toml");

        std::fs::write(
            &cargo_toml_path,
            r#"[package]
name = "test-package"
version = "0.1.0"

[dependencies]
serde = "1.0""#,
        )
        .unwrap();

        let package_name = read_cargo_package_name(&cargo_toml_path.to_string_lossy()).unwrap();
        assert_eq!(package_name, "test-package");
    }

    #[test]
    fn test_read_cargo_package_name_not_found() {
        let temp_dir = tempdir().unwrap();
        let cargo_toml_path = temp_dir.path().join("Cargo.toml");

        std::fs::write(
            &cargo_toml_path,
            r#"[dependencies]
serde = "1.0""#,
        )
        .unwrap();

        assert!(read_cargo_package_name(&cargo_toml_path.to_string_lossy()).is_err());
    }
}
