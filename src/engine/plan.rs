//! 执行计划的解释器：按顺序执行 `ExecutionPlan` 里的各 Phase 步骤，
//! 处理 dry-run 预览、整体 deadline 分摊到单步超时、以及 Phase 级别的失败容错策略。

use crate::domain::git::GitCommandRunner;
use crate::domain::self_update::{SelfUpdateError, download_asset, install_binary};
use crate::error::{AppError, Result};
use crate::model::operation::{EditOperation, Operation, SelfUpdateOperation, ShellOperation};
use crate::model::plan::{
    DisplayMessage, ExecutionPlan, ExecutionResult, OperationError, Phase, Step,
};
use crate::utils::output;
use std::time::{Duration, Instant};

/// 不设时间上限地执行计划
pub fn run_plan(plan: &ExecutionPlan) -> Result<ExecutionResult> {
    let parent = plan
        .messages()
        .iter()
        .any(|msg| matches!(msg, DisplayMessage::Header { .. }))
        .then_some(output::TaskNumber::SINGLE);
    run_plan_with_deadline(plan, None, parent)
}

/// 执行计划，`deadline` 到了会中止后续步骤；dry-run 计划只打印不落地
pub fn run_plan_with_deadline(
    plan: &ExecutionPlan,
    deadline: Option<Instant>,
    parent: Option<output::TaskNumber>,
) -> Result<ExecutionResult> {
    if plan.dry_run() {
        // dry-run 不产生副作用，因此直接返回空结果，deadline 也一并忽略
        let mut title = format!("仅预览 / {} 项操作", plan.operation_count());
        if let Some(stages) = planned_stages(plan) {
            title.push_str(&format!(" / {stages}"));
        }
        output::dry_run_header(&title);
        display_plan(plan, parent);
        return Ok(ExecutionResult::new());
    }

    render_messages(plan.messages());
    if let Some(stages) = planned_stages(plan) {
        output::item(
            "计划",
            &format!("{stages} / {} 项操作", plan.operation_count()),
        );
    }

    let runner = GitCommandRunner::new();
    let mut result = ExecutionResult::new();

    for (phase, step) in phase_sections(plan) {
        output::phase_header(parent, step, phase.label());

        if !run_phase(phase, &runner, &mut result, deadline) {
            return Ok(result);
        }
    }

    render_messages(plan.footer_messages());

    Ok(result)
}

// 纯提示阶段没有实际操作，单阶段直接看接下来的标题即可。
fn planned_stages(plan: &ExecutionPlan) -> Option<String> {
    let stages: Vec<_> = plan
        .phases()
        .iter()
        .filter(|phase| phase.operation_count() > 0)
        .map(Phase::label)
        .collect();
    (stages.len() > 1).then(|| stages.join(" -> "))
}

// 正式执行和预览沿用概览的阶段顺序。保留纯提示阶段，但不占用操作阶段的编号。
fn phase_sections(plan: &ExecutionPlan) -> impl Iterator<Item = (&Phase, Option<usize>)> {
    let mut index = 0;
    plan.phases()
        .iter()
        .filter(|phase| !phase.is_empty())
        .map(move |phase| {
            let step = (phase.operation_count() > 0).then(|| {
                index += 1;
                index
            });
            (phase, step)
        })
}

/// 执行单个 Phase，返回 false 表示应停止整个计划的后续 Phase
fn run_phase(
    phase: &Phase,
    runner: &GitCommandRunner,
    result: &mut ExecutionResult,
    deadline: Option<Instant>,
) -> bool {
    for step in phase.steps() {
        if let Some(deadline) = deadline
            && Instant::now() >= deadline
        {
            result.add_error(OperationError::new("同步超时"));
            output::error("执行失败: 同步超时，跳过剩余操作");
            return false;
        }

        match step {
            Step::Op(op) => {
                let tolerate = phase.is_continue_on_error();
                // 剩余时间作为该步骤的子进程超时，双保险：既不无限等待，也不越过总 deadline
                let timeout = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                if !run_op_step(op, runner, result, tolerate, timeout) && !tolerate {
                    return false;
                }
            }
            Step::Parallel { jobs, tasks } => {
                if !run_parallel(tasks, *jobs, runner, result, deadline) {
                    return false;
                }
            }
            Step::Msg(msg) => render_message(msg),
        }
    }
    true
}

