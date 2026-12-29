use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, Window,
};

use crate::config::{AppConfig, ConfigState};

/// 与 `tauri.conf.json` 的 `minWidth` / `minHeight` 对齐的逻辑尺寸下限。
pub const MIN_WINDOW_WIDTH: u32 = 640;
pub const MIN_WINDOW_HEIGHT: u32 = 420;
const MOVE_DEBOUNCE: Duration = Duration::from_millis(300);

/// 跟踪窗口移动来源与单飞 OS 防抖线程持久化状态，避免把启动/呼出/最大化还原的程序定位
/// 误记成用户拖拽，也绝不在高频 `WM_MOVE` 期间向 Tokio 异步池投递同步 `sleep` 任务。
#[derive(Default)]
pub struct WindowPositionTracker {
    inner: Mutex<MoveTrackState>,
    flusher_running: AtomicBool,
}

#[derive(Default)]
struct MoveTrackState {
    ignore_target: Option<(PhysicalPosition<i32>, Instant)>,
    suppress_until: Option<Instant>,
    pending_pos: Option<(i32, i32)>,
    last_moved_at: Option<Instant>,
    generation: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum DebouncePoll {
    Wait(Duration),
    Ready((i32, i32)),
    Idle,
}

impl WindowPositionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn mark_programmatic_target(&self, target: PhysicalPosition<i32>, now: Instant) {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        guard.ignore_target = Some((target, now));
    }

    fn suppress_for(&self, duration: Duration, now: Instant) {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        guard.suppress_until = Some(now + duration);
    }

    fn should_ignore_move(&self, pos: PhysicalPosition<i32>, now: Instant) -> bool {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        if let Some(until) = guard.suppress_until {
            if now < until {
                return true;
            }
            guard.suppress_until = None;
        }
        if let Some((target, at)) = guard.ignore_target {
            if now.saturating_duration_since(at) < Duration::from_millis(900) {
                if (pos.x - target.x).abs() <= 4 && (pos.y - target.y).abs() <= 4 {
                    return true;
                }
            } else {
                guard.ignore_target = None;
            }
        }
        false
    }

    fn record_user_move(&self, pos: PhysicalPosition<i32>, now: Instant) -> u64 {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        guard.generation = guard.generation.wrapping_add(1);
        guard.pending_pos = Some((pos.x, pos.y));
        guard.last_moved_at = Some(now);
        guard.generation
    }

    fn try_acquire_flusher(&self) -> bool {
        self.flusher_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn release_flusher_or_reacquire_if_pending(&self) -> bool {
        self.flusher_running.store(false, Ordering::Release);
        let has_pending = self
            .inner
            .lock()
            .expect("window position mutex poisoned")
            .pending_pos
            .is_some();
        has_pending && self.try_acquire_flusher()
    }

    fn poll_debounce(&self, debounce: Duration, now: Instant) -> DebouncePoll {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        match (guard.pending_pos, guard.last_moved_at) {
            (Some(pos), Some(at)) => {
                let elapsed = now.saturating_duration_since(at);
                if elapsed >= debounce {
                    guard.pending_pos = None;
                    guard.last_moved_at = None;
                    DebouncePoll::Ready(pos)
                } else {
                    DebouncePoll::Wait(debounce - elapsed)
                }
            }
            _ => {
                guard.pending_pos = None;
                guard.last_moved_at = None;
                DebouncePoll::Idle
            }
        }
    }

    #[cfg(test)]
    fn take_pending_if_ticket(&self, ticket: u64) -> Option<(i32, i32)> {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        if guard.generation == ticket {
            guard.last_moved_at = None;
            guard.pending_pos.take()
        } else {
            None
        }
    }

    fn take_any_pending(&self) -> Option<(i32, i32)> {
        let mut guard = self.inner.lock().expect("window position mutex poisoned");
        guard.generation = guard.generation.wrapping_add(1);
        guard.last_moved_at = None;
        guard.pending_pos.take()
    }

    pub fn cancel_pending(&self) {
        let _ = self.take_any_pending();
    }
}

/// Apply native rounded corners to the opaque window.
#[cfg(target_os = "windows")]
pub fn apply_rounded_corners(window: &WebviewWindow) {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: i32 = 2;

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut core::ffi::c_void,
            dw_attribute: u32,
            pv_attribute: *const core::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    let Ok(hwnd) = window.hwnd() else {
        crate::logging::log_warn("window", "圆角裁切：拿不到 HWND，跳过");
        return;
    };

    let preference: i32 = DWMWCP_ROUND;
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd.0,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        )
    };
    if hr != 0 {
        crate::logging::log_warn(
            "window",
            &format!(
                "圆角裁切：DwmSetWindowAttribute 返回 HRESULT 0x{hr:x}，可能是系统版本太老（Win10 v20H1 以前没有这个属性）"
            ),
        );
    }
}

