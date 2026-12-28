//! 在独立的临时 Git 仓库中验证发版预览和项目配置优先级。

use std::fs;
use std::path::Path;
use std::process::Command;

fn run(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .current_dir(dir)
        // 从 Git hook 启动测试时也要隔离临时仓库和原工作区。
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_AUTHOR_NAME", "pma")
        .env("GIT_AUTHOR_EMAIL", "pma@example.invalid")
        .env("GIT_COMMITTER_NAME", "pma")
        .env("GIT_COMMITTER_EMAIL", "pma@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn release_preview_uses_git_root_and_honors_explicit_file_selection() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let module = root.join("proj.android/app");
    fs::create_dir_all(&module).unwrap();
    run(root, "git", &["init", "-b", "master"]);
    let pma = |args: &[&str]| run(&module, env!("CARGO_BIN_EXE_pma"), args);

    let empty = pma(&["re", "--dry-run"]);
    assert!(empty.contains("version.txt"));
    assert!(!root.join("version.txt").exists());

    let cmake = "project(car VERSION 0.2.1)\nset(APP_VERSION_CODE 6)\n";
    let gradle = "android { defaultConfig { versionCode 1; versionName '1.0' } }\n";
    fs::write(root.join("CMakeLists.txt"), cmake).unwrap();
    fs::write(module.join("build.gradle"), gradle).unwrap();
    run(root, "git", &["add", "."]);
    run(root, "git", &["commit", "-m", "initial"]);
    let init = pma(&["release", "--init", "--dry-run"]);
    let config: serde_json::Value = serde_json::from_str(&init).unwrap();
    assert_eq!(
        config["files"],
        serde_json::json!(["CMakeLists.txt", "proj.android/app/build.gradle"])
    );
    assert!(!root.join(".pma.json").exists());
    let preview = pma(&["re", "--dry-run"]);
    assert!(preview.contains("+set(APP_VERSION_CODE 7)"));
    assert!(preview.contains("versionCode 2; versionName '0.2.2'"));
    assert!(run(root, "git", &["status", "--porcelain"]).is_empty());

    fs::write(root.join(".pma.json"), r#"{"files":["CMakeLists.txt"]}"#).unwrap();
    let explicit = pma(&["re", "patch", "proj.android/app/build.gradle", "--dry-run"]);
    assert!(explicit.contains("versionName '1.0.1'"));
    assert!(!explicit.contains("APP_VERSION_CODE"));
    pma(&["re", "--skip-push"]);
    assert_eq!(
        run(root, "git", &["tag", "--points-at", "HEAD"]).trim(),
        "v0.2.2"
    );
    assert_eq!(
        fs::read_to_string(root.join("CMakeLists.txt")).unwrap(),
        cmake.replace("0.2.1", "0.2.2").replace("CODE 6", "CODE 7")
    );
    assert_eq!(
        fs::read_to_string(module.join("build.gradle")).unwrap(),
        gradle
    );
}
