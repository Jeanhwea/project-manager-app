//! 命令结束时打印简短汇总和失败详情。按仓库隔离采集，按扫描序号汇总。

use super::output::{self, Status};
use crate::error::AppError;
use crate::model::plan::Outcome;
use std::cell::RefCell;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Entry {
    index: usize,
    name: String,
    planned: usize,
    preview: bool,
    stages: Vec<(String, Vec<Outcome>)>,
    queries: Vec<Outcome>,
    issues: Vec<(String, String)>,
    skipped: Vec<String>,
    result: Option<String>,
}

thread_local! {
    static CURRENT: RefCell<Entry> = RefCell::default();
    static REPOS: RefCell<Vec<Entry>> = RefCell::default();
}

/// 仓库执行完毕后取出本线程的记录，允许同一个 worker 继续处理其他仓库。
pub(crate) fn take_repo(index: usize, name: String, preview: bool) -> Entry {
    let mut entry = CURRENT.take();
    entry.index = index;
    entry.name = name;
    entry.preview |= preview;
    entry
}

/// 仅主线程收集已经结束的仓库。
pub(crate) fn collect(entries: impl IntoIterator<Item = Entry>) {
    REPOS.with_borrow_mut(|repos| repos.extend(entries));
}

/// 先记下整个计划，以便失败中止时分辨尚未执行的操作。
pub fn plan(total: usize, preview: bool) {
    CURRENT.with_borrow_mut(|r| {
        r.planned += total;
        r.preview |= preview;
    });
}

/// 阶段内的并发任务按计划顺序合并后一次记录。
pub fn phase(title: String, items: Vec<Outcome>) {
    CURRENT.with_borrow_mut(|r| r.stages.push((title, items)));
}

/// 实际发生的远端查询单独统计，不混入预览中的计划操作。
pub fn query(outcome: Outcome) {
    CURRENT.with_borrow_mut(|r| r.queries.push(outcome));
}

/// 记录未能进入计划的检查、超时或采集错误。
pub fn issue(action: &str, reason: &str) {
    CURRENT.with_borrow_mut(|r| r.issues.push((action.to_owned(), reason.to_owned())));
}

/// 提示型跳过没有对应的计划操作。
pub fn skip(reason: &str) {
    CURRENT.with_borrow_mut(|r| r.skipped.push(reason.to_owned()));
}

/// 已完成的发布结果放在报告内，避免预览和中途失败时宣告成功。
pub fn result(message: &str) {
    CURRENT.with_borrow_mut(|r| r.result = Some(message.to_owned()));
}

fn clean(s: &str) -> String {
    output::clean_line(&s.replace(['\r', '\n'], " "))
}

fn status_line(status: Status, text: &str) {
    output::message(&format!("{}  {}", status.label(true), clean(text)));
}

fn failure(title: &str, command: &str, reason: &str, hint: Option<&str>) {
    status_line(Status::Error, &format!("{title} / {command}"));
    for line in reason.lines() {
        output::child_line(line);
    }
    if let Some(hint) = hint {
        output::indented(&format!("恢复建议  {}", clean(hint)));
    }
}

impl Entry {
    fn operations(&self) -> impl Iterator<Item = &Outcome> {
        self.stages.iter().flat_map(|(_, items)| items)
    }

    fn failed(&self) -> bool {
        !self.issues.is_empty()
            || self
                .operations()
                .chain(&self.queries)
                .any(|op| matches!(op, Outcome::Failed { .. }))
    }

    fn skipped_repo(&self) -> bool {
        self.planned == 0 && !self.skipped.is_empty() && !self.failed()
    }

    fn details(&self, total: usize) {
        if total > 1 && !self.failed() {
            let number = output::TaskNumber {
                index: self.index,
                total,
            };
            let name = format!("{} | {}", number.aligned(), self.name);
            if self.skipped_repo() {
                status_line(Status::Skip, &name);
            } else if self.preview {
                status_line(Status::Info, &format!("{name} / 预览 {} 项", self.planned));
            } else {
                status_line(Status::Success, &name);
            }
        }
        if self.failed()
            || self
                .operations()
                .any(|op| matches!(op, Outcome::Skipped(_)))
        {
            self.partial_success();
        }
        if let Some(message) = &self.result
            && !self.failed()
        {
            status_line(Status::Success, message);
        }
        for item in self.operations() {
            if let Outcome::Skipped(reason) = item {
                status_line(Status::Skip, reason);
            }
        }
    }

