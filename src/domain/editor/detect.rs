//! 发布清单的探测与校验，锁文件由相应的包管理器统一刷新。

use super::project::{file_kind, python_package};
use super::{EditorError, EditorRegistry, Version};
use crate::domain::git::release::{is_gitignored, subproject_files};
use crate::domain::git::{GitOperation, ReleaseError};
use crate::error::{AppError, Result};
use crate::model::operation::ShellOperation;
use crate::model::plan::{AddOperation, DisplayMessage};
use crate::utils;
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// 探测、基准计算与改写共用同一份原文，避免多次读取产生不同的版本。
#[derive(Debug)]
pub struct ReleaseFile {
    pub path: String,
    pub content: String,
    pub version: Option<String>,
    pub kind: String,
    platform: bool,
    numeric_only: bool,
}

impl ReleaseFile {
    fn normalized(&self) -> Option<String> {
        let value = self.version.as_ref()?;
        if super::position::dotted_number(value) {
            match value.matches('.').count() {
                0 => return Some(format!("{value}.0.0")),
                1 => return Some(format!("{value}.0")),
                _ => {}
            }
        }
        Some(value.clone())
    }
}

/// 显式选择优先，只有自动发布才拦截版本冲突。
pub fn resolve_config_files(
    registry: &EditorRegistry,
    root: &Path,
    files: &[String],
) -> Result<Vec<ReleaseFile>> {
    if files.is_empty() {
        let detected = discover(registry, root)?;
        check_versions(&detected)?;
        return Ok(detected);
    }
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for file in files {
        let path = root.join(file);
        let relative = path.strip_prefix(root).map_err(|_| unsafe_path(file))?;
        if seen.insert(relative.to_owned()) {
            let relative = relative.to_str().ok_or_else(|| unsafe_path(file))?;
            let parsed = inspect(registry, root, relative, Source::Explicit)?
                .ok_or_else(|| ReleaseError::VersionFieldNotFound { path: file.clone() })?;
            selected.push(parsed);
        }
    }
    Ok(selected)
}

/// 生成 .pma.json 时列出所有候选，让用户可以缩小范围。
pub fn detect_config_files(registry: &EditorRegistry, root: &Path) -> Result<Vec<String>> {
    Ok(discover(registry, root)?
        .into_iter()
        .map(|file| {
            Path::new(&file.path)
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect())
}

fn discover(registry: &EditorRegistry, root: &Path) -> Result<Vec<ReleaseFile>> {
    let mut files = Vec::new();
    let mut candidates = registry
        .candidate_files()
        .into_iter()
        .flat_map(|pattern| expand_glob_pattern(root, pattern))
        .collect::<Vec<_>>();
    // pyproject 声明的包名将 src 布局和扁平布局限定到同名包，避免扫到工具和依赖。
    if let Some(package) = python_package(root) {
        candidates.retain(|path| !path.ends_with("/__version__.py"));
        for dir in [package.clone(), format!("src/{package}")] {
            for name in ["__version__.py", "__init__.py", "version.py"] {
                candidates.push(format!("{dir}/{name}"));
            }
        }
    }
    for relative in candidates {
        if let Some(file) = inspect(registry, root, &relative, Source::Root)? {
            files.push(file);
        }
    }
    if files.is_empty() {
        for relative in subproject_files(root, registry.manifest_names())? {
            if let Some(file) = inspect(registry, root, &relative, Source::Git)? {
                files.push(file);
            }
        }
    }
    Ok(files)
}

fn unsafe_path(path: &str) -> AppError {
    AppError::InvalidInput {
        reason: format!(
            "{path} 不是项目内可发布的普通文件，请检查路径、链接、忽略规则或嵌套仓库"
        ),
    }
}

/// 自动探测和显式选择都不能穿过符号链接、.git 或独立仓库。
pub fn check_release_path(root: &Path, path: &Path) -> Result<()> {
    let invalid = || unsafe_path(&path.display().to_string());
    let relative = path.strip_prefix(root).map_err(|_| invalid())?;
    let mut entry = root.to_owned();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        entry.push(name);
        if name == ".git" || entry.is_symlink() || (entry != path && entry.join(".git").exists())
        {
            return Err(invalid());
        }
    }
    if (path.try_exists()? && !path.is_file()) || is_gitignored(path) {
        return Err(invalid());
    }
    Ok(())
}

#[derive(PartialEq)]
enum Source {
    Explicit,
    Root,
    // subproject_files 已通过 git ls-files --exclude-standard 和逐级路径检查。
    Git,
}

fn inspect(
    registry: &EditorRegistry,
    root: &Path,
    relative: &str,
    source: Source,
) -> Result<Option<ReleaseFile>> {
    let path = root.join(relative);
    let explicit = source == Source::Explicit;
    if source == Source::Root && !path.try_exists()? {
        return Ok(None);
    }
    let editor = registry
        .detect_editor(&path)
        .ok_or_else(|| ReleaseError::UnknownFileType {
            path: relative.into(),
        })?;
    if source != Source::Git
        && let Err(err) = check_release_path(root, &path)
    {
        if !explicit && matches!(err, AppError::InvalidInput { .. }) {
            return Ok(None);
        }
        return Err(err);
    }
    if source == Source::Root
        && path
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != root)
            .any(|dir| dir.join(".pma.json").exists())
    {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path).map_err(|source| ReleaseError::ReadFile {
        path: relative.to_owned(),
        source,
    })?;
    let (parsed, location) = match editor.parse_for_edit(&content) {
        Ok(parsed) => parsed,
        Err(EditorError::VersionNotFound(_)) if !explicit => return Ok(None),
        Err(source) => {
            return Err(EditorError::ConfigFile {
                path: relative.to_owned(),
                source: Box::new(source),
            }
            .into());
        }
    };
    let Some(range) = location.project_version() else {
        return Ok(None);
    };
    // 内存补齐的 0.0.0 不是项目已有的版本，不能参与版本冲突判断。
    let version = matches!(parsed, Cow::Borrowed(_)).then(|| parsed[range].to_owned());
    let mut kind = file_kind(&path, &content).to_owned();
    for (label, value) in location.build_numbers(&parsed) {
        kind.push_str(&format!(" · {label} {value}"));
    }
    Ok(Some(ReleaseFile {
        path: path
            .to_str()
            .ok_or_else(|| unsafe_path(relative))?
            .to_owned(),
        content,
        version,
        kind,
        platform: editor.is_platform_config(),
        numeric_only: editor.numeric_only(),
    }))
}