/// 同步窗口的深浅色系统提示（原生菜单、对话框与 DWM 边框深色位），不开启窗口透明。
pub fn apply_window_theme(window: &WebviewWindow, theme: &str) {
    let target = match theme {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    let _ = window.set_theme(target);

    #[cfg(target_os = "windows")]
    if let Some(t) = target {
        const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: *mut core::ffi::c_void,
                dw_attribute: u32,
                pv_attribute: *const core::ffi::c_void,
                cb_attribute: u32,
            ) -> i32;
        }
        if let Ok(hwnd) = window.hwnd() {
            let use_dark: i32 = i32::from(matches!(t, tauri::Theme::Dark));
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd.0,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &use_dark as *const i32 as *const core::ffi::c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
    }
}

/// 应用界面缩放比例（Issue #120）：走 WebView 原生 `set_zoom`，不修改系统 DPI 缩放。
pub fn apply_ui_scale(window: &WebviewWindow, scale: f64) {
    let normalized = crate::config::normalize_ui_scale(scale);
    if let Err(err) = window.set_zoom(normalized) {
        crate::logging::log_warn("window", &format!("设置界面缩放 {normalized} 失败: {err}"));
    }
}

/// 在页面加载完成钩子中重新应用界面缩放，防止 WebView2 导航或刷新后重置为 100%。
pub fn apply_webview_ui_scale<R: tauri::Runtime>(webview: &tauri::Webview<R>, scale: f64) {
    let normalized = crate::config::normalize_ui_scale(scale);
    if let Err(err) = webview.set_zoom(normalized) {
        crate::logging::log_warn("window", &format!("设置界面缩放 {normalized} 失败: {err}"));
    }
}

/// 在工作区范围内计算居中偏上的窗口坐标：
/// - 默认窗口放在屏幕工作区约 22% 高度处；
/// - 用户把窗口拉高后（Issue #64），底部绝不超出工作区下沿（优先保证整窗完整可见）。
fn clamp_upper_center(
    work_pos: PhysicalPosition<i32>,
    work_size: PhysicalSize<u32>,
    win_size: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let max_x = work_pos.x + (work_size.width as i32 - win_size.width as i32).max(0);
    let max_y = work_pos.y + (work_size.height as i32 - win_size.height as i32).max(0);
    let desired_x = work_pos.x + (work_size.width as i32 - win_size.width as i32) / 2;
    let desired_y = work_pos.y + (work_size.height as f64 * 0.22) as i32;

    PhysicalPosition::new(
        desired_x.clamp(work_pos.x, max_x),
        desired_y.clamp(work_pos.y, max_y),
    )
}

/// 启动时恢复上次保存的用户窗口逻辑尺寸，并夹紧到当前显示器工作区内，避免跨显示器
/// 拔插后窗口比屏幕还大。
pub fn restore_saved_size(window: &WebviewWindow, cfg: &AppConfig) {
    let Some((saved_w, saved_h)) = cfg.window_size else {
        return;
    };
    let mut target_w = saved_w.max(MIN_WINDOW_WIDTH);
    let mut target_h = saved_h.max(MIN_WINDOW_HEIGHT);
    if let Ok(Some(monitor)) = window.current_monitor() {
        let scale = monitor.scale_factor().max(0.5);
        let work = monitor.work_area();
        let max_w = ((work.size.width as f64 / scale).floor() as u32).max(MIN_WINDOW_WIDTH);
        let max_h = ((work.size.height as f64 / scale).floor() as u32).max(MIN_WINDOW_HEIGHT);
        target_w = target_w.min(max_w);
        target_h = target_h.min(max_h);
    }
    let _ = window.set_size(LogicalSize::new(target_w as f64, target_h as f64));
}

