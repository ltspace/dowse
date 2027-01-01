//! 耗时命令的进度显示。
//!
//! stderr 是终端时在同一行原地刷新：转轮、计数、百分比、已用 / 剩余时间、当前文件。
//! 由独立线程定时重绘，所以卡在一个大文件或提交阶段时也看得出程序还活着。输出被
//! 重定向时不画这一行，索引类命令改为每千个文件往 stdout 打一行（跟以前一样）。

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dowse::i18n::tr_str;
use dowse::{IndexProgress, IndexStage, display_path};

const REDRAW_INTERVAL: Duration = Duration::from_millis(120);
/// 阶段刚开始时速度还不稳，过了这么久才显示剩余时间。
const ETA_AFTER: Duration = Duration::from_secs(3);
/// 重定向输出时每处理这么多文件打一行（须为核心层回调间隔 50 的整数倍）。
const PLAIN_LINE_EVERY: usize = 1000;
const FALLBACK_COLUMNS: usize = 80;

/// 终端当前行上进度文字的显示宽度，0 表示没有。所有要写终端的地方都先拿这把锁。
static DRAWN: Mutex<usize> = Mutex::new(0);

fn lock_line() -> MutexGuard<'static, usize> {
    DRAWN.lock().unwrap_or_else(|e| e.into_inner())
}

fn erase(drawn: &mut usize) {
    if *drawn > 0 {
        // 用空格覆盖而不是 ANSI 清行，旧版控制台不一定开了转义序列支持。
        eprint!("\r{:width$}\r", "", width = *drawn);
        let _ = std::io::stderr().flush();
        *drawn = 0;
    }
}

/// 擦掉进度行后再执行 `write`，期间不会重绘；进度行由下一次定时重绘补回来。
pub fn print_above(write: &mut dyn FnMut()) {
    let mut drawn = lock_line();
    erase(&mut drawn);
    write();
}

struct State {
    label: &'static str,
    done: usize,
    total: Option<usize>,
    path: PathBuf,
    phase_start: Instant,
}

/// 一条命令的进度显示；drop 时擦掉进度行。
pub struct Progress {
    state: Arc<Mutex<State>>,
    ticker: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Progress {
    pub fn start(label: &'static str) -> Self {
        let state = Arc::new(Mutex::new(State {
            label,
            done: 0,
            total: None,
            path: PathBuf::new(),
            phase_start: Instant::now(),
        }));
        let ticker = std::io::stderr().is_terminal().then(|| {
            // 核心库的警告也写 stderr，不先擦行会接在进度文字后面。
            dowse::diag::set_stderr_guard(print_above);
            let (stop, stopped) = channel();
            let state = state.clone();
            let handle = std::thread::spawn(move || {
                let mut frame = 0;
                while stopped.recv_timeout(REDRAW_INTERVAL) == Err(RecvTimeoutError::Timeout) {
                    let line = {
                        let state = state.lock().unwrap_or_else(|e| e.into_inner());
                        render(&state, state.phase_start.elapsed(), frame, columns())
                    };
                    let mut drawn = lock_line();
                    let width = text_width(&line);
                    eprint!("\r{line}{:pad$}", "", pad = drawn.saturating_sub(width));
                    let _ = std::io::stderr().flush();
                    *drawn = width;
                    frame += 1;
                }
            });
            (stop, handle)
        });
        Self { state, ticker }
    }

    /// 更新计数；换了阶段（`label` 变化）时重新计时。
    pub fn set(&self, label: &'static str, done: usize, total: Option<usize>, path: &Path) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.label != label {
            state.label = label;
            state.phase_start = Instant::now();
        }
        state.done = done;
        state.total = total;
        state.path = path.to_path_buf();
    }

