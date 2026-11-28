import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { LocalLyricsKind } from './library'

// 在线匹配（模块 10a）：歌词与标签编辑器、批量修改标签窗口共用的后端命令与类型。
// 全部与 Rust 端（lp-core::online / lp-core::lyrics::batch）的 camelCase DTO 一一对应。

/** 歌词检索来源：主词源（网易云、QQ 音乐，可带回标签与封面）与备用词源（酷狗、LRCLIB，只提供歌词）。 */
export type LyricsSourceKind = 'Netease' | 'QQMusic' | 'Kugou' | 'Lrclib'

/** 主词源（`online_search` 只接受这两个）。 */
export type PrimarySource = 'Netease' | 'QQMusic'

/** 下拉框与状态提示里显示的来源名（与 C# `LyricsSourceKind.ToDisplayLabel` 一致）。 */
export const LYRICS_SOURCE_LABELS: Record<LyricsSourceKind, string> = {
  Netease: '网易云音乐',
  QQMusic: 'QQ 音乐',
  Kugou: '酷狗音乐（仅歌词）',
  Lrclib: 'LRCLIB（仅歌词）',
}

/** 是否为备用词源（只补歌词，不改写标签与封面）。 */
export function isFallbackSource(kind: LyricsSourceKind): boolean {
  return kind === 'Kugou' || kind === 'Lrclib'
}

/** 在线命令失败时 `invoke` 抛出的对象。 */
export interface OnlineCommandError {
  /** `emptyQuery` / `fallbackSource` / `primarySource` / `noFile` / `unknownSong` / `cancelled` / `failed`。 */
  kind: string
  /** 中文说明，可直接展示。 */
  message: string
}

/** 取失败原因文案（后端 `Err` 是 `{ kind, message }`，其他形态兜底）。 */
export function onlineErrorText(raw: unknown, fallback: string): string {
  if (raw && typeof raw === 'object' && 'message' in raw) {
    const message = (raw as { message: unknown }).message
    if (typeof message === 'string' && message.trim() !== '') return message
  }
  if (typeof raw === 'string' && raw.trim() !== '') return raw
  if (raw instanceof Error && raw.message.trim() !== '') return raw.message
  return fallback
}

// ───────────────────────────── 搜索 ─────────────────────────────

/** 本地文件信息，用来给搜索结果打分（编辑器打开了文件才有）。 */
export interface FileContext {
  /** 标签里的标题；留空则用文件名推。 */
  title?: string | null
  artist?: string | null
  album?: string | null
  /** 毫秒，未知为 0。 */
  durationMs: number
  /** 文件路径（标题为空时用文件名推标题 / 默认关键词）。 */
  filePath?: string | null
}

/** 一首在线歌曲（搜索结果的一行）。 */
export interface OnlineSong {
  source: PrimarySource
  /** 来源里的歌曲 ID（网易云是数字 ID，QQ 是 `songmid`）。传给 `onlineLoadResult` 的 `id`。 */
  sourceId: string
  title: string
  /** 歌手，多个用 `/` 连接（显示用）。 */
  artist: string
  /** 各位歌手的名字，一人一项；写标签时用它，名字里带 `/` 的歌手才不会被拆开。不知道边界时为空。 */
  artists: string[]
  album: string
  /** 毫秒，未知为 0。 */
  durationMs: number
  year: number | null
  trackNumber: number | null
  discNumber: number | null
  genre: string | null
  composer: string | null
  coverUrl: string | null
  /** QQ 音乐的数值 song id。 */
  numericSourceId: string | null
  /** 来源名（「网易云音乐」「QQ 音乐」）。 */
  sourceLabel: string
  /** 列表里显示的歌名（空白时是「未知歌曲」）。 */
  displayTitle: string
  /** 「歌手 · 专辑」。 */
  subtitle: string
  /** `m:ss`，未知为 `--:--`。 */
  durationText: string
}

