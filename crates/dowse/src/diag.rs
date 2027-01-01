//! 轻量级诊断日志格式化与输出工具（零额外三方依赖）。
//!
//! 为 `dowse` 核心库与 `dowse-app` 桌面端提供统一的本地时间戳、级别标签、
//! 对齐组件名及单行化排版，全部写入 `stderr`（不触碰 `stdout`，保障 MCP
//! stdio 协议通道纯净）。

use std::fmt::Display;

/// 日志严重级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// 常规生命周期与状态信息。
    Info,
    /// 可自愈的瞬时冲突、降级或非致命异常。
    Warn,
    /// 需要关注或导致操作失败的错误。
    Error,
}

impl LogLevel {
    /// 固定 5 字符宽度的级别标签，保证多行日志纵列对齐。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

/// 把相对 UTC 的分钟偏移量格式化为 `±HH:MM`（如 `+08:00`、`+00:00`、`-05:00`）。
pub fn format_offset_minutes(offset_minutes: i32) -> String {
    let sign = if offset_minutes >= 0 { '+' } else { '-' };
    let abs = offset_minutes.unsigned_abs();
    let hours = abs / 60;
    let mins = abs % 60;
    format!("{sign}{hours:02}:{mins:02}")
}

#[cfg(windows)]
fn local_timestamp_parts() -> (i32, u32, u32, u32, u32, u32, u32, i32) {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::SystemInformation::GetLocalTime;
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

    const TIME_ZONE_ID_STANDARD: u32 = 1;
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    let mut tzi = TIME_ZONE_INFORMATION::default();
    let tz_state = unsafe { GetTimeZoneInformation(&mut tzi) };
    let extra_bias = match tz_state {
        TIME_ZONE_ID_STANDARD => tzi.StandardBias,
        TIME_ZONE_ID_DAYLIGHT => tzi.DaylightBias,
        _ => 0,
    };
    // Windows Bias 定义为 UTC = local + Bias，因此本地相对 UTC 偏移为 -(Bias + extra_bias)
    let offset_minutes = -(tzi.Bias + extra_bias);
    (
        i32::from(st.wYear),
        u32::from(st.wMonth),
        u32::from(st.wDay),
        u32::from(st.wHour),
        u32::from(st.wMinute),
        u32::from(st.wSecond),
        u32::from(st.wMilliseconds),
        offset_minutes,
    )
}

#[cfg(not(windows))]
fn local_timestamp_parts() -> (i32, u32, u32, u32, u32, u32, u32, i32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (hour, rem) = (rem / 3600, rem % 3600);
    let (min, sec) = (rem / 60, rem % 60);
    let (year, month, day) = civil_from_days(days as i64);
    (
        year as i32,
        month,
        day,
        hour as u32,
        min as u32,
        sec as u32,
        millis,
        0,
    )
}

/// 将自 Unix 纪元（1970-01-01）起的天数换算为 `(year, month, day)`（Howard Hinnant 算法）。
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// 返回格式化的当前本地时间戳：`YYYY-MM-DD HH:MM:SS.mmm ±HH:MM`（非 Windows 平台为 `+00:00`）。
pub fn format_timestamp_now() -> String {
    let (year, month, day, hour, min, sec, millis, offset_minutes) = local_timestamp_parts();
    let offset = format_offset_minutes(offset_minutes);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}.{millis:03} {offset}")
}

/// 使用指定时间戳拼装严格单行的诊断日志字符串。
pub fn format_log_line_with_ts(
    timestamp: &str,
    level: LogLevel,
    component: &str,
    msg: &str,
) -> String {
    let normalized = msg.replace("\r\n", "\n");
    let flat_msg = normalized.trim_end_matches('\n').replace('\n', " | ");
    format!(
        "{timestamp} [{}] [{component:<7}] {flat_msg}",
        level.as_str()
    )
}

/// 使用当前本地时间戳拼装严格单行的诊断日志字符串。
pub fn format_log_line(level: LogLevel, component: &str, msg: &str) -> String {
    let ts = format_timestamp_now();
    format_log_line_with_ts(&ts, level, component, msg)
}

type StderrGuard = fn(&mut dyn FnMut());
static STDERR_GUARD: std::sync::OnceLock<StderrGuard> = std::sync::OnceLock::new();

/// 登记一个包住每次日志输出的函数，让占用着终端当前行的宿主（命令行的进度条）
/// 有机会先把那一行擦掉。只有第一次登记生效。
pub fn set_stderr_guard(guard: StderrGuard) {
    let _ = STDERR_GUARD.set(guard);
}

fn emit(level: LogLevel, component: &str, msg: impl Display) {
    let line = format_log_line(level, component, &msg.to_string());
    let mut write = || eprintln!("{line}");
    match STDERR_GUARD.get() {
        Some(guard) => guard(&mut write),
        None => write(),
    }
}

/// 输出一条 `INFO` 级别诊断日志到 `stderr`。
pub fn log_info(component: &str, msg: impl Display) {
    emit(LogLevel::Info, component, msg);
}

/// 输出一条 `WARN` 级别诊断日志到 `stderr`。
pub fn log_warn(component: &str, msg: impl Display) {
    emit(LogLevel::Warn, component, msg);
}

/// 输出一条 `ERROR` 级别诊断日志到 `stderr`。
pub fn log_error(component: &str, msg: impl Display) {
    emit(LogLevel::Error, component, msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_offset_minutes_handles_positive_zero_and_negative() {
        assert_eq!(format_offset_minutes(480), "+08:00");
        assert_eq!(format_offset_minutes(0), "+00:00");
        assert_eq!(format_offset_minutes(-300), "-05:00");
        assert_eq!(format_offset_minutes(330), "+05:30");
    }

    #[test]
    fn format_log_line_aligns_columns_and_flattens_newlines() {
        let line = format_log_line_with_ts(
            "2026-12-16 15:10:02.123 +08:00",
            LogLevel::Warn,
            "ocr",
            "第一行\r\n第二行\n第三行\n",
        );
        assert_eq!(
            line,
            "2026-12-16 15:10:02.123 +08:00 [WARN ] [ocr    ] 第一行 | 第二行 | 第三行"
        );
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }

    #[test]
    fn format_timestamp_now_produces_expected_length_and_separators() {
        let ts = format_timestamp_now();
        assert_eq!(ts.len(), 30, "unexpected timestamp: {ts}");
        assert!(ts.ends_with(":00") || ts.contains('+') || ts.contains('-'));
    }
}