/// 将已保存的物理窗口坐标校验并夹紧到当前已连接显示器的工作区内（Issue #41）：
/// - 优先匹配包含窗口中心点的显示器工作区；
/// - 若中心点恰好落在工作区边缘外，回退匹配与保存窗口矩形重叠面积 >= 25% 的最大重叠显示器；
/// - 一旦匹配到目标显示器，把 `(x, y)` 夹紧进其 `work_area` 内部，确保搜索栏与整窗绝不跑出屏幕；
/// - 若没有任何已连接显示器满足条件（典型场景：上次停在外接显示器、现已拔除），返回 `None`，
///   由调用方优雅回退至 `position_upper_center`。
pub fn clamp_saved_position_to_monitors(
    saved: PhysicalPosition<i32>,
    win_size: PhysicalSize<u32>,
    work_areas: &[(PhysicalPosition<i32>, PhysicalSize<u32>)],
) -> Option<PhysicalPosition<i32>> {
    if work_areas.is_empty() {
        return None;
    }
    let win_w = (win_size.width as i32).max(1);
    let win_h = (win_size.height as i32).max(1);
    let center_x = saved.x.saturating_add(win_w / 2);
    let center_y = saved.y.saturating_add(win_h / 2);
    let win_area = i64::from(win_w) * i64::from(win_h);

    let mut chosen: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)> = None;
    for &(work_pos, work_size) in work_areas {
        if work_size.width == 0 || work_size.height == 0 {
            continue;
        }
        let wx0 = work_pos.x;
        let wy0 = work_pos.y;
        let wx1 = wx0.saturating_add(work_size.width as i32);
        let wy1 = wy0.saturating_add(work_size.height as i32);
        if center_x >= wx0 && center_x < wx1 && center_y >= wy0 && center_y < wy1 {
            chosen = Some((work_pos, work_size));
            break;
        }
    }

    if chosen.is_none() {
        let mut best_overlap: i64 = 0;
        let win_x1 = saved.x.saturating_add(win_w);
        let win_y1 = saved.y.saturating_add(win_h);
        for &(work_pos, work_size) in work_areas {
            if work_size.width == 0 || work_size.height == 0 {
                continue;
            }
            let wx0 = work_pos.x;
            let wy0 = work_pos.y;
            let wx1 = wx0.saturating_add(work_size.width as i32);
            let wy1 = wy0.saturating_add(work_size.height as i32);
            let overlap_w = win_x1.min(wx1) - saved.x.max(wx0);
            let overlap_h = win_y1.min(wy1) - saved.y.max(wy0);
            if overlap_w > 0 && overlap_h > 0 {
                let overlap = i64::from(overlap_w) * i64::from(overlap_h);
                if overlap * 4 >= win_area && overlap > best_overlap {
                    best_overlap = overlap;
                    chosen = Some((work_pos, work_size));
                }
            }
        }
    }

    let (work_pos, work_size) = chosen?;
    let max_x = work_pos.x + (work_size.width as i32 - win_w).max(0);
    let max_y = work_pos.y + (work_size.height as i32 - win_h).max(0);
    Some(PhysicalPosition::new(
        saved.x.clamp(work_pos.x, max_x),
        saved.y.clamp(work_pos.y, max_y),
    ))
}

fn set_window_position_programmatic(
    window: &WebviewWindow,
    pos: PhysicalPosition<i32>,
) -> tauri::Result<()> {
    if let Some(tracker) = window.try_state::<WindowPositionTracker>() {
        tracker.mark_programmatic_target(pos, Instant::now());
    }
    window.set_position(pos)
}

