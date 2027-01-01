//! 语义化版本发布：`pma release patch|minor|major`，另外用 `--init` 生成/查看 `.pma.json`。
//! 主线流程是「定位仓库根 -> 由 tag（或文件版本）确定基准版本 -> 算出新版本号 -> 改写各版本文件
//! -> git add/commit -> 打 tag -> 推送到所有 remote」。
//! 改动全部先攒成 ExecutionPlan，所以 `--dry-run` 能预览而不落盘，`--skip-push` 则停在本地。

use crate::commands::Command;
use crate::domain::editor::{
    BumpType, EditorError, EditorRegistry, ReleaseFile, add_lockfile_operations,
    check_release_path, detect_config_files, extract_fallback_version, resolve_config_files,
};
use crate::domain::git::GitOperation;
use crate::domain::git::{
    ReleaseError, ReleaseGitState, collect_context, resolve_git_root, validate_git_state,
};
use crate::domain::project_config;
use crate::domain::runner::pool::resolve_jobs;
use crate::engine::plan;
use crate::error::{AppError, Result};
use crate::model::git::GitContext;
use crate::model::operation::{EditOperation, Operation, ShellOperation};
use crate::model::plan::{DisplayMessage, ExecutionPlan, ExecutionResult, Phase, Step};
use crate::model::project_config::ProjectConfig;
use crate::utils::output;
use std::path::Path;
use std::path::PathBuf;

/// `pma release` 的参数集合
#[derive(Debug, clap::Args)]
#[command(after_help = "发布预览（在 master 分支的仓库根目录执行）
  pma release --init --dry-run               # 查看自动发现的文件清单
  pma release patch --dry-run                # 预览版本、构建号和锁文件操作
  pma re -j 4 --dry-run                     # 查看并行任务和每一步命令
  pma release patch Cargo.toml --dry-run     # 补丁版本，如 1.2.3 -> 1.2.4
  pma release minor package.json --dry-run   # 次版本，如 1.2.3 -> 1.3.0

根项目没有静态版本时，自动查找 Git 仓库中的子项目清单。
自动探测的项目版本不一致时，请用 .pma.json 或文件参数指定发布范围。
自动识别 Cocos2d-x、Android、iOS、macOS、Unity 和 Godot 配置中的固定版本号。
Cocos Creator 首次发布可补齐 package.json 顶层 version，保留 creator.version。
构建号随版本递增，变量和模板由原构建系统处理。")]
pub struct ReleaseArgs {
    #[arg(
        value_enum,
        default_value = "patch",
        help = "递增主版本（major）、次版本（minor）或补丁版本（patch）"
    )]
    pub bump_type: BumpType,
    /// 优先级：命令行 > `.pma.json` 的 files 字段 > 按编辑器候选路径自动探测
    #[arg(help = "待更新的版本文件，省略时先读取 .pma.json 的 files，再尝试自动探测")]
    pub files: Vec<String>,
    /// true 表示留在当前目录；默认会切到 git 根目录再定位版本文件
    #[arg(
        long,
        short = 'n',
        default_value = "false",
        help = "使用当前目录作为项目根目录"
    )]
    pub no_root: bool,
    #[arg(
        long,
        short,
        default_value = "false",
        help = "允许在 master 以外的分支发布"
    )]
    pub force: bool,
    #[arg(long, default_value = "false", help = "仅在本地提交和打标签，跳过推送")]
    pub skip_push: bool,
    #[arg(
        short,
        long,
        default_value_t = 4,
        help = "独立锁文件或远端的并发上限，1 串行，0 按 CPU 线程数选择"
    )]
    pub jobs: usize,
    #[arg(
        long,
        default_value = "false",
        help = "仅预览版本差异、Git 操作或 --init 文件清单"
    )]
    pub dry_run: bool,
    #[arg(long, short = 'm', help = "追加到版本号之后的提交说明")]
    pub message: Option<String>,
    #[arg(long, help = "预发布后缀，如 alpha 对应 v1.0.0-alpha")]
    pub pre_release: Option<String>,
    #[arg(
        long,
        default_value = "false",
        help = "将自动探测的文件列表写入新建的 .pma.json 后退出"
    )]
    pub init: bool,
}

