//! 外部命令调用的入参与出参描述：builder 风格组装上下文，避免到处散传参数。

use std::path::PathBuf;
use std::time::Duration;

/// 子进程输出的处理方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputMode {
    /// 收集到内存里由调用方解析
    #[default]
    Capture,
    /// 并行读取两路输出，成功时回显，失败时留给报告
    Streaming,
}

/// 一次外部命令调用的完整描述
#[derive(Debug, Clone)]
pub struct ExecutionContext {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<PathBuf>,
    pub output_mode: OutputMode,
    /// 超时上限，None 表示不限时；只对 Streaming 模式生效
    pub timeout: Option<Duration>,
}

impl ExecutionContext {
    /// 以程序名为起点，其余参数通过 builder 逐个追加
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            working_dir: None,
            output_mode: OutputMode::default(),
            timeout: None,
        }
    }

    /// 追加命令行参数，可重复调用
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// 指定子进程工作目录；不设置则继承当前进程的工作目录
    pub fn working_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.working_dir = Some(dir.into());
        self
    }

    /// 切换输出处理方式
    pub fn output_mode(mut self, mode: OutputMode) -> Self {
        self.output_mode = mode;
        self
    }

    /// 设置超时上限，None 表示不限时
    pub fn timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }
}

/// 命令执行结果
#[derive(Debug)]
pub struct CommandResult {
    pub exit_code: i32,
    pub success: bool,
    /// 捕获模式或命令失败时保存，长任务仅保留日志末尾
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

impl CommandResult {
    /// 保留退出状态和两路输出，限制最终报告中的日志体积。
    pub fn failure_details(&self) -> String {
        let mut text = format!("退出码 {}", self.exit_code);
        for (source, stream) in [("stderr", &self.stderr), ("stdout", &self.stdout)] {
            let Some(log) = stream.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let lines: Vec<_> = log.lines().rev().take(21).collect();
            text.push_str(&format!("\n{source}\n"));
            if lines.len() > 20 {
                text.push_str("[前文已截断]\n");
            }
            for line in lines.into_iter().take(20).rev() {
                let clean = crate::utils::output::clean_line(line);
                if let Some((pos, _)) = clean.char_indices().nth(1024) {
                    text.push_str(&clean[..pos]);
                    text.push_str("[行已截断]");
                } else {
                    text.push_str(&clean);
                }
                text.push('\n');
            }
        }
        text.trim_end().to_owned()
    }

    /// 按捕获到的输出构造结果；退出码为 0 视为成功
    pub fn with_output(exit_code: i32, stdout: String, stderr: String) -> Self {
        Self {
            exit_code,
            success: exit_code == 0,
            stdout: Some(stdout),
            stderr: Some(stderr),
        }
    }
}