    /// 核心库 [`IndexProgress`] 回调的统一入口。
    pub fn on_index(&self, progress: IndexProgress) {
        let label = match progress.stage {
            IndexStage::Scanning => tr_str("扫描文件"),
            IndexStage::Indexing => tr_str("索引"),
            IndexStage::Committing => tr_str("保存索引"),
            IndexStage::Merging => tr_str("整理索引"),
        };
        self.set(label, progress.processed, progress.total, &progress.path);
        if self.ticker.is_none()
            && progress.stage == IndexStage::Indexing
            && progress.processed > 0
            && progress.processed.is_multiple_of(PLAIN_LINE_EVERY)
        {
            println!("{}", plain_line(progress.processed, progress.total));
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if let Some((stop, handle)) = self.ticker.take() {
            drop(stop);
            let _ = handle.join();
            erase(&mut lock_line());
        }
    }
}

fn plain_line(done: usize, total: Option<usize>) -> String {
    match total {
        Some(total) => tr!("  已处理 {}/{} 个文件…", done, total),
        None => tr!("  已处理 {} 个文件…", done),
    }
}

fn render(state: &State, elapsed: Duration, frame: usize, columns: usize) -> String {
    let spinner = ['|', '/', '-', '\\'][frame % 4];
    let mut line = format!("{spinner} {}", state.label);
    match state.total {
        Some(total) if total > 0 => {
            let percent = state.done.min(total) * 100 / total;
            line += &format!("  {}/{total} ({percent} %)", state.done);
        }
        _ if state.done > 0 => line += &format!("  {}", state.done),
        _ => {}
    }
    line += &format!("  {}", clock(elapsed));
    if let Some(total) = state.total
        && elapsed >= ETA_AFTER
        && (1..total).contains(&state.done)
    {
        let left = elapsed.mul_f64((total - state.done) as f64 / state.done as f64);
        line += &tr!(", 剩余约 {}", clock(left));
    }
    // 写满最后一列会让部分终端自动换行，原地刷新就失效了，所以留一列。
    let columns = columns.saturating_sub(1);
    let path = display_path(&state.path.to_string_lossy());
    let room = columns.saturating_sub(text_width(&line) + 2);
    if !path.is_empty() && room >= 12 {
        line += "  ";
        line += &keep_end(&path, room);
    }
    keep_start(&line, columns)
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// 字符占的列数。宁可高估：低估会折行并留下残影，高估只是少显示几个字。
fn char_width(c: char) -> usize {
    if c.is_control() {
        0
    } else if (c as u32) < 0x1100 {
        1
    } else {
        2
    }
}

fn text_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

fn keep_start(s: &str, columns: usize) -> String {
    let mut width = 0;
    s.chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            width += char_width(*c);
            width <= columns
        })
        .collect()
}

/// 路径太长时保留结尾（文件名），前面用 `...` 代替。
fn keep_end(s: &str, columns: usize) -> String {
    if text_width(s) <= columns {
        return s.to_owned();
    }
    let mut width = 3;
    let mut tail: Vec<char> = s
        .chars()
        .rev()
        .take_while(|c| {
            width += char_width(*c);
            width <= columns
        })
        .collect();
    tail.reverse();
    "...".chars().chain(tail).collect()
}

#[cfg(windows)]
fn columns() -> usize {
    use windows::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE,
    };
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // Git Bash 的 mintty 不是真正的控制台，查不到就用保守的默认宽度。
    let ok = unsafe {
        GetStdHandle(STD_ERROR_HANDLE)
            .is_ok_and(|handle| GetConsoleScreenBufferInfo(handle, &mut info).is_ok())
    };
    let width = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    if ok && width > 1 {
        width as usize
    } else {
        FALLBACK_COLUMNS
    }
}

#[cfg(not(windows))]
fn columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(FALLBACK_COLUMNS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(done: usize, total: Option<usize>, path: &str) -> State {
        State {
            label: "Index",
            done,
            total,
            path: PathBuf::from(path),
            phase_start: Instant::now(),
        }
    }

    #[test]
    fn line_shows_count_percent_and_remaining_time() {
        let s = state(250, Some(1000), "a.txt");
        let line = render(&s, Duration::from_secs(60), 0, 200);
        assert!(
            line.starts_with("| Index  250/1000 (25 %)  01:00"),
            "{line}"
        );
        assert!(line.contains("03:00"), "{line}");
        assert!(line.ends_with("  a.txt"), "{line}");

        let early = render(&s, Duration::from_secs(1), 0, 200);
        assert!(!early.contains(','), "{early}");
        let unknown = render(&state(7, None, ""), Duration::from_secs(9), 1, 200);
        assert_eq!(unknown, "/ Index  7  00:09");
    }

    #[test]
    fn line_never_reaches_the_last_column() {
        let path = r"D:\视频\très long dossier\encore un dossier\文件名称文件名称.mkv";
        for columns in 0..120 {
            let s = state(123_456, Some(1_000_000), path);
            let line = render(&s, Duration::from_secs(4000), 2, columns);
            assert!(
                text_width(&line) <= columns.saturating_sub(1),
                "{columns}: {line}"
            );
        }
        assert_eq!(keep_end(r"D:\aaaa\film.mkv", 11), "...film.mkv");
    }
}
