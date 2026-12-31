//! 图片文件判定（[`is_image`]）、OCR 原始输出的清洗（[`clean_cjk_spaces`]/
//! [`dual_form_content`]，去掉 Windows OCR 引擎在中文单字之间插入的空格），
//! 以及 Windows OCR 引擎的薄封装（`engine_impl` 子模块；非 Windows 平台是
//! 返回"不可用"的桩实现，让 dowse 在其他平台上也能正常编译）。

use std::path::Path;
use std::sync::atomic::AtomicBool;

/// 支持 OCR 的图片扩展名（不含点，小写）。见设计文档第三节"索引侧变化"。
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp"];

/// 单张图片体积上限，沿用文本抽取的 20MB 预算（extract.rs::MAX_FILE_BYTES 同值，
/// 两边独立定义是因为图片和文本走的是两条完全不同的管线，没必要为了共享一个常量
/// 硬把 extract.rs 的私有常量拉成 pub(crate)）。
pub(crate) const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// WinRT 解码图片像素前的单边最大像素硬上限（65,535 px）。
pub(crate) const MAX_OCR_IMAGE_DIMENSION: u32 = 65_535;
/// WinRT 解码图片像素前的总像素硬上限（1 亿像素 ≈ 400 MB RGBA）：
/// 既完整覆盖 `2160 × 40000` 超长网页/手机长截图，又在全帧解码前拦截 `65535 × 65535` 图像炸弹。
pub(crate) const MAX_OCR_IMAGE_PIXELS: u64 = 100_000_000;

/// 扫描件 PDF 自动离线 OCR 的最大渲染页数上限：兼顾多页合同/票据的全文召回与后台 CPU 预算。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MAX_SCANNED_PDF_PAGES: u32 = 25;

#[cfg_attr(not(test), allow(dead_code))]
static NEVER_STOP: AtomicBool = AtomicBool::new(false);

/// OCR 任务因收到外部停止信号（`OcrPipeline::stop` / `drain_ocr_queue` 超时）而被中途主动取消。
/// `worker_loop` 据此区分"优雅中断退回 `pending`"与"文件损坏标记 `Failed`"。
#[derive(Debug)]
pub(crate) struct OcrCancelledError;

impl std::fmt::Display for OcrCancelledError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::tr_str("OCR 任务已响应停止信号取消"))
    }
}

impl std::error::Error for OcrCancelledError {}

pub(crate) fn is_ocr_cancelled(err: &anyhow::Error) -> bool {
    err.downcast_ref::<OcrCancelledError>().is_some()
}

/// 在调用 `GetSoftwareBitmap*` 触发底层 WIC 全帧像素分配之前校验图片尺寸头部。
pub(crate) fn validate_ocr_image_dimensions(
    raw_w: u32,
    raw_h: u32,
    oriented_w: u32,
    oriented_h: u32,
) -> anyhow::Result<()> {
    if raw_w == 0 || raw_h == 0 || oriented_w == 0 || oriented_h == 0 {
        anyhow::bail!(tr!(
            "图片像素尺寸非法（存在 0 边长: raw={raw_w}x{raw_h}, oriented={oriented_w}x{oriented_h}）"
        ));
    }
    if raw_w > MAX_OCR_IMAGE_DIMENSION
        || raw_h > MAX_OCR_IMAGE_DIMENSION
        || oriented_w > MAX_OCR_IMAGE_DIMENSION
        || oriented_h > MAX_OCR_IMAGE_DIMENSION
    {
        anyhow::bail!(tr!(
            "图片单边像素超过安全上限 {MAX_OCR_IMAGE_DIMENSION} (raw={raw_w}x{raw_h}, oriented={oriented_w}x{oriented_h})"
        ));
    }
    let raw_pixels = (raw_w as u64) * (raw_h as u64);
    let oriented_pixels = (oriented_w as u64) * (oriented_h as u64);
    if raw_pixels > MAX_OCR_IMAGE_PIXELS || oriented_pixels > MAX_OCR_IMAGE_PIXELS {
        anyhow::bail!(tr!(
            "图片总像素超过安全上限 {MAX_OCR_IMAGE_PIXELS} (raw={raw_w}x{raw_h}, oriented={oriented_w}x{oriented_h})"
        ));
    }
    Ok(())
}

/// 超大图/长截图切片 OCR 的最大切片数上限，防止极端尺寸图片耗尽 CPU/内存。
const MAX_OCR_TILES: usize = 24;
/// 单个 OCR 切片的软边长上限（远低于 WinRT `MaxImageDimension`，兼顾识别精度与内存）。
const OCR_TILE_MAX_SIDE: u32 = 2400;
/// 切片边长下限，避免极端小 `max_dim` 参数造成死循环。
const OCR_TILE_MIN_SIDE: u32 = 512;

/// 单个待识别切片在缩放后（或原始）坐标系下的矩形区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OcrTileRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// 超大图/长截图的缩放与切片规划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OcrTilePlan {
    pub scaled_w: u32,
    pub scaled_h: u32,
    pub needs_scale: bool,
    pub tiles: Vec<OcrTileRect>,
}

fn axis_tile_spans(len: u32, tile_size: u32, step: u32) -> Vec<(u32, u32)> {
    if len <= tile_size {
        return vec![(0, len.max(1))];
    }
    let mut spans = Vec::new();
    let mut pos = 0u32;
    loop {
        if pos.saturating_add(tile_size) >= len {
            let start = len.saturating_sub(tile_size);
            if spans.last().is_none_or(|&(prev, _)| prev != start) {
                spans.push((start, len - start));
            }
            break;
        }
        spans.push((pos, tile_size));
        pos = pos.saturating_add(step.max(1));
    }
    spans
}

fn ceil_tile_count(len: u32, tile_size: u32, step: u32) -> usize {
    if len <= tile_size {
        1
    } else {
        ((len - tile_size - 1) / step.max(1)) as usize + 2
    }
}