/** 匹配度：四路分值（0-1）与加权总分。 */
export interface MatchScore {
  title: number
  artist: number
  album: number
  duration: number
  total: number
  /** 总分的百分数文本，如「87」。 */
  percent: string
  /** 被直接排除（伴奏 / 纯音乐）。 */
  rejected: boolean
  rejectReason: string | null
  /** 标题与歌手都可信。 */
  confident: boolean
}

export interface OnlineSearchItem {
  song: OnlineSong
  /** 没有 `fileContext` 时为 `null`。 */
  score: MatchScore | null
  /** 总分低于匹配度阈值（界面标注“匹配度较低”）。 */
  belowThreshold: boolean
}

export interface OnlineSearchResponse {
  source: LyricsSourceKind
  /** 实际使用的关键词（请求里留空时由文件名推出）。 */
  query: string
  /** 是否按本地文件打了分；打分时 `items` 已按总分从高到低排序。 */
  scored: boolean
  /** 设置里的匹配度阈值（0.30–1.00）。 */
  threshold: number
  /** 阈值的百分数文本，如「60」。 */
  thresholdPercent: string
  items: OnlineSearchItem[]
}

/**
 * 搜索歌曲（只接受主词源）。带了 `fileContext` 就给结果打分并排序；`query` 留空时用文件名推关键词。
 * 失败抛 `{ kind, message }`：`emptyQuery` / `fallbackSource` / `failed`。
 */
export function onlineSearch(
  source: LyricsSourceKind,
  query: string,
  fileContext?: FileContext | null,
): Promise<OnlineSearchResponse> {
  return invoke<OnlineSearchResponse>('online_search', { source, query, fileContext: fileContext ?? null })
}

// ───────────────────────────── 取详情 ─────────────────────────────

/** 封面（Base64，不带 `data:` 前缀；可直接填进 `write_tags` 的 `coverBase64` / `coverMimeType`）。 */
export interface OnlineCover {
  mimeType: string
  base64: string
  /** 字节数。 */
  size: number
  /** 像素尺寸；认不出时为 null。 */
  width: number | null
  height: number | null
}

export interface LoadedResult {
  /** 详情接口返回的歌曲信息（字段比搜索摘要更全，用它填标签）。 */
  song: OnlineSong
  /** 按偏好选好的歌词（双语优先；逐字不可用时回退逐行）；没有歌词为 `null`。 */
  lyrics: string | null
  /** 歌词格式说明，如「双语逐字歌词」「逐行歌词（该来源无逐字）（该来源无翻译）」。 */
  lyricsLabel: string | null
  /** 请求了逐字但只有逐行。 */
  wordFallback: boolean
  hasWordLyrics: boolean
  hasTranslation: boolean
  lineLyrics: string | null
  wordLyrics: string | null
  bilingualLineLyrics: string | null
  bilingualWordLyrics: string | null
  cover: OnlineCover | null
  /** 与桌面版一致的状态栏文案：「已载入QQ 音乐的标签双语逐字歌词、封面，请确认后保存。」 */
  statusText: string
}

/**
 * 取一首搜索结果的标签、歌词与封面。`id` 是搜索结果的 `sourceId`；`song` 可选地传回搜索结果摘要
 * （不传就从最近搜索的缓存里找，QQ 音乐必须先搜索过）。
 * 失败抛 `{ kind, message }`：`unknownSong` / `primarySource` / `failed`。
 */
export function onlineLoadResult(
  source: LyricsSourceKind,
  id: string,
  wordLyrics: boolean,
  song?: OnlineSong | null,
): Promise<LoadedResult> {
  return invoke<LoadedResult>('online_load_result', { source, id, wordLyrics, song: song ?? null })
}

// ───────────────────────────── 在线标签 ─────────────────────────────

/** 在线标签候选列表里的一行：搜索结果 + 匹配度 + 封面缩略图。 */
export interface TagCandidate extends OnlineSearchItem {
  /** 缩略图地址（https 小图，只用来显示）；没有封面为 null。 */
  thumbnailUrl: string | null
}

