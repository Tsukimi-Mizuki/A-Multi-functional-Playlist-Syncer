//! 本地歌词类型的 SQLite 索引：扫描过的文件与它们的歌词类型、修改时间、大小。
//!
//! 「歌词转逐字」在列出曲库后要先知道每首歌的歌词是逐字、逐行、纯音乐还是没有歌词。
//! 识别一次要读标签、读旁边的 .lrc，对上千首的曲库每次都重做太慢，所以把结论记在这个
//! SQLite 文件里（数据目录下的 `lyrics-index.sqlite`），键是文件路径，值带上文件的修改时间
//! 与大小：只要文件没变就直接用索引，变了就重新识别并覆盖这一行。
//!
//! 索引只是缓存，删掉它不会丢任何数据，下次扫描会重新识别。读写都在
//! `spawn_blocking` 里做（见 `lyrics::batch`），这里用 `Mutex` 串行化同一个连接。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params, params_from_iter};
use thiserror::Error;

use super::kind::LyricsKind;

/// 一次 `IN (...)` 查询里最多绑多少个路径（SQLite 默认变量上限 999，留余量）。
const QUERY_CHUNK: usize = 400;

/// 打开数据库时等锁的上限：被另一个进程占着时不要卡住界面。
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// 文件的时间戳与大小。两者都没变，就认为索引里的歌词类型仍然有效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// 修改时间（距 UNIX 纪元的毫秒数）。
    pub mtime_ms: i64,
    /// 字节数。
    pub size: u64,
}

impl FileStamp {
    /// 从文件元数据取修改时间与大小；拿不到修改时间时返回 `None`（这种文件不缓存）。
    pub fn of(metadata: &std::fs::Metadata) -> Option<Self> {
        let modified = metadata.modified().ok()?;
        let since_epoch = modified.duration_since(UNIX_EPOCH).ok()?;
        Some(Self {
            mtime_ms: i64::try_from(since_epoch.as_millis()).unwrap_or(i64::MAX),
            size: metadata.len(),
        })
    }
}

/// 歌词类型索引的错误。消息是中文前缀 + SQLite 的原因，给运行日志用。
#[derive(Debug, Error)]
pub enum CatalogError {
    /// 建目录或打开数据库失败。
    #[error("无法打开歌词类型索引：{0}")]
    Open(String),
    /// 查询失败。
    #[error("读取歌词类型索引失败：{0}")]
    Read(String),
    /// 写入失败。
    #[error("写入歌词类型索引失败：{0}")]
    Write(String),
}

impl From<rusqlite::Error> for CatalogError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Read(error.to_string())
    }
}

/// 歌词类型索引（SQLite）。
pub struct LyricsCatalog {
    conn: Mutex<Connection>,
}

impl LyricsCatalog {
    /// 打开（必要时创建）索引文件，并保证表存在。
    pub fn open(path: &Path) -> Result<Self, CatalogError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| CatalogError::Open(format!("无法创建数据目录：{error}")))?;
        }
        let conn = Connection::open(path).map_err(|error| CatalogError::Open(error.to_string()))?;
        conn.busy_timeout(BUSY_TIMEOUT)
            .map_err(|error| CatalogError::Open(error.to_string()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS lyrics_kind (
                 path TEXT PRIMARY KEY NOT NULL,
                 mtime_ms INTEGER NOT NULL,
                 size INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 checked_at INTEGER NOT NULL
             );",
        )
        .map_err(|error| CatalogError::Open(error.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 批量取索引里的记录。没记录过的路径不会出现在返回的 map 里；认不出的类型当作没记录。
    pub fn get_many(
        &self,
        paths: &[String],
    ) -> Result<HashMap<String, (FileStamp, LyricsKind)>, CatalogError> {
        let mut found = HashMap::new();
        if paths.is_empty() {
            return Ok(found);
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| CatalogError::Read("索引被上一次失败的写入锁住了".to_owned()))?;
        for chunk in paths.chunks(QUERY_CHUNK) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT path, mtime_ms, size, kind FROM lyrics_kind WHERE path IN ({placeholders})"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(|error| CatalogError::Read(error.to_string()))?;
            for row in rows {
                let (path, mtime_ms, size, kind) = row?;
                let Some(kind) = kind.parse::<LyricsKind>().ok() else {
                    // 旧版本或手工改过的数据库：忽略这一行，下次扫描会重新写入。
                    continue;
                };
                let size = u64::try_from(size).unwrap_or(0);
                found.insert(path, (FileStamp { mtime_ms, size }, kind));
            }
        }
        Ok(found)
    }

    /// 写入（或覆盖）一批记录。同一次扫描的结果放在一个事务里，要么全写进去要么都不写。
    pub fn upsert(&self, entries: &[(String, FileStamp, LyricsKind)]) -> Result<(), CatalogError> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| CatalogError::Write("索引被上一次失败的写入锁住了".to_owned()))?;
        let write = |error: rusqlite::Error| CatalogError::Write(error.to_string());
        let tx = conn.transaction().map_err(write)?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO lyrics_kind (path, mtime_ms, size, kind, checked_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(path) DO UPDATE SET
                         mtime_ms = excluded.mtime_ms,
                         size = excluded.size,
                         kind = excluded.kind,
                         checked_at = excluded.checked_at",
                )
                .map_err(write)?;
            let checked_at = unix_seconds();
            for (path, stamp, kind) in entries {
                stmt.execute(params![
                    path,
                    stamp.mtime_ms,
                    i64::try_from(stamp.size).unwrap_or(i64::MAX),
                    kind.as_str(),
                    checked_at
                ])
                .map_err(write)?;
            }
        }
        tx.commit().map_err(write)
    }
}