/// 根据图片尺寸和 `OcrEngine::MaxImageDimension` 生成切片规划：
/// - 若宽高均不超过 `max_dim`，走单图快速路径（`needs_scale = false`，1 个切片）；
/// - 否则优先保持 1:1 分辨率按重叠条带/网格切片（如 `2160 × 20630` 长截图）；
/// - 仅当 1:1 网格切片数超过 `MAX_OCR_TILES` 时才按单轴闭式上界二分缩小到不超过 `MAX_OCR_TILES`，
///   并在生成切片前施加最终硬夹紧兜底，保证对 `0..=u32::MAX` 的任意输入恒满足 `tiles.len() <= MAX_OCR_TILES`。
pub(crate) fn plan_ocr_tiles(width: u32, height: u32, max_dim: u32) -> OcrTilePlan {
    let w = width.max(1);
    let h = height.max(1);
    let eff_max = max_dim.max(OCR_TILE_MIN_SIDE);
    if w <= eff_max && h <= eff_max {
        return OcrTilePlan {
            scaled_w: w,
            scaled_h: h,
            needs_scale: false,
            tiles: vec![OcrTileRect { x: 0, y: 0, w, h }],
        };
    }

    let tile_max = eff_max.clamp(OCR_TILE_MIN_SIDE, OCR_TILE_MAX_SIDE);
    let overlap = (tile_max / 12).clamp(96, 192);
    let step = tile_max.saturating_sub(overlap).max(1);

    let mut scaled_w = w;
    let mut scaled_h = h;
    let unscaled_tiles =
        ceil_tile_count(w, tile_max, step).saturating_mul(ceil_tile_count(h, tile_max, step));
    if unscaled_tiles > MAX_OCR_TILES {
        let max_axis_len = tile_max.saturating_add((MAX_OCR_TILES as u32 - 1).saturating_mul(step));
        let mut lo = 0.0f64;
        let mut hi = ((max_axis_len as f64) / (w.max(h) as f64)).min(1.0);
        let mut best_w = 1u32;
        let mut best_h = 1u32;
        for _ in 0..64 {
            let mid = 0.5 * (lo + hi);
            let sw = ((w as f64) * mid).round().clamp(1.0, max_axis_len as f64) as u32;
            let sh = ((h as f64) * mid).round().clamp(1.0, max_axis_len as f64) as u32;
            let nx = ceil_tile_count(sw, tile_max, step);
            let ny = ceil_tile_count(sh, tile_max, step);
            if nx.saturating_mul(ny) <= MAX_OCR_TILES {
                best_w = sw;
                best_h = sh;
                lo = mid;
            } else {
                hi = mid;
            }
        }
        scaled_w = best_w;
        scaled_h = best_h;
    }

    // 最终硬兜底：无论浮点舍入如何，绝不允许展开超出 MAX_OCR_TILES。
    if ceil_tile_count(scaled_w, tile_max, step)
        .saturating_mul(ceil_tile_count(scaled_h, tile_max, step))
        > MAX_OCR_TILES
    {
        scaled_w = scaled_w.min(tile_max);
        scaled_h = scaled_h.min(tile_max);
    }

    let needs_scale = scaled_w != w || scaled_h != h;
    let x_spans = axis_tile_spans(scaled_w, tile_max, step);
    let y_spans = axis_tile_spans(scaled_h, tile_max, step);
    let mut tiles = Vec::with_capacity((x_spans.len() * y_spans.len()).min(MAX_OCR_TILES));
    'tile_build: for &(y, th) in &y_spans {
        for &(x, tw) in &x_spans {
            if tiles.len() >= MAX_OCR_TILES {
                break 'tile_build;
            }
            tiles.push(OcrTileRect { x, y, w: tw, h: th });
        }
    }

    OcrTilePlan {
        scaled_w,
        scaled_h,
        needs_scale,
        tiles,
    }
}

