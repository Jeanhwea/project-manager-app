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

fn sections(log: &str) -> (&str, &str) {
    // 原始错误日志可能含空行或代码围栏，只检查错误详情之前的布局。
    let layout = log
        .split_once("\nERROR  ")
        .map_or(log, |(before, _)| before);
    assert!(
        !layout
            .lines()
            .any(|line| line.starts_with('#') || line == "```text" || line.starts_with("- ")),
        "{log}"
    );
    assert!(
        !layout.contains("命令 `pma") && !layout.contains("\n\n"),
        "{log}"
    );
    let marker = if log.starts_with("~~>") { "~~>" } else { "==>" };
    let heading = format!("{marker} 汇总  ");
    assert_eq!(log.matches(&heading).count(), 1, "{log}");
    let (process, summary) = log.split_once(&heading).unwrap();
    assert_eq!(log.matches("总耗时").count(), 1, "{log}");
    assert!(
        summary.lines().next().unwrap().contains("总耗时"),
        "{summary}"
    );
    (process, summary)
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
        sections(&preview).0.starts_with("~~> 发布 ")
            && preview.contains("4 项操作")
            && preview.contains("v1.2.3 -> v1.2.4"),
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
    let overview = actual.find("4 项操作 / 更新版本 -> 提交与标签").unwrap();
    assert!(
        overview < actual.find("==> 1 更新版本").unwrap(),
        "{actual}"
    );
    for (log, marker) in [(&preview, "~~>"), (&actual, "==>")] {
        assert!(log.starts_with(&format!("{marker} 发布 ")), "{log}");
        assert!(log.contains(&format!("{marker} 2 提交与标签")), "{log}");
    }
    for log in [&preview, &actual] {
        for prefix in ["分支 ", "文件来源 ", "4 项操作", "@@ ", "-", "+"] {
            assert!(log.lines().any(|line| line.starts_with(prefix)), "{log}");
        }
    }
    assert!(preview.contains("预览 4 项"));
    assert!(!preview.contains("成功 4"));
    let report = sections(&actual).1;
    assert!(report.contains("成功 4/4 项 / 总耗时"), "{report}");
    assert_eq!(report.lines().count(), 2, "{report}");
    assert_eq!(actual.matches("总耗时").count(), 1);
    assert!(actual.contains("OK  本地发布 v1.2.4 / 未推送"), "{actual}");
    assert!(!actual.contains("git push") && !actual.contains("~~>"));
}

fn tracked_fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    let temp = fixture();
    let root = temp.path();
    let remote = tempfile::tempdir().unwrap();
    git(root, &["init", "--bare", remote.path().to_str().unwrap()]);
    git(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(root, &["push", "-u", "origin", "master"]);
    (temp, remote)
}

#[test]
fn sync_lists_the_repo_and_plan_but_hides_internal_queries() {
    let (temp, _remote) = tracked_fixture();
    let root = temp.path();
    let log = run(root, PMA, &["s", "-a", "--dry-run"]);
    let (process, summary) = sections(&log);
    let plan = process.lines().next().unwrap();
    assert!(plan.starts_with("~~> 同步全部分支与标签 / "), "{log}");
    assert!(plan.contains(root.file_name().unwrap().to_str().unwrap()));
    assert_eq!(summary.lines().count(), 1, "{summary}");
    assert!(!process.contains("==> git ") && !process.contains("refs/heads/master"));
    assert!(!summary.contains("远端查询"));
    assert!(
        !log.contains("同步预览") && !log.contains("跳过 0"),
        "{log}"
    );
    assert!(!log.contains("1.1 ") && !log.contains("同步其他分支"));
    assert!(
        log.contains("~~> 1 拉取当前分支") && log.contains("~~> 2 拉取标签"),
        "{log}"
    );
    let stages = log.find("拉取当前分支 -> 拉取标签").unwrap();
    let pull = log.find("\n~~> git pull origin master").unwrap();
    assert!(stages < pull, "{log}");

    let actual = invoke(root, PMA, &["s", "-a"]);
    assert!(actual.status.success());
    let log = String::from_utf8(actual.stdout).unwrap();
    let (process, _) = sections(&log);
    assert!(process.contains("==> git pull origin master"), "{log}");
    assert!(process.contains("==> git fetch origin --tags"), "{log}");
    assert!(!log.contains("ls-remote") && !log.contains("refs/heads/master"));
    assert!(!String::from_utf8_lossy(&actual.stderr).contains("==> git"));
}

