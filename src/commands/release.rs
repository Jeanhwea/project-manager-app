//! 语义化版本发布：`pma release patch|minor|major`，另外用 `--init` 生成/查看 `.pma.json`。
//! 主线流程是「定位仓库根 → 由 tag（或文件版本）确定基准版本 → 算出新版本号 → 改写各版本文件
//! → git add/commit → 打 tag → 推送到所有 remote」。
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
use crate::engine::plan;
use crate::error::{AppError, Result};
use crate::model::git::GitContext;
use crate::model::operation::{EditOperation, Operation};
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
  pma release patch Cargo.toml --dry-run     # 补丁版本，如 1.2.3 → 1.2.4
  pma release minor package.json --dry-run   # 次版本，如 1.2.3 → 1.3.0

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
        plan::run_plan(plan)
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
    crate::domain::editor::write_version(&target.to_string_lossy(), None, &content)?;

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
    add_release_metadata(&mut plan, args, &ctx.state);

    plan.add_message(DisplayMessage::Item {
        label: "文件来源".into(),
        value: ctx.selection.into(),
    });
    let edit_phase = build_edit_phase(ctx)?;
    let has_changes = edit_phase.operation_count() != 0;
    let mut paths: std::collections::HashSet<_> = ctx.config_files.iter()
        .map(|file| file.path.as_str()).collect();
    for step in edit_phase.steps() {
        // 锁文件和新建的 version.txt 没有经过清单探测，必须单独校验。
        if let Step::Op(Operation::Git(GitOperation::Add { path, .. })) = step
            && paths.insert(path.as_str()) {
            check_release_path(&ctx.work_dir, Path::new(path))?;
        }
    }
    if ctx.git_ctx.has_uncommitted_changes {
        let paths: Vec<_> = paths.into_iter().collect();
        crate::domain::git::release::check_pending_changes(&ctx.work_dir, &paths)?;
    }
    if !edit_phase.is_empty() {
        plan.add_phase(edit_phase);
    }

    let git_phase = build_git_phase(args, &ctx.state, &ctx.git_ctx, has_changes);
    if !git_phase.is_empty() {
        plan.add_phase(git_phase);
    }

    Ok(plan)
}

fn add_release_metadata(plan: &mut ExecutionPlan, args: &ReleaseArgs, state: &ReleaseGitState) {
    plan.add_message(DisplayMessage::Item {
        label: "当前版本".to_string(),
        value: state.current_tag.clone(),
    });
    plan.add_message(DisplayMessage::Item {
        label: "目标版本".to_string(),
        value: state.new_tag.clone(),
    });
    if state.used_fallback {
        // 首次发布或 tag 被删净时的常见情形，提醒用户基准值是猜出来的
        plan.add_message(DisplayMessage::Warning {
            msg: format!("无 git tag，使用文件版本 {} 作为基准", state.current_tag),
        });
    }
    if args.message.is_some() {
        plan.add_message(DisplayMessage::Detail {
            label: "提交消息".to_string(),
            value: state.commit_message.clone(),
        });
    }
}

fn build_edit_phase(ctx: &ReleaseContext) -> Result<Phase> {
    let mut edit_phase = Phase::new("版本修改");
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
            description: format!("create {path}"),
            path: path.clone(),
            content: format!("{}\n", state.new_tag.trim_start_matches('v')),
        });
        edit_phase.add(GitOperation::Add {
            path,
            working_dir: ctx.work_dir.clone(),
        });
    }

    let mut changed_files = Vec::new();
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
                "{} · {}",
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

        edit_phase.add(EditOperation::WriteVersion {
            original: Some(original.clone()),
            path: file_path.clone(),
            content: edited.clone(),
            description: format!("edit {}", file_path),
        });

        if let Some(diff) = compute_line_diff(file_path, original, &edited) {
            edit_phase.add_message(diff);
        }
        changed_files.push(file_path.as_str());
    }

    // 先写完所有清单，再让包管理器读取本地路径依赖，避免锁文件受清单顺序影响。
    add_lockfile_operations(&mut edit_phase, &ctx.work_dir, &changed_files);
    for file_path in changed_files {
        edit_phase.add(GitOperation::Add {
            path: file_path.to_owned(),
            working_dir: PathBuf::from("."),
        });
    }

    Ok(edit_phase)
}

fn compute_line_diff(file_path: &str, original: &str, edited: &str) -> Option<DisplayMessage> {
    let old_lines: Vec<&str> = original.lines().collect();
    let new_lines: Vec<&str> = edited.lines().collect();

    // 首次补齐版本字段可能新增一行，去掉相同的首尾，避免后续行全部错位。
    if old_lines.len() != new_lines.len() {
        let prefix = old_lines
            .iter()
            .zip(&new_lines)
            .take_while(|(a, b)| a == b)
            .count();
        let old = &old_lines[prefix..];
        let new = &new_lines[prefix..];
        let suffix = old
            .iter()
            .rev()
            .zip(new.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let old_count = old.len() - suffix;
        let new_count = new.len() - suffix;
        return Some(DisplayMessage::Diff {
            file: file_path.to_string(),
            old_start: prefix + usize::from(old_count != 0),
            new_start: prefix + usize::from(new_count != 0),
            old_lines: old[..old_count].iter().map(|s| s.to_string()).collect(),
            new_lines: new[..new_count].iter().map(|s| s.to_string()).collect(),
            old_count,
            new_count,
        });
    }

    let changed_lines: Vec<(String, String)> = old_lines
        .iter()
        .zip(new_lines.iter())
        .filter(|(old, new)| old != new)
        .map(|(old, new)| (old.to_string(), new.to_string()))
        .collect();

    if changed_lines.is_empty() {
        return None;
    }

    let count = changed_lines.len();
    Some(DisplayMessage::Diff {
        file: file_path.to_string(),
        old_start: 1,
        new_start: 1,
        old_lines: changed_lines.iter().map(|(old, _)| old.clone()).collect(),
        new_lines: changed_lines.iter().map(|(_, new)| new.clone()).collect(),
        old_count: count,
        new_count: count,
    })
}

fn build_git_phase(
    args: &ReleaseArgs,
    state: &ReleaseGitState,
    ctx: &GitContext,
    has_changes: bool,
) -> Phase {
    let mut git_phase = Phase::new("Git 提交推送");

    // 这里的操作都以当前进程 cwd（"."）执行：文件参数是绝对路径，commit/tag 本来就作用于整个仓库，
    // 因此 --no-root 时在子目录里执行也不会漏掉仓库根的改动
    if has_changes {
        git_phase.add(GitOperation::Commit {
            message: state.commit_message.clone(),
            working_dir: PathBuf::from("."),
        });
    }

    // 没有文件改动就只补 tag（例如版本号已是目标值、或只想给当前 HEAD 打标）
    git_phase.add(GitOperation::CreateTag {
        tag: state.new_tag.clone(),
        working_dir: PathBuf::from("."),
    });

    // 推送不分主次：每个 remote 都要拿到同一个 tag 与分支
    if !args.skip_push {
        for remote in ctx.remote_names() {
            git_phase.add(GitOperation::PushTag {
                remote: remote.to_string(),
                tag: state.new_tag.clone(),
                working_dir: PathBuf::from("."),
            });
            git_phase.add(GitOperation::PushBranch {
                remote: remote.to_string(),
                branch: state.current_branch.clone(),
                working_dir: PathBuf::from("."),
            });
        }
    }

    git_phase
}