#[derive(Debug)]
pub(crate) struct ReleaseContext {
    work_dir: PathBuf,
    git_ctx: GitContext,
    /// 基准版本、目标版本、提交信息等发布前置计算结果
    state: ReleaseGitState,
    /// 本次发布选中的文件及原文
    config_files: Vec<ReleaseFile>,
    selection: &'static str,
    /// 改文件时需要按路径查编辑器，故把注册表一并带上给 plan 阶段用
    registry: EditorRegistry,
}

impl Command for ReleaseArgs {
    type Context = ReleaseContext;
    type Plan = ExecutionPlan;

    fn collect(&self) -> Result<ReleaseContext> {
        let work_dir = if self.no_root {
            std::env::current_dir()?
        } else {
            resolve_git_root()?
        };

        let cli_files = if self.files.is_empty() {
            project_config::load(&work_dir)?
                .map(|c| c.files)
                .unwrap_or_default()
        } else {
            self.files.clone()
        };

        let git_ctx = collect_context(&work_dir)?;
        let registry = EditorRegistry::default_with_editors();
        let config_files = resolve_config_files(&registry, &work_dir, &cli_files)?;
        let fallback_version = extract_fallback_version(&config_files);
        let selection = if !self.files.is_empty() {
            "命令行"
        } else if !cli_files.is_empty() {
            ".pma.json"
        } else {
            "自动探测"
        };

        let state = validate_git_state(
            &work_dir,
            self.force,
            &self.bump_type,
            &self.pre_release,
            &self.message,
            &git_ctx,
            fallback_version.as_deref(),
        )?;

        Ok(ReleaseContext {
            work_dir,
            git_ctx,
            state,
            config_files,
            selection,
            registry,
        })
    }

    fn plan(&self, ctx: &ReleaseContext) -> Result<ExecutionPlan> {
        let plan = build_execution_plan(self, ctx)?;
        Ok(plan.with_dry_run(self.dry_run))
    }

