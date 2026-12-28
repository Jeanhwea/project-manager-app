//! 用真实的 pma、临时文件和本地 Git 标签验证版本升级的可观察结果。

mod common;

use common::{invoke, run};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const PMA: &str = env!("CARGO_BIN_EXE_pma");

fn git(root: &Path, args: &[&str]) -> String {
    run(root, "git", args).trim().to_owned()
}

fn repository(files: &[(&str, &str)]) -> TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-b", "master"]);
    for (name, content) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "--allow-empty", "-m", "initial"]);
    temp
}

#[test]
fn minor_release_keeps_all_existing_formats_and_uses_highest_project_version() {
    // v1.6.7 支持的十种格式。最高版本放在中间，防止按文件顺序或字符串大小选基准。
    let files = [
        (
            "Cargo.toml",
            "[package]\r\nname = \"demo\"\r\nversion = \"1.9.9\" # 发布\r\n[dependencies]\r\nlib = \"1.9.9\"\r\n",
        ),
        (
            "package.json",
            r#"{"version":"1.9.9","dependencies":{"demo":"1.9.9"}}"#,
        ),
        ("version.txt", "v1.9.9\r\n"),
        (
            "CMakeLists.txt",
            "project(demo VERSION 1.9.9 LANGUAGES CXX)\n",
        ),
        (
            "Formula/demo.rb",
            "class Demo < Formula\n  version \"1.9.9\"\nend\n",
        ),
        ("pom.xml", "<project><version>1.10.3</version></project>"),
        ("demo/__version__.py", "__version__ = '1.9.9'  # keep\n"),
        ("pyproject.toml", "[project]\nversion = \"1.9.9\"\n"),
        (
            "src-tauri/tauri.conf.json",
            r#"{"version":"1.9.9","productName":"demo"}"#,
        ),
        (
            "app.json",
            r#"{"expo":{"version":"1.9.9"},"version":"9.0.0"}"#,
        ),
    ];
    let mut fixture = files.to_vec();
    // 避免安装了 pnpm 的机器在测试时启动包管理器。
    fixture.extend([(".gitignore", "pnpm-lock.yaml\n"), ("version", "8.0.0\n")]);
    let temp = repository(&fixture);
    let root = temp.path();
    let mut args = vec!["release", "minor", "--skip-push"];
    args.extend(files.iter().map(|(path, _)| *path));
    run(root, PMA, &args);

    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v1.11.0");
    for (name, original) in files {
        let old = if name == "pom.xml" { "1.10.3" } else { "1.9.9" };
        assert_eq!(
            fs::read_to_string(root.join(name)).unwrap(),
            original.replacen(old, "1.11.0", 1),
            "{name}"
        );
    }
    assert_eq!(fs::read_to_string(root.join("version")).unwrap(), "8.0.0\n");
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn patch_after_prerelease_uses_the_full_tag_and_increments_each_build_once() {
    let temp = repository(&[
        ("version.txt", "1.2.3\n"),
        (
            "CMakeLists.txt",
            "project(app VERSION 1.2.3)\nset(APP_VERSION_CODE 9)\n",
        ),
        ("gradle.properties", "VERSION_NAME=9.0.0\nVERSION_CODE=19\n"),
    ]);
    let root = temp.path();
    let args = ["re", "patch", "--pre-release", "rc.1", "--skip-push"];
    run(root, PMA, &args);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v1.2.4-rc.1");
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "1.2.4-rc.1\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        "project(app VERSION 1.2.4)\nset(APP_VERSION_CODE 10)\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("gradle.properties")).unwrap(),
        "VERSION_NAME=1.2.4-rc.1\nVERSION_CODE=20\n"
    );

    git(root, &["commit", "--allow-empty", "-m", "next change"]);
    run(root, PMA, &["re", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v1.2.5");
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "1.2.5\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        "project(app VERSION 1.2.5)\nset(APP_VERSION_CODE 11)\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("gradle.properties")).unwrap(),
        "VERSION_NAME=1.2.5\nVERSION_CODE=21\n"
    );
}

