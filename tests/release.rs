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
fn cocos_creator_initializes_and_bumps_only_the_game_version() {
    let package = r#"{
  "name": "tap-tap-car-ts",
  "uuid": "710c9a29-2ad5-49da-af36-572ab8dc2c5a",
  "creator": {
    "version": "3.8.8"
  }
}
"#;
    let temp = repository(&[
        ("package.json", package),
        (
            "settings/v2/packages/project.json",
            r#"{"__version__":"1.0.6"}"#,
        ),
        ("extensions/tool/package.json", r#"{"version":"9.0.0"}"#),
    ]);
    let root = temp.path();
    let init = run(root, PMA, &["re", "--init", "--dry-run"]);
    let config: serde_json::Value = serde_json::from_str(&init).unwrap();
    assert_eq!(config["files"], serde_json::json!(["package.json"]));
    let preview = run(root, PMA, &["re", "minor", "--dry-run"]);
    assert!(preview.contains(r#"+  "version": "0.1.0","#), "{preview}");
    assert!(!preview.contains("3.8.8"));
    assert!(
        preview.contains("Cocos Creator") && preview.contains("@@ -2,0 +3,1 @@"),
        "{preview}"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());

    run(root, PMA, &["re", "minor", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.1.0");
    assert_eq!(git(root, &["diff", "--name-only", "HEAD~"]), "package.json");
    assert!(!root.join("version.txt").exists());
    git(root, &["commit", "--allow-empty", "-m", "next"]);
    run(root, PMA, &["re", "patch", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.1.1");
    assert_eq!(
        fs::read_to_string(root.join("package.json")).unwrap(),
        package.replace("  \"uuid\"", "  \"version\": \"0.1.1\",\n  \"uuid\"")
    );
}

#[test]
fn apps_discovery_and_release_use_the_same_static_manifests() {
    let cargo = "[package]\nname = 'demo'\nversion = '0.1.5'\n[dependencies]\nlib = '0.1.5'\n";
    let package = r#"{"version":"0.1.5","dependencies":{"lib":"0.1.5"}}"#;
    let manifests = [
        ("apps/auth/Cargo.toml", cargo),
        ("apps/cli/Cargo.toml", cargo),
        ("apps/client/Cargo.toml", cargo),
        ("apps/desktop/package.json", package),
        ("apps/desktop/src-tauri/Cargo.toml", cargo),
        (
            "apps/desktop/src-tauri/tauri.conf.json",
            r#"{"version":"0.1.5"}"#,
        ),
        ("apps/mobile/package.json", package),
        (
            "apps/mobile/app.json",
            r#"{"expo":{"version":"0.1.5","extra":{"version":"0.1.5"}}}"#,
        ),
        ("apps/web/package.json", package),
    ];
    let mut files = manifests.to_vec();
    files.extend([
        (".gitignore", "pnpm-lock.yaml\napps/generated/\n"),
        ("apps/generated/package.json", package),
        ("apps/web/node_modules/lib/package.json", package),
        ("apps/tools/package.json", r#"{"private":true}"#),
        ("apps/tools/app.json", r#"{"version":"9.9.9"}"#),
        (
            "apps/tools/src-tauri/tauri.conf.json",
            r#"{"version":"../package.json"}"#,
        ),
        (
            "apps/tools/Cargo.toml",
            "[package]\nversion.workspace = true\n",
        ),
        (
            "apps/mobile/app.config.js",
            "versionCode: androidVersionCode(config.version)",
        ),
        (
            "apps/mobile/android/app/build.gradle",
            "defaultConfig { versionName '0.1.5'; versionCode 1005 }",
        ),
        (
            "scripts/format/package.json",
            r#"{"private":true,"devDependencies":{"fmt":"0.1.5"}}"#,
        ),
    ]);
    let temp = repository(&files);
    let root = temp.path();
    let init = run(root, PMA, &["release", "--init", "--dry-run"]);
    let config: serde_json::Value = serde_json::from_str(&init).unwrap();
    let expected = manifests.map(|(path, _)| path);
    assert_eq!(config["files"], serde_json::json!(expected));
    assert!(!root.join(".pma.json").exists());
    let preview = run(root, PMA, &["release", "patch", "--dry-run"]);
    assert!(preview.contains("v0.1.6"), "{preview}");
    assert!(git(root, &["status", "--porcelain"]).is_empty());

    run(root, PMA, &["release", "patch", "--skip-push"]);
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.1.6");
    for (path, source) in files {
        let content = if expected.contains(&path) {
            source.replacen("0.1.5", "0.1.6", 1)
        } else {
            source.to_owned()
        };
        assert_eq!(
            fs::read_to_string(root.join(path)).unwrap(),
            content,
            "{path}"
        );
    }
    assert!(!root.join("version.txt").exists());
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn subprojects_are_identified_by_static_manifests_in_any_directory_layout() {
    let package = r#"{"version":"1.2.3"}"#;
    let temp = repository(&[
        ("package.json", r#"{"private":true,"workspaces":["ui/*"]}"#),
        ("client/ui/package.json", package),
        ("lib/native/CMakeLists.txt", "project(lib VERSION 1.2.3)"),
        (
            "modules/a/b/pom.xml",
            "<project><version>1.2.3</version></project>",
        ),
        ("server/pyproject.toml", "[project]\nversion = '1.2.3'\n"),
        ("server/src/__init__.py", "__version__ = '3.0.0'"),
        (
            "server/poetry/pyproject.toml",
            "[project]\ndynamic = ['version']\n",
        ),
        ("third/vendor/lib/package.json", package),
        ("ui/.cache/package.json", package),
        ("ui/dist/package.json", package),
        ("tools/.pma.json", r#"{"files":["package.json"]}"#),
        ("tools/package.json", package),
        ("tools/child/package.json", package),
        ("docs/version.txt", "3.0.0"),
    ]);
    let root = temp.path();
    let init = run(root, PMA, &["release", "--init", "--dry-run"]);
    let config: serde_json::Value = serde_json::from_str(&init).unwrap();
    assert_eq!(
        config["files"],
        serde_json::json!([
            "client/ui/package.json",
            "lib/native/CMakeLists.txt",
            "modules/a/b/pom.xml",
            "server/pyproject.toml",
        ])
    );
    let preview = run(root, PMA, &["release", "--dry-run"]);
    assert!(preview.contains("v1.2.4"), "{preview}");
    assert!(!preview.contains("pnpm"), "{preview}");
    assert!(git(root, &["status", "--porcelain"]).is_empty());

    fs::write(root.join("package.json"), package).unwrap();
    let init = run(root, PMA, &["release", "--init", "--dry-run"]);
    let config: serde_json::Value = serde_json::from_str(&init).unwrap();
    assert_eq!(config["files"], serde_json::json!(["package.json"]));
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
fn independently_versioned_apps_require_a_release_selection() {
    let temp = repository(&[
        (
            "apps/cli/Cargo.toml",
            "[package]\nname='cli'\nversion='0.1.5'\n",
        ),
        ("apps/web/package.json", r#"{"version":"2.0.0"}"#),
    ]);
    let root = temp.path();
    let init = run(root, PMA, &["release", "--init", "--dry-run"]);
    assert!(init.contains("apps/cli/Cargo.toml") && init.contains("apps/web/package.json"));
    for flag in ["--dry-run", "--skip-push"] {
        assert_rejected_without_changes(root, &["release", flag], ".pma.json");
    }

    run(
        root,
        PMA,
        &["release", "patch", "apps/cli/Cargo.toml", "--skip-push"],
    );
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.1.6");
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        "apps/cli/Cargo.toml"
    );
}

#[test]
fn malformed_subproject_manifest_does_not_trigger_a_partial_release() {
    let temp = repository(&[
        ("backend/pyproject.toml", "[project]\nversion = '1.2.3'\n"),
        (
            "frontend/package.json",
            r#"{"version":"1.2.3","version":"1.2.4"}"#,
        ),
    ]);
    for flag in ["--dry-run", "--skip-push"] {
        assert_rejected_without_changes(temp.path(), &["re", flag], "frontend/package.json");
    }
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

#[test]
fn cargo_locks_include_the_shared_crate_even_when_it_is_listed_last() {
    let temp = repository(&[
        (
            ".pma.json",
            r#"{"files":["apps/client/Cargo.toml","apps/auth/Cargo.toml"]}"#,
        ),
        (
            "apps/client/Cargo.toml",
            "[package]\nname='client'\nversion='0.1.5'\nedition='2021'\n[dependencies]\nauth={path='../auth'}\n",
        ),
        ("apps/client/src/lib.rs", ""),
        (
            "apps/auth/Cargo.toml",
            "[package]\nname='auth'\nversion='0.1.5'\nedition='2021'\n",
        ),
        ("apps/auth/src/lib.rs", ""),
        ("apps/other/package.json", r#"{"version":"2.0.0"}"#),
    ]);
    let root = temp.path();
    let client = root.join("apps/client");
    run(&client, "cargo", &["generate-lockfile", "--offline"]);
    let lock = fs::read_to_string(client.join("Cargo.lock")).unwrap();
    git(root, &["add", "apps/client/Cargo.lock"]);
    git(root, &["commit", "-m", "lock dependencies"]);

    run(root, PMA, &["release", "--skip-push"]);
    assert_eq!(
        fs::read_to_string(client.join("Cargo.lock")).unwrap(),
        lock.replace("0.1.5", "0.1.6")
    );
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]), "v0.1.6");
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        "apps/auth/Cargo.toml\napps/client/Cargo.lock\napps/client/Cargo.toml"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn virtual_cargo_workspace_refreshes_its_shared_lock_once() {
    let workspace = "[workspace]\nresolver='2'\nmembers=['crates/*']\n";
    let temp = repository(&[
        ("Cargo.toml", workspace),
        (
            "crates/ui/Cargo.toml",
            "[package]\nname='ui'\nversion='1.2.3'\nedition='2021'\n",
        ),
        ("crates/ui/src/lib.rs", ""),
        (
            "crates/api/Cargo.toml",
            "[package]\nname='api'\nversion='1.2.3'\nedition='2021'\n",
        ),
        ("crates/api/src/lib.rs", ""),
    ]);
    let root = temp.path();
    run(root, "cargo", &["generate-lockfile", "--offline"]);
    let lock = fs::read_to_string(root.join("Cargo.lock")).unwrap();
    git(root, &["add", "Cargo.lock"]);
    git(root, &["commit", "-m", "lock dependencies"]);

    let preview = run(root, PMA, &["re", "--dry-run"]);
    assert_eq!(
        preview.matches("cargo update --workspace").count(),
        1,
        "{preview}"
    );
    run(root, PMA, &["re", "--skip-push"]);
    assert_eq!(
        fs::read_to_string(root.join("Cargo.toml")).unwrap(),
        workspace
    );
    assert_eq!(
        fs::read_to_string(root.join("Cargo.lock")).unwrap(),
        lock.replace("1.2.3", "1.2.4")
    );
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        "Cargo.lock\ncrates/api/Cargo.toml\ncrates/ui/Cargo.toml"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn shared_locks_require_a_workspace_inside_the_selected_root() {
    let js = r#"{"version":"1.2.3"}"#;
    let py = "[project]\nversion = '1.2.3'\n";
    let temp = repository(&[
        (
            "web/package.json",
            r#"{"private":true,"workspaces":["libs/*"]}"#,
        ),
        ("web/package-lock.json", "{}"),
        ("web/libs/a/package.json", js),
        ("web/libs/b/package.json", js),
        ("ui/pnpm-workspace.yaml", "packages:\n  - widgets/*\n"),
        ("ui/pnpm-lock.yaml", "lockfileVersion: '9.0'\n"),
        ("ui/widgets/button/package.json", js),
        (
            "analytics/pyproject.toml",
            "[tool.uv.workspace]\nmembers = ['lib']\n",
        ),
        ("analytics/uv.lock", "version = 1\n"),
        ("analytics/lib/pyproject.toml", py),
        ("unrelated/package.json", r#"{"private":true}"#),
        ("unrelated/yarn.lock", ""),
        ("unrelated/client/package.json", js),
    ]);
    let root = temp.path();
    let preview = run(root, PMA, &["re", "--dry-run"]);
    for lock in ["package-lock.json", "pnpm-lock.yaml", "uv.lock"] {
        assert_eq!(preview.matches(lock).count(), 1, "{preview}");
    }
    assert!(!preview.contains("yarn.lock"), "{preview}");
    let local = run(
        &root.join("web/libs"),
        PMA,
        &["re", "--no-root", "--dry-run"],
    );
    assert!(
        local.contains("v1.2.4") && !local.contains("package-lock.json"),
        "{local}"
    );
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}

#[test]
fn root_manifests_require_consensus_but_explicit_selection_stays_local() {
    let temp = repository(&[
        ("package.json", r#"{"version":"2.0.0"}"#),
        ("src-tauri/tauri.conf.json", r#"{"version":"1.2.3"}"#),
        (
            "src-tauri/Cargo.toml",
            "[package]\nname='demo'\nversion='1.2.3'\n",
        ),
    ]);
    let root = temp.path();
    let init = run(root, PMA, &["re", "--init", "--dry-run"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&init).unwrap()["files"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    for flag in ["--dry-run", "--skip-push"] {
        assert_rejected_without_changes(root, &["re", flag], ".pma.json");
    }
    let preview = run(root, PMA, &["re", "patch", "package.json", "--dry-run"]);
    assert!(
        preview.contains("Tauri") && preview.contains("顶层 version"),
        "{preview}"
    );
    run(root, PMA, &["re", "patch", "package.json", "--skip-push"]);
    assert_eq!(git(root, &["diff", "--name-only", "HEAD~"]), "package.json");
}

#[test]
fn python_package_name_scopes_source_discovery_and_preserves_version_prefix() {
    let module = "# 示例\r\n__version__ = 'v1.2.3'  # 保留\r\n";
    let temp = repository(&[
        (
            "pyproject.toml",
            "[project]\nname='my-tool'\nversion='1.2.3'\n",
        ),
        ("src/my_tool/__init__.py", module),
        ("src/my_tool/version.py", "from . import __version__\n"),
        ("examples/__version__.py", module),
        ("src/other/__init__.py", module),
    ]);
    let root = temp.path();
    let init = run(root, PMA, &["re", "--init", "--dry-run"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&init).unwrap()["files"],
        serde_json::json!(["pyproject.toml", "src/my_tool/__init__.py"])
    );
    run(root, PMA, &["re", "--skip-push"]);
    assert_eq!(
        fs::read_to_string(root.join("src/my_tool/__init__.py")).unwrap(),
        module.replace("1.2.3", "1.2.4")
    );
    assert_eq!(
        git(root, &["diff", "--name-only", "HEAD~"]),
        "pyproject.toml\nsrc/my_tool/__init__.py"
    );
}

#[test]
fn invalid_config_does_not_expand_the_release_or_escape_no_root() {
    let temp = repository(&[
        (".pma.json", "{broken"),
        ("version.txt", "1.0.0"),
        ("module/package.json", r#"{"version":"2.0.0"}"#),
    ]);
    let root = temp.path();
    assert_rejected_without_changes(root, &["re", "--skip-push"], ".pma.json");
    assert_rejected_without_changes(
        &root.join("module"),
        &["re", "patch", "../version.txt", "--no-root", "--skip-push"],
        "version.txt",
    );
}

#[test]
fn existing_changes_are_not_included_in_a_release_commit() {
    let temp = repository(&[("version.txt", "1.0.0"), ("notes", "original")]);
    let root = temp.path();
    fs::write(root.join("notes"), "pending").unwrap();
    git(root, &["add", "notes"]);
    let result = invoke(root, PMA, &["re", "--skip-push"]);
    assert!(!result.status.success());
    assert_eq!(git(root, &["diff", "--cached", "--name-only"]), "notes");
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "1.0.0"
    );
    git(root, &["commit", "-m", "notes"]);
    fs::write(root.join("version.txt"), "1.0.1").unwrap();
    let result = invoke(root, PMA, &["re", "--skip-push"]);
    assert!(!result.status.success());
    assert_eq!(
        fs::read_to_string(root.join("version.txt")).unwrap(),
        "1.0.1"
    );
    assert!(git(root, &["tag"]).is_empty());
}

#[cfg(unix)]
#[test]
fn ignored_and_linked_inputs_are_excluded_and_permissions_survive() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = repository(&[
        (".gitignore", "app.json\n"),
        ("package.json", r#"{"version":"1.2.3"}"#),
        ("package.json.tmp", "private"),
        ("example", "1.2.3"),
    ]);
    let root = temp.path();
    symlink("example", root.join("version")).unwrap();
    fs::write(root.join("app.json"), r#"{"expo":{"version":"1.2.3"}}"#).unwrap();
    fs::set_permissions(root.join("package.json"), fs::Permissions::from_mode(0o755)).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "link"]);
    let init = run(root, PMA, &["re", "--init", "--dry-run"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&init).unwrap()["files"],
        serde_json::json!(["package.json"])
    );
    assert_rejected_without_changes(root, &["re", "patch", "version", "--skip-push"], "version");
    run(root, PMA, &["re", "--skip-push"]);
    assert_eq!(
        fs::metadata(root.join("package.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert_eq!(
        fs::read_to_string(root.join("package.json.tmp")).unwrap(),
        "private"
    );
    assert!(root.join("version").is_symlink());
    assert_eq!(git(root, &["diff", "--name-only", "HEAD~"]), "package.json");
}

#[test]
fn creator_native_template_does_not_set_the_initial_game_version() {
    let temp = repository(&[
        (
            "package.json",
            r#"{"name":"game","uuid":"id","creator":{"version":"3.8.8"}}"#,
        ),
        (
            "settings/v2/packages/project.json",
            r#"{"__version__":"1.0.6"}"#,
        ),
        (
            "native/engine/android/app/build.gradle.kts",
            "android { defaultConfig {\nversionName = \"9.0\"\nminSdk = 26\nversionCode = 7\n} }\n",
        ),
    ]);
    let root = temp.path();
    let preview = run(root, PMA, &["re", "minor", "--dry-run"]);
    for item in [
        "Cocos Creator",
        "v0.1.0",
        "Android 构建号 7",
        "@@ -2,1 +2,1 @@",
        "@@ -4,1 +4,1 @@",
    ] {
        assert!(preview.contains(item), "{preview}");
    }
    assert!(!preview.contains("minSdk"));
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}
