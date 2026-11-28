//! 本地歌词的类型：逐字、逐行、纯音乐提示、没有时间轴或没有歌词。
//!
//! 扫描本地曲库时用它给每个文件标一个类型，界面在「本地状态」下方显示。判断规则与
//! 「歌词转逐字」里的分类一致：尖括号词标签（增强 LRC），或者方括号写法的逐字 LRC
//! （[00:01.000]第[00:01.300]一[00:01.600]句）都算逐字；只在行尾带一个结束时间的
//! [开始]歌词[结束] 仍然是逐行歌词。
//!
//! 「纯音乐」只认网易云给无词曲目返回的提示行（「纯音乐，请欣赏」这类）：整份歌词的每一行
//! 都带纯音乐标记才算。宁可漏判，也不把普通歌词里提到「纯音乐」的一句当成提示。

use std::sync::LazyLock;

use icu_normalizer::ComposingNormalizerBorrowed;
use regex::Regex;

use super::models::{LyricDocument, RawLyrics};
use super::parser;

/// 带文字的行里有多大比例夹着「行内时间标签」，就认为整首是方括号写法的逐字歌词。
const BRACKET_WORD_RATIO: f64 = 0.3;

/// [mm:ss.xx] 行时间标签与 <mm:ss.xx> 词时间标签（可以出现在一行里的任何位置）。
static TIME_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\[[0-9]{1,3}:[0-9]{1,2}(?:[.:][0-9]{1,3})?\]|<[0-9]{1,3}:[0-9]{1,2}(?:[.:][0-9]{1,3})?>",
    )
    .expect("时间标签正则合法")
});

/// [ti:…]、[ar:…] 这类说明标签行（不是歌词）。
static INFO_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[([A-Za-z]+):.*\]\s*$").expect("说明标签正则合法"));

/// 纯音乐提示行里会出现的词（简体、繁体、英文各一）。
const INSTRUMENTAL_MARKERS: [&str; 3] = ["纯音乐", "純音樂", "instrumental"];

/// 本地歌词的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LyricsKind {
    /// 文件里没有歌词，旁边也没有同名的 .lrc。
    Missing,
    /// 有歌词文字，但没有时间轴。
    Untimed,
    /// 逐行歌词。
    Line,
    /// 逐字歌词（增强 LRC 的词标签，或方括号写法的逐字 LRC）。
    Word,
    /// 纯音乐提示行，例如「纯音乐，请欣赏」。
    Instrumental,
}

impl LyricsKind {
    /// 给界面用的名字（LocalMatchView.localLyricsKind 直接序列化成它）。
    /// 歌词类型索引也存这个名字，所以改动会让旧索引里对应的行失效。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "none",
            Self::Untimed => "untimed",
            Self::Line => "line",
            Self::Word => "word",
            Self::Instrumental => "instrumental",
        }
    }
}

/// 从歌词类型索引里存的字符串还原类型（与 `as_str` 相反）。
///
/// 认不出来时返回 `Err`：数据库可能是旧版本写的，或者被人改过，
/// 调用方应当忽略这一行、下次扫描时重新识别并覆盖。
impl std::str::FromStr for LyricsKind {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "none" => Ok(Self::Missing),
            "untimed" => Ok(Self::Untimed),
            "line" => Ok(Self::Line),
            "word" => Ok(Self::Word),
            "instrumental" => Ok(Self::Instrumental),
            _ => Err(()),
        }
    }
}

/// 判断一份歌词原文属于哪一类；None、空白或只有说明标签都算没有歌词。
pub fn classify(text: Option<&str>) -> LyricsKind {
    let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
        return LyricsKind::Missing;
    };
    if is_instrumental_notice(text) {
        return LyricsKind::Instrumental;
    }
    classify_document(&parser::parse(&RawLyrics::from_lrc(text)))
}

/// 判断已经解析好的歌词属于哪一类（有文字但没有时间轴的算 LyricsKind::Untimed）。
pub(crate) fn classify_document(document: &LyricDocument) -> LyricsKind {
    if document.is_empty() {
        LyricsKind::Untimed
    } else if document.has_word_level() || is_bracket_word_level(document) {
        LyricsKind::Word
    } else {
        LyricsKind::Line
    }
}

/// 方括号写法的逐字歌词：[00:01.000]第[00:01.300]一[00:01.600]句[00:02.000]——每个字前面是它的起始时间，
/// 用的是和行时间一样的方括号（LDDC 等工具的「逐字 LRC」）。本程序的解析器只认尖括号的词标签，
/// 会把这种行当成「文字里夹着方括号」的逐行歌词，所以这里单独认：一行正文里有时间标签，而且不只是行尾那一个。
///
/// 只在行尾带一个时间标签的（[开始]歌词[结束]）是标了结束时间的逐行歌词，不算逐字；这种文件里的译文行也是这个样子。
fn is_bracket_word_level(document: &LyricDocument) -> bool {
    let lines: Vec<&str> = document
        .lines
        .iter()
        .map(|line| line.text.trim())
        .filter(|text| !text.is_empty())
        .collect();
    if lines.is_empty() {
        return false;
    }
    let inner = lines
        .iter()
        .filter(|text| {
            let mut tags = TIME_TAG.find_iter(text);
            match (tags.next(), tags.next()) {
                (Some(_), Some(_)) => true,
                (Some(only), None) => only.end() != text.len(),
                _ => false,
            }
        })
        .count();
    inner as f64 >= BRACKET_WORD_RATIO * lines.len() as f64
}

