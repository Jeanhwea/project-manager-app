//! pma 可执行文件入口：注册各层模块，解析命令行，并在出错时打印完整错误链。
//!
//! 业务分层：`cli` 负责解析、`commands` 负责流程编排、`domain` 负责领域能力、
//! `model` 放纯数据结构、`engine` 负责把执行计划落地、`utils` 提供通用工具。

mod cli;
mod commands;
mod domain;
mod engine;
mod error;
mod model;
mod utils;

use crate::error::AppError;
use crate::utils::{output, report};
use clap::{CommandFactory, FromArgMatches};
use std::error::Error;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut command = cli::Cli::command();
    if utils::output::plain_terminal() {
        colored::control::set_override(false);
        command = command.color(clap::ColorChoice::Never);
    }
    let matches = command.get_matches();
    let cli = cli::Cli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
    let start = cli.show_report().then(std::time::Instant::now);
    if start.is_some() {
        // 只显示 clap 解析后的命令名，避免将私密参数写进报告。
        let mut name = String::from("pma");
        let mut args = &matches;
        while let Some((sub, nested)) = args.subcommand() {
            name.push(' ');
            name.push_str(sub);
            args = nested;
        }
        let preview = args
            .try_get_one::<bool>("dry_run")
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false);
        output::start_document(&name, preview);
        report::plan(0, preview);
    }
    let result = cli::dispatch(cli);
    if let Some(start) = start {
        output::finish_process();
        report::finish(start.elapsed(), result.as_ref().err());
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            // 同一交互终端已显示失败详情，重定向时仍提供独立 stderr 诊断。
            if start.is_none()
                || !std::io::stdout().is_terminal()
                || !std::io::stderr().is_terminal()
            {
                render_error_chain(&err, &mut std::io::stderr());
            }
            ExitCode::FAILURE
        }
    }
}

// 逐层展开 source()，让用户看到一条错误链而不是只剩最外层那句话
fn render_error_chain<W: Write>(err: &AppError, w: &mut W) {
    let _ = writeln!(
        w,
        "{}  {}",
        utils::output::Status::Error.stderr_label(),
        utils::command_line::redact(&err.to_string())
    );
    let mut current: Option<&dyn Error> = err.source();
    while let Some(cause) = current {
        let _ = writeln!(
            w,
            "{}caused by: {}",
            utils::output::INDENT,
            utils::command_line::redact(&cause.to_string())
        );
        current = cause.source();
    }
}