fn overlap_key(line: &str) -> String {
    line.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 合并多个切片的 OCR 行输出，去除相邻切片重叠带产生的重复行。
pub(crate) fn merge_tile_ocr_lines(tile_line_groups: &[Vec<String>]) -> String {
    let mut merged: Vec<String> = Vec::new();
    let mut merged_keys: Vec<String> = Vec::new();

    for group in tile_line_groups {
        let prev_tail_start = merged_keys.len().saturating_sub(24);
        let prev_tail = merged_keys[prev_tail_start..].to_vec();
        let mut in_overlap = !prev_tail.is_empty();
        let mut leading_seen = 0usize;

        for raw in group {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let key = overlap_key(line);
            if in_overlap && leading_seen < 12 {
                leading_seen += 1;
                let char_len = key.chars().count();
                let exact_match = prev_tail.iter().any(|k| k == &key);
                if char_len >= 4 && exact_match {
                    continue;
                }
                if char_len > 0 && leading_seen <= 2 && exact_match {
                    continue;
                }
                // 边界处可能出现 1 行被横切截断的残行：前 2 行不匹配时仍允许后续行继续检查重叠带。
                if leading_seen > 2 {
                    in_overlap = false;
                }
            } else {
                in_overlap = false;
            }
            merged.push(line.to_string());
            merged_keys.push(key);
        }
    }

    merged.join("\n")
}

/// 这个文件是否落在图片 OCR 管线的处理范围内（只看扩展名，不读文件，跟
/// extract.rs::is_extractable 是同款设计：启动对账拿它做便宜的预过滤）。
/// 落在敏感凭据目录（如 `.ssh`、`private-credentials`）内的图片直接跳过，永不入 OCR 队列。
pub(crate) fn is_image(path: &Path) -> bool {
    if crate::secret_guard::is_sensitive_path(path) {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// 这个文件是否为 PDF（只看扩展名，大小写不敏感）。供无文本层扫描件 PDF 回落到离线 OCR 队列时分流。
pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// 一个字符是否算 CJK 表意文字。只覆盖常用汉字区、扩展 A 区、兼容表意文字区——
/// 清洗规则只关心"两侧是不是汉字"，没必要连生僻的补充平面区块也考虑进来。
fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

/// 清洗 OCR 原始输出：Windows OCR 引擎习惯在每个词/字之间插一个空格，包括中文
/// 单字之间（实测 `test_zh.png` 识别结果是 "分 布 式 限 流 器 ..."，逐字带空格）。
/// 只删"两侧都是 CJK 字符"的空格，把它还原成 "分布式限流器"；英文单词间的空格
/// （"milestone 4 spike"）必须保留，删了英文就连成一坨读不出来、也搜不到了。
pub(crate) fn clean_cjk_spaces(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let prev = out.chars().last();
            let next = chars.get(i + 1).copied();
            if let (Some(p), Some(n)) = (prev, next)
                && is_cjk(p)
                && is_cjk(n)
            {
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// 双形态入索引内容：OCR 原始输出 + 去 CJK 间空格拼接后的形态一起写进 content，
/// 用空间换召回——左右结构汉字偶发拆字（池→氵也）之类的系统性误差没法自动纠正，
/// 两种形态哪个能命中都算搜到。清洗后跟原文一模一样（纯英文场景，没有 CJK 间空格
/// 可删）时不重复堆一份，省一点索引体积。
///
/// 空输入（识别不出任何文字）返回空字符串，调用方按"已处理但无文字"记录，不重试。
pub(crate) fn dual_form_content(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    let cleaned = clean_cjk_spaces(raw);
    if cleaned == raw {
        raw.to_string()
    } else {
        format!("{raw}\n{cleaned}")
    }
}

#[cfg(windows)]
mod engine_impl {
    use std::io::Read;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use anyhow::Context;
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Foundation::{
        AsyncActionCompletedHandler, AsyncOperationCompletedHandler, AsyncStatus, IAsyncAction,
        IAsyncInfo, IAsyncOperation,
    };
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    };
    use windows::Media::Ocr::{OcrEngine, OcrResult};
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
    use windows::core::{Interface, RuntimeType};

    /// 等待 WinRT 异步句柄时的取消信号轮询步长（正常完成走 Condvar 即刻唤醒，零轮询延迟）。
    const WINRT_CANCEL_POLL: Duration = Duration::from_millis(50);
    /// 单个 WinRT 异步步骤（解码/单页渲染/单切片识别）的最大超时上限，防止损坏流在 WIC/PDF 层永久挂死。
    const WINRT_STEP_TIMEOUT: Duration = Duration::from_secs(30);

    enum WinRtWaitError {
        Win(windows::core::Error),
        Cancelled,
        TimedOut,
    }

    impl WinRtWaitError {
        fn into_anyhow(self, ctx: impl FnOnce() -> String) -> anyhow::Error {
            match self {
                Self::Cancelled => anyhow::Error::new(super::OcrCancelledError),
                Self::TimedOut => {
                    anyhow::anyhow!(tr!("{}（等待 WinRT 异步操作超过 30s 超时）", ctx()))
                }
                Self::Win(e) => anyhow::anyhow!("{}: {e}", ctx()),
            }
        }
    }

    trait WinRtCancelableOp: Interface {
        type Output;
        fn set_completed(
            &self,
            notify: impl Fn() + Send + Sync + 'static,
        ) -> windows::core::Result<()>;
        fn get_results(&self) -> windows::core::Result<Self::Output>;
    }

    impl WinRtCancelableOp for IAsyncAction {
        type Output = ();

        fn set_completed(
            &self,
            notify: impl Fn() + Send + Sync + 'static,
        ) -> windows::core::Result<()> {
            self.SetCompleted(&AsyncActionCompletedHandler::new(move |_, _| {
                notify();
                Ok(())
            }))
        }

        fn get_results(&self) -> windows::core::Result<Self::Output> {
            self.GetResults()
        }
    }

    impl<T: RuntimeType + 'static> WinRtCancelableOp for IAsyncOperation<T> {
        type Output = T;

        fn set_completed(
            &self,
            notify: impl Fn() + Send + Sync + 'static,
        ) -> windows::core::Result<()> {
            self.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
                notify();
                Ok(())
            }))
        }

        fn get_results(&self) -> windows::core::Result<Self::Output> {
            self.GetResults()
        }
    }

    /// 驱动 WinRT 异步操作并同时支持 `stop` 信号即时 `IAsyncInfo::Cancel()` 与单步超时熔断。
    fn wait_winrt_op<Op: WinRtCancelableOp>(
        op: windows::core::Result<Op>,
        stop: &AtomicBool,
        timeout: Duration,
    ) -> Result<Op::Output, WinRtWaitError> {
        if stop.load(Ordering::Relaxed) {
            if let Ok(started_op) = op
                && let Ok(info) = started_op.cast::<IAsyncInfo>()
            {
                let _ = info.Cancel();
                let _ = info.Close();
            }
            return Err(WinRtWaitError::Cancelled);
        }

        let op = op.map_err(WinRtWaitError::Win)?;
        let info: IAsyncInfo = op.cast().map_err(WinRtWaitError::Win)?;

        if stop.load(Ordering::Relaxed) {
            let _ = info.Cancel();
            let _ = info.Close();
            return Err(WinRtWaitError::Cancelled);
        }

        if info.Status().map_err(WinRtWaitError::Win)? != AsyncStatus::Started {
            let res = op.get_results().map_err(WinRtWaitError::Win);
            let _ = info.Close();
            return res;
        }

        let pair = Arc::new((Mutex::new(false), Condvar::new()));
        let pair_cb = pair.clone();
        op.set_completed(move || {
            let (lock, cvar) = &*pair_cb;
            let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
            *done = true;
            cvar.notify_all();
        })
        .map_err(WinRtWaitError::Win)?;

        let started = Instant::now();
        let (lock, cvar) = &*pair;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !*done {
            if stop.load(Ordering::Relaxed) {
                // 先释放锁再调用 Cancel()，防止 WinRT 在同线程同步回调 Completed 造成重入死锁。
                drop(done);
                let _ = info.Cancel();
                let _ = info.Close();
                return Err(WinRtWaitError::Cancelled);
            }
            if info.Status().map_err(WinRtWaitError::Win)? != AsyncStatus::Started {
                break;
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                drop(done);
                let _ = info.Cancel();
                let _ = info.Close();
                return Err(WinRtWaitError::TimedOut);
            }
            let slice = (timeout - elapsed).min(WINRT_CANCEL_POLL);
            let (next_guard, _) = cvar
                .wait_timeout(done, slice)
                .unwrap_or_else(|e| e.into_inner());
            done = next_guard;
        }
        drop(done);

        if stop.load(Ordering::Relaxed) {
            let _ = info.Cancel();
            let _ = info.Close();
            return Err(WinRtWaitError::Cancelled);
        }

        let res = op.get_results().map_err(WinRtWaitError::Win);
        let _ = info.Close();
        res
    }

    /// 探测系统是否有任何可用的 OCR 语言包。管线启动前调一次；没有就整体停用，
    /// 不崩溃（见设计文档"降级与错误处理"一节）。
    pub fn is_available() -> bool {
        OcrEngine::TryCreateFromUserProfileLanguages().is_ok()
    }

    /// 一个不跨线程共享的 OCR 引擎句柄。worker 池每个线程各自创建一份，绝不共享
    /// 同一个实例——OcrEngine 和 SoftwareBitmap 都不是线程安全的（设计文档第二节）。
    pub struct Engine(OcrEngine);

    /// 创建引擎：用 TryCreateFromUserProfileLanguages 而不是精确语言标签匹配——
    /// spike 已验证标签写死 "zh-Hans" 会因为系统实际标签是 "zh-Hans-CN" 而匹配失败。
    pub fn create_engine() -> anyhow::Result<Engine> {
        OcrEngine::TryCreateFromUserProfileLanguages()
            .map(Engine)
            .map_err(|e| anyhow::anyhow!(tr!("创建 OCR 引擎失败（可能没有任何语言包）: {e}")))
    }

    /// 用标准 Win32 文件 I/O 读取受体积上限约束的字节，避开
    /// `StorageFile::GetFileFromPathAsync` 的两个限制：
    /// 1. `StorageFile` 拒绝带 `FILE_ATTRIBUTE_HIDDEN` / `SYSTEM` 属性的文件
    ///    （`0x80070005 / UNABLE_TO_MASK_PATH`，Issue #72）；
    /// 2. `StorageFile` 不认 `\\?\` 扩展长度路径前缀。
    ///
    /// 读完即关闭文件句柄，解码/渲染和 OCR 期间不占用源文件锁。
    fn read_bounded_bytes(path: &Path, max_bytes: u64, label: &str) -> anyhow::Result<Vec<u8>> {
        let file =
            std::fs::File::open(path).with_context(|| tr!("打开{label}失败 {}", path.display()))?;
        let len = file
            .metadata()
            .with_context(|| tr!("读取{label}元数据失败 {}", path.display()))?
            .len();
        if len > max_bytes {
            anyhow::bail!(tr!("{label}体积超过上限 {} ({len} bytes)", path.display()));
        }
        let mut buf = Vec::with_capacity(len as usize);
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut buf)
            .with_context(|| tr!("读取{label}字节失败 {}", path.display()))?;
        if buf.len() as u64 > max_bytes {
            anyhow::bail!(tr!("{label}体积超过上限 {}", path.display()));
        }
        Ok(buf)
    }

    fn read_image_bytes(path: &Path) -> anyhow::Result<Vec<u8>> {
        read_bounded_bytes(path, super::MAX_IMAGE_BYTES, crate::i18n::tr_str("图片"))
    }

    fn bytes_to_random_access_stream(
        bytes: &[u8],
        stop: &AtomicBool,
    ) -> Result<InMemoryRandomAccessStream, WinRtWaitError> {
        let stream = InMemoryRandomAccessStream::new().map_err(WinRtWaitError::Win)?;
        let writer = DataWriter::CreateDataWriter(&stream).map_err(WinRtWaitError::Win)?;
        writer.WriteBytes(bytes).map_err(WinRtWaitError::Win)?;
        let _ = wait_winrt_op(writer.StoreAsync(), stop, WINRT_STEP_TIMEOUT)?;
        let _ = wait_winrt_op(writer.FlushAsync(), stop, WINRT_STEP_TIMEOUT)?;
        // DetachStream 防止 DataWriter drop 时把底层 InMemoryRandomAccessStream 一并关掉。
        let _ = writer.DetachStream().map_err(WinRtWaitError::Win)?;
        stream.Seek(0).map_err(WinRtWaitError::Win)?;
        Ok(stream)
    }

    fn extract_ocr_lines(result: &OcrResult) -> windows::core::Result<Vec<String>> {
        if let Ok(lines) = result.Lines() {
            let count = lines.Size().unwrap_or(0);
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                if let Ok(line) = lines.GetAt(i)
                    && let Ok(text) = line.Text()
                {
                    let s = text.to_string_lossy();
                    if !s.trim().is_empty() {
                        out.push(s);
                    }
                }
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }
        let raw = result.Text()?.to_string_lossy();
        Ok(raw
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recognize(engine: &Engine, path: &Path) -> anyhow::Result<String> {
        recognize_cancelable(engine, path, &super::NEVER_STOP)
    }

    /// 对一张图片跑支持即时取消的 OCR，返回原始识别文本（未清洗，调用方自己过 dual_form_content）。
    /// 解码全帧像素前先硬性校验单边与总像素预算，并立即释放 `Vec<u8>` 消除双份原始字节驻留。
    pub fn recognize_cancelable(
        engine: &Engine,
        path: &Path,
        stop: &AtomicBool,
    ) -> anyhow::Result<String> {
        if stop.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(super::OcrCancelledError));
        }
        let bytes = read_image_bytes(path)?;
        let stream = bytes_to_random_access_stream(&bytes, stop)
            .map_err(|e| e.into_anyhow(|| tr!("创建图片内存流失败 {}", path.display())))?;
        drop(bytes);

        let res = (|| -> anyhow::Result<String> {
            let decoder = wait_winrt_op(
                BitmapDecoder::CreateAsync(&stream),
                stop,
                WINRT_STEP_TIMEOUT,
            )
            .map_err(|e| e.into_anyhow(|| tr!("解码图片失败 {}", path.display())))?;
            let orig_w = decoder
                .OrientedPixelWidth()
                .map_err(|e| anyhow::anyhow!(tr!("读取图片宽度失败 {}: {e}", path.display())))?;
            let orig_h = decoder
                .OrientedPixelHeight()
                .map_err(|e| anyhow::anyhow!(tr!("读取图片高度失败 {}: {e}", path.display())))?;
            let raw_w = decoder.PixelWidth().unwrap_or(orig_w);
            let raw_h = decoder.PixelHeight().unwrap_or(orig_h);
            super::validate_ocr_image_dimensions(raw_w, raw_h, orig_w, orig_h)
                .with_context(|| tr!("图片像素尺寸超出安全阈值 {}", path.display()))?;

            // WinRT `BitmapTransform` 先在原始像素方向上应用 ScaledWidth/ScaledHeight，
            // 再做 EXIF 旋转并应用 Bounds；90°/270° 旋转图需要互换缩放宽高。
            let exif_swapped = orig_w != raw_w && orig_h != raw_h;
            let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(512);
            let plan = super::plan_ocr_tiles(orig_w, orig_h, max_dim);

            if !plan.needs_scale && plan.tiles.len() == 1 {
                let bitmap =
                    wait_winrt_op(decoder.GetSoftwareBitmapAsync(), stop, WINRT_STEP_TIMEOUT)
                        .map_err(|e| {
                            e.into_anyhow(|| tr!("加载图片位图失败 {}", path.display()))
                        })?;
                let result =
                    wait_winrt_op(engine.0.RecognizeAsync(&bitmap), stop, WINRT_STEP_TIMEOUT);
                let _ = bitmap.Close();
                let result =
                    result.map_err(|e| e.into_anyhow(|| tr!("OCR 识别失败 {}", path.display())))?;
                return Ok(result
                    .Text()
                    .map_err(|e| anyhow::anyhow!(tr!("读取 OCR 文本失败 {}: {e}", path.display())))?
                    .to_string_lossy());
            }

            let mut tile_groups: Vec<Vec<String>> = Vec::with_capacity(plan.tiles.len());
            for (idx, tile) in plan.tiles.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return Err(anyhow::Error::new(super::OcrCancelledError));
                }
                let transform = BitmapTransform::new().map_err(|e| {
                    anyhow::anyhow!(tr!("创建图片裁剪变换失败 {}: {e}", path.display()))
                })?;
                if plan.needs_scale {
                    let (sw, sh) = if exif_swapped {
                        (plan.scaled_h, plan.scaled_w)
                    } else {
                        (plan.scaled_w, plan.scaled_h)
                    };
                    transform.SetScaledWidth(sw).map_err(|e| {
                        anyhow::anyhow!(tr!("设置缩放宽度失败 {}: {e}", path.display()))
                    })?;
                    transform.SetScaledHeight(sh).map_err(|e| {
                        anyhow::anyhow!(tr!("设置缩放高度失败 {}: {e}", path.display()))
                    })?;
                    transform
                        .SetInterpolationMode(BitmapInterpolationMode::Fant)
                        .map_err(|e| {
                            anyhow::anyhow!(tr!("设置缩放插值失败 {}: {e}", path.display()))
                        })?;
                }
                transform
                    .SetBounds(BitmapBounds {
                        X: tile.x,
                        Y: tile.y,
                        Width: tile.w,
                        Height: tile.h,
                    })
                    .map_err(|e| {
                        anyhow::anyhow!(tr!("设置切片区域失败 {}: {e}", path.display()))
                    })?;

                let bitmap = wait_winrt_op(
                    decoder.GetSoftwareBitmapTransformedAsync(
                        BitmapPixelFormat::Bgra8,
                        BitmapAlphaMode::Premultiplied,
                        &transform,
                        ExifOrientationMode::RespectExifOrientation,
                        ColorManagementMode::DoNotColorManage,
                    ),
                    stop,
                    WINRT_STEP_TIMEOUT,
                )
                .map_err(|e| {
                    e.into_anyhow(|| {
                        tr!(
                            "裁剪图片切片 {}/{} 失败 {}",
                            idx + 1,
                            plan.tiles.len(),
                            path.display()
                        )
                    })
                })?;
                let ocr_res =
                    wait_winrt_op(engine.0.RecognizeAsync(&bitmap), stop, WINRT_STEP_TIMEOUT);
                let _ = bitmap.Close();
                let ocr_res = ocr_res.map_err(|e| {
                    e.into_anyhow(|| {
                        tr!(
                            "OCR 识别切片 {}/{} 失败 {}",
                            idx + 1,
                            plan.tiles.len(),
                            path.display()
                        )
                    })
                })?;
                tile_groups.push(extract_ocr_lines(&ocr_res).map_err(|e| {
                    anyhow::anyhow!(tr!("提取切片 OCR 行失败 {}: {e}", path.display()))
                })?);
            }
            Ok(super::merge_tile_ocr_lines(&tile_groups))
        })();
        let _ = stream.Close();
        res
    }

    fn recognize_pdf_page(
        engine: &Engine,
        pdf_doc: &PdfDocument,
        page_idx: u32,
        stop: &AtomicBool,
    ) -> Result<String, WinRtWaitError> {
        if stop.load(Ordering::Relaxed) {
            return Err(WinRtWaitError::Cancelled);
        }
        let page = pdf_doc.GetPage(page_idx).map_err(WinRtWaitError::Win)?;
        let page_stream = InMemoryRandomAccessStream::new().map_err(WinRtWaitError::Win)?;
        let res = (|| -> Result<String, WinRtWaitError> {
            let render_opts = PdfPageRenderOptions::new().map_err(WinRtWaitError::Win)?;
            if let Ok(size) = page.Size()
                && size.Width > 0.0
                && size.Height > 0.0
            {
                let max_side_cap = OcrEngine::MaxImageDimension()
                    .map(|d| d.min(2400))
                    .unwrap_or(2400) as f32;
                // 目标宽度拉到 ~1600 px（A4 约 794 DIP 拉到 1600 px ≈ 190 DPI，小字号合同/发票清晰可读；
                // 已在 [1600, 2400] 区间的宽幅页面保持 1:1 免去二次插值模糊），并限制长边不超过 2400 px。
                let target_w = size.Width.clamp(1600.0, max_side_cap);
                let mut scale = target_w / size.Width;
                if size.Height * scale > max_side_cap {
                    scale = max_side_cap / size.Height;
                }
                let dest_w = (size.Width * scale).round().max(1.0) as u32;
                let dest_h = (size.Height * scale).round().max(1.0) as u32;
                render_opts
                    .SetDestinationWidth(dest_w)
                    .map_err(WinRtWaitError::Win)?;
                render_opts
                    .SetDestinationHeight(dest_h)
                    .map_err(WinRtWaitError::Win)?;
            }

            wait_winrt_op(
                page.RenderWithOptionsToStreamAsync(&page_stream, &render_opts),
                stop,
                WINRT_STEP_TIMEOUT,
            )?;
            page_stream.Seek(0).map_err(WinRtWaitError::Win)?;
            let decoder = wait_winrt_op(
                BitmapDecoder::CreateAsync(&page_stream),
                stop,
                WINRT_STEP_TIMEOUT,
            )?;
            let orig_w = decoder.OrientedPixelWidth().map_err(WinRtWaitError::Win)?;
            let orig_h = decoder.OrientedPixelHeight().map_err(WinRtWaitError::Win)?;
            let raw_w = decoder.PixelWidth().unwrap_or(orig_w);
            let raw_h = decoder.PixelHeight().unwrap_or(orig_h);
            if super::validate_ocr_image_dimensions(raw_w, raw_h, orig_w, orig_h).is_err() {
                return Err(WinRtWaitError::Win(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_INVALIDARG,
                )));
            }
            let bitmap = wait_winrt_op(decoder.GetSoftwareBitmapAsync(), stop, WINRT_STEP_TIMEOUT)?;
            let ocr_res = wait_winrt_op(engine.0.RecognizeAsync(&bitmap), stop, WINRT_STEP_TIMEOUT);
            let _ = bitmap.Close();
            let raw = ocr_res?
                .Text()
                .map_err(WinRtWaitError::Win)?
                .to_string_lossy();
            Ok(super::dual_form_content(&raw.replace('\x0C', "")))
        })();
        let _ = page_stream.Close();
        let _ = page.Close();
        res
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recognize_pdf(engine: &Engine, path: &Path, max_bytes: u64) -> anyhow::Result<String> {
        recognize_pdf_cancelable(engine, path, max_bytes, &super::NEVER_STOP)
    }

    /// 对无文本层的扫描件 PDF 逐页渲染并跑支持即时取消的离线系统 OCR（最多前 `MAX_SCANNED_PDF_PAGES` 页），
    /// 每页独立走 `dual_form_content` 清洗后以 `\n\x0C\n` 拼接，保持与文本 PDF 一致的页边界。
    pub fn recognize_pdf_cancelable(
        engine: &Engine,
        path: &Path,
        max_bytes: u64,
        stop: &AtomicBool,
    ) -> anyhow::Result<String> {
        if stop.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(super::OcrCancelledError));
        }
        let bytes = read_bounded_bytes(path, max_bytes, "PDF")?;
        let pdf_stream = bytes_to_random_access_stream(&bytes, stop)
            .map_err(|e| e.into_anyhow(|| tr!("创建 PDF 内存流失败 {}", path.display())))?;
        drop(bytes);

        let load_res = wait_winrt_op(
            PdfDocument::LoadFromStreamAsync(&pdf_stream),
            stop,
            WINRT_STEP_TIMEOUT,
        );
        if let Err(WinRtWaitError::Win(ref err)) = load_res
            && err.code() == windows::Win32::Foundation::ERROR_WRONG_PASSWORD.to_hresult()
        {
            // 受用户密码保护的加密 PDF 无法无密渲染：记为空文本完成态，避免后台无限重试。
            let _ = pdf_stream.Close();
            return Ok(String::new());
        }
        let pdf_doc = match load_res {
            Ok(doc) => doc,
            Err(e) => {
                let _ = pdf_stream.Close();
                return Err(e.into_anyhow(|| tr!("加载 PDF 失败 {}", path.display())));
            }
        };

        let run_res = (|| -> anyhow::Result<String> {
            if pdf_doc.IsPasswordProtected().map_err(|e| {
                anyhow::anyhow!(tr!("检查 PDF 加密属性失败 {}: {e}", path.display()))
            })? {
                return Ok(String::new());
            }
            let total_pages = pdf_doc
                .PageCount()
                .map_err(|e| anyhow::anyhow!(tr!("读取 PDF 页数失败 {}: {e}", path.display())))?;
            let pages_to_ocr = total_pages.min(super::MAX_SCANNED_PDF_PAGES);
            let mut page_texts = Vec::with_capacity(pages_to_ocr as usize);
            for page_idx in 0..pages_to_ocr {
                if stop.load(Ordering::Relaxed) {
                    return Err(anyhow::Error::new(super::OcrCancelledError));
                }
                let text = recognize_pdf_page(engine, &pdf_doc, page_idx, stop).map_err(|e| {
                    e.into_anyhow(|| {
                        tr!(
                            "PDF 第 {} 页渲染或 OCR 失败 {}",
                            page_idx + 1,
                            path.display()
                        )
                    })
                })?;
                page_texts.push(text);
            }
            if page_texts.iter().all(|p| p.trim().is_empty()) {
                return Ok(String::new());
            }
            Ok(page_texts.join("\n\x0C\n"))
        })();

        let _ = pdf_stream.Close();
        run_res
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};
        use windows::core::HSTRING;

        #[test]
        fn read_image_bytes_reads_hidden_file_in_hidden_directory() {
            let root = tempfile::tempdir().unwrap();
            let hidden_dir = root.path().join("hidden-folder");
            std::fs::create_dir_all(&hidden_dir).unwrap();
            let file = hidden_dir.join("hidden-shot.png");
            let payload = b"not-a-real-png-but-readable";
            std::fs::write(&file, payload).unwrap();

            unsafe {
                SetFileAttributesW(
                    &HSTRING::from(hidden_dir.as_os_str()),
                    FILE_ATTRIBUTE_HIDDEN,
                )
                .unwrap();
                SetFileAttributesW(&HSTRING::from(file.as_os_str()), FILE_ATTRIBUTE_HIDDEN)
                    .unwrap();
            }

            assert_eq!(read_image_bytes(&file).unwrap(), payload);
            // 也验证 canonicalize 产出的 \\?\ 扩展长度路径可以直接读。
            let canonical = file.canonicalize().unwrap();
            assert_eq!(read_image_bytes(&canonical).unwrap(), payload);
        }
    }
}

