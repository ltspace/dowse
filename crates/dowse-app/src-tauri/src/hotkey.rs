//! 全局快捷键跟键盘布局的换算。
//!
//! 前端捕获到的是**物理键位**（`KeyboardEvent.code`，如 `Backquote`），而 Windows 的
//! `RegisterHotKey` 认的是**虚拟键**，由布局决定；底层库 `global-hotkey` 却按美式布局
//! 写死了"键位 → 虚拟键"。在法语键盘上 `Backquote` 这个键位（`²`）是 `VK_OEM_7`，库里
//! 注册的却是 `VK_OEM_3`（`ù`），于是按下去没反应。
//!
//! 这里先查出该键位在当前布局下的虚拟键，再换成库里会注册出同一个虚拟键的那个
//! `Code`。配置文件里存的始终是物理键位，换布局后重启即可。

use std::collections::HashMap;

use tauri_plugin_global_shortcut::{Code, Shortcut};

/// `(键位, 扫描码, 该键位在美式布局下的虚拟键)`。第三列就是 `global-hotkey` 写死的映射。
#[rustfmt::skip]
const KEYS: &[(Code, u32, u32)] = &[
    (Code::Backquote, 0x29, 0xC0),
    (Code::Digit1, 0x02, 0x31), (Code::Digit2, 0x03, 0x32), (Code::Digit3, 0x04, 0x33),
    (Code::Digit4, 0x05, 0x34), (Code::Digit5, 0x06, 0x35), (Code::Digit6, 0x07, 0x36),
    (Code::Digit7, 0x08, 0x37), (Code::Digit8, 0x09, 0x38), (Code::Digit9, 0x0A, 0x39),
    (Code::Digit0, 0x0B, 0x30), (Code::Minus, 0x0C, 0xBD), (Code::Equal, 0x0D, 0xBB),
    (Code::KeyQ, 0x10, 0x51), (Code::KeyW, 0x11, 0x57), (Code::KeyE, 0x12, 0x45),
    (Code::KeyR, 0x13, 0x52), (Code::KeyT, 0x14, 0x54), (Code::KeyY, 0x15, 0x59),
    (Code::KeyU, 0x16, 0x55), (Code::KeyI, 0x17, 0x49), (Code::KeyO, 0x18, 0x4F),
    (Code::KeyP, 0x19, 0x50), (Code::BracketLeft, 0x1A, 0xDB), (Code::BracketRight, 0x1B, 0xDD),
    (Code::KeyA, 0x1E, 0x41), (Code::KeyS, 0x1F, 0x53), (Code::KeyD, 0x20, 0x44),
    (Code::KeyF, 0x21, 0x46), (Code::KeyG, 0x22, 0x47), (Code::KeyH, 0x23, 0x48),
    (Code::KeyJ, 0x24, 0x4A), (Code::KeyK, 0x25, 0x4B), (Code::KeyL, 0x26, 0x4C),
    (Code::Semicolon, 0x27, 0xBA), (Code::Quote, 0x28, 0xDE), (Code::Backslash, 0x2B, 0xDC),
    (Code::KeyZ, 0x2C, 0x5A), (Code::KeyX, 0x2D, 0x58), (Code::KeyC, 0x2E, 0x43),
    (Code::KeyV, 0x2F, 0x56), (Code::KeyB, 0x30, 0x42), (Code::KeyN, 0x31, 0x4E),
    (Code::KeyM, 0x32, 0x4D), (Code::Comma, 0x33, 0xBC), (Code::Period, 0x34, 0xBE),
    (Code::Slash, 0x35, 0xBF),
];

/// 键位换成库里注册出同一虚拟键的 `Code`。不受布局影响的键（F1、方向键等）原样返回；
/// 当前布局给出的虚拟键在库里没有对应项（如法语键盘的 `!`）时返回 `None`。
fn resolve_code(code: Code, vk_of_scancode: impl Fn(u32) -> u32) -> Option<Code> {
    let Some(&(_, scancode, _)) = KEYS.iter().find(|(c, ..)| *c == code) else {
        return Some(code);
    };
    let vk = vk_of_scancode(scancode);
    if vk == 0 {
        return Some(code);
    }
    KEYS.iter()
        .find(|(_, _, us_vk)| *us_vk == vk)
        .map(|(c, ..)| *c)
}

