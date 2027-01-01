//! 验证终端纯文本协议、并发归属、执行顺序和失败状态。所有推送仅指向临时本地仓库。

mod common;

use common::{invoke, run};
use std::fs;
use std::path::Path;

const PMA: &str = env!("CARGO_BIN_EXE_pma");

fn git(root: &Path, args: &[&str]) -> String {
    run(root, "git", args)
}

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-b", "master"]);
    fs::create_dir(root.join("my game")).unwrap();
    fs::write(
        root.join("my game/package.json"),
        r#"{"name":"race","version":"1.2.3"}"#,
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    temp
}

#[test]
fn plain_preview_real_commands_and_verbose_json() {
    let temp = fixture();
    let root = temp.path();
    let init = invoke(root, PMA, &["re", "--init", "--dry-run", "-v"]);
    assert!(init.status.success());
    assert!(
        String::from_utf8_lossy(&init.stderr)
            .lines()
            .any(|line| line.starts_with("==> git rev-parse"))
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&init.stdout).unwrap()["files"],
        serde_json::json!(["my game/package.json"])
    );
    let preview = run(root, PMA, &["re", "--dry-run"]);
    assert!(
        preview.starts_with("~~> 仅预览 / 4 项操作") && preview.contains("v1.2.3 -> v1.2.4"),
        "{preview}"
    );
    assert!(
        preview
            .lines()
            .any(|line| line == r#"~~> git add -- "my game/package.json""#)
    );
    assert!(
        !preview.contains("==> git ")
            && !preview.contains("OK  ")
            && !preview.contains("diff --git")
            && !preview.contains('\x1b')
    );
    assert!(!preview.contains(root.to_str().unwrap()));
    assert!(git(root, &["status", "--porcelain"]).is_empty());

    let actual = run(root, PMA, &["re", "--skip-push"]);
    for cmd in [
        r#"==> git add -- "my game/package.json""#,
        r#"==> git commit -m "v1.2.4""#,
        "==> git tag v1.2.4",
    ] {
        assert_eq!(
            actual.lines().filter(|line| *line == cmd).count(),
            1,
            "{actual}"
        );
    }
    let overview = actual
        .find("计划      更新版本 -> 提交与标签 / 4 项操作")
        .unwrap();
    assert!(
        overview < actual.find("## 1.1 更新版本").unwrap(),
        "{actual}"
    );
    for log in [&preview, &actual] {
        assert!(log.contains("# 1 发布 "), "{log}");
        assert!(log.contains("## 1.2 提交与标签"), "{log}");
    }
    assert!(actual.contains("OK  本地发布 v1.2.4 / 未推送"), "{actual}");
    assert!(!actual.contains("git push") && !actual.contains("~~>"));
}

#[test]
fn sync_lists_the_repo_before_probing_and_the_plan_before_commands() {
    let temp = fixture();
    let root = temp.path();
    let remote = tempfile::tempdir().unwrap();
    git(root, &["init", "--bare", remote.path().to_str().unwrap()]);
    git(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(root, &["push", "-u", "origin", "master"]);

    let log = run(root, PMA, &["s", "-a", "--dry-run"]);
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines[0], "# 1 同步全部分支与标签 / 仅预览");
    assert!(
        lines[1].starts_with("  ")
            && Path::new(lines[1].trim()).ends_with(root.file_name().unwrap()),
        "{log}"
    );
    assert_eq!(lines[2], "==> git ls-remote --heads origin", "{log}");
    assert_eq!(log.matches("ls-remote").count(), 1);
    assert!(
        !log.contains("同步预览") && !log.contains("跳过 0"),
        "{log}"
    );
    assert!(!log.contains("# 1/1 ") && !log.contains("同步其他分支"));
    assert!(
        log.contains("## 1.1 拉取当前分支") && log.contains("## 1.2 拉取标签"),
        "{log}"
    );
    let stages = log.find("拉取当前分支 -> 拉取标签").unwrap();
    let pull = log.find("\n~~> git pull origin master").unwrap();
    assert!(stages < pull, "{log}");
}