/// 当前时间（Unix 秒），只用来记录这一行什么时候写的。
fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn catalog(root: &TempDir) -> LyricsCatalog {
        LyricsCatalog::open(&root.path().join("data").join("lyrics-index.sqlite")).unwrap()
    }

    #[test]
    fn unknown_paths_are_absent() {
        let root = TempDir::new();
        let catalog = catalog(&root);
        let found = catalog.get_many(&["D:\\Music\\a.flac".to_owned()]).unwrap();
        assert!(found.is_empty());
        // 空输入不查也不报错。
        assert!(catalog.get_many(&[]).unwrap().is_empty());
    }

    #[test]
    fn entries_round_trip_with_their_stamp() {
        let root = TempDir::new();
        let catalog = catalog(&root);
        let stamp = FileStamp {
            mtime_ms: 1_764_000_000_123,
            size: 4_321,
        };
        catalog
            .upsert(&[
                ("D:\\Music\\a.flac".to_owned(), stamp, LyricsKind::Word),
                (
                    "D:\\Music\\b.mp3".to_owned(),
                    FileStamp {
                        mtime_ms: 7,
                        size: 8,
                    },
                    LyricsKind::Instrumental,
                ),
            ])
            .unwrap();

        let found = catalog
            .get_many(&[
                "D:\\Music\\a.flac".to_owned(),
                "D:\\Music\\b.mp3".to_owned(),
                "D:\\Music\\c.mp3".to_owned(),
            ])
            .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found["D:\\Music\\a.flac"], (stamp, LyricsKind::Word));
        assert_eq!(
            found["D:\\Music\\b.mp3"].1,
            LyricsKind::Instrumental,
            "类型要原样存回来"
        );
    }

    #[test]
    fn later_scans_replace_the_stale_row() {
        let root = TempDir::new();
        let catalog = catalog(&root);
        let path = "D:\\Music\\a.flac".to_owned();
        catalog
            .upsert(&[(
                path.clone(),
                FileStamp {
                    mtime_ms: 1,
                    size: 2,
                },
                LyricsKind::Line,
            )])
            .unwrap();
        let newer = FileStamp {
            mtime_ms: 3,
            size: 4,
        };
        catalog
            .upsert(&[(path.clone(), newer, LyricsKind::Word)])
            .unwrap();
        let found = catalog.get_many(&[path]).unwrap();
        assert_eq!(found.values().next().unwrap(), &(newer, LyricsKind::Word));
    }

    #[test]
    fn unrecognised_kind_values_are_ignored() {
        let root = TempDir::new();
        let catalog = catalog(&root);
        {
            // 模拟旧版本写的、现在认不出的类型。
            let conn = catalog.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO lyrics_kind (path, mtime_ms, size, kind, checked_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params!["D:\\Music\\a.flac", 1, 2, "singalong", 0],
            )
            .unwrap();
        }
        assert!(
            catalog
                .get_many(&["D:\\Music\\a.flac".to_owned()])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn open_creates_the_data_directory() {
        let root = TempDir::new();
        let nested = root.path().join("deep").join("data");
        assert!(!nested.exists());
        let _ = LyricsCatalog::open(&nested.join("lyrics-index.sqlite")).unwrap();
        assert!(nested.join("lyrics-index.sqlite").is_file());
    }

    #[test]
    fn stamps_follow_the_file_metadata() {
        let root = TempDir::new();
        let file = root.path().join("a.flac");
        std::fs::write(&file, b"1234").unwrap();
        let metadata = std::fs::metadata(&file).unwrap();
        let stamp = FileStamp::of(&metadata).unwrap();
        assert_eq!(stamp.size, 4);
        assert!(stamp.mtime_ms > 0);
    }
}