export interface TagCandidatesResponse {
  /** 实际使用的关键词（请求里留空时由文件名推出）。 */
  query: string
  /** 是否按本地文件打了分；打分时 `items` 已按总分从高到低排序。 */
  scored: boolean
  threshold: number
  thresholdPercent: string
  /** 网易云与 QQ 音乐的候选合在一起。 */
  items: TagCandidate[]
  /** 搜索失败的来源（「网易云音乐：……」）；另一个来源的结果照常在 `items` 里。 */
  failures: string[]
}

/**
 * 在线标签候选：同一个关键词同时搜网易云与 QQ 音乐，按匹配度排序。只搜索，不取歌词、不下载封面。
 * 两个来源都失败才抛 `{ kind, message }`：`emptyQuery` / `failed`。
 */
export function onlineTagCandidates(query: string, fileContext?: FileContext | null): Promise<TagCandidatesResponse> {
  return invoke<TagCandidatesResponse>('online_tag_candidates', { query, fileContext: fileContext ?? null })
}

export interface CoverSize {
  width: number
  height: number
}

/** 一条候选的封面下载下来是多少像素（后端只读图片开头）；没有封面或认不出来为 null。 */
export function onlineCoverSize(song: OnlineSong): Promise<CoverSize | null> {
  return invoke<CoverSize | null>('online_cover_size', { song })
}

/** 一条候选的标签字段与封面（没有歌词）。 */
export interface LoadedTags {
  song: OnlineSong
  /** 没要封面或没下载到为 null。 */
  cover: OnlineCover | null
}

/** 取一条候选的标签与封面，不取歌词；`cover` 为假时连封面也不下载。 */
export function onlineLoadTags(song: OnlineSong, cover: boolean): Promise<LoadedTags> {
  return invoke<LoadedTags>('online_load_tags', { source: song.source, id: song.sourceId, song, cover })
}

// ───────────────────────────── 备用词源 ─────────────────────────────

export interface FallbackLyrics {
  /** 「酷狗音乐」「LRCLIB」。 */
  sourceLabel: string
  title: string
  artist: string
  album: string
  durationMs: number
  score: MatchScore
  lyrics: string | null
  lyricsLabel: string | null
  hasWordLyrics: boolean
  hasTranslation: boolean
  lineLyrics: string | null
  wordLyrics: string | null
  bilingualLineLyrics: string | null
  bilingualWordLyrics: string | null
  /** 如「已从酷狗音乐载入双语逐字歌词（仅歌词，标签与封面保持当前内容），请确认后保存。」 */
  statusText: string
}

/**
 * 备用词源（`Kugou` / `Lrclib`，只提供歌词）按本地标题、歌手与时长检索一份歌词；没有匹配返回 `null`。
 * 失败抛 `{ kind, message }`：`noFile`（标题为空）/ `primarySource` / `failed`。
 */
export function lyricsSourceFetch(
  source: LyricsSourceKind,
  title: string,
  artist: string,
  durationMs: number,
  options: { album?: string | null; wordLyrics?: boolean } = {},
): Promise<FallbackLyrics | null> {
  return invoke<FallbackLyrics | null>('lyrics_source_fetch', {
    source,
    title,
    artist,
    durationMs,
    album: options.album ?? null,
    wordLyrics: options.wordLyrics ?? false,
  })
}

/** 当前设置里的在线匹配度阈值。 */
export interface MatchThreshold {
  /** 0.30–1.00。 */
  threshold: number
  /** 百分数文本，如「60」。 */
  percent: string
  min: number
  max: number
  default: number
}

export function getMatchThreshold(): Promise<MatchThreshold> {
  return invoke<MatchThreshold>('get_match_threshold')
}

// ───────────────────────────── 批量获取 ─────────────────────────────

/** 来源优先级（与 `settings.json` 里的名字一致）。 */
export type SourcePriority = 'NeteaseFirst' | 'QQMusicFirst' | 'NeteaseOnly' | 'QQMusicOnly'

export interface BatchFile {
  path: string
  name: string
  /** 字节。 */
  size: number
}

export interface BatchScan {
  folder: string
  recursive: boolean
  /** 目录为空白或不存在。 */
  directoryMissing: boolean
  /** 支持的音频文件（`.mp3 .flac .m4a .ogg .wav .aac .wma .opus`），按路径排序。 */
  files: BatchFile[]
}