fn display_operation(op: &Operation, dry: bool) {
    let line = match op {
        Operation::Git(git) => git.command_line(),
        Operation::Shell(ShellOperation::Run {
            program, args, dir, ..
        }) => crate::utils::command_line::format(program, args, dir.as_deref()),
        Operation::Edit(EditOperation::WriteVersion {
            original: Some(_), ..
        }) => return,
        Operation::Edit(_) | Operation::SelfUpdate(_) => {
            output::indented(&op.description());
            return;
        }
    };
    if dry {
        output::dry_command(&line);
    } else {
        output::command(&line);
    }
}

fn parallel_header(jobs: usize, total: usize) {
    output::indented(&format!("并发 {jobs} / {total} 个任务"));
}

// 任务内部串行，批次间等待所有已启动进程退出。失败不会启动下一批或依赖阶段。
fn run_parallel(
    tasks: &[Vec<Operation>],
    jobs: usize,
    runner: &GitCommandRunner,
    result: &mut ExecutionResult,
    deadline: Option<Instant>,
) -> bool {
    parallel_header(jobs, tasks.len());
    for (batch, chunk) in tasks.chunks(jobs).enumerate() {
        std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for (offset, task) in chunk.iter().enumerate() {
                let id = Some(output::TaskNumber {
                    index: batch * jobs + offset + 1,
                    total: tasks.len(),
                });
                let sink = output::current_sink();
                workers.push(scope.spawn(move || {
                    output::with_task(id, sink, || {
                        let mut outcome = ExecutionResult::new();
                        for op in task {
                            let timeout =
                                deadline.map(|end| end.saturating_duration_since(Instant::now()));
                            if timeout == Some(Duration::ZERO) {
                                outcome.add_error(OperationError::new("执行超时"));
                                break;
                            }
                            if !run_op_step(op, runner, &mut outcome, false, timeout) {
                                break;
                            }
                        }
                        outcome
                    })
                }));
            }
            for worker in workers {
                match worker.join() {
                    Ok(outcome) => result.merge(outcome),
                    Err(_) => result.add_error(OperationError::new("并发任务异常退出")),
                }
            }
        });
        if !result.is_success() {
            return false;
        }
    }
    true
}

/// 执行一个步骤，返回 false 表示该步骤失败；是否继续由调用方按容错策略决定
fn run_op_step(
    op: &Operation,
    runner: &GitCommandRunner,
    result: &mut ExecutionResult,
    tolerate: bool,
    timeout: Option<Duration>,
) -> bool {
    if let Operation::Git(git_op) = op
        && let Some(reason) = git_op.should_skip()
    {
        output::skip(&reason);
        result.add_executed();
        return true;
    }

    display_operation(op, false);
    match execute_operation(op, runner, timeout) {
        Ok(()) => {
            result.add_executed();
            true
        }
        Err(e) => {
            if tolerate {
                output::warning(&format!("执行失败，已跳过: {}", first_line(&e.to_string())));
                // 容错模式下不计入 executed，也不记 error，后续阶段不受影响；单独累计供汇总展示
                result.add_warning();
                return false;
            }
            let hint = recovery_hint(op, result.executed_count());
            let description = if is_timeout(&e) {
                format!("{} (超时)", op.description())
            } else {
                op.description()
            };
            let error = OperationError::new(description).with_recovery_hint(hint);
            result.add_error(error);
            output::error(&format!("执行失败: {}", e));
            false
        }
    }
}

fn is_timeout(err: &AppError) -> bool {
    matches!(
        err,
        AppError::Git(crate::domain::git::GitError::Timeout { .. })
    )
}

// 错误信息常带多行 git 输出，回显时压缩成第一行非空内容
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(text)
        .to_string()
}

/// 失败后给出人工补救提示；git 操作有专属文案，其余退化为"已完成 N 步"
fn recovery_hint(failed_op: &Operation, executed_count: usize) -> String {
    if let Operation::Git(git_op) = failed_op
        && let Some(text) = git_op.recovery_hint(executed_count)
    {
        return text;
    }
    format!("{} 个操作已完成", executed_count)
}

