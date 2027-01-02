//! 视频内嵌字幕抽取：MKV / WebM（Matroska）和 MP4 / MOV 里的**文本**字幕轨。
//!
//! 只解析容器结构，不解码音视频，也不依赖 ffmpeg。图形字幕（PGS、VobSub）没有
//! 文字，不处理。文件可能有几十 GB，所以全程按偏移跳读：
//! - 没有文本字幕轨的文件只读文件头那几 KB；
//! - MKV 优先用 Cues 索引直接定位字幕块，没有索引才逐簇扫块头；
//! - MP4 用采样表直接定位字幕采样。
//!
//! 所有长度字段都来自不可信的文件内容：分配前一律先跟上限和文件大小比较。

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

/// 能抽内嵌字幕的扩展名。
const SUBTITLE_EXTS: &[&str] = &["mkv", "webm", "mp4", "m4v", "mov"];
/// 单条字幕的字节上限；正常字幕最多几百字节。
const MAX_SAMPLE_BYTES: u64 = 256 * 1024;
/// 单个文件抽出的字幕文本总上限。
pub(crate) const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
/// 索引类结构（Tracks、Cues、采样表）单个的字节上限。
const MAX_TABLE_BYTES: u64 = 64 * 1024 * 1024;
/// 单条 MP4 字幕轨的采样数上限；一部电影通常一两千条。
const MAX_SAMPLES: usize = 1_000_000;
/// 没有字幕索引的 MKV 要逐块扫描，机械盘上可能很慢；超时就保留已读到的部分。
const MAX_SCAN_TIME: Duration = Duration::from_secs(30);
/// 去重时往回看几行：自动生成的滚动字幕会把上一两行再显示一遍。
const REPEAT_WINDOW: usize = 2;