    fn execute(&self, plan: &ExecutionPlan) -> Result<ExecutionResult> {
        let result = plan::run_plan(plan)?;
        if !result.is_success() {
            return Err(AppError::ReleaseFailed {
                operations: result
                    .errors()
                    .iter()
                    .map(|e| e.description())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        Ok(result)
    }
}

pub fn run(args: ReleaseArgs) -> Result<()> {
    // --init 只负责生成配置，短路返回，不进入 release 的 collect/plan/execute
    if args.init {
        return init_project_config(&args);
    }
    Command::run(&args)
}

fn init_project_config(args: &ReleaseArgs) -> Result<()> {
    let work_dir = if args.no_root {
        std::env::current_dir()?
    } else {
        resolve_git_root()?
    };

    let target = project_config::config_path(&work_dir);
    // 已存在时不覆盖：里面可能是用户手工挑选/调整过的 files 列表
    if target.exists() && !args.dry_run {
        return Err(AppError::AlreadyExists {
            resource: "项目配置".into(),
            name: target.display().to_string(),
        });
    }

    let registry = EditorRegistry::default_with_editors();
    let detected = detect_config_files(&registry, &work_dir)?;
    let content = ProjectConfig::render(&detected);
    if args.dry_run {
        output::message(&content);
        return Ok(());
    }
    output::message("- 创建项目发布配置");
    output::begin_process();
    crate::utils::report::plan(1, false);
    let write = crate::domain::editor::write_version(&target.to_string_lossy(), None, &content);
    let label = "写入 .pma.json".to_string();
    let outcome = match &write {
        Ok(_) => crate::model::plan::Outcome::Done(label.clone()),
        Err(e) => crate::model::plan::Outcome::Failed {
            command: label.clone(),
            reason: e.to_string(),
            hint: None,
        },
    };
    crate::utils::report::phase(label, vec![outcome]);
    write?;

    output::item("已创建", &target.display().to_string());
    if detected.is_empty() {
        output::warning("未自动探测到任何版本文件，请手动编辑 files 字段");
    } else {
        for f in &detected {
            output::item("文件", f);
        }
    }
    Ok(())
}

fn build_execution_plan(args: &ReleaseArgs, ctx: &ReleaseContext) -> Result<ExecutionPlan> {
    let mut plan = ExecutionPlan::new();
    let state = &ctx.state;
    let name = ctx
        .work_dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    plan.add_message(DisplayMessage::Header {
        title: format!("发布 {name}  {} -> {}", state.current_tag, state.new_tag),
    });
    plan.add_message(DisplayMessage::Item {
        label: "分支".into(),
        value: state.current_branch.clone(),
    });
    plan.add_message(DisplayMessage::Item {
        label: "文件来源".into(),
        value: ctx.selection.into(),
    });
    if state.used_fallback {
        plan.add_message(DisplayMessage::Detail {
            label: "版本基准".into(),
            value: "项目文件 (无 Git 标签)".into(),
        });
    }

    let (edit, mut paths) = build_edit_phase(ctx)?;
    plan.add_phase(edit);
    let locks = lock_phase(&mut paths, &ctx.work_dir, args.jobs);
    if !locks.is_empty() {
        plan.add_phase(locks);
    }

    // 先完成所有校验，再把绝对路径转换成相对于工作目录的 Git 参数。
    let mut selected: std::collections::HashSet<_> = ctx
        .config_files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    for path in &paths {
        if selected.insert(path.as_str()) {
            check_release_path(&ctx.work_dir, Path::new(path))?;
        }
    }
    if ctx.git_ctx.has_uncommitted_changes {
        crate::domain::git::release::check_pending_changes(
            &ctx.work_dir,
            &selected.into_iter().collect::<Vec<_>>(),
        )?;
    }
    let mut local = Phase::new(if paths.is_empty() {
        "创建标签"
    } else {
        "提交与标签"
    });
    for path in &paths {
        let relative =
            Path::new(path)
                .strip_prefix(&ctx.work_dir)
                .map_err(|_| AppError::InvalidInput {
                    reason: format!("文件不在项目目录内 {path}"),
                })?;
        local.add(GitOperation::Add {
            path: relative.to_string_lossy().replace('\\', "/"),
            working_dir: ctx.work_dir.clone(),
        });
    }
    if !paths.is_empty() {
        local.add(GitOperation::Commit {
            message: state.commit_message.clone(),
            working_dir: ctx.work_dir.clone(),
        });
    }
    local.add(GitOperation::CreateTag {
        tag: state.new_tag.clone(),
        working_dir: ctx.work_dir.clone(),
    });
    plan.add_phase(local);

    let remotes = if args.skip_push {
        vec![]
    } else {
        ctx.git_ctx.remote_names()
    };
    let count = remotes.len();
    if count > 0 {
        let mut push = Phase::new("推送远端");
        // 每个远端是一条顺序执行的任务链，标签失败时该远端不再推送分支。
        let tasks = remotes
            .into_iter()
            .map(|remote| {
                vec![
                    GitOperation::PushTag {
                        remote: remote.to_owned(),
                        tag: state.new_tag.clone(),
                        working_dir: ctx.work_dir.clone(),
                    }
                    .into(),
                    GitOperation::PushBranch {
                        remote: remote.to_owned(),
                        branch: state.current_branch.clone(),
                        working_dir: ctx.work_dir.clone(),
                    }
                    .into(),
                ]
            })
            .collect();
        push.add_parallel(resolve_jobs(args.jobs, count), tasks);
        plan.add_phase(push);
    }
    if !args.dry_run {
        plan.add_footer_message(DisplayMessage::Blank);
        plan.add_footer_message(DisplayMessage::Success {
            msg: if count == 0 {
                format!("本地发布 {} / 未推送", state.new_tag)
            } else {
                format!("已发布 {} / {count} 个远端", state.new_tag)
            },
        });
    }
    Ok(plan)
}

// 从包管理器计划中分离串行暂存操作。相同或嵌套的工作目录可能共用依赖，保守串行。
fn lock_phase(paths: &mut Vec<String>, root: &Path, jobs: usize) -> Phase {
    let mut pending = Phase::new("锁文件");
    add_lockfile_operations(
        &mut pending,
        root,
        &paths.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut locks = Phase::new("更新锁文件");
    let mut tasks = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut overlap = false;
    for step in pending.into_steps() {
        match step {
            Step::Msg(message) => locks.add_message(message),
            Step::Op(Operation::Git(GitOperation::Add { path, .. })) => paths.push(path),
            Step::Op(Operation::Shell(shell)) => {
                let ShellOperation::Run { dir, .. } = &shell;
                let dir = dir.as_deref().unwrap_or(root);
                overlap |= dirs
                    .iter()
                    .any(|other| dir.starts_with(other) || other.starts_with(dir));
                dirs.push(dir.to_path_buf());
                tasks.push(vec![Operation::Shell(shell)]);
            }
            _ => unreachable!("锁文件计划仅包含包管理器、暂存与提示"),
        }
    }
    let limit = if overlap {
        1
    } else {
        resolve_jobs(jobs, tasks.len())
    };
    locks.add_parallel(limit, tasks);
    locks
}

fn build_edit_phase(ctx: &ReleaseContext) -> Result<(Phase, Vec<String>)> {
    let mut changed_files = Vec::new();
    let mut edit_phase = Phase::new("更新版本");
    let state = &ctx.state;
    let registry = &ctx.registry;
    if ctx.config_files.is_empty() {
        // 首次发布的兜底文件也走执行计划，避免预览或分支校验失败时留下文件。
        let path = ctx
            .work_dir
            .join("version.txt")
            .to_string_lossy()
            .replace('\\', "/");
        edit_phase.add(EditOperation::WriteVersion {
            original: None,
            description: "创建 version.txt".into(),
            path: path.clone(),
            content: format!("{}\n", state.new_tag.trim_start_matches('v')),
        });
        changed_files.push(path);
    }

    for file in &ctx.config_files {
        let file_path = &file.path;
        let editor = registry
            .detect_editor(Path::new(file_path))
            .ok_or_else(|| ReleaseError::UnknownFileType {
                path: file_path.clone(),
            })?;

        let original = &file.content;
        let edited = editor
            .edit(original, state.new_tag.trim_start_matches('v'))
            .map_err(|source| EditorError::ConfigFile {
                path: file_path.clone(),
                source: Box::new(source),
            })?;
        let relative = Path::new(file_path)
            .strip_prefix(&ctx.work_dir)
            .unwrap_or(Path::new(file_path));
        edit_phase.add_message(DisplayMessage::Detail {
            label: relative.display().to_string(),
            value: format!(
                "{} / {}",
                file.kind,
                file.version.as_deref().unwrap_or("首次补齐")
            ),
        });
        let baseline = state.current_tag.trim_start_matches('v');
        if let Some(version) = &file.version
            && version != baseline
        {
            edit_phase.add_message(DisplayMessage::Warning {
                msg: format!(
                    "{} 的版本 {version} 与发布基准 {baseline} 不一致",
                    relative.display()
                ),
            });
        }

        // 版本号已经是目标值时没有可写的内容，跳过本文件（也就不产生 Op，见 has_changes）
        if original == &edited {
            continue;
        }

        let diffs = compute_line_diff(original, &edited);
        edit_phase.add(EditOperation::WriteVersion {
            original: Some(original.clone()),
            path: file_path.clone(),
            content: edited,
            description: format!("edit {}", file_path),
        });

        for diff in diffs {
            edit_phase.add_message(diff);
        }
        changed_files.push(file_path.clone());
    }

    Ok((edit_phase, changed_files))
}

// 版本替换不改变行数，按连续的改动行分段，预览中保留真实行号。
fn compute_line_diff(original: &str, edited: &str) -> Vec<DisplayMessage> {
    let old: Vec<_> = original.lines().collect();
    let new: Vec<_> = edited.lines().collect();
    let hunk = |start: usize, before: &[&str], after: &[&str]| DisplayMessage::Diff {
        old_start: start + usize::from(!before.is_empty()),
        new_start: start + usize::from(!after.is_empty()),
        old_lines: before.iter().map(|s| s.to_string()).collect(),
        new_lines: after.iter().map(|s| s.to_string()).collect(),
        old_count: before.len(),
        new_count: after.len(),
    };
    if old.len() != new.len() {
        // 首次新增版本字段时只展示插入部分，后续行不参与差异。
        let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let before = &old[prefix..];
        let after = &new[prefix..];
        let suffix = before
            .iter()
            .rev()
            .zip(after.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        return vec![hunk(
            prefix,
            &before[..before.len() - suffix],
            &after[..after.len() - suffix],
        )];
    }
    let mut diffs = Vec::new();
    let mut line = 0;
    while line < old.len() {
        if old[line] == new[line] {
            line += 1;
            continue;
        }
        let start = line;
        while line < old.len() && old[line] != new[line] {
            line += 1;
        }
        diffs.push(hunk(start, &old[start..line], &new[start..line]));
    }
    diffs
}