#[test]
fn verbose_queries_go_to_stderr_without_raw_branch_or_remote_data() {
    let (temp, _remote) = tracked_fixture();
    for (args, query) in [
        (
            &["s", "-a", "--dry-run", "-v"][..],
            "git ls-remote --heads origin",
        ),
        (&["doctor", "-v"][..], "git remote show origin"),
    ] {
        let out = invoke(temp.path(), PMA, args);
        assert!(out.status.success());
        let log = String::from_utf8(out.stdout).unwrap();
        sections(&log);
        let trace = String::from_utf8(out.stderr).unwrap();
        assert_eq!(trace.matches(&format!("==> {query}")).count(), 1, "{trace}");
        assert!(trace.contains("==> git branch "), "{trace}");
        assert!(!log.contains(query) && !log.contains("远端查询"));
        for text in [&log, &trace] {
            assert!(!text.contains("refs/heads/master") && !text.contains("Fetch URL:"));
        }
    }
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
        let (process, report) = sections(&log);
        let plan = process.split_once("\n==> ").unwrap().0;
        assert!(plan.contains(&format!("查看状态 / 2 个仓库{suffix}")));
        let mut names = Vec::new();
        for index in 1..=2 {
            let name = plan
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{index} | ")))
                .unwrap();
            names.push(name);
            assert!(
                process
                    .lines()
                    .any(|line| line == format!("==> {index} | {name}")),
                "{log}"
            );
        }
        assert!(report.contains("仓库成功 2/2"), "{log}");
        assert!(
            report.find("OK  1 ").unwrap() < report.find("OK  2 ").unwrap(),
            "{report}"
        );
        assert_eq!(log.matches("总耗时").count(), 1);
        names.sort();
        assert_eq!(names, ["api", "my tools"]);
        if jobs != "1" {
            let first = log.find("INFO  进度 1/2").unwrap();
            let last = log.find("INFO  进度 2/2").unwrap();
            assert!(log.find("==> 1 | ").unwrap() < last);
            assert!(log.find("==> 2 | ").unwrap() < last);
            assert!(first < last, "{log}");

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
                .find_map(|line| line.strip_prefix(&format!("{index} | ")))
                .unwrap();
            let title = format!("==> {index} | {entry}");
            let block = log
                .split_once(&title)
                .unwrap()
                .1
                .split(&format!("\n==> {} | ", 3 - index))
                .next()
                .unwrap();
            assert!(block.contains(&format!("==> {index}.1 ")), "{log}");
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
    let (execution, report) = sections(&log);
    assert!(execution.contains("==> git push broken v1.2.4"));
    assert!(
        !execution.contains("fatal:") && !execution.contains("退出码"),
        "{execution}"
    );
    assert!(
        report.contains("成功 4/6 项 / 失败 1") && report.contains("未执行 1"),
        "{report}"
    );
    assert!(report.contains("ERROR  ") && report.contains("git push broken v1.2.4"));
    assert!(
        report.contains("退出码") && report.contains("stderr") && report.contains("missing.git"),
        "{report}"
    );
    assert_eq!(log.matches("总耗时").count(), 1);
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
            lines.iter().all(|l| l.starts_with(&format!("{id} | "))),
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

#[test]
fn mixed_remote_results_are_reported_once_and_partial_success_is_named() {
    let temp = fixture();
    let root = temp.path();
    let good = tempfile::tempdir().unwrap();
    git(root, &["init", "--bare", good.path().to_str().unwrap()]);
    git(
        root,
        &["remote", "add", "alpha", good.path().to_str().unwrap()],
    );
    git(root, &["remote", "add", "beta", "missing.git"]);
    let out = invoke(root, PMA, &["re", "-j", "2"]);
    assert!(!out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let (process, summary) = sections(&text);
    assert!(process.contains("==> 2 | git push beta v1.2.4"));
    assert!(!process.contains("missing.git"));
    assert!(summary.contains("成功 6/8 项 / 失败 1"), "{summary}");
    assert!(summary.contains("未执行 1"));
    assert!(summary.contains("git push alpha master"));
    assert!(summary.contains("git push beta v1.2.4"));
    assert!(summary.contains("退出码") && summary.contains("missing.git"));
    assert_eq!(summary.matches("ERROR  ").count(), 1);
}

#[test]
fn remote_query_failure_and_skip_do_not_become_successful_syncs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["broken", "offline"] {
        git(root, &["init", "-b", "master", name]);
        git(root, &["-C", name, "commit", "--allow-empty", "-m", "init"]);
    }
    git(
        root,
        &["-C", "broken", "remote", "add", "origin", "missing.git"],
    );
    for jobs in ["1", "2"] {
        let text = run(root, PMA, &["s", "-j", jobs, "--dry-run", "."]);
        let (process, summary) = sections(&text);
        assert!(!process.contains("ls-remote") && !process.contains("missing.git"));
        assert!(summary.contains("失败 1 / 跳过 1"), "{summary}");
        assert!(summary.contains("远端查询失败 1/1"));
        assert_eq!(summary.matches("git ls-remote --heads origin").count(), 1);
        assert!(summary.contains("missing.git") && summary.contains("\n退出码"));
        assert!(!summary.contains("OK  "));
    }
}

#[test]
fn plain_data_stays_plain_and_preflight_failure_has_no_empty_steps() {
    let temp = fixture();
    let root = temp.path();
    for args in [
        &["guide"][..],
        &["config", "path"],
        &["self", "version"],
        &["--version"],
        &["--help"],
    ] {
        let text = run(root, PMA, args);
        assert!(
            !text.is_empty() && !text.starts_with("==> ") && !text.contains("==> 汇总"),
            "{text}"
        );
    }
    let out = invoke(root, PMA, &["re", "patch", "missing.toml", "--dry-run"]);
    assert!(!out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let (process, summary) = sections(&text);
    assert!(process.is_empty() && text.starts_with("~~> 汇总"), "{text}");
    assert!(summary.contains("ERROR  ") && summary.contains("missing.toml"));
}

#[cfg(unix)]
#[test]
fn failing_hook_preserves_literal_output_and_redacts_credentials() {
    use std::os::unix::fs::PermissionsExt;
    let temp = fixture();
    let root = temp.path();
    let hook = root.join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\necho 'out-message'\necho '```' >&2\necho 'https://private:secret@host.invalid/err-message' >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let out = invoke(root, PMA, &["re", "--skip-push"]);
    assert!(!out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let (process, summary) = sections(&text);
    assert!(!process.contains("out-message") && !process.contains("err-message"));
    assert!(
        summary.contains("out-message") && summary.contains("err-message"),
        "{summary}"
    );
    assert!(!text.contains("secret"));
    assert!(summary.lines().any(|line| line == "```"), "{summary}");
}