export interface BatchRequest {
  /** 要处理的文件（取自 `batchScan` 的结果）。 */
  files: string[]
  /** 标签 / 封面来源次序；不传用设置里的值。 */
  tagPriority?: SourcePriority
  /** 歌词来源次序；不传用设置里的值。 */
  lyricsPriority?: SourcePriority
  /** 覆盖已有的标签、封面与歌词（默认 false：只补缺失）。 */
  overwriteExisting?: boolean
  /** 是否获取歌词（默认 true）。 */
  fetchLyrics?: boolean
  /** 优先逐字歌词（默认 false）。 */
  preferWordLyrics?: boolean
}

export type BatchStatus = 'success' | 'skipped' | 'failed'

export interface BatchResult {
  filePath: string
  fileName: string
  status: BatchStatus
  success: boolean
  skipped: boolean
  /** 中文说明，如「已写入标签、封面、双语逐字歌词（歌词来源：酷狗音乐）」「标签、封面与歌词已完整，跳过」。 */
  message: string
  matchedTitle: string | null
  matchedArtist: string | null
  /** 来源名（「网易云音乐」「QQ 音乐」「酷狗音乐」「LRCLIB」）。 */
  sourceLabel: string | null
  /** 写入的歌词格式，如「双语逐字歌词」。 */
  lyricsFormat: string | null
}

/** `batch:progress` 事件的载荷。 */
export interface BatchProgress {
  /** 已处理完的文件数（`finished` 事件才会增加）。 */
  completed: number
  total: number
  /** 这个文件在请求里的下标（去重后）。 */
  index: number
  path: string
  fileName: string
  /** `started`（开始处理）/ `finished`（处理完，`result` 有值）。 */
  stage: 'started' | 'finished'
  result: BatchResult | null
}

export interface BatchSummary {
  /** 请求的文件总数（去重后）。 */
  total: number
  /** 实际处理完的文件数（取消时小于 `total`）。 */
  processed: number
  success: number
  skipped: number
  failed: number
  cancelled: boolean
  /** 已处理文件的结果，按请求顺序。 */
  results: BatchResult[]
}

/** 批量任务失败时抛出的对象：`busy`（已有任务在跑）/ `noFiles`。 */
export interface BatchJobError {
  kind: 'busy' | 'noFiles'
  message: string
}

/** 扫描文件夹里的音频文件。 */
export function batchScan(folder: string, recursive: boolean): Promise<BatchScan> {
  return invoke<BatchScan>('batch_scan', { folder, recursive })
}

/**
 * 批量获取标签、封面与歌词：最多 3 个文件并发，进度走 `batch:progress` 事件，返回时给出汇总
 * （被取消时是已处理的部分）。匹配度阈值取自设置。
 */
export function batchRun(options: BatchRequest): Promise<BatchSummary> {
  return invoke<BatchSummary>('batch_run', { options })
}

/** 取消正在进行的批量任务；没有任务时返回 false。 */
export function batchCancel(): Promise<boolean> {
  return invoke<boolean>('batch_cancel')
}

/** 订阅批量进度；返回取消订阅函数。 */
export function onBatchProgress(handler: (progress: BatchProgress) => void): Promise<UnlistenFn> {
  return listen<BatchProgress>('batch:progress', (event) => handler(event.payload))
}

/* ---- 歌词转逐字（批量修改标签里，对选中的歌或整个清单） ---- */

/** 歌词放在哪里：音频文件里内嵌的，或旁边同名的 `.lrc`。 */
export type WordLyricsTarget = 'embedded' | 'sidecar'

/**
 * 一首歌的结论：`ready` 可以转换（预览）、`converted` 已经换好、`alreadyWord` 本来就是逐字、`noLyrics` 没有歌词或歌词没有时间轴、
 * `noMatch` 没找到这首歌、`noWordLyrics` 在线来源没有它的逐字歌词、`mismatch` 找到的逐字歌词与现有歌词对不上（多半是另一个版本）、
 * `failed` 读写失败。
 */