/// 这个扩展名的容器是否会尝试读内嵌字幕。
pub(crate) fn may_have_subtitles(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SUBTITLE_EXTS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// 抽出全部文本字幕轨，轨与轨之间用空行隔开；没有字幕或文件损坏返回空串，
/// 打不开返回 `None`。
pub(crate) fn extract(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut src = Source::new(file, len);
    let mut tracks = Vec::new();
    // 读到一半出错（文件被截断、还在下载）时，已经抽到的部分照样有用。
    let _ = extract_tracks(&mut src, &mut tracks);

    let mut seen = HashSet::new();
    let mut out = String::new();
    for text in tracks.into_iter().map(|t| t.text) {
        if text.is_empty() || !seen.insert(text.clone()) {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&text);
    }
    Some(out)
}

fn extract_tracks<R: Read + Seek>(src: &mut Source<R>, out: &mut Vec<TrackText>) -> io::Result<()> {
    let mut magic = [0u8; 4];
    src.read_at(0, &mut magic)?;
    if magic == [0x1A, 0x45, 0xDF, 0xA3] {
        mkv::extract(src, out)
    } else {
        mp4::extract(src, out)
    }
}

/// 一条字幕轨累积的纯文本。
#[derive(Default)]
struct TrackText {
    text: String,
    recent: VecDeque<String>,
}

impl TrackText {
    fn push(&mut self, cue: &str) {
        for line in cue.lines() {
            let line = strip_markup(line);
            let line = line.trim();
            if line.is_empty() || self.recent.iter().any(|r| r == line) {
                continue;
            }
            if self.text.len() + line.len() >= MAX_TEXT_BYTES {
                return;
            }
            self.text.push_str(line);
            self.text.push('\n');
            if self.recent.len() == REPEAT_WINDOW {
                self.recent.pop_front();
            }
            self.recent.push_back(line.to_owned());
        }
    }
}

/// 去掉 `<i>` 这类标签、`{\an8}` 这类 ASS 样式码，还原常见的 HTML 实体。
/// `<` 后面不像标签（如 `a < b`、`<3`）时原样保留。
fn strip_markup(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find(['<', '{', '&']) {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let skipped = if let Some(tag) = rest.strip_prefix('<') {
            let is_tag = tag.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '/');
            rest.find('>').filter(|_| is_tag).map(|end| (end + 1, ""))
        } else if rest.starts_with("{\\") {
            rest.find('}').map(|end| (end + 1, ""))
        } else {
            [
                ("&amp;", "&"),
                ("&lt;", "<"),
                ("&gt;", ">"),
                ("&nbsp;", " "),
                ("&quot;", "\""),
                ("&#39;", "'"),
                ("&lrm;", ""),
                ("&rlm;", ""),
            ]
            .into_iter()
            .find(|(entity, _)| rest.starts_with(entity))
            .map(|(entity, plain)| (entity.len(), plain))
        };
        let (len, plain) = skipped.unwrap_or((1, &rest[..1]));
        out.push_str(plain);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// 带小缓冲的按偏移读取。容器解析的访问模式是"读十几个字节、跳几十 KB"，
/// `BufReader` 默认每跳一次就重灌一整块，这里只读需要的量。
struct Source<R> {
    inner: R,
    len: u64,
    buf: Vec<u8>,
    buf_start: u64,
}

const READ_AHEAD: usize = 4096;

impl<R: Read + Seek> Source<R> {
    fn new(inner: R, len: u64) -> Self {
        Self {
            inner,
            len,
            buf: Vec::new(),
            buf_start: 0,
        }
    }

    fn read_at(&mut self, pos: u64, out: &mut [u8]) -> io::Result<()> {
        let end = pos
            .checked_add(out.len() as u64)
            .filter(|end| *end <= self.len)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        if out.len() > READ_AHEAD {
            self.inner.seek(SeekFrom::Start(pos))?;
            return self.inner.read_exact(out);
        }
        if pos < self.buf_start || end > self.buf_start + self.buf.len() as u64 {
            let want = (READ_AHEAD as u64).min(self.len - pos);
            self.inner.seek(SeekFrom::Start(pos))?;
            self.buf.clear();
            self.buf_start = pos;
            self.inner.by_ref().take(want).read_to_end(&mut self.buf)?;
            if self.buf.len() < out.len() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        let from = (pos - self.buf_start) as usize;
        out.copy_from_slice(&self.buf[from..from + out.len()]);
        Ok(())
    }

    fn read_vec(&mut self, pos: u64, len: u64, max: u64) -> io::Result<Vec<u8>> {
        if len > max || pos.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut out = vec![0; len as usize];
        self.read_at(pos, &mut out)?;
        Ok(out)
    }
}

fn be_uint(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .take(8)
        .fold(0, |acc, b| (acc << 8) | u64::from(*b))
}

mod mkv {
    use super::*;

    const SEGMENT: u32 = 0x1853_8067;
    const SEEK_HEAD: u32 = 0x114D_9B74;
    const TRACKS: u32 = 0x1654_AE6B;
    const CUES: u32 = 0x1C53_BB6B;
    const CLUSTER: u32 = 0x1F43_B675;
    const BLOCK_GROUP: u32 = 0xA0;
    const BLOCK: u32 = 0xA1;
    const SIMPLE_BLOCK: u32 = 0xA3;
    const SUBTITLE_TRACK: u64 = 0x11;

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Codec {
        Plain,
        Ass,
        /// ffmpeg 写进 WebM 的 `D_WEBVTT/*`：正文前面还有"标识符"和"设置"两行。
        WebmVtt,
    }

    enum Compression {
        None,
        Zlib,
        /// 每帧共同的前缀被剥掉了，要补回去。
        HeaderStripping(Vec<u8>),
    }

    struct Track {
        codec: Codec,
        compression: Compression,
        out: usize,
    }

    struct Element {
        id: u32,
        data: u64,
        /// 数据区结尾；长度未知（直播流常见）时为父元素的结尾。
        end: u64,
        unknown_size: bool,
    }

    /// 读变长整数，返回 (值, 字节数)。`keep_marker` 时保留长度标记位（元素 ID 的写法）。
    fn vint(bytes: &[u8], keep_marker: bool) -> Option<(u64, usize)> {
        let first = *bytes.first()?;
        let len = first.leading_zeros() as usize + 1;
        if len > 8 || bytes.len() < len {
            return None;
        }
        let raw = be_uint(&bytes[..len]);
        let value = if keep_marker {
            raw
        } else {
            raw & ((1u64 << (7 * len)) - 1)
        };
        Some((value, len))
    }

    fn element_at<R: Read + Seek>(
        src: &mut Source<R>,
        pos: u64,
        parent_end: u64,
    ) -> io::Result<Element> {
        let mut head = [0u8; 12];
        let n = parent_end.saturating_sub(pos).min(12) as usize;
        src.read_at(pos, &mut head[..n])?;
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let (id, id_len) = vint(&head[..n], true)
            .filter(|v| v.1 <= 4)
            .ok_or_else(bad)?;
        let (size, size_len) = vint(&head[id_len..n], false).ok_or_else(bad)?;
        let data = pos + (id_len + size_len) as u64;
        let unknown_size = size == (1u64 << (7 * size_len)) - 1;
        let end = if unknown_size {
            parent_end
        } else {
            data.checked_add(size).ok_or_else(bad)?.min(parent_end)
        };
        Ok(Element {
            id: id as u32,
            data,
            end,
            unknown_size,
        })
    }

    /// 遍历一段已读进内存的子元素。
    fn children(mut bytes: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
        std::iter::from_fn(move || {
            let (id, id_len) = vint(bytes, true)?;
            let (size, size_len) = vint(&bytes[id_len..], false)?;
            let start = id_len + size_len;
            let end = start.checked_add(usize::try_from(size).ok()?)?;
            let data = bytes.get(start..end)?;
            bytes = &bytes[end..];
            Some((id as u32, data))
        })
    }

    fn child(bytes: &[u8], id: u32) -> Option<&[u8]> {
        children(bytes).find(|(i, _)| *i == id).map(|(_, d)| d)
    }

    fn codec_of(id: &[u8]) -> Option<Codec> {
        let id = std::str::from_utf8(id).ok()?.trim_end_matches('\0');
        match id {
            "S_TEXT/UTF8" | "S_TEXT/ASCII" | "S_TEXT/WEBVTT" => Some(Codec::Plain),
            "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => Some(Codec::Ass),
            _ if id.starts_with("D_WEBVTT/") && id != "D_WEBVTT/METADATA" => Some(Codec::WebmVtt),
            _ => None,
        }
    }

    /// 返回 `None` 表示用了不支持的编码（加密、bzip2 等），整条轨跳过。
    fn compression_of(entry: &[u8]) -> Option<Compression> {
        let Some(encodings) = child(entry, 0x6D80) else {
            return Some(Compression::None);
        };
        let mut all = children(encodings).filter(|(id, _)| *id == 0x6240);
        let Some((_, encoding)) = all.next() else {
            return Some(Compression::None);
        };
        if all.next().is_some() {
            return None;
        }
        // ContentEncodingScope 的最低位表示压缩了帧内容；只压缩 CodecPrivate 的不影响这里。
        if child(encoding, 0x5032).map_or(1, be_uint) & 1 == 0 {
            return Some(Compression::None);
        }
        let settings = child(encoding, 0x5034)?;
        match child(settings, 0x4254).map_or(0, be_uint) {
            0 => Some(Compression::Zlib),
            3 => Some(Compression::HeaderStripping(
                child(settings, 0x4255).unwrap_or_default().to_vec(),
            )),
            _ => None,
        }
    }

    pub(super) fn extract<R: Read + Seek>(
        src: &mut Source<R>,
        out: &mut Vec<TrackText>,
    ) -> io::Result<()> {
        let len = src.len;
        let ebml = element_at(src, 0, len)?;
        let segment = element_at(src, ebml.end, len)?;
        if segment.id != SEGMENT {
            return Err(io::ErrorKind::InvalidData.into());
        }

        let mut tracks: HashMap<u64, Track> = HashMap::new();
        let mut cues_pos = None;
        let mut first_cluster = None;
        let mut pos = segment.data;
        while pos < segment.end {
            let el = element_at(src, pos, segment.end)?;
            match el.id {
                SEEK_HEAD => {
                    let body = src.read_vec(el.data, el.end - el.data, MAX_SAMPLE_BYTES)?;
                    for (_, seek) in children(&body).filter(|(id, _)| *id == 0x4DBB) {
                        if child(seek, 0x53AB).map(be_uint) == Some(u64::from(CUES)) {
                            cues_pos = child(seek, 0x53AC)
                                .and_then(|p| segment.data.checked_add(be_uint(p)));
                        }
                    }
                }
                TRACKS => {
                    let body = src.read_vec(el.data, el.end - el.data, MAX_TABLE_BYTES)?;
                    for (_, entry) in children(&body).filter(|(id, _)| *id == 0xAE) {
                        if child(entry, 0x83).map(be_uint) != Some(SUBTITLE_TRACK) {
                            continue;
                        }
                        let (Some(number), Some(codec), Some(compression)) = (
                            child(entry, 0xD7).map(be_uint),
                            child(entry, 0x86).and_then(codec_of),
                            compression_of(entry),
                        ) else {
                            continue;
                        };
                        out.push(TrackText::default());
                        tracks.insert(
                            number,
                            Track {
                                codec,
                                compression,
                                out: out.len() - 1,
                            },
                        );
                    }
                    if tracks.is_empty() {
                        return Ok(());
                    }
                }
                CUES => cues_pos = Some(pos),
                CLUSTER => {
                    first_cluster.get_or_insert(pos);
                    // Tracks 按规范在第一个簇之前；簇长度未知时也没法跳过去继续找。
                    if !tracks.is_empty() || el.unknown_size {
                        break;
                    }
                }
                _ => {}
            }
            pos = el.end;
        }
        let Some(first_cluster) = first_cluster.filter(|_| !tracks.is_empty()) else {
            return Ok(());
        };

        // 索引损坏时退回扫描；索引只覆盖了部分字幕轨时，没覆盖到的轨靠扫描补齐。
        let cued = cues_pos
            .and_then(|p| read_cues(src, p, &segment, &tracks).ok())
            .unwrap_or_default();
        let mut covered = HashSet::new();
        for (track, block_pos) in cued {
            let Ok(el) = element_at(src, block_pos, segment.end) else {
                continue;
            };
            if read_block(src, &el, &tracks, &|n| n == track, out).unwrap_or(false) {
                covered.insert(track);
            }
        }
        if covered.len() < tracks.len() {
            let wanted = |n: u64| !covered.contains(&n);
            scan(src, first_cluster, segment.end, &tracks, &wanted, out)?;
        }
        Ok(())
    }

    /// 从 Cues 里取出字幕块的绝对位置，按文件顺序去重。没有相对位置的条目不收，
    /// 对应的轨会走扫描。
    fn read_cues<R: Read + Seek>(
        src: &mut Source<R>,
        pos: u64,
        segment: &Element,
        tracks: &HashMap<u64, Track>,
    ) -> io::Result<BTreeSet<(u64, u64)>> {
        let el = element_at(src, pos, segment.end)?;
        if el.id != CUES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let body = src.read_vec(el.data, el.end - el.data, MAX_TABLE_BYTES)?;
        let mut cluster_data: HashMap<u64, u64> = HashMap::new();
        let mut found = BTreeSet::new();
        for (_, point) in children(&body).filter(|(id, _)| *id == 0xBB) {
            for (_, position) in children(point).filter(|(id, _)| *id == 0xB7) {
                let Some(track) = child(position, 0xF7).map(be_uint) else {
                    continue;
                };
                if !tracks.contains_key(&track) {
                    continue;
                }
                let (Some(cluster), Some(relative)) = (
                    child(position, 0xF1).map(be_uint),
                    child(position, 0xF0).map(be_uint),
                ) else {
                    continue;
                };
                let data = match cluster_data.get(&cluster) {
                    Some(data) => *data,
                    None => {
                        let at = segment.data.saturating_add(cluster);
                        let el = element_at(src, at, segment.end)?;
                        if el.id != CLUSTER {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        cluster_data.insert(cluster, el.data);
                        el.data
                    }
                };
                found.insert((track, data.saturating_add(relative)));
            }
        }
        Ok(found)
    }

    /// 没有索引可用时逐簇走一遍块头，只读字幕块的正文。
    fn scan<R: Read + Seek>(
        src: &mut Source<R>,
        first_cluster: u64,
        end: u64,
        tracks: &HashMap<u64, Track>,
        wanted: &dyn Fn(u64) -> bool,
        out: &mut [TrackText],
    ) -> io::Result<()> {
        let start = Instant::now();
        let mut pos = first_cluster;
        while pos < end && start.elapsed() < MAX_SCAN_TIME {
            let el = element_at(src, pos, end)?;
            // 簇不跳过，直接进入它的子元素：这样长度未知的簇也能正确处理。
            pos = if el.id == CLUSTER { el.data } else { el.end };
            read_block(src, &el, tracks, wanted, out)?;
        }
        Ok(())
    }

    /// `el` 是目标字幕轨的块时把文本追加到对应的轨并返回 `true`。
    fn read_block<R: Read + Seek>(
        src: &mut Source<R>,
        el: &Element,
        tracks: &HashMap<u64, Track>,
        wanted: &dyn Fn(u64) -> bool,
        out: &mut [TrackText],
    ) -> io::Result<bool> {
        let block = match el.id {
            SIMPLE_BLOCK => (el.data, el.end),
            BLOCK_GROUP => {
                let mut pos = el.data;
                loop {
                    if pos >= el.end {
                        return Ok(false);
                    }
                    let inner = element_at(src, pos, el.end)?;
                    if inner.id == BLOCK {
                        break (inner.data, inner.end);
                    }
                    pos = inner.end;
                }
            }
            _ => return Ok(false),
        };
        let mut head = [0u8; 11];
        let n = (block.1 - block.0).min(11) as usize;
        src.read_at(block.0, &mut head[..n])?;
        let Some((number, number_len)) = vint(&head[..n], false) else {
            return Ok(false);
        };
        let Some(track) = tracks.get(&number).filter(|_| wanted(number)) else {
            return Ok(false);
        };
        // 轨号之后是 2 字节时间码和 1 字节标志；字幕块不会用 lacing，用了就不认。
        let header = number_len + 3;
        if n < header || head[header - 1] & 0x06 != 0 {
            return Ok(false);
        }
        let start = block.0 + header as u64;
        let Ok(payload) = src.read_vec(start, block.1 - start, MAX_SAMPLE_BYTES) else {
            return Ok(false);
        };
        let payload = match &track.compression {
            Compression::None => payload,
            Compression::HeaderStripping(prefix) => [prefix.as_slice(), &payload].concat(),
            Compression::Zlib => {
                let mut plain = Vec::new();
                let read = flate2::read::ZlibDecoder::new(payload.as_slice())
                    .take(MAX_SAMPLE_BYTES)
                    .read_to_end(&mut plain);
                if read.is_err() {
                    return Ok(false);
                }
                plain
            }
        };
        let text = String::from_utf8_lossy(&payload);
        let text = text.trim_end_matches('\0');
        match track.codec {
            Codec::Plain => out[track.out].push(text),
            Codec::Ass => out[track.out].push(&ass_text(text)),
            Codec::WebmVtt => out[track.out].push(text.splitn(3, '\n').nth(2).unwrap_or("")),
        }
        Ok(true)
    }

    /// ASS 事件：前 8 个逗号分隔字段是样式和边距，其余才是台词。
    fn ass_text(event: &str) -> String {
        let text = event.splitn(9, ',').nth(8).unwrap_or("");
        // `{\p1}` 之后是矢量绘图坐标，不是文字。
        let drawing = text
            .split("\\p")
            .skip(1)
            .any(|s| s.starts_with(|c: char| ('1'..='9').contains(&c)));
        if drawing {
            return String::new();
        }
        text.replace("\\N", "\n")
            .replace("\\n", "\n")
            .replace("\\h", " ")
    }
}

mod mp4 {
    use super::*;

    /// 一个 box 的 (类型, 数据起点, 结尾)。
    type BoxAt = ([u8; 4], u64, u64);

    fn box_at<R: Read + Seek>(src: &mut Source<R>, pos: u64, parent_end: u64) -> io::Result<BoxAt> {
        let mut head = [0u8; 8];
        src.read_at(pos, &mut head)?;
        let kind = [head[4], head[5], head[6], head[7]];
        let (size, header) = match be_uint(&head[..4]) {
            0 => (parent_end - pos, 8),
            1 => {
                let mut large = [0u8; 8];
                src.read_at(pos + 8, &mut large)?;
                (be_uint(&large), 16)
            }
            n => (n, 8),
        };
        let end = pos.checked_add(size).filter(|end| *end <= parent_end);
        match end {
            Some(end) if size >= header => Ok((kind, pos + header, end)),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn find<R: Read + Seek>(
        src: &mut Source<R>,
        parent: (u64, u64),
        kind: &[u8; 4],
    ) -> io::Result<Option<(u64, u64)>> {
        let mut pos = parent.0;
        while pos + 8 <= parent.1 {
            let (k, data, end) = box_at(src, pos, parent.1)?;
            if &k == kind {
                return Ok(Some((data, end)));
            }
            pos = end;
        }
        Ok(None)
    }

    fn table<R: Read + Seek>(
        src: &mut Source<R>,
        parent: (u64, u64),
        kind: &[u8; 4],
    ) -> io::Result<Option<Vec<u8>>> {
        find(src, parent, kind)?
            .map(|(data, end)| src.read_vec(data, end - data, MAX_TABLE_BYTES))
            .transpose()
    }

    pub(super) fn extract<R: Read + Seek>(
        src: &mut Source<R>,
        out: &mut Vec<TrackText>,
    ) -> io::Result<()> {
        let len = src.len;
        let Some(moov) = find(src, (0, len), b"moov")? else {
            return Ok(());
        };
        let mut pos = moov.0;
        while pos + 8 <= moov.1 {
            let (kind, data, end) = box_at(src, pos, moov.1)?;
            if &kind == b"trak" {
                let mut track = TrackText::default();
                let result = read_track(src, (data, end), &mut track);
                out.push(track);
                result?;
            }
            pos = end;
        }
        Ok(())
    }

    fn read_track<R: Read + Seek>(
        src: &mut Source<R>,
        trak: (u64, u64),
        out: &mut TrackText,
    ) -> io::Result<()> {
        let Some(mdia) = find(src, trak, b"mdia")? else {
            return Ok(());
        };
        let Some(hdlr) = table(src, mdia, b"hdlr")? else {
            return Ok(());
        };
        if !matches!(hdlr.get(8..12), Some(b"sbtl" | b"subt" | b"text")) {
            return Ok(());
        }
        let Some(minf) = find(src, mdia, b"minf")? else {
            return Ok(());
        };
        let Some(stbl) = find(src, minf, b"stbl")? else {
            return Ok(());
        };
        // stsd：版本标志 4 字节 + 条目数 4 字节 + 首条目长度 4 字节，然后是编码名。
        // 编码名为 `text` 的是章节轨，不算字幕。
        let is_vtt = match table(src, stbl, b"stsd")?
            .as_deref()
            .and_then(|b| b.get(12..16))
        {
            Some(b"tx3g") => false,
            Some(b"wvtt") => true,
            _ => return Ok(()),
        };
        for (offset, size) in sample_ranges(src, stbl)? {
            let Ok(sample) = src.read_vec(offset, size, MAX_SAMPLE_BYTES) else {
                continue;
            };
            if is_vtt {
                push_vtt_sample(&sample, out);
            } else {
                push_tx3g_sample(&sample, out);
            }
        }
        Ok(())
    }

    /// 由 stsz / stsc / stco 三张表算出每个采样的 (偏移, 长度)。
    fn sample_ranges<R: Read + Seek>(
        src: &mut Source<R>,
        stbl: (u64, u64),
    ) -> io::Result<Vec<(u64, u64)>> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let u32_at = |b: &[u8], at: usize| b.get(at..at + 4).map(be_uint);

        let stsz = table(src, stbl, b"stsz")?.ok_or_else(bad)?;
        let uniform = u32_at(&stsz, 4).ok_or_else(bad)?;
        let count = u32_at(&stsz, 8).ok_or_else(bad)? as usize;
        let count = count.min(MAX_SAMPLES);
        let (offsets, width) = match table(src, stbl, b"stco")? {
            Some(t) => (t, 4),
            None => (table(src, stbl, b"co64")?.ok_or_else(bad)?, 8),
        };
        let stsc = table(src, stbl, b"stsc")?.ok_or_else(bad)?;
        // (首个块号, 每块采样数)
        let runs: Vec<(u64, u64)> = stsc
            .get(8..)
            .unwrap_or_default()
            .as_chunks::<12>()
            .0
            .iter()
            .map(|r| (be_uint(&r[..4]), be_uint(&r[4..8])))
            .collect();

        let mut ranges = Vec::new();
        let mut run = 0;
        let chunks = offsets.get(8..).unwrap_or_default().chunks_exact(width);
        for (i, chunk) in chunks.enumerate() {
            while runs.get(run + 1).is_some_and(|r| r.0 <= i as u64 + 1) {
                run += 1;
            }
            let mut offset = be_uint(chunk);
            for _ in 0..runs.get(run).ok_or_else(bad)?.1 {
                if ranges.len() >= count {
                    return Ok(ranges);
                }
                let size = if uniform != 0 {
                    uniform
                } else {
                    u32_at(&stsz, 12 + ranges.len() * 4).ok_or_else(bad)?
                };
                // 偏移越界说明表已经不可信；同时挡住 uniform 模式下的超大循环。
                if offset.checked_add(size).is_none_or(|end| end > src.len) {
                    return Ok(ranges);
                }
                ranges.push((offset, size));
                offset += size;
            }
        }
        Ok(ranges)
    }

    /// tx3g：2 字节长度 + 文本（UTF-8，或带 BOM 的 UTF-16），后面的样式 box 忽略。
    fn push_tx3g_sample(sample: &[u8], out: &mut TrackText) {
        let Some(len) = sample.get(..2).map(|b| be_uint(b) as usize) else {
            return;
        };
        let text = &sample[2..sample.len().min(2 + len)];
        if text.starts_with(&[0xFE, 0xFF]) || text.starts_with(&[0xFF, 0xFE]) {
            let encoding = if text[0] == 0xFE {
                encoding_rs::UTF_16BE
            } else {
                encoding_rs::UTF_16LE
            };
            out.push(&encoding.decode(text).0);
        } else {
            out.push(&String::from_utf8_lossy(text).replace('\r', "\n"));
        }
    }

    /// wvtt：采样由 box 组成，台词在 `vttc` 里的 `payl`。
    fn push_vtt_sample(sample: &[u8], out: &mut TrackText) {
        fn boxes(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
            std::iter::from_fn(move || {
                let size = be_uint(bytes.get(..4)?) as usize;
                let body = bytes.get(8..size)?;
                let kind = &bytes[4..8];
                bytes = &bytes[size..];
                Some((kind, body))
            })
        }
        for (_, cue) in boxes(sample).filter(|(kind, _)| *kind == b"vttc") {
            for (_, text) in boxes(cue).filter(|(kind, _)| *kind == b"payl") {
                out.push(&String::from_utf8_lossy(text));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn run(bytes: Vec<u8>) -> Vec<String> {
        let mut src = Source::new(Cursor::new(&bytes), bytes.len() as u64);
        let mut out = Vec::new();
        let _ = extract_tracks(&mut src, &mut out);
        out.into_iter().map(|t| t.text).collect()
    }

    /// 编码一个 EBML 元素，长度固定用 4 字节写法，方便算偏移。
    fn el(id: u32, data: &[u8]) -> Vec<u8> {
        let id_bytes = id.to_be_bytes();
        let skip = id_bytes.iter().take_while(|b| **b == 0).count();
        let mut out = id_bytes[skip..].to_vec();
        out.extend((0x1000_0000u32 | data.len() as u32).to_be_bytes());
        out.extend(data);
        out
    }

    fn block(track: u8, payload: &[u8]) -> Vec<u8> {
        [&[0x80 | track, 0, 0, 0][..], payload].concat()
    }

    fn track(number: u8, kind: u8, codec: &str, extra: &[u8]) -> Vec<u8> {
        let body = [
            el(0xD7, &[number]),
            el(0x83, &[kind]),
            el(0x86, codec.as_bytes()),
            extra.to_vec(),
        ];
        el(0xAE, &body.concat())
    }

    fn mkv(segment: &[Vec<u8>]) -> Vec<u8> {
        [el(0x1A45_DFA3, &[]), el(0x1853_8067, &segment.concat())].concat()
    }

    /// 只有一条字幕的最小 MKV。
    pub(crate) fn mkv_with_subtitle(text: &str) -> Vec<u8> {
        let tracks = track(2, 0x11, "S_TEXT/UTF8", &[]);
        let cluster = el(0xA3, &block(2, text.as_bytes()));
        mkv(&[el(0x1654_AE6B, &tracks), el(0x1F43_B675, &cluster)])
    }

    #[test]
    fn mkv_without_cues_scans_every_text_track() {
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut zlib, "phrase compressée".as_bytes()).unwrap();
        let zlib = zlib.finish().unwrap();
        // ContentEncodings > ContentEncoding > ContentCompression（默认算法 zlib）
        let encoding = el(0x6D80, &el(0x6240, &el(0x5034, &[])));
        let tracks = [
            track(1, 1, "V_VP9", &[]),
            track(2, 0x11, "S_TEXT/UTF8", &[]),
            track(3, 0x11, "S_TEXT/ASS", &[]),
            track(4, 0x11, "S_TEXT/UTF8", &encoding),
            track(5, 0x11, "S_HDMV/PGS", &[]),
            track(6, 0x11, "D_WEBVTT/SUBTITLES", &[]),
        ];
        let cluster = [
            el(0xE7, &[0]),
            el(0xA3, &block(1, b"video bytes")),
            el(0xA0, &el(0xA1, &block(2, b"<i>Bonjour</i> &amp; a < b"))),
            el(
                0xA0,
                &el(
                    0xA1,
                    &block(3, b"0,0,Default,,0,0,0,,{\\an8}Un, deux\\Ntrois"),
                ),
            ),
            el(
                0xA0,
                &el(0xA1, &block(3, b"1,0,D,,0,0,0,,{\\p1}m 0 0 l 9 9")),
            ),
            el(0xA0, &el(0xA1, &block(4, &zlib))),
            el(0xA3, &block(5, b"image")),
            el(0xA3, &block(6, b"id\nline:0\nweb vtt")),
        ];
        let file = mkv(&[
            el(0x1654_AE6B, &tracks.concat()),
            el(0x1F43_B675, &cluster.concat()),
        ]);
        assert_eq!(
            run(file.clone()),
            [
                "Bonjour & a < b\n",
                "Un, deux\ntrois\n",
                "phrase compressée\n",
                "web vtt\n"
            ]
        );
        // 任意位置截断都不能 panic。
        for cut in 0..file.len() {
            run(file[..cut].to_vec());
        }
    }

    #[test]
    fn mkv_cues_are_used_and_uncovered_tracks_are_scanned() {
        let tracks = el(
            0x1654_AE6B,
            &[
                track(2, 0x11, "S_TEXT/UTF8", &[]),
                track(3, 0x11, "S_TEXT/UTF8", &[]),
            ]
            .concat(),
        );
        let skipped = el(0xA3, &block(2, b"absent de l'index"));
        let cluster = el(
            0x1F43_B675,
            &[
                skipped.clone(),
                el(0xA3, &block(2, b"dans l'index")),
                el(0xA3, &block(3, b"autre piste")),
            ]
            .concat(),
        );
        let position = [
            el(0xF7, &[2]),
            el(0xF1, &(tracks.len() as u32).to_be_bytes()),
            el(0xF0, &(skipped.len() as u32).to_be_bytes()),
        ];
        let cues = el(0x1C53_BB6B, &el(0xBB, &el(0xB7, &position.concat())));
        let cues_at = (tracks.len() + cluster.len()) as u32;
        // SeekHead 放前面会挪动偏移，所以先算出它的长度再整体平移。
        let seek_head = |shift: u32| {
            el(
                0x114D_9B74,
                &el(
                    0x4DBB,
                    &[
                        el(0x53AB, &0x1C53_BB6Bu32.to_be_bytes()),
                        el(0x53AC, &(cues_at + shift).to_be_bytes()),
                    ]
                    .concat(),
                ),
            )
        };
        // Cues 里的簇位置也要平移，这里直接把 SeekHead 放在簇之后、Cues 之前。
        let head = seek_head(seek_head(0).len() as u32);
        let file = mkv(&[tracks.clone(), cluster.clone(), head, cues.clone()]);
        // SeekHead 在簇之后读不到：退回扫描，两条轨都完整。
        assert_eq!(
            run(file),
            ["absent de l'index\ndans l'index\n", "autre piste\n"]
        );
        // Cues 在簇之前：第 2 轨只取索引里的块，第 3 轨扫描补齐。
        let position = [
            el(0xF7, &[2]),
            el(0xF1, &((tracks.len() + cues.len()) as u32).to_be_bytes()),
            el(0xF0, &(skipped.len() as u32).to_be_bytes()),
        ];
        let cues = el(0x1C53_BB6B, &el(0xBB, &el(0xB7, &position.concat())));
        assert_eq!(
            run(mkv(&[tracks, cues, cluster])),
            ["dans l'index\n", "autre piste\n"]
        );
    }

    fn bx(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32 + 8).to_be_bytes()[..], kind, data].concat()
    }

    fn mp4(handler: &[u8; 4], codec: &[u8; 4], samples: &[Vec<u8>]) -> Vec<u8> {
        let words = |w: &[u32]| w.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let mdat = bx(b"mdat", &samples.concat());
        let mut sizes = vec![0, 0, samples.len() as u32];
        sizes.extend(samples.iter().map(|s| s.len() as u32));
        let stbl = [
            bx(b"stsd", &[&words(&[0, 1, 16])[..], codec].concat()),
            bx(b"stsz", &words(&sizes)),
            bx(b"stsc", &words(&[0, 1, 1, samples.len() as u32, 1])),
            bx(b"stco", &words(&[0, 1, 8])),
        ];
        let hdlr = bx(b"hdlr", &[&[0; 8][..], handler].concat());
        let mdia = [hdlr, bx(b"minf", &bx(b"stbl", &stbl.concat()))].concat();
        [mdat, bx(b"moov", &bx(b"trak", &bx(b"mdia", &mdia)))].concat()
    }

    #[test]
    fn mp4_reads_tx3g_and_wvtt_but_not_chapters() {
        let tx3g = |s: &str| [&(s.len() as u16).to_be_bytes()[..], s.as_bytes()].concat();
        let samples = [tx3g("Première ligne"), tx3g(""), tx3g("Deuxième")];
        let file = mp4(b"sbtl", b"tx3g", &samples);
        assert_eq!(run(file.clone()), ["Première ligne\nDeuxième\n"]);
        for cut in 0..file.len() {
            run(file[..cut].to_vec());
        }
        assert_eq!(run(mp4(b"text", b"text", &samples)), [""]);

        let vtt = bx(b"vttc", &bx(b"payl", "<v Léa>Salut".as_bytes()));
        assert_eq!(run(mp4(b"text", b"wvtt", &[vtt])), ["Salut\n"]);
    }

    #[test]
    fn rolling_captions_are_not_repeated() {
        let mut track = TrackText::default();
        for cue in ["un", "un\ndeux", "deux\ntrois", "un"] {
            track.push(cue);
        }
        assert_eq!(track.text, "un\ndeux\ntrois\nun\n");
    }
}
