//! 歌词解析与匹配：LRC / 增强 LRC / YRC / QRC（3DES 变体）/ KRC，匹配打分与批量匹配。
//!
//! 对应 C# 的 `Core/Lyrics/`（`LyricParser`、`QrcDecryptor`、`QqTripleDes`、`KrcLyricsParser`、
//! `LyricsMatchScorer`、`BatchLyricsService`）。模块 5 只做解析层：
//!
//! - [`parser`]：LRC / 增强 LRC / YRC / QRC 文本的解析、译文合并，以及 `to_plain_lrc` / `to_enhanced_lrc` 序列化；
//! - [`qrc`]：QQ 音乐 QRC 的非标准 3DES 变体 + zlib 解密；
//! - [`krc`]：酷狗 KRC 的 XOR + zlib 解密与解析；
//! - [`service`]：把网易云歌词接口、解析与序列化串起来，给界面预览用。
//!
//! 模块 10 加上：
//!
//! - [`scorer`]：`LyricsMatchScorer`，在线搜索结果与本地歌曲的四路打分；
//! - [`batch`]：`BatchLyricsService`（批量标签 / 封面 / 歌词）、任务编排与在线补全挂钩 `BatchEnricher`。
//!
//! 在线搜索与取词（QQ / 酷狗 / LRCLIB）在 [`crate::online`]。
//!
//! - [`notice`]：联网取回的歌词先去掉平台插入的声明行（「享有本翻译作品的著作权」之类）再呈现 / 写入；
//!   在线来源一律用 [`notice::parse_online`] 解析，不直接调 [`parser::parse`]。

pub mod batch;
pub mod catalog;
pub mod html;
pub mod kind;
pub mod krc;
pub mod models;
pub mod notice;
pub mod parser;
pub mod qrc;
pub mod scorer;
pub mod service;
mod zlib;

pub use catalog::{FileStamp, LyricsCatalog};
pub use kind::LyricsKind;
pub use models::{LyricDocument, LyricLine, LyricWord, RawLyrics};
pub use service::{
    LYRICS_SOURCE_LABEL, LyricsError, LyricsErrorKind, LyricsLookup, LyricsMode, LyricsPreview,
    LyricsPreviewOptions, LyricsService,
};
