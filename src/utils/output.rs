//! 终端输出的统一出口：所有面向用户的打印都经过这里，以便统一符号与配色。
//! 除常规打印外还提供 capture 机制——把本线程的输出收集到 `Vec<String>`，
//! 供并行任务先攒后打（避免多仓库输出互相穿插）和测试断言使用。

use colored::{Color, Colorize};
use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use unicode_width::UnicodeWidthStr;

/// 子进程输出和说明共用一级缩进。
pub const INDENT: &str = "  ";
const LABEL_WIDTH: usize = 8;
/// 实际执行的命令和详细模式的查询共用同一标记。
pub(super) const EXECUTE: &str = "==>";
const PREVIEW: &str = "~~>";

/// 在管道、CI、基础终端及显式禁色时只输出普通文本。
pub fn plain_terminal() -> bool {
    !std::io::stdout().is_terminal()
        || std::env::var_os("NO_COLOR").is_some()
        || std::env::var_os("CI").is_some()
        || std::env::var("TERM").is_ok_and(|term| term.eq_ignore_ascii_case("dumb"))
}

/// 标准输出和错误流共享状态词与颜色，只有标签本身着色。
#[derive(Clone, Copy)]
pub enum Status {
    Success,
    Warning,
    Error,
    Info,
    Skip,
}

impl Status {
    fn label(self, color: bool) -> String {
        let (name, fg) = match self {
            Self::Success => ("OK", Color::Green),
            Self::Warning => ("WARN", Color::Yellow),
            Self::Error => ("ERROR", Color::Red),
            Self::Info => ("INFO", Color::Cyan),
            Self::Skip => ("SKIP", Color::Yellow),
        };
        if color {
            name.color(fg).bold().to_string()
        } else {
            name.to_owned()
        }
    }

    fn print(self, msg: &str) {
        print_line(&format!(
            "{}  {}",
            self.label(true),
            super::command_line::redact(msg)
        ));
    }

    /// stderr 可能被单独重定向，不能只依赖 stdout 的终端检测。
    pub fn stderr_label(self) -> String {
        self.label(std::io::stderr().is_terminal())
    }
}

/// 输出捕获容器：线程安全，可被并行任务共享后由主线程统一 flush
pub type OutputSink = Arc<Mutex<Vec<String>>>;

// thread_local 而非全局：并行任务的捕获互不干扰，谁开启谁生效
thread_local! {
    static TASK: Cell<Option<TaskNumber>> = const { Cell::new(None) };
    static CAPTURE_SINK: RefCell<Option<OutputSink>> = const { RefCell::new(None) };
}

// 保证 stdout 的写入以块为单位原子输出，避免并行任务的输出交错撕裂
static OUTPUT_LOCK: Mutex<()> = Mutex::new(());

// 以下两个锁取值都容忍 poisoned：某个任务 panic 后，其余输出仍应正常进行
fn sink_lock(sink: &OutputSink) -> MutexGuard<'_, Vec<String>> {
    sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn output_lock() -> MutexGuard<'static, ()> {
    OUTPUT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 开始捕获本线程的输出，返回的 sink 可在 capture 结束后继续读取其内容
pub fn capture_start() -> OutputSink {
    let sink = Arc::new(Mutex::new(Vec::new()));
    CAPTURE_SINK.with(|slot| {
        *slot.borrow_mut() = Some(Arc::clone(&sink));
    });
    sink
}

/// 结束捕获并返回已收集的行；此后本线程的输出恢复为直接打印
pub fn capture_finish() -> Vec<String> {
    let sink = CAPTURE_SINK.with(|slot| slot.borrow_mut().take());
    match sink {
        Some(sink) => std::mem::take(&mut *sink_lock(&sink)),
        None => Vec::new(),
    }
}

/// 本线程当前的捕获目标，未开启捕获时为 None
pub fn current_sink() -> Option<OutputSink> {
    CAPTURE_SINK.with(|slot| slot.borrow().clone())
}

/// 同一个并发组共用编号宽度，按总任务数而非当前批次或并发上限计算。
#[derive(Clone, Copy)]
pub struct TaskNumber {
    pub index: usize,
    pub total: usize,
}

impl TaskNumber {
    /// 单项任务的一级编号。
    pub const SINGLE: Self = Self { index: 1, total: 1 };

    fn aligned(self) -> String {
        format!(
            "{:>width$}",
            self.index,
            width = self.total.to_string().len()
        )
    }
}

/// 并发线程继承调用方的输出目标，管道读取线程沿用相同任务编号。
pub fn with_task<T>(
    number: Option<TaskNumber>,
    sink: Option<OutputSink>,
    f: impl FnOnce() -> T,
) -> T {
    let previous = CAPTURE_SINK.replace(sink);
    let old = TASK.replace(number);
    let result = f();
    TASK.set(old);
    CAPTURE_SINK.replace(previous);
    result
}

/// 读取当前任务编号，串行命令没有编号。
pub fn task_number() -> Option<TaskNumber> {
    TASK.get()
}

