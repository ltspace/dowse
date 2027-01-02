//! MP3 标签（ID3v2.2 / 2.3 / 2.4，没有时退回 ID3v1）：标题、歌手、专辑、歌词等文字。
//!
//! 只读标签里的文字帧，封面图片和音频数据都跳过去，所以跟文件大小无关。
//! 所有长度都来自不可信的文件内容，读之前一律先跟上限比较。

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

/// 单个文字帧的字节上限，够放很长的歌词。
const MAX_FRAME_BYTES: u64 = 256 * 1024;
/// 整个标签做过"去同步"处理时要先读进内存才能还原；封面大的标签只看开头这一段。
const MAX_UNSYNC_TAG_BYTES: u64 = 1024 * 1024;

/// 收录的文字帧（ID3v2.3 / 2.4 写法）：标题、歌手、专辑、作曲、作词、流派。
const TEXT_FRAMES: &[&[u8]] = &[
    b"TIT1", b"TIT2", b"TIT3", b"TPE1", b"TPE2", b"TPE3", b"TPE4", b"TALB", b"TCOM", b"TEXT",
    b"TCON",
];
/// 同上，ID3v2.2 的三字母写法。
const TEXT_FRAMES_V22: &[&[u8]] = &[
    b"TT1", b"TT2", b"TT3", b"TP1", b"TP2", b"TP3", b"TP4", b"TAL", b"TCM", b"TXT", b"TCO",
];

/// 这个扩展名是否会尝试读标签。
pub(crate) fn may_have_tags(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp3"))
}

/// 标签里的文字，每项一行；没有标签或标签损坏返回已经读到的部分，打不开返回 `None`。
pub(crate) fn extract(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    Some(read_tags(&mut BufReader::with_capacity(4096, file), len))
}

fn read_tags<R: Read + Seek>(src: &mut R, len: u64) -> String {
    let mut lines = Vec::new();
    // 读到一半出错时，已经读到的照样有用。
    let _ = read_id3v2(src, len, &mut lines);
    if lines.is_empty() {
        let _ = read_id3v1(src, len, &mut lines);
    }
    let mut text = String::new();
    for line in lines {
        text.push_str(&line);
        text.push('\n');
    }
    text
}

fn read_id3v2<R: Read + Seek>(src: &mut R, len: u64, lines: &mut Vec<String>) -> io::Result<()> {
    let mut head = [0u8; 10];
    src.seek(SeekFrom::Start(0))?;
    src.read_exact(&mut head)?;
    let version = head[3];
    if &head[..3] != b"ID3" || !(2..=4).contains(&version) {
        return Ok(());
    }
    let size = syncsafe(&head[6..10]).min(len.saturating_sub(10));
    // 2.4 的去同步是逐帧做的，更早的版本是整个标签一起做的。
    if head[5] & 0x80 != 0 && version < 4 {
        let mut tag = Vec::new();
        src.take(size.min(MAX_UNSYNC_TAG_BYTES))
            .read_to_end(&mut tag)?;
        let tag = remove_unsync(&tag);
        let end = tag.len() as u64;
        return read_frames(&mut Cursor::new(tag), 0, end, head[5], version, lines);
    }
    read_frames(src, 10, 10 + size, head[5], version, lines)
}

fn read_frames<R: Read + Seek>(
    src: &mut R,
    mut pos: u64,
    end: u64,
    tag_flags: u8,
    version: u8,
    lines: &mut Vec<String>,
) -> io::Result<()> {
    src.seek(SeekFrom::Start(pos))?;
    if tag_flags & 0x40 != 0 {
        if version == 2 {
            // 2.2 里这一位表示整个标签压缩过，没有公开的格式。
            return Ok(());
        }
        // 扩展头：2.4 的长度把自己也算在内，2.3 不算。
        let mut size = [0u8; 4];
        src.read_exact(&mut size)?;
        pos += if version == 4 {
            syncsafe(&size)
        } else {
            4 + be_uint(&size)
        };
    }
    let (id_len, head_len) = if version == 2 { (3, 6) } else { (4, 10) };
    let wanted = if version == 2 {
        TEXT_FRAMES_V22
    } else {
        TEXT_FRAMES
    };
    while pos + head_len as u64 <= end {
        let mut head = [0u8; 10];
        src.seek(SeekFrom::Start(pos))?;
        src.read_exact(&mut head[..head_len])?;
        let id = &head[..id_len];
        // 帧之后是填充的零。
        if id[0] == 0 {
            break;
        }
        let size = match version {
            2 => be_uint(&head[3..6]),
            4 => syncsafe(&head[4..8]),
            _ => be_uint(&head[4..8]),
        };
        let data = pos + head_len as u64;
        pos = data + size;
        let is_lyrics = matches!(id, b"USLT" | b"ULT");
        if pos > end || size > MAX_FRAME_BYTES || !(is_lyrics || wanted.contains(&id)) {
            continue;
        }
        let mut body = vec![0u8; size as usize];
        src.read_exact(&mut body)?;
        let Some(body) = frame_body(body, head[9], version) else {
            continue;
        };
        let Some((&encoding, text)) = body.split_first() else {
            continue;
        };
        let text = if is_lyrics {
            // 语言（3 字节）和说明之后才是歌词。
            text.get(3..).and_then(|rest| after_nul(rest, encoding))
        } else {
            Some(text)
        };
        let Some(text) = text.and_then(|text| decode(text, encoding)) else {
            continue;
        };
        // 流派可能只是编号，如 "(17)"。
        let is_genre = matches!(id, b"TCON" | b"TCO");
        for line in text.split(['\0', '\r', '\n']).map(str::trim) {
            let useful = !line.is_empty() && !(is_genre && !line.contains(char::is_alphabetic));
            if useful && !lines.iter().any(|known| known == line) {
                lines.push(line.to_owned());
            }
        }
    }
    Ok(())
}