#[test]
fn serial_and_parallel_scans_list_all_repositories_before_work() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["api", "my tools"] {
        git(root, &["init", "-b", "master", name]);
    }
    for (jobs, suffix) in [("1", ""), ("4", " / 并发 2")] {
        let log = run(root, PMA, &["status", "-j", jobs, "."]);
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines[0], format!("# 查看状态 / 2 个仓库{suffix}"));
        let mut names = Vec::new();
        for index in 1..=2 {
            let name = lines[index + 1]
                .strip_prefix(&format!("  {index} | "))
                .unwrap();
            names.push(name);
            assert!(
                lines[4..]
                    .iter()
                    .any(|line| *line == format!("# {index} {name}")),
                "{log}"
            );
        }
        names.sort();
        assert_eq!(names, ["api", "my tools"]);
        if jobs != "1" {
            let first = log.find("INFO  进度 1/2").unwrap();
            let last = log.find("INFO  进度 2/2").unwrap();
            assert!(log.find("# 1 ").unwrap() < last);
            assert!(log.find("# 2 ").unwrap() < last);
            assert!(first < last, "{log}");
            assert!(log.contains("INFO  汇总 / 仓库 2/2 / "), "{log}");
            assert!(
                !log.contains("进行中 0") && !log.contains("0 项操作"),
                "{log}"
            );
        }
    }
}

#[test]
fn branch_steps_use_their_repository_number_in_both_modes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["api", "tools"] {
        git(root, &["init", "-b", "master", name]);
        git(root, &["-C", name, "commit", "--allow-empty", "-m", "init"]);
        git(root, &["-C", name, "branch", "dev"]);
    }
    for (jobs, target) in [("1", "dev"), ("2", "master")] {
        let log = run(root, PMA, &["branch", "switch", target, "-j", jobs, "."]);
        for index in 1..=2 {
            let entry = log
                .lines()
                .find_map(|line| line.strip_prefix(&format!("  {index} | ")))
                .unwrap();
            let title = format!("# {index} {entry}");
            let block = log
                .split_once(&title)
                .unwrap()
                .1
                .split("\n# ")
                .next()
                .unwrap();
            assert!(block.contains(&format!("## {index}.1 ")), "{log}");
            assert!(block.contains(&format!("git checkout {target}")), "{log}");
        }
    }
}

#[test]
fn two_digit_remote_numbers_are_global_and_serial_mode_has_no_numbers() {
    let temp = fixture();
    let root = temp.path();
    for index in 1..=12 {
        git(root, &["remote", "add", &format!("r{index:02}"), "unused"]);
    }
    let parallel = run(root, PMA, &["re", "-j", "3", "--dry-run"]);
    assert!(parallel.contains("并发 3 / 12 个任务"), "{parallel}");
    for index in 1..=12 {
        let prefix = format!("\n~~> {index:>2} | git push r{index:02}");
        assert!(parallel.contains(&format!("{prefix} v1.2.4")), "{parallel}");
        assert!(parallel.contains(&format!("{prefix} master")), "{parallel}");
    }
    let serial = run(root, PMA, &["re", "-j", "1", "--dry-run"]);
    assert!(!serial.contains(" | ") && !serial.contains("并发"));
    assert_eq!(serial.matches("git push").count(), 24);
}

#[test]
fn failed_tag_push_stops_its_branch_and_suppresses_success() {
    let temp = fixture();
    let root = temp.path();
    git(root, &["remote", "add", "broken", "missing.git"]);
    let result = invoke(root, PMA, &["re"]);
    let log = String::from_utf8(result.stdout).unwrap();
    assert!(!result.status.success(), "{log}");
    assert!(log.contains("==> git push broken v1.2.4"));
    assert!(!log.contains("git push broken master") && !log.contains("OK  已发布"));
    assert!(String::from_utf8_lossy(&result.stderr).contains("ERROR  "));
    assert_eq!(git(root, &["tag", "--points-at", "HEAD"]).trim(), "v1.2.4");
}