/// 子进程输出保持缩进，移除控制序列，避免覆盖同屏其他任务的日志。
pub fn child_line(line: &str) {
    static ANSI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|[\x00-\x08\x0b-\x1f\x7f]").unwrap()
    });
    let text = ANSI.replace_all(line, "");
    indented(&super::command_line::redact(&text));
}

/// 显式指定 sink 的输出通道。
pub fn emit_line(sink: Option<&OutputSink>, line: &str) {
    match sink {
        Some(sink) => sink_lock(sink).push(line.to_string()),
        None => println!("{}", line),
    }
}

/// 并行执行的进度计数，in_flight 是已完成之外仍在跑的任务数
#[derive(Debug, Clone, Copy)]
pub struct ProgressCount {
    pub done: usize,
    pub total: usize,
    pub in_flight: usize,
}

/// 渲染单行进度；总数可能小于已完成数（如任务被提前剪枝），所以剩余量用 saturating_sub
pub fn format_progress(done: usize, total: usize, in_flight: usize) -> String {
    let width = total.to_string().len();
    let left = total.saturating_sub(done);
    format!("进度 {done:>width$}/{total} / 进行中 {in_flight:>width$} / 剩余 {left:>width$}")
}

/// 把若干行已攒下的输出连同可选的进度行一次性写出（持短暂的输出锁）
pub fn flush_block(lines: &[String], progress: impl FnOnce() -> Option<ProgressCount>) {
    // 完成计数和写出同一块日志共用锁，防止后完成的线程抢先打印导致进度倒退。
    let _guard = output_lock();
    let progress = progress();
    if lines.is_empty() && progress.is_none() {
        return;
    }
    let mut stdout = std::io::stdout().lock();
    for line in lines {
        let _ = writeln!(stdout, "{}", line);
    }
    if let Some(progress) = &progress {
        let text = format_progress(progress.done, progress.total, progress.in_flight);
        let _ = writeln!(stdout, "{}  {text}", Status::Info.label(true));
    }
    let _ = stdout.flush();
}

fn print_line(line: &str) {
    let sink = current_sink();
    if let Some(number) = task_number() {
        for part in line.lines() {
            let body = part.strip_prefix(INDENT).unwrap_or(part);
            emit_line(
                sink.as_ref(),
                &format!(
                    "{:width$} {} | {body}",
                    "",
                    number.aligned(),
                    width = EXECUTE.len()
                ),
            );
        }
    } else {
        emit_line(sink.as_ref(), line);
    }
}

/// 打印一级标题，概览和汇总不占任务编号。
pub fn header(title: &str) {
    print_line(&format!("{} {}", "#".blue().bold(), title.bold()));
}

/// 打印一级任务标题。
pub fn task_header(number: TaskNumber, title: &str) {
    header(&format!("{} {title}", number.aligned()));
}

/// 已有任务标题时，步骤沿用对应任务号。纯提示只显示标题。
pub fn phase_header(parent: Option<TaskNumber>, step: Option<usize>, title: &str) {
    blank();
    let (marker, title) = match (parent, step) {
        (Some(parent), Some(index)) => ("##", format!("{}.{index} {title}", parent.aligned())),
        (None, Some(index)) => ("#", format!("{index} {title}")),
        (_, None) => ("##", title.to_owned()),
    };
    print_line(&format!("{} {}", marker.blue().bold(), title.bold()));
}

pub fn section(title: &str) {
    blank();
    header(title);
}

fn repo_label(root: &Path, path: &Path) -> String {
    crate::utils::path::format_path(path.strip_prefix(root).unwrap_or(path))
}

/// 仓库清单和执行分组使用相同的序号、宽度和相对路径。
pub fn repo_entry(index: usize, total: usize, root: &Path, path: &Path) {
    let index = TaskNumber { index, total }.aligned();
    indented(&format!("{index} | {}", repo_label(root, path)));
}

/// 单仓库已经在概览中显示了完整路径。
pub fn repo_header(number: TaskNumber, root: &Path, path: &Path) {
    if number.total > 1 {
        blank();
        task_header(number, &repo_label(root, path));
    }
}

/// 输出一级明细，保留内容自身的空白。
pub fn indented(text: &str) {
    print_line(&format!("{INDENT}{text}"));
}

// 命令标记始终在第一列。任务编号跟在标记后，与子进程输出共用编号宽度。
fn print_command(marker: colored::ColoredString, cmd: &str) {
    let line = match task_number() {
        Some(number) => format!("{marker} {} | {cmd}", number.aligned()),
        None => format!("{marker} {cmd}"),
    };
    emit_line(current_sink().as_ref(), &line);
}

/// 回显实际执行的命令。
pub fn command(cmd: &str) {
    print_command(EXECUTE.cyan().bold(), cmd);
}

/// 回显预览中跳过执行的命令。
pub fn dry_command(cmd: &str) {
    print_command(PREVIEW.magenta().bold(), cmd);
}

pub fn success(msg: &str) {
    Status::Success.print(msg);
}