/// 窗口居中偏上——参照 Spotlight/Raycast 的位置习惯，不是正中央。
/// 若窗口当前处于最大化状态则跳过重定位，避免破坏最大化贴边状态。
pub fn position_upper_center(window: &WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized().unwrap_or(false) {
        return Ok(());
    }
    let Some(monitor) = window.current_monitor()? else {
        return Ok(());
    };
    let work = monitor.work_area();
    let win_size = window.outer_size()?;
    let pos = clamp_upper_center(work.position, work.size, win_size);
    set_window_position_programmatic(window, pos)
}

/// 若配置里存有用户上次拖放的窗口坐标且在当前已连接显示器工作区内有效，则恢复到该位置；
/// 否则回退到 `position_upper_center`。
pub fn restore_or_center_position(window: &WebviewWindow) -> tauri::Result<()> {
    if window.is_maximized().unwrap_or(false) {
        return Ok(());
    }
    flush_pending_window_position(window.app_handle());
    let saved = window
        .try_state::<ConfigState>()
        .and_then(|cfg| cfg.get().window_position);
    if let Some((x, y)) = saved
        && let Ok(win_size) = window.outer_size()
        && let Ok(monitors) = window.available_monitors()
    {
        let work_areas: Vec<(PhysicalPosition<i32>, PhysicalSize<u32>)> = monitors
            .into_iter()
            .map(|m| {
                let w = m.work_area();
                (w.position, w.size)
            })
            .collect();
        if let Some(clamped) =
            clamp_saved_position_to_monitors(PhysicalPosition::new(x, y), win_size, &work_areas)
        {
            return set_window_position_programmatic(window, clamped);
        }
    }
    position_upper_center(window)
}

/// 重置已保存的自定义窗口坐标，并将当前窗口移回居中偏上默认位置。
pub fn reset_window_position(window: &WebviewWindow) -> Result<(), String> {
    if let Some(tracker) = window.try_state::<WindowPositionTracker>() {
        tracker.cancel_pending();
    }
    if let Some(cfg) = window.try_state::<ConfigState>() {
        cfg.set_window_position(None).map_err(|e| e.to_string())?;
    }
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    }
    position_upper_center(window).map_err(|e| e.to_string())
}

/// 立即把尚未到期的防抖窗口位置刷入 `ConfigState`（在隐藏或再次呼出前调用）。
pub fn flush_pending_window_position(app: &AppHandle) {
    let Some(tracker) = app.try_state::<WindowPositionTracker>() else {
        return;
    };
    if let Some(pos) = tracker.take_any_pending()
        && let Some(cfg) = app.try_state::<ConfigState>()
        && let Err(err) = cfg.set_window_position(Some(pos))
    {
        crate::logging::log_warn("window", &format!("保存窗口位置失败: {err:#}"));
    }
}

