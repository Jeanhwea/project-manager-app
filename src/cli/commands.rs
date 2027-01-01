//! pma 的顶层命令行定义：一个 `Cli` 根命令加若干子命令（`Commands`）。
//! 内置手册可直接输出，仓库操作由 `crate::commands` 下的对应模块处理。

use clap::Parser;

use crate::commands::{
    branch::{BranchArgs, BranchCleanArgs},
    config::ConfigArgs,
    doctor::DoctorArgs,
    fork::ForkArgs,
    gitlab::GitlabArgs,
    release::ReleaseArgs,
    self_update::SelfManageArgs,
    snap::SnapArgs,
    status::StatusArgs,
    sync::SyncArgs,
};
use crate::error::Result;

// 将同一份手册编入二进制，安装后无需访问源码目录或网络。
const GUIDE: &str = include_str!("../../docs/agent-guide.md");

/// 根命令与全局输出选项
#[derive(Parser)]
#[command(name = "pma")]
#[command(about = "管理一个或多个 Git 仓库，支持同步代码、清理分支和发布版本")]
#[command(after_help = "快速上手
  pma status .            # 查看当前仓库或目录下的仓库
  pma sync --dry-run .    # 预览拉取和推送，会查询远端
  pma help branch clean   # 查看分支清理的参数和示例
  pma guide               # 阅读 Agent 操作手册")]
#[command(version)]
#[command(styles = crate::cli::styles())]
pub struct Cli {
    #[arg(
        short = 'v',
        long,
        global = true,
        help = "在 stderr 显示本地和远端 Git 查询命令"
    )]
    pub verbose: bool,
    #[command(subcommand)]
    pub command: Commands,
}

/// 所有可用子命令，变体上的文档注释即 clap 的 help 文案
#[derive(clap::Subcommand)]
pub enum Commands {
    /// 输出 Agent 快速上手手册（Markdown）
    #[command(after_long_help = GUIDE)]
    Guide,

    /// 查看当前分支、工作区状态、远端和最新标签
    #[command(visible_alias = "st")]
    Status(StatusArgs),

    /// 拉取代码和标签，按配置推送所有本地分支和标签
    #[command(visible_alias = "s")]
    Sync(SyncArgs),

    /// 检查仓库健康状况，添加 --fix 执行修复
    Doctor(DoctorArgs),

    /// 列出、切换、重命名、拉取或清理分支
    #[command(visible_alias = "br")]
    Branch {
        #[command(subcommand)]
        command: BranchArgs,
    },

    /// 清理本地及远端分支和跟踪引用，等同于 branch clean
    #[command(visible_alias = "c")]
    Clean(BranchCleanArgs),

    /// 更新版本文件、提交并打标签，默认推送到所有远端
    #[command(visible_alias = "re")]
    Release(ReleaseArgs),

    /// 用 Git 提交创建、查看或恢复项目快照
    Snap {
        #[command(subcommand)]
        command: SnapArgs,
    },

    /// 复制本地模板，初始化新仓库并创建首次提交
    Fork(ForkArgs),

    /// 配置 GitLab 登录信息或批量克隆群组项目
    #[command(visible_alias = "gl")]
    Gitlab {
        #[command(subcommand)]
        command: GitlabArgs,
    },

    /// 查看或初始化用户配置
    Config {
        #[command(subcommand)]
        command: ConfigArgs,
    },

    /// 查看版本或更新 pma
    #[command(name = "self")]
    SelfManage {
        #[command(subcommand)]
        command: SelfManageArgs,
    },
}

impl Cli {
    /// 纯文档、版本和供脚本读取的输出不附加执行报告。
    pub fn show_report(&self) -> bool {
        match &self.command {
            Commands::Guide
            | Commands::SelfManage {
                command: SelfManageArgs::Version,
            }
            | Commands::Config {
                command: ConfigArgs::Path,
            } => false,
            Commands::Release(args) => !(args.init && args.dry_run),
            _ => true,
        }
    }
}

/// 把解析后的子命令路由到对应实现，命令内部的失败统一以 `AppError` 上抛
pub fn dispatch(cli: Cli) -> Result<()> {
    crate::utils::command_line::set_verbose(cli.verbose);
    match cli.command {
        Commands::Guide => {
            crate::utils::output::message(GUIDE.trim_end());
            Ok(())
        }
        Commands::Status(args) => crate::commands::status::run(args),
        Commands::Sync(args) => crate::commands::sync::run(args),
        Commands::Doctor(args) => crate::commands::doctor::run(args),
        Commands::Branch { command } => crate::commands::branch::run(command),
        // Clean 只是 branch clean 的顶层别名，走通用多仓库路径而非 branch::run
        Commands::Clean(args) => crate::commands::run_multi_repo_cmd(&args, &args.repo_path),
        Commands::Release(args) => crate::commands::release::run(args),
        Commands::Snap { command } => crate::commands::snap::run(command),
        Commands::Fork(args) => crate::commands::fork::run(args),
        Commands::Gitlab { command } => crate::commands::gitlab::run(command),
        Commands::Config { command } => crate::commands::config::run(command),
        Commands::SelfManage { command } => crate::commands::self_update::run(command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::output;
    use clap::{CommandFactory, error::ErrorKind};

    #[test]
    fn guide_prints_the_bundled_markdown() {
        let cli = Cli::try_parse_from(["pma", "guide"]).unwrap();
        output::capture_start();
        let result = dispatch(cli);
        let lines = output::capture_finish();
        result.unwrap();
        assert_eq!(lines.join("\n"), GUIDE.trim_end());
    }

    #[test]
    fn help_and_documentation_examples_parse() {
        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("pma guide"));
        for source in [help.as_str(), GUIDE, include_str!("../../readme.org")] {
            let examples = source
                .lines()
                .map(str::trim)
                .filter(|s| s.starts_with("pma "));
            assert!(examples.clone().next().is_some());
            for line in examples {
                // 示例使用简单参数和行尾注释。只校验语法，不执行 Git 操作。
                let args = line
                    .split_whitespace()
                    .take_while(|word| *word != "#")
                    .map(|word| word.trim_matches('"'));
                if let Err(err) = Cli::try_parse_from(args) {
                    assert_eq!(err.kind(), ErrorKind::DisplayHelp, "{line}\n{err}");
                }
            }
        }
    }
}