/// 只打印计划不做任何改动，用于 dry-run；计划为空时提示"无操作"
fn display_plan(plan: &ExecutionPlan, parent: Option<output::TaskNumber>) {
    let has_operations = plan.operation_count() > 0;
    if !has_operations && plan.messages().is_empty() && plan.footer_messages().is_empty() {
        output::skip("无操作");
        return;
    }

    render_messages(plan.messages());

    for (phase, step) in phase_sections(plan) {
        output::phase_header(parent, step, phase.label());
        for step in phase.steps() {
            match step {
                Step::Op(op) => display_operation(op, true),
                Step::Parallel { jobs, tasks } => {
                    parallel_header(*jobs, tasks.len());
                    for (index, task) in tasks.iter().enumerate() {
                        output::with_task(
                            Some(output::TaskNumber {
                                index: index + 1,
                                total: tasks.len(),
                            }),
                            output::current_sink(),
                            || {
                                for op in task {
                                    display_operation(op, true);
                                }
                            },
                        );
                    }
                }
                Step::Msg(msg) => render_message(msg),
            }
        }
    }

    render_messages(plan.footer_messages());
}

pub fn render_messages(messages: &[DisplayMessage]) {
    for msg in messages {
        render_message(msg);
    }
}

pub fn render_message(msg: &DisplayMessage) {
    match msg {
        DisplayMessage::Header { title } => {
            output::task_header(output::TaskNumber::SINGLE, title)
        }
        DisplayMessage::Section { title } => output::section(title),
        DisplayMessage::Item { label, value } => output::item(label, value),
        DisplayMessage::Detail { label, value } => output::detail(label, value),
        DisplayMessage::Diff {
            old_start,
            new_start,
            old_lines,
            new_lines,
            old_count,
            new_count,
        } => {
            output::indented(&format!(
                "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
            ));
            for line in old_lines {
                output::removed_line(line);
            }
            for line in new_lines {
                output::added_line(line);
            }
        }
        DisplayMessage::Success { msg } => output::success(msg),
        DisplayMessage::Warning { msg } => output::warning(msg),
        DisplayMessage::Skip { msg } => output::skip(msg),
        DisplayMessage::Blank => output::blank(),
    }
}

/// 按类型分发到各执行器
fn execute_operation(
    op: &Operation,
    runner: &GitCommandRunner,
    timeout: Option<Duration>,
) -> Result<()> {
    match op {
        Operation::Git(git_op) => git_op.execute(runner, timeout),
        Operation::Shell(shell_op) => execute_shell(shell_op, timeout),
        Operation::Edit(edit_op) => execute_edit(edit_op),
        Operation::SelfUpdate(update_op) => execute_self_update(update_op),
    }
}

// optional 的命令无论退出码如何都不算失败，只降级为告警
fn execute_shell(op: &ShellOperation, timeout: Option<Duration>) -> Result<()> {
    match op {
        ShellOperation::Run {
            program,
            args,
            dir,
            optional,
            ..
        } => {
            use crate::domain::runner::{CommandRunner, ExecutionContext, OutputMode};

            let mut ctx = ExecutionContext::new(program)
                .args(args.iter().cloned())
                .output_mode(OutputMode::Streaming)
                .timeout(timeout);

            if let Some(dir) = dir {
                ctx = ctx.working_dir(dir);
            }

            let runner = CommandRunner;
            let result = match runner.execute(&ctx) {
                Ok(r) => r,
                Err(e) => {
                    if *optional {
                        output::warning(&format!("无法执行 {}: {}", program, e));
                        return Ok(());
                    }
                    return Err(AppError::InvalidInput {
                        reason: format!("无法执行 {}: {}", program, e),
                    });
                }
            };

            if !result.success {
                if *optional {
                    output::warning(&format!(
                        "{} 执行失败 (exit code {})、已跳过继续执行",
                        program, result.exit_code
                    ));
                    return Ok(());
                }
                return Err(AppError::InvalidInput {
                    reason: format!("{} 执行失败 (exit code {})", program, result.exit_code),
                });
            }
        }
    }
    Ok(())
}

