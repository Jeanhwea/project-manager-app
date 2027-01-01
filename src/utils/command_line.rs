//! 从实际参数生成可读的命令回显，执行时仍使用原始 argv。

use regex::Regex;
use std::borrow::Cow;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

static VERBOSE: AtomicBool = AtomicBool::new(false);

/// 是否将只读探测过程写到 stderr。
pub fn set_verbose(enabled: bool) {
    VERBOSE.store(enabled, Ordering::Relaxed);
}

/// URL 中的认证信息不能进入命令、进度或错误日志。
pub fn redact(text: &str) -> Cow<'_, str> {
    static LOGIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(https?://)[^/\s@]+@").unwrap());
    LOGIN.replace_all(text, "${1}***@")
}

fn quote(arg: &str, force: bool) -> String {
    let value = redact(arg);
    if !force
        && !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "_./:=+@%-,".contains(c))
    {
        return value.into_owned();
    }
    let mut quoted = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '\\' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(c);
            }
            c if c.is_control() => quoted.extend(c.escape_default()),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// 当前目录省略，其他目录标明执行位置，子目录优先用相对路径。
pub fn format(program: &str, args: &[impl AsRef<str>], dir: Option<&Path>) -> String {
    let mut line = quote(program, false);
    for (index, arg) in args.iter().enumerate() {
        line.push(' ');
        let message = index > 0 && args[index - 1].as_ref() == "-m";
        line.push_str(&quote(arg.as_ref(), message));
    }
    if let Some(dir) = dir {
        let cwd = std::env::current_dir().ok();
        let path = cwd
            .as_deref()
            .and_then(|p| dir.strip_prefix(p).ok())
            .unwrap_or(dir);
        if !path.as_os_str().is_empty() && path != Path::new(".") {
            return format!("(cd {} && {line})", quote(&path.to_string_lossy(), false));
        }
    }
    line
}

/// 网络查询默认可见，本地查询仅在详细模式显示，保持 JSON stdout 纯净。
pub fn git_query(args: &[&str], dir: Option<&Path>) -> bool {
    if matches!(args, ["ls-remote", ..] | ["remote", "show", _, ..]) {
        super::output::command(&format("git", args, dir));
        return true;
    }
    if VERBOSE.load(Ordering::Relaxed) {
        eprintln!("{} {}", super::output::EXECUTE, format("git", args, dir));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_preserves_argument_boundaries_and_masks_credentials() {
        let line = format(
            "git",
            &["clone", "https://user:secret@example.com/team/repo", "a b"],
            None,
        );
        assert!(!line.contains("secret"));
        assert!(line.contains("example.com/team/repo"));
        assert!(line.ends_with("\"a b\""));
        assert_eq!(
            format("git", &["commit", "-m", "a \"b\"\n$c"], None),
            r#"git commit -m "a \"b\"\n\$c""#
        );
    }
}