    fn partial_success(&self) {
        let mut completed = Vec::new();
        for (stage, ops) in &self.stages {
            let successes: Vec<_> = ops
                .iter()
                .filter_map(|item| match item {
                    Outcome::Done(label) => Some(label.as_str()),
                    _ => None,
                })
                .collect();
            if !successes.is_empty() {
                let mut text = format!("{stage} {} 项", successes.len());
                if successes.len() != ops.len() {
                    text.push_str(&format!("（{}）", successes.join("、")));
                }
                completed.push(text);
            }
        }
        if !completed.is_empty() {
            let prefix = if self.name.is_empty() {
                String::new()
            } else {
                format!("{} / ", self.name)
            };
            status_line(
                Status::Success,
                &format!("{prefix}{}", completed.join("、")),
            );
        }
    }

    fn failures(&self) {
        let prefix = if self.name.is_empty() {
            String::new()
        } else {
            format!("{} / ", self.name)
        };
        for (action, reason) in &self.issues {
            failure(&format!("{prefix}检查"), action, reason, None);
        }
        for (stage, items) in self
            .stages
            .iter()
            .map(|(title, ops)| (title.as_str(), ops))
            .chain([("远端查询", &self.queries)])
        {
            for op in items {
                if let Outcome::Failed {
                    command,
                    reason,
                    hint,
                } = op
                {
                    failure(
                        &format!("{prefix}{stage}"),
                        command,
                        reason,
                        hint.as_deref(),
                    );
                }
            }
        }
    }
}

/// 所有工作线程退出后汇总。以实际结果计数，预览不会产生成功操作。
pub fn finish(elapsed: Duration, error: Option<&AppError>) {
    let mut entries = REPOS.take();
    let has_repos = !entries.is_empty();
    if !has_repos {
        entries.push(CURRENT.take());
    }
    entries.sort_by_key(|entry| entry.index);
    if let Some(err) = error
        && !entries.iter().any(Entry::failed)
    {
        entries[0]
            .issues
            .push(("命令未完成".into(), err.to_string()));
    }
    let preview = entries.iter().any(|r| r.preview);
    let planned: usize = entries.iter().map(|r| r.planned).sum();
    let mut success = 0;
    let mut failed = 0;
    let mut skipped = 0;
    for op in entries.iter().flat_map(Entry::operations) {
        match op {
            Outcome::Done(_) => success += 1,
            Outcome::Failed { .. } => failed += 1,
            Outcome::Skipped(_) => skipped += 1,
        }
    }
    let mut counts = Vec::new();
    if has_repos {
        let bad = entries.iter().filter(|r| r.failed()).count();
        let skip = entries.iter().filter(|r| r.skipped_repo()).count();
        let good = entries.len() - bad - skip;
        let label = if preview { "已预览" } else { "成功" };
        let mut line = format!("仓库{label} {good}/{}", entries.len());
        if bad > 0 {
            line.push_str(&format!(" / 失败 {bad}"));
        }
        if skip > 0 {
            line.push_str(&format!(" / 跳过 {skip}"));
        }
        if entries.len() > 1 || planned == 0 || bad > 0 || skip > 0 {
            counts.push(line);
        }
    }
    if preview && planned > 0 {
        counts.push(format!("预览 {planned} 项"));
    } else if planned > 0 {
        counts.push(format!("成功 {success}/{planned} 项"));
        if failed > 0 {
            counts.push(format!("失败 {failed}"));
        }
        let pending = planned.saturating_sub(success + failed + skipped);
        if skipped > 0 {
            counts.push(format!("跳过 {skipped}"));
        }
        if pending > 0 {
            counts.push(format!("未执行 {pending}"));
        }
    }
    let queries = entries.iter().flat_map(|r| &r.queries);
    let bad = queries
        .clone()
        .filter(|q| matches!(q, Outcome::Failed { .. }))
        .count();
    if bad > 0 {
        counts.push(format!("远端查询失败 {bad}/{}", queries.count()));
    }
    let issues: usize = entries.iter().map(|r| r.issues.len()).sum();
    if issues > 0 {
        counts.push(format!("异常 {issues}"));
    }
    counts.push(format!("总耗时 {}", output::format_elapsed(elapsed)));
    output::heading(&format!("汇总  {}", counts.join(" / ")), preview);
    for entry in &entries {
        entry.details(entries.len());
    }
    for entry in &entries {
        entry.failures();
    }
}
