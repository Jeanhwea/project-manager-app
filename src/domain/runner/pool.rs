//! 多仓库并行调度：固定大小的 thread pool 配共享游标领任务，最后统一汇总打印。
//! 串行场景不走这里（见 `commands::multi_repo` 的串行分支），本模块只在 jobs > 1 时被调用。

use crate::commands::MultiRepo;
use crate::domain::git::repository::RepoInfo;
use crate::utils::{output, report};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// 跨 worker 线程共享的进度计数器
pub(crate) struct SyncProgress {
    completed: AtomicUsize,
    in_flight: AtomicUsize,
}

impl SyncProgress {
    pub(crate) fn new() -> Self {
        Self {
            completed: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
        }
    }

    /// 标记一个仓库开始处理
    pub(crate) fn begin(&self) {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
    }

    /// 回报本仓库处理完毕后的完成序号（从 1 开始计数）
    pub(crate) fn complete(&self) -> usize {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.completed.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 尚未处理完的仓库数（含正在处理的那个）
    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }
}

/// 算出实际并发度：`jobs == 0` 时按 CPU 核数自动取值，最后不超过仓库总数
pub(crate) fn resolve_jobs(jobs: usize, total: usize) -> usize {
    let jobs = if jobs == 0 {
        thread::available_parallelism().map_or(1, |n| n.get())
    } else {
        jobs
    };
    jobs.min(total)
}

/// 用固定大小的线程池并行处理多个仓库。
///
/// worker 通过共享游标领取仓库下标，仓库的输出先缓冲到内存、整块打印以避免交错，
/// 结果统一收集后进汇总；全部 worker 结束（由 `thread::scope` 保证）再打印总结 footer。
pub(crate) fn run_parallel<C: MultiRepo + Sync>(
    cmd: &C,
    root: &Path,
    repos: &[RepoInfo],
    jobs: usize,
) {
    let total = repos.len();
    // 共享游标 + 各 worker 自取下标：比预先均分成 jobs 段更能吸收慢仓库带来的倾斜
    let cursor = AtomicUsize::new(0);
    let progress = SyncProgress::new();
    let outcomes = Mutex::new(Vec::with_capacity(total));

    // scope 保证汇总前所有 worker 都已退出，因此可以安全借用外部的 repos / cmd
    thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let index = cursor.fetch_add(1, Ordering::SeqCst);
                    if index >= total {
                        break;
                    }
                    progress.begin();
                    let outcome = process_repo_buffered(
                        cmd,
                        index,
                        total,
                        root,
                        &repos[index].path,
                        &progress,
                    );
                    // worker panic 会让锁中毒，这里照常取出数据继续汇总而不是二次 panic
                    outcomes
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push(outcome);
                }
            });
        }
    });

    let outcomes = outcomes
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    report::collect(outcomes);
}

/// 处理单个仓库：先把该仓库的输出缓冲下来，收尾时整块 flush，
/// 避免并发下多个仓库的输出行交错
fn process_repo_buffered<C: MultiRepo>(
    cmd: &C,
    index: usize,
    total: usize,
    root: &Path,
    repo_path: &Path,
    progress: &SyncProgress,
) -> report::Entry {
    output::capture_start();
    output::begin_worker();
    let number = output::TaskNumber {
        index: index + 1,
        total,
    };
    let entry = crate::commands::process_repo(cmd, number, root, repo_path);
    output::finish_process();
    let lines = output::capture_finish();
    output::flush_block(&lines, || {
        Some(output::ProgressCount {
            done: progress.complete(),
            total,
            in_flight: progress.in_flight(),
        })
    });

    entry
}