/// 按帧标志还原正文；压缩或加密的帧返回 `None`。
fn frame_body(mut body: Vec<u8>, flags: u8, version: u8) -> Option<Vec<u8>> {
    let (unreadable, grouped, unsync, sized) = match version {
        3 => (0xC0, 0x20, 0, 0),
        4 => (0x0C, 0x40, 0x02, 0x01),
        _ => return Some(body),
    };
    if flags & unreadable != 0 {
        return None;
    }
    let skip = usize::from(flags & grouped != 0) + 4 * usize::from(flags & sized != 0);
    if skip > body.len() {
        return None;
    }
    body.drain(..skip);
    if flags & unsync != 0 {
        body = remove_unsync(&body);
    }
    Some(body)
}

fn read_id3v1<R: Read + Seek>(src: &mut R, len: u64, lines: &mut Vec<String>) -> io::Result<()> {
    let Some(start) = len.checked_sub(128) else {
        return Ok(());
    };
    let mut tag = [0u8; 128];
    src.seek(SeekFrom::Start(start))?;
    src.read_exact(&mut tag)?;
    if &tag[..3] == b"TAG" {
        // 标题、歌手、专辑，各 30 字节，后面补零或空格。
        for field in tag[3..93].as_chunks::<30>().0 {
            let field = field.split(|b| *b == 0).next().unwrap_or_default();
            lines.extend(
                decode(field, 0)
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty()),
            );
        }
    }
    Ok(())
}

/// 去掉第一个以 NUL 结尾的字符串。
fn after_nul(bytes: &[u8], encoding: u8) -> Option<&[u8]> {
    if matches!(encoding, 1 | 2) {
        let at = bytes
            .as_chunks()
            .0
            .iter()
            .position(|pair| *pair == [0, 0])?;
        bytes.get(at * 2 + 2..)
    } else {
        let at = bytes.iter().position(|b| *b == 0)?;
        bytes.get(at + 1..)
    }
}

fn decode(bytes: &[u8], encoding: u8) -> Option<String> {
    let utf16 = |bytes: &[u8], default: &'static encoding_rs::Encoding| {
        // 一帧里有几个值时，每个值前面都可能有自己的 BOM。
        default.decode(bytes).0.replace('\u{FEFF}', "")
    };
    match encoding {
        0 => Some(decode_local(bytes)),
        1 => Some(utf16(bytes, encoding_rs::UTF_16LE)),
        2 => Some(utf16(bytes, encoding_rs::UTF_16BE)),
        3 => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

/// 标准说这是 Latin-1，实际上很多软件写的是本机编码（中文系统上是 GBK）或 UTF-8。
fn decode_local(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => decode_ansi(bytes),
    }
}

#[cfg(windows)]
fn decode_ansi(bytes: &[u8]) -> String {
    use windows::Win32::Globalization::{
        CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
    };
    // 每个字节最多对应一个 UTF-16 单元。
    let mut wide = vec![0u16; bytes.len()];
    let written = unsafe {
        MultiByteToWideChar(
            CP_ACP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        )
    };
    String::from_utf16_lossy(&wide[..usize::try_from(written).unwrap_or(0)])
}

#[cfg(not(windows))]
fn decode_ansi(bytes: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
}

/// 每个 `FF 00` 里的 `00` 都是写入时补上的。
fn remove_unsync(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut after_ff = false;
    for &byte in bytes {
        if !(after_ff && byte == 0) {
            out.push(byte);
        }
        after_ff = byte == 0xFF;
    }
    out
}

fn be_uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |acc, b| (acc << 8) | u64::from(*b))
}

