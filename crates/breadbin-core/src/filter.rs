//! Leaving out files by what kind they are, how large and how old.

use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::folder::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Folders,
    Pictures,
    Videos,
    Music,
    Documents,
    Archives,
    Code,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Size {
    /// Up to 1 MB.
    Small,
    /// Up to 100 MB.
    Medium,
    Large,
}

/// When it last changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Age {
    Day,
    Week,
    Month,
    Year,
    /// More than a year ago.
    Older,
}

impl Sort {
    /// As it is in the config file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Folders => "folders",
            Self::Pictures => "pictures",
            Self::Videos => "videos",
            Self::Music => "music",
            Self::Documents => "documents",
            Self::Archives => "archives",
            Self::Code => "code",
        }
    }
}

impl Size {
    /// As it is in the config file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }
}

impl Age {
    /// As it is in the config file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
            Self::Older => "older",
        }
    }
}

/// Everything that is set has to fit. Folders stay unless the kind says
/// otherwise, since what fits may be in them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub kind: Option<Sort>,
    pub size: Option<Size>,
    pub changed: Option<Age>,
}

/// The kind that an ending in small letters stands for.
pub fn kind_of(ending: &str) -> Option<Sort> {
    Some(match ending {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" | "heic" | "bmp" | "tif"
        | "tiff" | "ico" | "raw" | "xcf" | "psd" => Sort::Pictures,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "mpg" | "mpeg" | "wmv" => Sort::Videos,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" | "mid" => Sort::Music,
        "pdf" | "txt" | "md" | "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods" | "csv"
        | "ppt" | "pptx" | "odp" | "epub" | "tex" => Sort::Documents,
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2" | "iso" | "lz4" | "tgz" => {
            Sort::Archives
        }
        "sh" | "py" | "rs" | "lua" | "js" | "ts" | "c" | "h" | "cpp" | "hpp" | "go" | "java"
        | "toml" | "json" | "yaml" | "yml" | "html" | "css" | "slint" | "sql" | "nix" => Sort::Code,
        _ => return None,
    })
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn fits(&self, entry: &Entry, now: SystemTime) -> bool {
        if entry.folder {
            return self.kind.is_none_or(|k| k == Sort::Folders);
        }
        let kind = self
            .kind
            .is_none_or(|k| kind_of(&entry.ending()) == Some(k));
        let size = self.size.is_none_or(|s| {
            s == match entry.size {
                0..=1_000_000 => Size::Small,
                1_000_001..=100_000_000 => Size::Medium,
                _ => Size::Large,
            }
        });
        let changed = self.changed.is_none_or(|age| {
            let Some(when) = entry.modified else {
                return false;
            };
            // A clock that was wrong can have made it later than now.
            let old = now.duration_since(when).unwrap_or_default();
            let days = |n: u64| Duration::from_secs(n * 24 * 60 * 60);
            match age {
                Age::Day => old <= days(1),
                Age::Week => old <= days(7),
                Age::Month => old <= days(31),
                Age::Year => old <= days(366),
                Age::Older => old > days(366),
            }
        });
        kind && size && changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u64, days: u64) -> Entry {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 31);
        Entry {
            name: name.into(),
            folder: name.ends_with('/'),
            link: false,
            broken: false,
            hidden: false,
            size,
            modified: Some(now - Duration::from_secs(days * 86400)),
            created: None,
            mode: 0,
            owner: 0,
        }
    }

    #[test]
    fn everything_set_has_to_fit() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 31);
        let all = [
            entry("folder/", 0, 900),
            entry("a.JPG", 5_000_000, 2),
            entry("b.png", 10, 900),
            entry("c.pdf", 200_000_000, 0),
            entry("plain", 10, 20),
        ];
        let find = |filter: Filter| -> Vec<String> {
            let fits = all.iter().filter(|e| filter.fits(e, now));
            fits.map(|e| e.name.to_string_lossy().into_owned())
                .collect()
        };
        let none = Filter::default();
        assert!(none.is_empty() && find(none).len() == all.len());
        let kind = |k| Filter {
            kind: Some(k),
            ..none
        };
        assert_eq!(find(kind(Sort::Pictures)), ["a.JPG", "b.png"]);
        assert_eq!(find(kind(Sort::Folders)), ["folder/"]);
        let size = |s| Filter {
            size: Some(s),
            ..none
        };
        assert_eq!(find(size(Size::Medium)), ["folder/", "a.JPG"]);
        assert_eq!(find(size(Size::Large)), ["folder/", "c.pdf"]);
        let age = |a| Filter {
            changed: Some(a),
            ..none
        };
        assert_eq!(find(age(Age::Week)), ["folder/", "a.JPG", "c.pdf"]);
        assert_eq!(find(age(Age::Older)), ["folder/", "b.png"]);
        let both = Filter {
            kind: Some(Sort::Pictures),
            changed: Some(Age::Older),
            ..none
        };
        assert_eq!(find(both), ["b.png"]);
    }

    #[test]
    fn what_is_from_the_future_is_new() {
        let mut file = entry("a", 1, 0);
        file.modified = Some(SystemTime::now() + Duration::from_secs(86400 * 40));
        let new = Filter {
            changed: Some(Age::Day),
            ..Filter::default()
        };
        assert!(new.fits(&file, SystemTime::now()));
        file.modified = None;
        assert!(!new.fits(&file, SystemTime::now()));
    }
}