#[cfg(not(windows))]
mod engine_impl {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// 非 Windows 平台的桩实现：OCR 管线整个不可用。dowse 是 Windows 专用工具，
    /// 这里存在只是让 dowse 在非 Windows 平台上也能 `cargo check` 过，
    /// 不需要在每个调用点散布额外的 cfg 分支。
    pub fn is_available() -> bool {
        false
    }

    pub struct Engine;

    pub fn create_engine() -> anyhow::Result<Engine> {
        anyhow::bail!(crate::i18n::tr_str("OCR 仅支持 Windows"))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recognize(_engine: &Engine, _path: &Path) -> anyhow::Result<String> {
        anyhow::bail!(crate::i18n::tr_str("OCR 仅支持 Windows"))
    }

    pub fn recognize_cancelable(
        _engine: &Engine,
        _path: &Path,
        stop: &AtomicBool,
    ) -> anyhow::Result<String> {
        if stop.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(super::OcrCancelledError));
        }
        anyhow::bail!(crate::i18n::tr_str("OCR 仅支持 Windows"))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recognize_pdf(
        _engine: &Engine,
        _path: &Path,
        _max_bytes: u64,
    ) -> anyhow::Result<String> {
        Err(anyhow::anyhow!(crate::i18n::tr_str(
            "当前平台不支持系统 OCR"
        )))
    }