fn assert_rejected_without_changes(root: &Path, args: &[&str], reason: &str) {
    let head = git(root, &["rev-parse", "HEAD"]);
    let tags = git(root, &["tag", "--format=%(refname) %(objectname)"]);
    let result = invoke(root, PMA, args);
    assert!(!result.status.success(), "{args:?} unexpectedly succeeded");
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(error.contains(reason), "{args:?}: {error}");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git(root, &["tag", "--format=%(refname) %(objectname)"]),
        tags
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn annotated_release_tag_also_blocks_a_second_release_on_the_same_commit() {
    let temp = repository(&[("version.txt", "1.2.3\n")]);
    let root = temp.path();
    git(root, &["tag", "-a", "v1.2.3", "-m", "release"]);
    assert_rejected_without_changes(root, &["release", "--skip-push"], "v1.2.3");
}

#[test]
fn major_release_uses_the_latest_semver_even_with_a_newer_non_version_tag() {
    let temp = repository(&[("version.txt", "8.9.1\n")]);
    let root = temp.path();
    git(root, &["tag", "v2.10.3"]);
    git(root, &["commit", "--allow-empty", "-m", "docs"]);
    git(root, &["tag", "vdocs"]);
    git(root, &["commit", "--allow-empty", "-m", "next change"]);

    run(root, PMA, &["release", "major", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v3.0.0");
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "3.0.0\n"
    );
}

#[test]
fn already_updated_files_only_need_a_tag_without_an_extra_commit_or_build() {
    let temp = repository(&[
        ("version.txt", "1.2.4\n"),
        ("gradle.properties", "VERSION_NAME=1.2.4\nVERSION_CODE=99\n"),
    ]);
    let root = temp.path();
    git(root, &["tag", "v1.2.3"]);
    git(
        root,
        &["commit", "--allow-empty", "-m", "manual version bump"],
    );
    let head = git(root, &["rev-parse", "HEAD"]);

    run(root, PMA, &["re", "--skip-push"]);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v1.2.4");
    assert!(git(root, &["status", "--porcelain"]).is_empty());
    assert_rejected_without_changes(root, &["re", "--skip-push"], "v1.2.4");
}

#[test]
fn first_release_creates_version_file_only_after_validation() {
    let temp = repository(&[]);
    let root = temp.path();
    assert_rejected_without_changes(
        root,
        &["re", "patch", "typo.toml", "--skip-push"],
        "typo.toml",
    );
    assert_rejected_without_changes(
        root,
        &["re", "--pre-release", "rc..1", "--skip-push"],
        "pre-release",
    );
    git(root, &["checkout", "-b", "dev"]);
    assert_rejected_without_changes(root, &["re", "--skip-push"], "master");
    assert!(!root.join("version.txt").exists());

    run(root, PMA, &["re", "--force", "--skip-push"]);
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "0.0.1\n"
    );
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.0.1");
    assert_eq!(git(root, &["ls-files"]), "version.txt");
}

#[test]
fn no_root_does_not_touch_a_parent_project_with_the_same_file_name() {
    let temp = repository(&[
        ("version.txt", "5.0.0\n"),
        ("module/version.txt", "1.2.3\n"),
        ("module/.pma.json", r#"{"files":["version.txt"]}"#),
        ("module/app.json", r#"{"expo":{"version":"4.0.0"}}"#),
    ]);
    let root = temp.path();
    let module = root.join("module");
    run(&module, PMA, &["re", "--no-root", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v1.2.4");
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        "module/version.txt"
    );
    assert_eq!(
        fs::read_to_string(module.join("version.txt")).unwrap(),
        "1.2.4\n"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn cargo_release_updates_the_manifest_and_lockfile_in_the_same_commit() {
    let manifest =
        "[package]\n# name = \"example\"\nname = 'demo'\nversion = '1.0.0'\nedition = '2021'\n";
    let temp = repository(&[("Cargo.toml", manifest), ("src/lib.rs", "")]);
    let root = temp.path();
    run(root, "cargo", &["generate-lockfile", "--offline"]);
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    git(root, &["add", "Cargo.lock"]);
    git(root, &["commit", "-m", "lock dependencies"]);

    let preview = run(root, PMA, &["re", "--dry-run"]);
    assert!(preview.contains("cargo update --package demo"), "{preview}");
    assert!(git(root, &["status", "--porcelain"]).is_empty());
    run(root, PMA, &["re", "--skip-push"]);
    for (path, original) in [("Cargo.toml", manifest), ("Cargo.lock", lock.as_str())] {
        assert_eq!(
            fs::read_to_string(root.join(path)).unwrap(),
            original.replace("1.0.0", "1.0.1"),
            "{path}"
        );
    }
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        "Cargo.lock\nCargo.toml"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}
