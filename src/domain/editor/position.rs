//! 统一管理版本、构建号的 UTF-8 字节范围，逐段检查未授权区域是否保持原样。

use super::{EditorError, Result};
use std::ops::Range;

/// 文件内允许修改的字段类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    Version,
    Android,
    Apple,
}

#[derive(Debug)]
struct Field {
    kind: FieldKind,
    range: Range<usize>,
}

/// 一个文件中的所有可编辑字段。没有自有版本号的 Cargo 工作区根文件为空。
#[derive(Debug, Default)]
pub struct VersionLocation {
    fields: Vec<Field>,
}

/// 按原文顺序排列的具体改动，保留原始范围以便复核。
pub(super) struct Change {
    field: Field,
    value: String,
}

impl VersionLocation {
    /// 定位单个项目版本。
    pub(super) fn single(range: Range<usize>) -> Self {
        let mut location = Self::default();
        location.push(FieldKind::Version, range);
        location
    }

    /// 用解析器借用的原文切片定位字面量，避免按值搜索命中同名依赖或注释。
    pub(super) fn literal(content: &str, value: &str, name: &str) -> Result<Self> {
        // v 前缀属于文件格式，替换时只触碰其后的版本。
        let value = value.strip_prefix('v').unwrap_or(value);
        if let Some(range) = range_of(content, value)
            && value.starts_with(|c: char| c.is_ascii_digit())
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+_!".contains(&c))
        {
            return Ok(Self::single(range));
        }
        Err(EditorError::VersionNotFound(format!(
            "{name} 缺少静态版本号"
        )))
    }

    /// 登记其他构建配置的版本号或对应的构建号。
    pub(super) fn push(&mut self, kind: FieldKind, range: Range<usize>) {
        self.fields.push(Field { kind, range });
    }

    /// 读取项目版本时使用首个版本字段。
    pub(super) fn project_version(&self) -> Option<Range<usize>> {
        self.fields
            .iter()
            .find(|f| f.kind == FieldKind::Version)
            .map(|f| f.range.clone())
    }

    /// 预览只列出实际可编辑的构建号，忽略由脚本生成的值。
    pub(super) fn build_numbers<'a>(
        &'a self,
        content: &'a str,
    ) -> impl Iterator<Item = (&'static str, &'a str)> {
        self.fields.iter().filter_map(move |field| {
            let label = match field.kind {
                FieldKind::Version => return None,
                FieldKind::Android => "Android 构建号",
                FieldKind::Apple => "Apple 构建号",
            };
            Some((label, content.get(field.range.clone())?))
        })
    }

    /// 在生成任何改动前检查所有范围，版本未变时也不递增构建号。
    pub(super) fn plan(mut self, content: &str, version: &str) -> Result<Vec<Change>> {
        let first = self
            .project_version()
            .ok_or_else(|| EditorError::VersionNotFound("文件没有可编辑的项目版本".into()))?;
        let current = slice(content, first)?;
        self.fields.sort_by_key(|f| f.range.start);
        let mut end = 0;
        let mut changes = Vec::new();
        for field in self.fields {
            if field.range.start < end || field.range.is_empty() {
                return Err(invalid("字段范围为空或重叠"));
            }
            let old = slice(content, field.range.clone())?;
            let value = match field.kind {
                FieldKind::Version if old != current => {
                    return Err(invalid("文件内的项目版本不一致"));
                }
                FieldKind::Version => version.to_owned(),
                _ if current == version => old.to_owned(),
                FieldKind::Android => increment(old, 2_100_000_000)?.to_string(),
                FieldKind::Apple => {
                    // Apple 允许点分构建号，只递增最后一段。
                    let index = old.rfind('.').map_or(0, |i| i + 1);
                    format!("{}{}", &old[..index], increment(&old[index..], u32::MAX)?)
                }
            };
            end = field.range.end;
            changes.push(Change { field, value });
        }
        Ok(changes)
    }

    /// 用改写后重新解析的字段复核顺序、类型和值，并逐字节比较字段之间的原文。
    pub(super) fn verify(mut self, before: &str, after: &str, changes: &[Change]) -> Result<()> {
        self.fields.sort_by_key(|f| f.range.start);
        if self.fields.len() != changes.len() {
            return Err(invalid("改写后版本或构建号的数量发生变化"));
        }
        let (mut left, mut right) = (0, 0);
        for (new, change) in self.fields.iter().zip(changes) {
            let old = &change.field;
            if new.kind != old.kind || slice(after, new.range.clone())? != change.value {
                return Err(invalid("版本或构建号与计划不符"));
            }
            if slice(before, left..old.range.start)? != slice(after, right..new.range.start)? {
                return Err(invalid("版本或构建号以外的内容发生变化"));
            }
            left = old.range.end;
            right = new.range.end;
        }
        if slice(before, left..before.len())? != slice(after, right..after.len())? {
            return Err(invalid("最后一个字段之后的内容发生变化"));
        }
        Ok(())
    }
}

impl Change {
    /// 逆序替换，保证较早的字段仍可使用原始偏移。
    pub(super) fn apply(content: &str, changes: &[Self]) -> String {
        let mut edited = content.to_owned();
        for change in changes.iter().rev() {
            edited.replace_range(change.field.range.clone(), &change.value);
        }
        edited
    }
}

/// 十进制整数字面量。
pub(super) fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// 部分平台允许一至三段的数字版本或构建号。
pub(super) fn dotted_number(value: &str) -> bool {
    value.split('.').count() <= 3 && value.split('.').all(is_number)
}

/// 将借自原文的字符串切片还原为字节范围，重复的内容也能精确定位。
pub(super) fn range_of(content: &str, value: &str) -> Option<Range<usize>> {
    let start = value.as_ptr().addr().checked_sub(content.as_ptr().addr())?;
    let range = start..start.checked_add(value.len())?;
    (content.get(range.clone()) == Some(value)).then_some(range)
}

fn slice(content: &str, range: Range<usize>) -> Result<&str> {
    content
        .get(range)
        .ok_or_else(|| invalid("字段范围超出原文或不在 UTF-8 字符边界"))
}

fn invalid(reason: &str) -> EditorError {
    EditorError::FormatPreservationError(reason.into())
}

fn increment(current: &str, max: u32) -> Result<u32> {
    current
        .parse::<u32>()
        .ok()
        .and_then(|value| value.checked_add(1))
        .filter(|&value| value <= max)
        .ok_or_else(|| {
            EditorError::VersionFormatError(format!(
                "构建号 {current} 无法继续递增，请检查发布配置"
            ))
        })
}