#[cfg(unix)]
#[test]
fn remote_pushes_overlap_and_keep_their_own_output_and_order() {
    use std::os::unix::fs::PermissionsExt;
    let temp = fixture();
    let root = temp.path();
    let remotes = tempfile::tempdir().unwrap();
    for (name, peer) in [("alpha", "beta"), ("beta", "alpha")] {
        let remote = remotes.path().join(name);
        git(root, &["init", "--bare", remote.to_str().unwrap()]);
        git(root, &["remote", "add", name, remote.to_str().unwrap()]);
        // 两个接收钩子必须同时到达，避免用总耗时判断并发。
        let hook = remote.join("hooks/pre-receive");
        fs::write(
            &hook,
            format!(
                r#"#!/bin/sh
read old new ref
echo "receiving-{name} $ref" >&2
if test "$ref" = refs/tags/v1.2.4; then
  touch ../{name}.ready
  for n in 1 2 3 4 5 6 7 8 9 10; do
    test -f ../{peer}.ready && exit 0
    sleep 1
  done
  exit 1
fi
git show-ref --verify --quiet refs/tags/v1.2.4
"#
            ),
        )
        .unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let log = run(root, PMA, &["re", "-j", "2"]);
    for (id, name) in [(1, "alpha"), (2, "beta")] {
        let command = format!("\n==> {id} | git push {name}");
        let tag = log.find(&format!("{command} v1.2.4")).unwrap();
        let branch = log.find(&format!("{command} master")).unwrap();
        assert!(tag < branch);
        let lines: Vec<_> = log
            .lines()
            .filter(|l| l.contains(&format!("receiving-{name}")))
            .collect();
        assert_eq!(lines.len(), 2, "{log}");
        assert!(
            lines.iter().all(|l| l.contains(&format!("{id} | "))),
            "{log}"
        );
    }
    assert!(log.contains("OK  已发布 v1.2.4 / 2 个远端"), "{log}");
}

#[test]
fn narrow_plain_terminals_preserve_full_command_text() {
    let temp = fixture();
    let long = "长路径和空格 abc ".repeat(12);
    for (key, value) in [("NO_COLOR", "1"), ("TERM", "dumb"), ("CI", "true")] {
        let out = std::process::Command::new(PMA)
            .args(["re", "--dry-run", "-m", long.trim()])
            .current_dir(temp.path())
            .env("COLUMNS", "28")
            .env("CLICOLOR_FORCE", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env(key, value)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let log = String::from_utf8(out.stdout).unwrap();
        assert!(log.contains(long.trim()) && !log.contains('\x1b'), "{log}");
        assert!(!log.contains("DRY") && !log.contains('▸'));
    }
}

#[test]
fn lockfile_jobs_run_before_staging_and_use_their_own_directories() {
    let temp = fixture();
    let root = temp.path();
    for name in ["api", "tools"] {
        let path = root.join(name);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(path.join("src/lib.rs"), "").unwrap();
        fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='1.2.3'\nedition='2021'\n"),
        )
        .unwrap();
        run(&path, "cargo", &["generate-lockfile", "--offline"]);
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "add crates"]);
    let log = run(root, PMA, &["re", "-j", "2", "--skip-push"]);
    let stage = log.find("==> git add").unwrap();
    for (index, name) in [(1, "api"), (2, "tools")] {
        let cmd = format!("\n==> {index} | (cd {name} && cargo update --package {name})");
        assert!(log.find(&cmd).is_some_and(|pos| pos < stage), "{log}");
        assert!(
            fs::read_to_string(root.join(name).join("Cargo.lock"))
                .unwrap()
                .contains("1.2.4")
        );
    }
    assert!(git(root, &["status", "--porcelain"]).is_empty());
}