/// 处理 `WindowEvent::Moved`：仅在窗口可见、非最大化、非最小化且不属于程序自身定位时，
/// 由单飞（`AtomicBool`）独立 OS 防抖线程等待最后一次移动静默满 300ms 后写入 `config.json`，
/// 同一时刻最多运行 1 条防抖线程，100% 零占用 Tokio 异步工作池。
pub fn handle_window_moved(window: &Window, pos: PhysicalPosition<i32>) {
    if window.label() != "main" {
        return;
    }
    if !window.is_visible().unwrap_or(false)
        || window.is_maximized().unwrap_or(false)
        || window.is_minimized().unwrap_or(false)
    {
        return;
    }
    let Some(tracker) = window.try_state::<WindowPositionTracker>() else {
        return;
    };
    let now = Instant::now();
    if tracker.should_ignore_move(pos, now) {
        return;
    }
    let _ = tracker.record_user_move(pos, now);
    if !tracker.try_acquire_flusher() {
        return;
    }
    let app = window.app_handle().clone();
    let spawn_res = std::thread::Builder::new()
        .name("dowse-winpos-debounce".to_string())
        .spawn(move || {
            let Some(tracker) = app.try_state::<WindowPositionTracker>() else {
                return;
            };
            loop {
                match tracker.poll_debounce(MOVE_DEBOUNCE, Instant::now()) {
                    DebouncePoll::Wait(rem) => {
                        std::thread::sleep(rem);
                        continue;
                    }
                    DebouncePoll::Ready(saved_pos) => {
                        let skip = app.get_webview_window("main").is_some_and(|win| {
                            win.is_maximized().unwrap_or(false)
                                || win.is_minimized().unwrap_or(false)
                        });
                        if !skip
                            && let Some(cfg) = app.try_state::<ConfigState>()
                            && let Err(err) = cfg.set_window_position(Some(saved_pos))
                        {
                            crate::logging::log_warn(
                                "window",
                                &format!("防抖保存窗口位置失败: {err:#}"),
                            );
                        }
                    }
                    DebouncePoll::Idle => {}
                }
                if !tracker.release_flusher_or_reacquire_if_pending() {
                    break;
                }
            }
        });
    if spawn_res.is_err() {
        let _ = tracker.release_flusher_or_reacquire_if_pending();
        tracker.flusher_running.store(false, Ordering::Release);
    }
}

/// 切换最大化 / 还原，返回切换后的最大化状态。
pub fn toggle_maximize(window: &WebviewWindow) -> tauri::Result<bool> {
    if let Some(tracker) = window.try_state::<WindowPositionTracker>() {
        tracker.cancel_pending();
        tracker.suppress_for(Duration::from_millis(400), Instant::now());
    }
    if window.is_maximized()? {
        window.unmaximize()?;
        Ok(false)
    } else {
        window.maximize()?;
        Ok(true)
    }
}

/// 呼出：未最大化时优先恢复用户上次拖放的合法位置（无记录或外接屏已拔除则定位到居中偏上）、
/// 显示、抢焦点，再广播一个事件给前端——前端监听它来做"输入框自动聚焦、上次查询词全选"。
pub fn show_window(window: &WebviewWindow) {
    if !window.is_maximized().unwrap_or(false) {
        let _ = restore_or_center_position(window);
    }
    let _ = window.show();
    let _ = window.set_focus();
    let _ = window.emit("dowse://shown", ());
}

pub fn hide_window(window: &WebviewWindow) {
    flush_pending_window_position(window.app_handle());
    let _ = window.hide();
}

