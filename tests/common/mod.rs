//! 在隔离的 Git 环境中运行 CLI，避免读取用户配置或向远端推送。

use std::path::Path;
use std::process::{Command, Output};

/// 运行命令并保留退出码和错误输出。
pub fn invoke(dir: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        // 从 Git hook 启动测试时也要隔离临时仓库和原工作区。
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("CARGO_NET_OFFLINE", "true")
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
        .unwrap()
}

/// 执行预期成功的命令，失败时显示原始错误。
pub fn run(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = invoke(dir, program, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