/// 每字节只用低 7 位的整数。
fn syncsafe(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |acc, b| (acc << 7) | u64::from(*b & 0x7F))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn run(file: &[u8]) -> String {
        read_tags(&mut Cursor::new(file), file.len() as u64)
    }

    fn safe(n: usize) -> [u8; 4] {
        [21, 14, 7, 0].map(|shift| (n >> shift) as u8 & 0x7F)
    }

    fn tag(version: u8, flags: u8, frames: &[Vec<u8>]) -> Vec<u8> {
        let mut body = frames.concat();
        body.extend([0; 32]);
        let size = safe(body.len());
        [b"ID3", &[version, 0, flags][..], &size, &body, b"audio"].concat()
    }

    fn frame(version: u8, id: &str, flags: u8, body: &[u8]) -> Vec<u8> {
        let size = match version {
            2 => (body.len() as u32).to_be_bytes()[1..].to_vec(),
            4 => safe(body.len()).to_vec(),
            _ => (body.len() as u32).to_be_bytes().to_vec(),
        };
        let flags: &[u8] = if version == 2 { &[] } else { &[0, flags] };
        [id.as_bytes(), &size, flags, body].concat()
    }

    fn utf16(text: &str) -> Vec<u8> {
        let units = std::iter::once(0xFEFF).chain(text.encode_utf16());
        units.flat_map(u16::to_le_bytes).collect()
    }

    /// 只有标题的最小 MP3。
    pub(crate) fn mp3_with_title(title: &str) -> Vec<u8> {
        tag(
            4,
            0,
            &[frame(4, "TIT2", 0, &[&[3], title.as_bytes()].concat())],
        )
    }

    #[test]
    fn reads_text_frames_of_every_version() {
        let cover = frame(3, "APIC", 0, &vec![0xAB; 300_000]);
        let lyrics = [
            &[1][..],
            b"fra",
            &utf16(""),
            &[0, 0],
            &utf16("Il était\nune fois"),
        ]
        .concat();
        let v23 = tag(
            3,
            0,
            &[
                cover,
                frame(3, "TIT2", 0, &[&[1][..], &utf16("Été indien")].concat()),
                frame(3, "TPE1", 0, b"\0Joe Dassin"),
                frame(3, "TALB", 0x80, b"\0compressed"),
                frame(3, "TCON", 0, b"\0(17)"),
                frame(3, "TLEN", 0, b"\x00270000"),
                frame(3, "USLT", 0, &lyrics),
            ],
        );
        assert_eq!(run(&v23), "Été indien\nJoe Dassin\nIl était\nune fois\n");

        let v22 = tag(2, 0, &[frame(2, "TT2", 0, b"\0Old song")]);
        assert_eq!(run(&v22), "Old song\n");

        // 2.4：几个值用 NUL 隔开，帧前可以有分组字节和长度。
        let sized = [&[7, 0, 0, 0, 9][..], "\u{3}Café".as_bytes()].concat();
        let v24 = tag(
            4,
            0,
            &[
                frame(4, "TPE1", 0, b"\x03Simon\0Garfunkel"),
                frame(4, "TCON", 0, b"\x03Folk"),
                frame(4, "TALB", 0x41, &sized),
            ],
        );
        assert_eq!(run(&v24), "Simon\nGarfunkel\nFolk\nCafé\n");

        // 任意位置截断都不能 panic。
        for file in [v22, v24] {
            for cut in 0..file.len() {
                run(&file[..cut]);
            }
        }
        for cut in (0..v23.len()).step_by(97) {
            run(&v23[..cut]);
        }
    }

    #[test]
    fn undoes_unsynchronisation() {
        // UTF-16 的 BOM 正好是 FF FE，会被写成 FF 00 FE。
        let title = frame(3, "TIT2", 0, &[&[1][..], &utf16("Ÿ")].concat());
        let stored: Vec<u8> = title
            .iter()
            .flat_map(|b| if *b == 0xFF { vec![0xFF, 0] } else { vec![*b] })
            .collect();
        assert_ne!(stored, title);
        assert_eq!(run(&tag(3, 0x80, &[stored])), "Ÿ\n");
    }

    #[test]
    fn falls_back_to_id3v1_and_ignores_other_files() {
        let mut old = b"audio".to_vec();
        old.extend(b"TAG");
        for field in ["Yesterday", "The Beatles", "Help!"] {
            let mut bytes = field.as_bytes().to_vec();
            bytes.resize(30, 0);
            old.extend(bytes);
        }
        old.resize(5 + 128, 0);
        assert_eq!(run(&old), "Yesterday\nThe Beatles\nHelp!\n");
        assert_eq!(run(b"just audio"), "");
        assert_eq!(run(&[0xFF; 4096]), "");
    }
}
