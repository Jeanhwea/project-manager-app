//! 多仓库命令的公共驱动：先按深度发现仓库，再串行或并行对每个仓库跑一遍 collect → plan → execute。
//! 子命令只需实现 [`MultiRepo`]（关心单个仓库），遍历、并发、进度与汇总都由本模块负责。

use crate::domain::git::repository::{RepoInfo, RepoWalker};
use crate::domain::runner::pool;
use crate::error::Result;
use crate::model::plan::{ExecutionPlan, ExecutionResult};
use crate::utils::output;
use std::path::Path;

/// 面向「每个仓库跑一遍」的子命令（sync / doctor / status 等）
pub(crate) trait MultiRepo {
    /// 单个仓库的上下文
    type Context;

    /// 仅根据参数描述工作范围，在任何仓库查询开始前显示。
    fn action(&self) -> String;
    fn is_preview(&self) -> bool {
        false
    }

    fn collect(&self, repo_path: &Path) -> Result<Self::Context>;
    fn plan(&self, ctx: &Self::Context, repo_path: &Path) -> Result<ExecutionPlan>;
    /// 仓库序号随计划显式传递，不受线程调度和完成顺序影响。
    fn execute(&self, plan: &ExecutionPlan, repo: output::TaskNumber) -> Result<ExecutionResult> {
        crate::engine::plan::run_plan_with_deadline(plan, None, Some(repo))
    }
}

/// 所有多仓库命令共用的路径与搜索深度参数
#[derive(Debug, clap::Args)]
pub struct RepoPathArgs {
    #[arg(
        long,
        short,
        default_value = "3",
        help = "搜索层数，起始目录算第 1 层，遇到仓库就停止下探"
    )]
    pub max_depth: usize,
    #[arg(
        short,
        long,
        default_value_t = 1,
        help = "并行处理的仓库数，1 为串行，0 按 CPU 线程数选择"
    )]
    pub jobs: usize,
    #[arg(default_value = ".", help = "仓库或父目录，. 会先向上查找仓库根目录")]
    pub path: String,
}

fn resolve_walker_path(path: &str) -> Result<std::path::PathBuf> {
    if path == "." {
        // 默认路径下向上找仓库根：在仓库子目录里执行时也能作用于该仓库
        let cwd = std::env::current_dir()?;
        Ok(crate::domain::git::repository::find_repository_upwards(&cwd).unwrap_or(cwd))
    } else {
        Ok(crate::utils::path::canonicalize_path(path)?)
    }
}

/// 按仓库参数决定并发度。
pub fn run_multi_repo_cmd(cmd: &(impl MultiRepo + Sync), repo_path: &RepoPathArgs) -> Result<()> {
    run_multi_repo_cmd_with_jobs(cmd, repo_path, repo_path.jobs)
}

/// 按 `jobs` 决定并发度执行；`jobs = 0` 表示按 CPU 核数自动决定
pub fn run_multi_repo_cmd_with_jobs(
    cmd: &(impl MultiRepo + Sync),
    repo_path: &RepoPathArgs,
    jobs: usize,
) -> Result<()> {
    let root = resolve_walker_path(&repo_path.path)?;
    let walker = RepoWalker::new(&root, repo_path.max_depth)?;
    if walker.is_empty() {
        output::not_found("未找到 Git 仓库");
        return Ok(());
    }
    let jobs = pool::resolve_jobs(jobs, walker.total());
    print_overview(cmd, &root, walker.repositories(), jobs);
    if jobs <= 1 {
        run_serial(cmd, &root, walker.repositories());
    } else {
        // 并行分支内部已汇总打印结果，不返回 Err
        pool::run_parallel(cmd, &root, walker.repositories(), jobs);
    }
    Ok(())
}

// 直接复用本次扫描的顺序，保证并发任务即使乱序完成，也能按编号查回仓库。
fn print_overview(cmd: &impl MultiRepo, root: &Path, repos: &[RepoInfo], jobs: usize) {
    let total = repos.len();
    let mut title = cmd.action();
    if total > 1 {
        title.push_str(&format!(" / {total} 个仓库"));
    }
    if jobs > 1 {
        title.push_str(&format!(" / 并发 {jobs}"));
    }
    if cmd.is_preview() {
        title.push_str(" / 仅预览");
    }
    let title = crate::utils::command_line::redact(&title);
    if let [repo] = repos {
        output::task_header(output::TaskNumber::SINGLE, &title);
        output::indented(&crate::utils::path::format_path(&repo.path));
        return;
    }
    output::header(&title);
    output::indented(&crate::utils::path::format_path(root));
    for (index, repo) in repos.iter().enumerate() {
        output::repo_entry(index + 1, total, root, &repo.path);
    }
}