// 项目清单优先，旧平台模板允许与主版本不同。仅有平台配置时也要检查相互冲突。
fn check_versions(files: &[ReleaseFile]) -> Result<()> {
    let has_project = files.iter().any(|f| !f.platform && f.version.is_some());
    let sources = files
        .iter()
        .filter(|f| !has_project || !f.platform)
        .filter_map(|file| file.normalized().map(|v| (file, v)));
    // 优先取能保留预发布后缀的清单，再对照只能写入三段数字的 CMake 等文件。
    let Some((first, expected)) = sources.clone().min_by_key(|(f, _)| f.numeric_only) else {
        return Ok(());
    };
    for (file, version) in sources {
        let target = if file.numeric_only {
            expected.split(['-', '+']).next().unwrap_or(&expected)
        } else {
            &expected
        };
        if version != target {
            return Err(AppError::InvalidInput {
                reason: format!(
                    "{} 的版本 {expected} 与 {} 的版本 {version} 不一致，请在 .pma.json 或命令行指定要一起发布的文件",
                    first.path, file.path
                ),
            });
        }
    }
    Ok(())
}

/// 没有 Git 标签时选取最高的项目版本，平台配置仅作为后备。
pub fn extract_fallback_version(files: &[ReleaseFile]) -> Option<String> {
    let has_project = files.iter().any(|file| !file.platform);
    files
        .iter()
        .filter(|file| !has_project || !file.platform)
        .filter_map(|file| {
            let value = file.normalized()?;
            Version::parse(&value).ok()
        })
        .max()
        .map(|v| v.to_string())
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
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let dir_name = entry.file_name().to_string_lossy().to_string();
            // 隐藏目录与 node_modules 里的包不是本项目成员，跳过以免误改依赖的版本号
            if dir_name.starts_with('.')
                || matches!(
                    dir_name.as_ref(),
                    "node_modules" | "vendor" | "Pods" | "build" | "dist" | "target"
                )
                || (suffix == "/project.pbxproj" && !dir_name.ends_with(".xcodeproj"))
            {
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