    pub fn recognize_pdf_cancelable(
        _engine: &Engine,
        _path: &Path,
        _max_bytes: u64,
        stop: &AtomicBool,
    ) -> anyhow::Result<String> {
        if stop.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(super::OcrCancelledError));
        }
        Err(anyhow::anyhow!(crate::i18n::tr_str(
            "当前平台不支持系统 OCR"
        )))
    }
}

/// 探测系统是否有可用的 OCR 语言包。管线整体启用与否的开关，UI 侧也可以拿它
/// 提前决定要不要显示"OCR 不可用"的引导文案。
pub fn is_available() -> bool {
    engine_impl::is_available()
}

pub(crate) use engine_impl::{create_engine, recognize_cancelable, recognize_pdf_cancelable};
#[cfg(test)]
pub(crate) use engine_impl::{recognize, recognize_pdf};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn is_image_matches_supported_extensions_case_insensitively() {
        assert!(is_image(Path::new("shot.png")));
        assert!(is_image(Path::new("shot.PNG")));
        assert!(is_image(Path::new("photo.JPEG")));
        assert!(is_image(Path::new("a.webp")));
        assert!(is_image(Path::new("a.bmp")));
        assert!(is_image(Path::new("assets/monkey.png")));
        assert!(!is_image(Path::new(".ssh/recovery_qr.png")));
        assert!(!is_image(Path::new(
            r"\\?\C:\Users\dev\private-credentials\seed_phrase.jpg"
        )));
        assert!(!is_image(Path::new("note.txt")));
        assert!(!is_image(Path::new("noext")));
    }

    #[test]
    fn is_pdf_matches_case_insensitively() {
        assert!(is_pdf(Path::new("scan.pdf")));
        assert!(is_pdf(Path::new("SCAN.PDF")));
        assert!(is_pdf(Path::new("contract.Pdf")));
        assert!(!is_pdf(Path::new("shot.png")));
        assert!(!is_pdf(Path::new("Dockerfile")));
    }

    /// 纯中文场景：OCR 逐字输出、字间带空格（实测 test_zh.png 的真实样本），
    /// 清洗后应该完全贴回不带空格的连续汉字。
    #[test]
    fn clean_cjk_spaces_removes_spaces_between_cjk_characters() {
        let raw = "分 布 式 限 流 器 的 令 牌 桶 实 现";
        assert_eq!(clean_cjk_spaces(raw), "分布式限流器的令牌桶实现");
    }

    /// 中英混排场景（实测 test_mixed.png 的真实样本）：CJK-CJK 间的空格删掉，
    /// 英文单词之间、以及英文和 CJK 交界处的空格必须保留，否则英文单词会连成一坨。
    #[test]
    fn clean_cjk_spaces_keeps_spaces_touching_latin_text() {
        let raw = "Rust 调 用 Windows.Media.Ocr API OcrEngine.TryCreateFromLanguage(zh-Hans) 截 图 文 字 进 索 引 milestone 4 spike test";
        let cleaned = clean_cjk_spaces(raw);
        assert_eq!(
            cleaned,
            "Rust 调用 Windows.Media.Ocr API OcrEngine.TryCreateFromLanguage(zh-Hans) 截图文字进索引 milestone 4 spike test"
        );
    }

    /// 纯英文场景：不存在 CJK-CJK 间的空格，清洗应该是恒等变换。
    #[test]
    fn clean_cjk_spaces_is_identity_for_pure_latin_text() {
        let raw = "milestone 4 spike test with multiple english words";
        assert_eq!(clean_cjk_spaces(raw), raw);
    }

    #[test]
    fn dual_form_content_stacks_raw_and_cleaned_when_they_differ() {
        let raw = "分 布 式 限 流 器";
        let content = dual_form_content(raw);
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines, vec!["分 布 式 限 流 器", "分布式限流器"]);
    }

    #[test]
    fn dual_form_content_does_not_duplicate_when_cleaning_is_a_no_op() {
        let raw = "milestone 4 spike test";
        assert_eq!(dual_form_content(raw), raw);
    }

    #[test]
    fn dual_form_content_of_blank_text_is_empty() {
        assert_eq!(dual_form_content("   \n  "), "");
        assert_eq!(dual_form_content(""), "");
    }

    #[test]
    fn plan_ocr_tiles_keeps_normal_image_single_tile_unscaled() {
        let plan = plan_ocr_tiles(1920, 1080, 4096);
        assert!(!plan.needs_scale);
        assert_eq!(plan.scaled_w, 1920);
        assert_eq!(plan.scaled_h, 1080);
        assert_eq!(plan.tiles.len(), 1);
        assert_eq!(
            plan.tiles[0],
            OcrTileRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
    }

    #[test]
    fn plan_ocr_tiles_slices_tall_screenshot_at_native_resolution() {
        let plan = plan_ocr_tiles(2160, 20630, 4096);
        assert!(!plan.needs_scale, "长截图应保持 1:1 清晰度按纵向条带切片");
        assert_eq!(plan.scaled_w, 2160);
        assert_eq!(plan.scaled_h, 20630);
        assert!(plan.tiles.len() > 1 && plan.tiles.len() <= MAX_OCR_TILES);
        assert_eq!(plan.tiles.first().unwrap().y, 0);
        let last = plan.tiles.last().unwrap();
        assert_eq!(last.y + last.h, 20630);
        for t in &plan.tiles {
            assert!(t.w <= 4096 && t.h <= 4096);
            assert!(t.x + t.w <= plan.scaled_w && t.y + t.h <= plan.scaled_h);
        }
        // 相邻条带之间应存在重叠区，避免文字被切在缝隙里。
        assert!(plan.tiles[1].y < plan.tiles[0].y + plan.tiles[0].h);
    }

    #[test]
    fn plan_ocr_tiles_slices_wide_banner_and_bounds_huge_image() {
        let wide = plan_ocr_tiles(12000, 1000, 4096);
        assert!(!wide.needs_scale);
        assert!(wide.tiles.len() > 1 && wide.tiles.len() <= MAX_OCR_TILES);
        assert_eq!(
            wide.tiles.last().unwrap().x + wide.tiles.last().unwrap().w,
            12000
        );

        let huge = plan_ocr_tiles(20000, 20000, 4096);
        assert!(huge.needs_scale, "超大二维图片应等比缩小以守住切片预算");
        assert!(huge.tiles.len() <= MAX_OCR_TILES);
        for t in &huge.tiles {
            assert!(t.w <= 4096 && t.h <= 4096);
            assert!(t.x + t.w <= huge.scaled_w && t.y + t.h <= huge.scaled_h);
        }
    }

    #[test]
    fn merge_tile_ocr_lines_dedups_overlap_without_dropping_later_lines() {
        let groups = vec![
            vec![
                "第一行内容".to_string(),
                "重叠标题 alpha".to_string(),
                "重叠正文 beta".to_string(),
            ],
            vec![
                "重叠标题 alpha".to_string(),
                "重叠正文 beta".to_string(),
                "第二块独有行".to_string(),
                "重叠标题 alpha".to_string(),
            ],
        ];
        assert_eq!(
            merge_tile_ocr_lines(&groups),
            "第一行内容\n重叠标题 alpha\n重叠正文 beta\n第二块独有行\n重叠标题 alpha"
        );
    }

    #[test]
    fn plan_ocr_tiles_converges_for_u32_max_and_extreme_aspect_ratios() {
        for &(w, h, max_dim) in &[
            (u32::MAX, u32::MAX, 512),
            (u32::MAX, u32::MAX, 0),
            (u32::MAX, u32::MAX, u32::MAX),
            (u32::MAX, 1, 512),
            (1, u32::MAX, 512),
            (0, 0, 0),
            (65_535, 65_535, 2400),
            (2160, 40_000, 2400),
        ] {
            let plan = plan_ocr_tiles(w, h, max_dim);
            assert!(
                !plan.tiles.is_empty() && plan.tiles.len() <= MAX_OCR_TILES,
                "尺寸 ({w}, {h}, max_dim={max_dim}) 切片数必须满足 1..={MAX_OCR_TILES}，实际 {}",
                plan.tiles.len()
            );
            for t in &plan.tiles {
                assert!(t.w >= 1 && t.h >= 1);
                assert!(t.x.saturating_add(t.w) <= plan.scaled_w);
                assert!(t.y.saturating_add(t.h) <= plan.scaled_h);
            }
        }
    }

    #[test]
    fn validate_ocr_image_dimensions_allows_tall_screenshots_and_blocks_pixel_bombs() {
        // 合法高清图与 2160x40000（8640 万像素）超长截图必须放行
        assert!(validate_ocr_image_dimensions(1920, 1080, 1920, 1080).is_ok());
        assert!(validate_ocr_image_dimensions(2160, 40_000, 2160, 40_000).is_ok());
        assert!(validate_ocr_image_dimensions(40_000, 2160, 2160, 40_000).is_ok());

        // 0 边长、单边超过 65535、总像素超过 1 亿像素（如 65535x65535 = 42.9 亿像素 / ~17GB RGBA）必须拒绝
        assert!(validate_ocr_image_dimensions(0, 1080, 1920, 1080).is_err());
        assert!(validate_ocr_image_dimensions(1920, 1080, 1920, 0).is_err());
        assert!(validate_ocr_image_dimensions(65_536, 100, 65_536, 100).is_err());
        assert!(validate_ocr_image_dimensions(100, 65_536, 100, 65_536).is_err());
        assert!(validate_ocr_image_dimensions(65_535, 65_535, 65_535, 65_535).is_err());
        assert!(validate_ocr_image_dimensions(10_001, 10_000, 10_001, 10_000).is_err());

        // 验证 recognize/recognize_pdf 在预置取消标志时立即返回 OcrCancelledError
        if let Ok(engine) = create_engine() {
            let cancelled = AtomicBool::new(true);
            let err = recognize_cancelable(&engine, Path::new("nonexistent.png"), &cancelled)
                .unwrap_err();
            assert!(is_ocr_cancelled(&err));
            let pdf_err =
                recognize_pdf_cancelable(&engine, Path::new("nonexistent.pdf"), 1024, &cancelled)
                    .unwrap_err();
            assert!(is_ocr_cancelled(&pdf_err));
            // 保留对非取消薄封装的覆盖断言
            assert!(recognize(&engine, Path::new("nonexistent.png")).is_err());
            assert!(recognize_pdf(&engine, Path::new("nonexistent.pdf"), 1024).is_err());
        }
    }
}