/// 把按物理键位表达的快捷键换成当前布局下实际该注册的快捷键。
pub fn resolve(physical: Shortcut) -> Option<Shortcut> {
    let code = resolve_code(physical.key, layout::vk_of_scancode)?;
    Some(Shortcut::new(Some(physical.mods), code))
}

/// 当前布局下各键位的键帽字符（`"Backquote"` → `"²"`），给前端展示用。
/// 数字键不列：法语等布局的数字行默认打出的是符号，显示数字更好认。
pub fn key_labels() -> HashMap<String, String> {
    KEYS.iter()
        .filter(|(code, ..)| !code.to_string().starts_with("Digit"))
        .filter_map(|&(code, scancode, _)| {
            let label = layout::char_of_vk(layout::vk_of_scancode(scancode))?;
            Some((code.to_string(), label.to_uppercase().collect()))
        })
        .collect()
}

#[cfg(windows)]
mod layout {
    use std::sync::OnceLock;

    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, HKL, MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW,
    };

    /// 布局是按线程记的：统一以首次调用的线程（`run()` 里的主线程）为准，
    /// 避免后台线程查到另一套布局。
    fn current() -> HKL {
        static MAIN_THREAD: OnceLock<u32> = OnceLock::new();
        let thread = *MAIN_THREAD.get_or_init(|| unsafe { GetCurrentThreadId() });
        unsafe { GetKeyboardLayout(thread) }
    }

    pub fn vk_of_scancode(scancode: u32) -> u32 {
        unsafe { MapVirtualKeyExW(scancode, MAPVK_VSC_TO_VK_EX, Some(current())) }
    }

    pub fn char_of_vk(vk: u32) -> Option<char> {
        // 最高位标记死键（如 `^`），低 16 位才是字符。
        let raw = unsafe { MapVirtualKeyExW(vk, MAPVK_VK_TO_CHAR, Some(current())) } & 0xFFFF;
        char::from_u32(raw).filter(|c| !c.is_control() && !c.is_whitespace())
    }
}

#[cfg(not(windows))]
mod layout {
    pub fn vk_of_scancode(_scancode: u32) -> u32 {
        0
    }

    pub fn char_of_vk(_vk: u32) -> Option<char> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us(scancode: u32) -> u32 {
        KEYS.iter().find(|(_, s, _)| *s == scancode).unwrap().2
    }

    /// 法语 AZERTY 跟美式布局不同的几个键位（取自 kbdfr）。
    fn french(scancode: u32) -> u32 {
        match scancode {
            0x29 => 0xDE, // ²
            0x28 => 0xC0, // ù
            0x10 => 0x41, // A
            0x1E => 0x51, // Q
            0x35 => 0xDF, // !，VK_OEM_8
            other => us(other),
        }
    }

    #[test]
    fn us_layout_leaves_every_key_unchanged() {
        for &(code, ..) in KEYS {
            assert_eq!(resolve_code(code, us), Some(code));
        }
    }

    #[test]
    fn french_layout_registers_the_key_actually_pressed() {
        // 库把 Quote 注册成 VK_OEM_7，正是法语键盘上的 ²。
        assert_eq!(resolve_code(Code::Backquote, french), Some(Code::Quote));
        assert_eq!(resolve_code(Code::Quote, french), Some(Code::Backquote));
        assert_eq!(resolve_code(Code::KeyQ, french), Some(Code::KeyA));
        assert_eq!(resolve_code(Code::Slash, french), None);
        assert_eq!(resolve_code(Code::F9, french), Some(Code::F9));
    }

    #[cfg(windows)]
    #[test]
    fn labels_follow_the_current_layout() {
        let labels = key_labels();
        assert!(labels.contains_key("KeyE"), "{labels:?}");
        assert!(!labels.contains_key("Digit1"));
    }
}