/// 整份歌词是不是只有纯音乐提示（网易云给无词曲目返回的「纯音乐，请欣赏」这类行）。
fn is_instrumental_notice(text: &str) -> bool {
    let mut seen = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || INFO_TAG.is_match(line) {
            continue;
        }
        let body = normalize_line(&TIME_TAG.replace_all(line, ""));
        if body.is_empty() {
            continue;
        }
        seen = true;
        if !INSTRUMENTAL_MARKERS
            .iter()
            .any(|marker| body.contains(marker))
        {
            return false;
        }
    }
    seen
}

/// 去掉时间标签与说明标签后，NFKC、去空白（含 BOM）、小写。
fn normalize_line(text: &str) -> String {
    ComposingNormalizerBorrowed::new_nfkc()
        .normalize(text)
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '\u{feff}')
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_input_is_missing() {
        assert_eq!(classify(None), LyricsKind::Missing);
        assert_eq!(classify(Some("  \r\n\t")), LyricsKind::Missing);
        // 只有说明标签、没有歌词正文：算「没有时间轴」，与「歌词转逐字」一致。
        assert_eq!(classify(Some("[ti:歌名]\n[ar:歌手]")), LyricsKind::Untimed);
    }

    #[test]
    fn timed_lines_are_line_level() {
        assert_eq!(
            classify(Some("[00:01.00]第一句\n[00:05.00]第二句")),
            LyricsKind::Line
        );
        // 只在行尾带一个结束时间：仍然是逐行歌词。
        assert_eq!(classify(Some("[00:01.00]整句[00:03.00]")), LyricsKind::Line);
    }

    #[test]
    fn enhanced_lrc_word_tags_are_word_level() {
        let text = "[00:01.00]<00:01.00>第<00:01.30>一<00:01.60>句\n[00:05.00]<00:05.00>第<00:05.30>二<00:05.60>句";
        assert_eq!(classify(Some(text)), LyricsKind::Word);
    }

    #[test]
    fn bracket_word_lyrics_are_word_level() {
        let text = "[00:01.000]第[00:01.300]一[00:01.600]句[00:02.000]\n[00:05.000]第[00:05.300]二[00:05.600]句[00:06.000]";
        assert_eq!(classify(Some(text)), LyricsKind::Word);
    }

    #[test]
    fn text_without_timestamps_is_untimed() {
        assert_eq!(classify(Some("只有文字\n没有时间")), LyricsKind::Untimed);
    }

    #[test]
    fn instrumental_notice_lines_are_instrumental() {
        assert_eq!(
            classify(Some("[00:00.000]纯音乐，请欣赏\n")),
            LyricsKind::Instrumental
        );
        assert_eq!(
            classify(Some("[00:00.000]此歌曲为没有填词的纯音乐，请您欣赏")),
            LyricsKind::Instrumental
        );
        assert_eq!(classify(Some("纯音乐，请欣赏")), LyricsKind::Instrumental);
        // 繁体与英文的提示行。
        assert_eq!(
            classify(Some("[00:00.00]純音樂，請欣賞")),
            LyricsKind::Instrumental
        );
        assert_eq!(
            classify(Some("[00:00.00]Instrumental")),
            LyricsKind::Instrumental
        );
    }

    #[test]
    fn one_real_lyric_line_keeps_it_out_of_the_instrumental_bucket() {
        assert_eq!(
            classify(Some("[00:00.00]纯音乐，请欣赏\n[00:05.00]我是真的歌词")),
            LyricsKind::Line
        );
    }

    #[test]
    fn kind_names_for_the_view_are_stable() {
        assert_eq!(LyricsKind::Missing.as_str(), "none");
        assert_eq!(LyricsKind::Untimed.as_str(), "untimed");
        assert_eq!(LyricsKind::Line.as_str(), "line");
        assert_eq!(LyricsKind::Word.as_str(), "word");
        assert_eq!(LyricsKind::Instrumental.as_str(), "instrumental");
    }

    #[test]
    fn kind_names_round_trip_through_the_catalog() {
        for kind in [
            LyricsKind::Missing,
            LyricsKind::Untimed,
            LyricsKind::Line,
            LyricsKind::Word,
            LyricsKind::Instrumental,
        ] {
            assert_eq!(kind.as_str().parse::<LyricsKind>(), Ok(kind));
        }
        assert!("singalong".parse::<LyricsKind>().is_err());
    }
}
