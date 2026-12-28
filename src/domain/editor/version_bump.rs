//! 版本号解析与递增。
//! 对外只暴露 major/minor/patch 三段，解析则复用 semver crate，保证与 Git tag 语义一致。

use clap::ValueEnum;
use semver::Version as SemVersion;

/// release 时版本号的递增方式，同时作为 clap 命令行参数使用。
#[derive(ValueEnum, Clone, Debug, PartialEq)]
pub enum BumpType {
    // 别名让用户能写 --bump ma / mi / pa 这样的简写
    #[value(alias = "ma")]
    Major,
    #[value(alias = "mi")]
    Minor,
    #[value(alias = "pa")]
    Patch,
}

/// 只含 major/minor/patch 的版本号，忽略 semver 的预发布与构建元数据。
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// 按 semver 解析版本字符串，允许首尾空白；非法格式返回 VersionFormatError。
    pub fn parse(s: &str) -> super::Result<Self> {
        let ver = SemVersion::parse(s.trim()).map_err(|e| {
            super::EditorError::VersionFormatError(format!("Invalid version format: {}", e))
        })?;
        Ok(Self::from(ver))
    }

    /// 从 Git tag 解析版本号，容忍 v 前缀；解析失败返回 None。
    pub fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag.trim();
        let version_str = tag.strip_prefix('v').unwrap_or(tag);
        Self::parse(version_str).ok()
    }

    /// 递增指定段并把更低位归零，不修改自身。
    pub fn bump(&self, bump_type: &BumpType) -> super::Result<Self> {
        let mut next = self.clone();
        let part = match bump_type {
            BumpType::Major => {
                next.minor = 0;
                next.patch = 0;
                &mut next.major
            }
            BumpType::Minor => {
                next.patch = 0;
                &mut next.minor
            }
            BumpType::Patch => &mut next.patch,
        };
        *part = part.checked_add(1).ok_or_else(|| {
            super::EditorError::VersionFormatError(format!("版本号 {self} 无法继续递增"))
        })?;
        Ok(next)
    }

    /// 转成带 v 前缀的 Git tag 字符串。
    pub fn to_tag(&self) -> String {
        format!("v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl From<SemVersion> for Version {
    fn from(v: SemVersion) -> Self {
        Version {
            major: v.major,
            minor: v.minor,
            patch: v.patch,
        }
    }
}

impl From<&Version> for SemVersion {
    fn from(v: &Version) -> Self {
        SemVersion::new(v.major, v.minor, v.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_version_parse() {
        let v = Version::parse("1.2.3").unwrap();
        assert_eq!(v.major, 1);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 3);

        let v = Version::parse("  2.3.4  ").unwrap();
        assert_eq!(v.major, 2);
        assert_eq!(v.minor, 3);
        assert_eq!(v.patch, 4);

        assert!(Version::parse("invalid").is_err());
        assert!(Version::parse("1.2").is_err());
        assert!(Version::parse("1.2.3.4").is_err());
    }

    #[test]
    fn test_version_from_tag() {
        let v = Version::from_tag("v1.2.3").unwrap();
        assert_eq!(v.major, 1);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 3);

        let v = Version::from_tag("2.3.4").unwrap();
        assert_eq!(v.major, 2);
        assert_eq!(v.minor, 3);
        assert_eq!(v.patch, 4);
    }

    #[test]
    fn test_version_bump() {
        let v = Version {
            major: 1,
            minor: 2,
            patch: 3,
        };

        let bumped = v.bump(&BumpType::Major).unwrap();
        assert_eq!(bumped.major, 2);
        assert_eq!(bumped.minor, 0);
        assert_eq!(bumped.patch, 0);

        let bumped = v.bump(&BumpType::Minor).unwrap();
        assert_eq!(bumped.major, 1);
        assert_eq!(bumped.minor, 3);
        assert_eq!(bumped.patch, 0);

        let bumped = v.bump(&BumpType::Patch).unwrap();
        assert_eq!(bumped.major, 1);
        assert_eq!(bumped.minor, 2);
        assert_eq!(bumped.patch, 4);
    }

    #[test]
    fn version_numbers_never_truncate_or_wrap() {
        let version = Version::parse("1.2.4294967295").unwrap();
        assert_eq!(
            version.bump(&BumpType::Patch).unwrap().to_tag(),
            "v1.2.4294967296"
        );
        let version = Version::parse("1.2.18446744073709551615").unwrap();
        assert!(version.bump(&BumpType::Patch).is_err());
        assert_eq!(version.bump(&BumpType::Minor).unwrap().to_tag(), "v1.3.0");
    }

    #[test]
    fn test_version_to_tag() {
        let v = Version {
            major: 1,
            minor: 2,
            patch: 3,
        };
        assert_eq!(v.to_tag(), "v1.2.3");
    }

    #[test]
    fn test_version_display() {
        let v = Version {
            major: 1,
            minor: 2,
            patch: 3,
        };
        assert_eq!(format!("{}", v), "1.2.3");
    }

    #[test]
    fn test_version_from_semver() {
        let sem = SemVersion::parse("1.2.3").unwrap();
        let v: Version = sem.into();
        assert_eq!(v.major, 1);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 3);
    }

    #[test]
    fn test_version_to_semver() {
        let v = Version {
            major: 1,
            minor: 2,
            patch: 3,
        };
        let sem: SemVersion = (&v).into();
        assert_eq!(sem, SemVersion::new(1, 2, 3));
    }
}