export type WordLyricsStatus =
  | 'ready'
  | 'converted'
  | 'alreadyWord'
  | 'noLyrics'
  | 'noMatch'
  | 'noWordLyrics'
  | 'mismatch'
  | 'failed'

export interface WordLyricsResult {
  filePath: string
  fileName: string
  status: WordLyricsStatus
  /** 中文说明，如「可以转换：QQ 音乐的逐字歌词与现有歌词对上 42/45 行（歌词文件），保留现有译文」。 */
  message: string
  /** 逐字歌词的来源名。 */
  sourceLabel: string | null
  /** 要写（预览）或已经写了（转换）的地方。 */
  targets: WordLyricsTarget[]
  /** 现有歌词的译文会保留。 */
  keepsTranslation: boolean
}

/** `wordlyrics:progress` 事件的载荷（预览与转换共用）。 */
export interface WordLyricsProgress {
  completed: number
  total: number
  index: number
  path: string
  fileName: string
  stage: 'started' | 'finished'
  result: WordLyricsResult | null
}

export interface WordLyricsSummary {
  total: number
  /** 实际处理完的文件数（取消时小于 `total`）。 */
  processed: number
  /** 可以转换的（预览）。 */
  ready: number
  /** 已经转换的。 */
  converted: number
  /** 不需要或没法转换的。 */
  skipped: number
  failed: number
  cancelled: boolean
  results: WordLyricsResult[]
}

/**
 * 歌词转逐字 · 预览：逐个文件联网核对现有的逐行歌词能不能换成逐字的，**不写任何文件**。
 * 进度走 `wordlyrics:progress` 事件；与批量在线获取共用一个任务槽，用 `batchCancel` 取消。
 */
export function wordLyricsPreview(files: string[]): Promise<WordLyricsSummary> {
  return invoke<WordLyricsSummary>('word_lyrics_preview', { request: { files } })
}

/**
 * 歌词转逐字 · 转换：把预览时算好的逐字歌词写进文件（内嵌的写进音频标签，`.lrc` 里的写回 `.lrc`，原文件备份到 `_backup`），
 * 不再联网。只接受预览结论是 `ready` 的文件。
 */
export function wordLyricsApply(files: string[]): Promise<WordLyricsSummary> {
  return invoke<WordLyricsSummary>('word_lyrics_apply', { request: { files } })
}

/** 订阅歌词转逐字的进度；返回取消订阅函数。 */
export function onWordLyricsProgress(handler: (progress: WordLyricsProgress) => void): Promise<UnlistenFn> {
  return listen<WordLyricsProgress>('wordlyrics:progress', (event) => handler(event.payload))
}

/* ---- 本地歌词类型（「歌词转逐字」先识别曲库，再按类型筛选要处理的歌） ---- */

/** 一首歌现有的歌词类型；`null` 表示读不出来（损坏、没有权限等）。 */
export interface LyricsKindEntry {
  filePath: string
  kind: LocalLyricsKind | null
}

export interface LyricsKindScan {
  total: number
  entries: LyricsKindEntry[]
}

/** `lyrics:kinds:progress` 事件的载荷。 */
export interface LyricsKindProgress {
  completed: number
  total: number
}

/**
 * 识别这些音频文件现有的歌词类型（内嵌歌词优先，没有再看旁边同名的 `.lrc`），并把结论记进数据目录下的歌词类型索引；
 * 文件没改过就直接用上次的结论。只读文件：不联网、不写音频。进度走 `lyrics:kinds:progress` 事件。
 */
export function scanLyricsKinds(files: string[]): Promise<LyricsKindScan> {
  return invoke<LyricsKindScan>('scan_lyrics_kinds', { request: { files } })
}

/** 订阅歌词类型识别的进度；返回取消订阅函数。 */
export function onLyricsKindProgress(handler: (progress: LyricsKindProgress) => void): Promise<UnlistenFn> {
  return listen<LyricsKindProgress>('lyrics:kinds:progress', (event) => handler(event.payload))
}