fn run_serial<C: MultiRepo>(cmd: &C, root: &Path, repos: &[RepoInfo]) {
    let total = repos.len();
    for (index, repo_info) in repos.iter().enumerate() {
        let repo_path = &repo_info.path;
        let number = output::TaskNumber {
            index: index + 1,
            total,
        };
        output::repo_header(number, root, repo_path);

        match cmd.collect(repo_path) {
            Ok(ctx) => match cmd.plan(&ctx, repo_path) {
                Ok(plan) => {
                    if let Err(e) = cmd.execute(&plan, number) {
                        output::error_chain(&e);
                    }
                }
                Err(e) => output::error_chain(&e),
            },
            // collect 失败说明这个仓库不满足处理前提，跳过它继续跑下一个
            Err(e) => {
                output::warning(&format!("跳过 {}: {}", repo_path.display(), e));
                continue;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::runner::pool::SyncProgress;
    use crate::model::plan::DisplayMessage;
    use std::fs;
    use std::path::PathBuf;

    struct FakeSync;

    impl MultiRepo for FakeSync {
        type Context = PathBuf;

        fn action(&self) -> String {
            "测试同步".into()
        }

        fn collect(&self, repo_path: &Path) -> Result<PathBuf> {
            Ok(repo_path.to_path_buf())
        }

        fn plan(&self, ctx: &PathBuf, _repo_path: &Path) -> Result<ExecutionPlan> {
            let mut plan = ExecutionPlan::new();
            plan.add_message(DisplayMessage::Item {
                label: "仓库".to_string(),
                value: ctx.display().to_string(),
            });
            Ok(plan)
        }
    }

    fn temp_repos(count: usize) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        // 只要目录里存在 .git 就会被 RepoWalker 认成仓库，不必真的 git init
        for i in 0..count {
            fs::create_dir_all(dir.path().join(format!("repo{}", i)).join(".git")).unwrap();
        }
        dir
    }

    fn repo_path_args(path: &Path) -> RepoPathArgs {
        RepoPathArgs {
            max_depth: 3,
            jobs: 1,
            path: path.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn test_resolve_jobs_serial_by_default() {
        assert_eq!(pool::resolve_jobs(1, 10), 1);
    }

    #[test]
    fn test_resolve_jobs_explicit() {
        assert_eq!(pool::resolve_jobs(4, 10), 4);
        assert_eq!(pool::resolve_jobs(2, 1), 1);
    }

    #[test]
    fn test_resolve_jobs_clamped_to_total() {
        assert_eq!(pool::resolve_jobs(100, 3), 3);
    }

    #[test]
    fn test_resolve_jobs_auto_converges() {
        assert_eq!(pool::resolve_jobs(0, 1), 1);
        let jobs = pool::resolve_jobs(0, 8);
        assert!((1..=8).contains(&jobs));
    }

    #[test]
    fn test_run_multi_repo_serial() {
        let dir = temp_repos(3);
        run_multi_repo_cmd(&FakeSync, &repo_path_args(dir.path())).unwrap();
    }

    #[test]
    fn test_run_multi_repo_parallel() {
        let dir = temp_repos(3);
        run_multi_repo_cmd_with_jobs(&FakeSync, &repo_path_args(dir.path()), 2).unwrap();
    }

    #[test]
    fn test_run_multi_repo_parallel_auto() {
        let dir = temp_repos(2);
        run_multi_repo_cmd_with_jobs(&FakeSync, &repo_path_args(dir.path()), 0).unwrap();
    }

    #[test]
    fn test_run_multi_repo_single_repo_stays_serial() {
        let dir = temp_repos(1);
        run_multi_repo_cmd_with_jobs(&FakeSync, &repo_path_args(dir.path()), 4).unwrap();
    }

    #[test]
    fn test_execution_result_merge() {
        let mut total = ExecutionResult::new();
        total.add_executed();
        let mut other = ExecutionResult::new();
        other.add_executed();
        other.add_executed();
        total.merge(other);
        assert_eq!(total.executed_count(), 3);
        assert!(total.is_success());
    }

    #[test]
    fn test_failure_reason_strips_repo_prefix() {
        let mut result = ExecutionResult::new();
        result.add_error(crate::model::plan::OperationError::new(
            "[/data/repo] git pull origin main",
        ));
        assert_eq!(pool::failure_reason(&result), "git pull origin main");
    }

    #[test]
    fn test_failure_reason_without_errors() {
        assert_eq!(pool::failure_reason(&ExecutionResult::new()), "执行失败");
    }

    #[test]
    fn test_first_line_picks_first_non_empty() {
        assert_eq!(pool::first_line("\n  boom \nnext"), "boom");
        assert_eq!(pool::first_line("solo"), "solo");
    }

    #[test]
    fn test_sync_progress_counters() {
        let progress = SyncProgress::new();
        assert_eq!(progress.in_flight(), 0);
        progress.begin();
        assert_eq!(progress.in_flight(), 1);
        progress.begin();
        assert_eq!(progress.in_flight(), 2);
        assert_eq!(progress.complete(), 1);
        assert_eq!(progress.in_flight(), 1);
        assert_eq!(progress.complete(), 2);
        assert_eq!(progress.in_flight(), 0);
    }
}
