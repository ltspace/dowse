use tauri::{Emitter, LogicalSize, PhysicalPosition, PhysicalSize, WebviewWindow};

use crate::config::AppConfig;

/// 与 `tauri.conf.json` 的 `minWidth` / `minHeight` 对齐的逻辑尺寸下限。
pub const MIN_WINDOW_WIDTH: u32 = 640;
pub const MIN_WINDOW_HEIGHT: u32 = 420;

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
        eprintln!("圆角裁切：拿不到 HWND，跳过");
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
        eprintln!(
            "圆角裁切：DwmSetWindowAttribute 返回 HRESULT 0x{hr:x}，可能是系统版本太老（Win10 v20H1 以前没有这个属性）"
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
    window.set_position(pos)
}

/// 切换最大化 / 还原，返回切换后的最大化状态。
pub fn toggle_maximize(window: &WebviewWindow) -> tauri::Result<bool> {
    if window.is_maximized()? {
        window.unmaximize()?;
        Ok(false)
    } else {
        window.maximize()?;
        Ok(true)
    }
}

/// 呼出：未最大化时定位到居中偏上、显示、抢焦点，再广播一个事件给前端——
/// 前端监听它来做"输入框自动聚焦、上次查询词全选"（设计文档的交互规则）。
pub fn show_window(window: &WebviewWindow) {
    if !window.is_maximized().unwrap_or(false) {
        let _ = position_upper_center(window);
    }
    let _ = window.show();
    let _ = window.set_focus();
    let _ = window.emit("dowse://shown", ());
}

pub fn hide_window(window: &WebviewWindow) {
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
}