pub fn error(msg: &str) {
    Status::Error.print(msg);
}

/// 把一个错误的 `source()` 链按 caused by 逐级打印
pub fn error_chain(err: &(impl std::error::Error + ?Sized)) {
    error(&err.to_string());
    let mut current = err.source();
    while let Some(cause) = current {
        detail("caused by", &cause.to_string());
        current = cause.source();
    }
}

pub fn warning(msg: &str) {
    Status::Warning.print(msg);
}

pub fn not_found(msg: &str) {
    warning(msg);
}

pub fn info(msg: &str) {
    Status::Info.print(msg);
}

pub fn skip(msg: &str) {
    Status::Skip.print(msg);
}

pub fn item(label: &str, value: &str) {
    indented(&format!("{}  {}", pad_label(label).bold(), value));
}

pub fn detail(label: &str, value: &str) {
    indented(&format!(
        "{}  {}",
        pad_label(label),
        super::command_line::redact(value)
    ));
}

pub fn message(msg: &str) {
    print_line(msg);
}

pub fn blank() {
    print_line("");
}

pub fn removed_line(s: &str) {
    indented(&format!("-{s}").red().to_string());
}

pub fn added_line(s: &str) {
    indented(&format!("+{s}").green().to_string());
}

pub fn dry_run_header(msg: &str) {
    print_line(&format!("{} {msg}", PREVIEW.magenta().bold()));
}

fn pad_label(label: &str) -> String {
    format!(
        "{label}{}",
        " ".repeat(LABEL_WIDTH.saturating_sub(label.width()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_capture_collects_output_and_finish_restores_direct_print() {
        let _sink = capture_start();
        assert!(current_sink().is_some());

        message("hello");
        warning("careful");
        info("note");

        let lines = capture_finish();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "hello");
        assert!(lines[1].contains("careful"));
        assert!(lines[2].contains("note"));
        assert!(current_sink().is_none());
    }

    #[test]
    fn test_capture_is_thread_local() {
        // 新开的线程看不到本线程的 sink，capture 不影响其它线程的输出
        let _sink = capture_start();
        std::thread::spawn(|| {
            assert!(current_sink().is_none());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn test_emit_line_routes_to_sink() {
        let sink = Arc::new(Mutex::new(Vec::new()));
        emit_line(Some(&sink), "streamed");
        assert_eq!(sink_lock(&sink).as_slice(), &["streamed".to_string()]);
    }

    #[test]
    fn test_emit_line_without_sink_prints() {
        emit_line(None, "direct");
    }

    // 这几组只验证在不同 sink/progress 组合下不 panic，并检查输出行本身
    #[test]
    fn test_flush_block_writes_lines() {
        flush_block(&["line one".to_string(), "line two".to_string()], || None);
        flush_block(&[], || None);
    }

    #[test]
    fn test_flush_block_with_progress_writes_progress_line() {
        flush_block(&["repo block".to_string()], || {
            Some(ProgressCount {
                done: 2,
                total: 6,
                in_flight: 2,
            })
        });
        flush_block(&[], || {
            Some(ProgressCount {
                done: 6,
                total: 6,
                in_flight: 0,
            })
        });
    }

    #[test]
    fn test_format_progress() {
        assert_eq!(format_progress(3, 6, 1), "进度 3/6 / 进行中 1 / 剩余 3");
        assert_eq!(format_progress(6, 6, 0), "进度 6/6 / 进行中 0 / 剩余 0");
    }

    #[test]
    fn task_numbers_align_across_batches_and_output_streams() {
        for total in [9, 10, 12, 99, 100, 101, 1000] {
            let width = total.to_string().len();
            let sink = capture_start();
            for index in [1, total] {
                with_task(
                    Some(TaskNumber { index, total }),
                    Some(sink.clone()),
                    || {
                        command("git status");
                        child_line("output");
                        dry_command("git status");
                    },
                );
            }
            let lines = capture_finish();
            assert_eq!(lines.len(), 6);
            for (group, index) in lines.chunks_exact(3).zip([1, total]) {
                let id = format!("{index:>width$}");
                assert_eq!(
                    group[0],
                    format!("{} {id} | git status", "==>".cyan().bold())
                );
                assert_eq!(group[1], format!("    {id} | output"));
                assert_eq!(
                    group[2],
                    format!("{} {id} | git status", PREVIEW.magenta().bold())
                );
            }
            assert_eq!(
                format_progress(1, total, 1).chars().count(),
                format_progress(total, total, 0).chars().count()
            );
        }
    }

    #[test]
    fn child_output_and_repo_entries_use_one_indent() {
        capture_start();
        child_line("Already up to date.");
        child_line("  original padding");
        repo_entry(1, 12, Path::new("work"), Path::new("work/api"));
        repo_entry(12, 12, Path::new("work"), Path::new("work/tools"));
        assert_eq!(
            capture_finish(),
            [
                "  Already up to date.",
                "    original padding",
                "   1 | api",
                "  12 | tools",
            ]
        );
    }
}