pub fn toggle_window(window: &WebviewWindow) {
    if window.is_visible().unwrap_or(false) {
        hide_window(window);
    } else {
        show_window(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_upper_center_keeps_default_window_at_upper_band() {
        let pos = clamp_upper_center(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1040),
            PhysicalSize::new(860, 560),
        );
        assert_eq!(pos.x, (1920 - 860) / 2);
        assert_eq!(pos.y, (1040.0 * 0.22) as i32);
    }

    #[test]
    fn clamp_upper_center_prevents_tall_resized_window_from_clipping_bottom() {
        let pos = clamp_upper_center(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1040),
            PhysicalSize::new(1400, 960),
        );
        assert_eq!(pos.x, (1920 - 1400) / 2);
        assert_eq!(pos.y, 1040 - 960, "高窗口不能被 22% 起点顶出工作区下沿");
    }

    #[test]
    fn clamp_saved_position_preserves_valid_secondary_monitor_coords() {
        let monitors = [
            (PhysicalPosition::new(0, 0), PhysicalSize::new(1920, 1040)),
            (
                PhysicalPosition::new(-1920, 0),
                PhysicalSize::new(1920, 1040),
            ),
        ];
        let win = PhysicalSize::new(860, 560);
        let pos =
            clamp_saved_position_to_monitors(PhysicalPosition::new(-1500, 180), win, &monitors);
        assert_eq!(pos, Some(PhysicalPosition::new(-1500, 180)));
    }

    #[test]
    fn clamp_saved_position_clamps_partially_off_edge_into_target_work_area() {
        let monitors = [
            (PhysicalPosition::new(0, 0), PhysicalSize::new(1920, 1040)),
            (
                PhysicalPosition::new(1920, 0),
                PhysicalSize::new(2560, 1400),
            ),
        ];
        let win = PhysicalSize::new(860, 560);
        // 拖到了副屏右下角略微越界的位置，中心仍在副屏内 -> 夹紧回副屏工作区内部。
        let pos =
            clamp_saved_position_to_monitors(PhysicalPosition::new(3800, 1100), win, &monitors);
        assert_eq!(
            pos,
            Some(PhysicalPosition::new(1920 + 2560 - 860, 1400 - 560))
        );
    }

    #[test]
    fn clamp_saved_position_returns_none_when_external_monitor_unplugged() {
        let only_primary = [(PhysicalPosition::new(0, 0), PhysicalSize::new(1920, 1040))];
        let win = PhysicalSize::new(860, 560);

        // 完全落在已拔除左侧副屏上。
        assert_eq!(
            clamp_saved_position_to_monitors(PhysicalPosition::new(-1500, 180), win, &only_primary),
            None
        );

        // 仅极窄边缘（< 25% 面积）探入主屏，也视为原显示器已断开，回退居中偏上。
        assert_eq!(
            clamp_saved_position_to_monitors(PhysicalPosition::new(-800, 180), win, &only_primary),
            None
        );
    }

    #[test]
    fn move_tracker_ignores_programmatic_target_but_records_real_drag() {
        let tracker = WindowPositionTracker::new();
        let t0 = Instant::now();
        tracker.mark_programmatic_target(PhysicalPosition::new(530, 228), t0);

        // 程序自身 set_position 触发的同坐标 WM_MOVE 必须忽略。
        assert!(tracker.should_ignore_move(PhysicalPosition::new(530, 228), t0));
        assert!(tracker.should_ignore_move(
            PhysicalPosition::new(532, 229),
            t0 + Duration::from_millis(120)
        ));

        // 用户随即把窗口拖走（偏离目标 > 4px）必须正常记录。
        assert!(!tracker.should_ignore_move(
            PhysicalPosition::new(620, 310),
            t0 + Duration::from_millis(150)
        ));
        let ticket = tracker.record_user_move(
            PhysicalPosition::new(620, 310),
            t0 + Duration::from_millis(150),
        );
        assert_eq!(tracker.take_pending_if_ticket(ticket), Some((620, 310)));
    }

    #[test]
    fn single_flight_debouncer_spawns_once_and_flushes_only_final_position() {
        use std::sync::{Arc, atomic::AtomicUsize};

        let tracker = Arc::new(WindowPositionTracker::new());
        let spawned_threads = Arc::new(AtomicUsize::new(0));
        let flushed = Arc::new(Mutex::new(Vec::new()));
        let debounce = Duration::from_millis(45);

        for step in 1..=50 {
            let _ = tracker.record_user_move(
                PhysicalPosition::new(100 + step, 200 + step),
                Instant::now(),
            );
            if tracker.try_acquire_flusher() {
                spawned_threads.fetch_add(1, Ordering::SeqCst);
                let t = Arc::clone(&tracker);
                let out = Arc::clone(&flushed);
                std::thread::spawn(move || {
                    loop {
                        match t.poll_debounce(debounce, Instant::now()) {
                            DebouncePoll::Wait(rem) => {
                                std::thread::sleep(rem);
                                continue;
                            }
                            DebouncePoll::Ready(pos) => {
                                out.lock().unwrap().push(pos);
                            }
                            DebouncePoll::Idle => {}
                        }
                        if !t.release_flusher_or_reacquire_if_pending() {
                            break;
                        }
                    }
                });
            }
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        while tracker.flusher_running.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "debouncer thread did not exit");
            std::thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(
            spawned_threads.load(Ordering::SeqCst),
            1,
            "rapid WM_MOVE storm must only spawn 1 single-flight OS thread"
        );
        assert_eq!(*flushed.lock().unwrap(), vec![(150, 250)]);
    }
}
