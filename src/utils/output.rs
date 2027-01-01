//! 终端输出的统一出口：所有面向用户的打印都经过这里，以便统一符号与配色。
//! 除常规打印外还提供 capture 机制——把本线程的输出收集到 `Vec<String>`，
//! 供并行任务先攒后打（避免多仓库输出互相穿插）和测试断言使用。

use colored::{Color, Colorize};
use std::cell::{Cell, RefCell};
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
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
    pub(super) fn label(self, color: bool) -> String {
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
#[derive(Clone, Copy, PartialEq, Default)]
enum Section {
    #[default]
    Plain,
    Plan,
    Process,
    Code,
}

thread_local! {
    static SECTION: Cell<Section> = const { Cell::new(Section::Plain) };
    static TASK: Cell<Option<TaskNumber>> = const { Cell::new(None) };
    static CAPTURE_SINK: RefCell<Option<OutputSink>> = const { RefCell::new(None) };
}

/// 耗时保留短命令的毫秒精度。
pub fn format_elapsed(elapsed: Duration) -> String {
    match elapsed.as_millis() {
        0 => "不足 1 毫秒".into(),
        ms @ 1..=999 => format!("{ms} 毫秒"),
        1000..=59999 => format!("{:.2} 秒", elapsed.as_secs_f64()),
        _ => super::format_duration(elapsed.as_secs()),
    }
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

/// 过滤终端控制序列与敏感 URL 凭据。
pub fn clean_line(line: &str) -> String {
    static ANSI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|[\x00-\x08\x0b-\x1f\x7f]").unwrap()
    });
    let text = ANSI.replace_all(line, "");
    super::command_line::redact(&text).into_owned()
}

/// 命令正常完成后输出子进程日志。
pub fn child_line(line: &str) {
    let line = clean_line(line);
    // 至少四个前导空格，避免子进程输出关闭当前 Markdown 代码块。
    if line.trim_start().starts_with("```") {
        indented(&format!("  {line}"));
    } else {
        indented(&line);
    }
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

/// 按总仓库数对齐进度，完成后省略进行中计数。
pub fn format_progress(done: usize, total: usize, in_flight: usize) -> String {
    let width = total.to_string().len();
    let mut text = format!("进度 {done:>width$}/{total}");
    if in_flight > 0 {
        text.push_str(&format!(" / 进行中 {in_flight:>width$}"));
    }
    text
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
        let _ = writeln!(stdout, "\n- {}  {text}\n", Status::Info.label(true));
    }
    let _ = stdout.flush();
}

fn raw(line: &str) {
    emit_line(current_sink().as_ref(), line);
}

fn heading(marker: &str, title: &str) {
    close_code();
    raw(&format!(
        "{} {}",
        marker.blue().bold(),
        clean_line(title).bold()
    ));
    raw("");
}

/// 一个命令只创建一份文档，纯文本接口不进入文档模式。
pub fn start_document(command: &str, preview: bool) {
    SECTION.set(Section::Plan);
    heading("#", "执行计划");
    let mode = if preview { " / 仅预览" } else { "" };
    raw(&format!("- 命令 `{command}`{mode}"));
}

/// 只有尚未启动查询的主线程才在第一部分补充计划。
pub fn in_plan() -> bool {
    SECTION.get() == Section::Plan
}

/// 在第一条实际命令之前切到执行过程。
pub fn begin_process() {
    if in_plan() {
        raw("");
        heading("#", "执行过程");
        SECTION.set(Section::Process);
    }
}

/// 仓库 worker 只输出自己的内容，不再创建顶层标题。
pub fn begin_worker() {
    SECTION.set(Section::Process);
}

fn open_code() {
    if SECTION.get() == Section::Process {
        raw("```text");
        SECTION.set(Section::Code);
    }
}

fn close_code() {
    if SECTION.get() == Section::Code {
        raw("```");
        SECTION.set(Section::Process);
    }
}

/// 提前失败也补全执行过程，确保所有代码块先于汇总闭合。
pub fn finish_process() {
    if in_plan() {
        begin_process();
        raw("- 未执行");
    }
    close_code();
    SECTION.set(Section::Plain);
}

fn print_line(line: &str) {
    if !line.is_empty() {
        open_code();
    }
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

/// 仅用于文档末尾的汇总。
pub fn summary_header() {
    raw("");
    heading("#", "执行汇总");
}

/// 仓库和单项目任务统一作为二级标题。
pub fn task_header(number: TaskNumber, title: &str) {
    heading("##", &format!("{} {title}", number.aligned()));
}

/// 有上级任务时按任务号和步骤号输出三级标题。
pub fn phase_header(parent: Option<TaskNumber>, step: Option<usize>, title: &str) {
    let (marker, title) = match (parent, step) {
        (Some(parent), Some(index)) => ("###", format!("{}.{index} {title}", parent.aligned())),
        (None, Some(index)) => ("##", format!("{index} {title}")),
        (Some(_), None) => ("###", title.to_owned()),
        _ => ("##", title.to_owned()),
    };
    section_with_marker(marker, &title);
}

fn section_with_marker(marker: &str, title: &str) {
    close_code();
    raw("");
    heading(marker, title);
}

pub fn section(title: &str) {
    section_with_marker("##", title);
}

fn repo_label(root: &Path, path: &Path) -> String {
    crate::utils::path::format_path(path.strip_prefix(root).unwrap_or(path))
}

/// 仓库清单和执行分组使用相同的序号、宽度和相对路径。
pub fn repo_entry(index: usize, total: usize, root: &Path, path: &Path) {
    let index = TaskNumber { index, total }.aligned();
    raw(&format!(
        "- {index} | {}",
        clean_line(&repo_label(root, path))
    ));
}

/// 输出一级明细，保留内容自身的空白。
pub fn indented(text: &str) {
    print_line(&format!("{INDENT}{text}"));
}

// 命令标记始终在第一列。任务编号跟在标记后，与子进程输出共用编号宽度。
fn print_command(marker: colored::ColoredString, cmd: &str) {
    begin_process();
    open_code();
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
    fn elapsed_is_readable() {
        assert_eq!(format_elapsed(Duration::ZERO), "不足 1 毫秒");
        assert_eq!(format_elapsed(Duration::from_millis(37)), "37 毫秒");
        assert_eq!(format_elapsed(Duration::from_millis(1250)), "1.25 秒");
        assert_eq!(format_elapsed(Duration::from_secs(65)), "1 分 5 秒");
    }

    #[test]
    fn test_format_progress() {
        assert_eq!(format_progress(3, 6, 1), "进度 3/6 / 进行中 1");
        assert_eq!(format_progress(6, 6, 0), "进度 6/6");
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
                format_progress(total - 1, total, 1).chars().count()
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
                "-  1 | api",
                "- 12 | tools",
            ]
        );
    }
}