fn execute_edit(op: &EditOperation) -> Result<()> {
    match op {
        EditOperation::WriteVersion {
            path,
            original,
            content,
            ..
        } => {
            crate::domain::editor::write_version(path, original.as_deref(), content)?;
        }
        EditOperation::WriteFile { path, content, .. } => {
            crate::domain::editor::write_with_backup(path, content)?;
        }
        EditOperation::CopyDir { source, target, .. } => {
            copy_dir_recursive(std::path::Path::new(source), std::path::Path::new(target))?;
        }
    }
    Ok(())
}

fn copy_dir_recursive(source: &std::path::Path, target: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(target).map_err(|e| {
        AppError::Io(std::io::Error::new(
            e.kind(),
            format!("创建目录 {} 失败: {}", target.display(), e),
        ))
    })?;

    for entry in std::fs::read_dir(source).map_err(AppError::Io)? {
        let entry = entry.map_err(AppError::Io)?;
        let src_path = entry.path();
        let dst_path = target.join(entry.file_name());

        if src_path.is_dir() {
            // 不搬模板仓库自身的 .git：fork 出来的项目应当有自己的历史
            if entry.file_name() == ".git" {
                continue;
            }
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path).map_err(AppError::Io)?;
        }
    }

    Ok(())
}

/// 下载发布资产后原地替换当前可执行文件；中途失败会留下 SelfUpdateError 供上层提示手动安装
fn execute_self_update(op: &SelfUpdateOperation) -> Result<()> {
    match op {
        SelfUpdateOperation::DownloadAndInstall {
            api_url,
            browser_url,
            asset_name,
            ..
        } => {
            output::info(&format!("下载 {}...", asset_name));
            let data = download_asset(api_url, browser_url, asset_name)?;
            output::success("下载完成");

            let current_exe = std::env::current_exe()
                .map_err(|e| SelfUpdateError::CurrentExePath { source: e })?;
            install_binary(&data, asset_name, &current_exe)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::operation::ShellOperation;
    use crate::model::plan::Phase;

    // 依赖系统自带的 echo，测试只关心步骤推进与超时行为，不关心命令输出
    fn echo_plan() -> ExecutionPlan {
        let mut plan = ExecutionPlan::new();
        let mut phase = Phase::new("测试阶段");
        phase.add(ShellOperation::Run {
            program: "echo".to_string(),
            args: vec!["hello".to_string()],
            dir: None,
            description: "echo hello".to_string(),
            optional: false,
        });
        plan.add_phase(phase);
        plan
    }

    #[test]
    fn phase_numbers_ignore_empty_and_message_only_phases() {
        let mut plan = echo_plan();
        plan.add_phase(Phase::new("空阶段"));
        let mut notice = Phase::new("提示");
        notice.add_message(DisplayMessage::Skip {
            msg: "跳过".into()
        });
        plan.add_phase(notice);
        plan.add_phase(echo_plan().phases()[0].clone());
        let numbers: Vec<_> = phase_sections(&plan).map(|(_, n)| n).collect();
        assert_eq!(numbers, [Some(1), None, Some(2)]);
    }

    #[test]
    fn test_run_plan_without_deadline_runs_all_steps() {
        let result = run_plan(&echo_plan()).unwrap();
        assert_eq!(result.executed_count(), 1);
        assert!(result.is_success());
    }

    #[test]
    fn test_deadline_in_future_runs_all_steps() {
        let deadline = Instant::now() + Duration::from_secs(60);
        let result = run_plan_with_deadline(&echo_plan(), Some(deadline), None).unwrap();
        assert_eq!(result.executed_count(), 1);
        assert!(result.is_success());
    }

    #[test]
    fn test_deadline_already_passed_skips_remaining_steps() {
        let deadline = Instant::now() - Duration::from_secs(1);
        let result = run_plan_with_deadline(&echo_plan(), Some(deadline), None).unwrap();
        assert_eq!(result.executed_count(), 0);
        assert!(!result.is_success());
        assert_eq!(result.errors()[0].description(), "同步超时");
    }

    #[test]
    fn test_dry_run_ignores_deadline() {
        let plan = echo_plan().with_dry_run(true);
        let deadline = Instant::now() - Duration::from_secs(1);
        let result = run_plan_with_deadline(&plan, Some(deadline), None).unwrap();
        assert!(result.is_success());
    }
}
