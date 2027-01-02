//! 多个线程提前读文件，结果按原来的顺序交给唯一的写入线程。
//!
//! 读文件和抽文字占了建索引的大部分时间，而且各文件互不相干；写索引只能有一个线程。
//! 收到停止信号时不等还没读完的文件：读它们的线程做完手上这一个自己退出，结果丢掉。

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::meta::RootOptions;
use crate::rules::IndexRules;

/// 隔多久看一次停止信号。
const POLL: Duration = Duration::from_millis(20);
/// 每个线程最多提前读这么多个文件，免得一个慢文件让其它线程干等。
const FILES_PER_THREAD: usize = 16;
/// 读进来还没写完的文件一共最多占这么多字节。单个文件超过时独自处理。
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// PDF 和 Office 文件是压缩的，解开后占的内存远不止文件大小。
const PACKED_FACTOR: u64 = 4;

/// 读机械硬盘时的线程数：再多磁头来回跑，反而更慢。
const SPINNING_DISK_THREADS: usize = 2;
const MAX_AUTO_THREADS: usize = 8;

/// 读 `roots` 下的文件用几个线程。没有指定就取 CPU 线程数的四分之一。
pub(crate) fn thread_count<'a>(
    rules: &IndexRules,
    roots: impl IntoIterator<Item = &'a Path>,
) -> usize {
    if rules.read_threads > 0 {
        return rules.read_threads.min(crate::rules::MAX_READ_THREADS) as usize;
    }
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = (cpus / 4).clamp(1, MAX_AUTO_THREADS);
    if threads > SPINNING_DISK_THREADS && roots.into_iter().any(crate::volume::is_on_spinning_disk)
    {
        return SPINNING_DISK_THREADS;
    }
    threads
}

/// 估算读一个文件要占多少内存。
pub(crate) fn memory_cost(path: &Path, rules: &IndexRules, opts: RootOptions) -> u64 {
    // 图片只排队等 OCR，不整个读进来。
    if crate::ocr::is_image(path) {
        return 0;
    }
    let is_media = crate::media::media_kind(path, rules).is_some();
    if is_media && !crate::media::wants_text(path, opts) {
        return 0;
    }
    let size = crate::indexer::file_stat(path).map_or(0, |(_, size)| size);
    if is_media {
        return size.min(crate::subtitles::MAX_TEXT_BYTES as u64);
    }
    if crate::extract::is_plain_text_path_with(path, rules) {
        size
    } else {
        size.saturating_mul(PACKED_FACTOR)
    }
}

/// 还没读完就收到了停止信号。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stopped;

struct Job<J, R> {
    input: J,
    done: Sender<Loaded<R>>,
}

struct Loaded<R> {
    result: Result<R, Box<dyn Any + Send>>,
    cost: u64,
}

/// 读进来还没写完的文件占的内存。
#[derive(Default)]
struct Memory {
    used: u64,
    /// 轮到第几个文件来占。
    turn: u64,
}

struct Shared<J, R> {
    /// 待读的文件，和下一个的序号。
    jobs: Mutex<(Receiver<Job<J, R>>, u64)>,
    memory: Mutex<Memory>,
    memory_changed: Condvar,
    abandoned: AtomicBool,
}

impl<J, R> Shared<J, R> {
    /// 取下一个文件并占好内存。按顺序占：排在前面的总能先占到，写入线程才不会等一个
    /// 永远轮不上的文件。
    fn next_job(&self, cost: impl Fn(&J) -> u64) -> Option<(Job<J, R>, u64)> {
        let (job, number) = {
            let mut jobs = lock(&self.jobs);
            let job = jobs.0.recv().ok()?;
            jobs.1 += 1;
            (job, jobs.1 - 1)
        };
        if self.abandoned.load(Ordering::Relaxed) {
            return None;
        }
        // 要查文件大小，比较慢，所以不能拿着锁做。
        let cost = cost(&job.input);
        let mut memory = self
            .memory_changed
            .wait_while(lock(&self.memory), |memory| {
                let full = memory.used > 0 && memory.used.saturating_add(cost) > MAX_BYTES;
                (memory.turn != number || full) && !self.abandoned.load(Ordering::Relaxed)
            })
            .unwrap_or_else(|e| e.into_inner());
        if self.abandoned.load(Ordering::Relaxed) {
            return None;
        }
        memory.used = memory.used.saturating_add(cost);
        memory.turn += 1;
        drop(memory);
        self.memory_changed.notify_all();
        Some((job, cost))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type SpawnReader<J, R> = Box<dyn Fn(Arc<Shared<J, R>>)>;

/// 依次给出 `items` 里的每一项和读到的结果；第二个值是 `None` 的项不用读，只占个位置。
pub(crate) struct ReadAhead<'a, X, J, R, I> {
    items: std::iter::Fuse<I>,
    queue: VecDeque<(X, Option<Receiver<Loaded<R>>>)>,
    jobs: Option<Sender<Job<J, R>>>,
    shared: Arc<Shared<J, R>>,
    spawn_reader: SpawnReader<J, R>,
    readers: usize,
    max_readers: usize,
    /// 上一项占的内存，等它写完、来取下一项时才还。
    held: u64,
    stop: Option<&'a AtomicBool>,
}

impl<'a, X, J, R, I> ReadAhead<'a, X, J, R, I>
where
    J: Send + 'static,
    R: Send + 'static,
    I: Iterator<Item = (X, Option<J>)>,
{
    /// `new_reader` 在每个读线程里各调一次，返回真正读文件的函数，可以带自己的缓存。
    pub(crate) fn new<F, N>(
        items: impl IntoIterator<IntoIter = I>,
        threads: usize,
        stop: Option<&'a AtomicBool>,
        cost: impl Fn(&J) -> u64 + Clone + Send + 'static,
        new_reader: N,
    ) -> Self
    where
        F: FnMut(J) -> R,
        N: Fn() -> F + Clone + Send + 'static,
    {
        let (jobs, receiver) = channel();
        let spawn_reader = move |shared: Arc<Shared<J, R>>| {
            let (cost, new_reader) = (cost.clone(), new_reader.clone());
            std::thread::spawn(move || {
                let mut reader = None;
                while let Some((job, cost)) = shared.next_job(&cost) {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        reader.get_or_insert_with(&new_reader)(job.input)
                    }));
                    let _ = job.done.send(Loaded { result, cost });
                }
            });
        };
        Self {
            items: items.into_iter().fuse(),
            queue: VecDeque::new(),
            jobs: Some(jobs),
            shared: Arc::new(Shared {
                jobs: Mutex::new((receiver, 0)),
                memory: Mutex::default(),
                memory_changed: Condvar::new(),
                abandoned: AtomicBool::new(false),
            }),
            spawn_reader: Box::new(spawn_reader),
            readers: 0,
            max_readers: threads.max(1),
            held: 0,
            stop,
        }
    }

    fn fill(&mut self) {
        while self.queue.len() < self.max_readers * FILES_PER_THREAD {
            let Some((item, input)) = self.items.next() else {
                return;
            };
            let result = input.map(|input| {
                if self.readers < self.max_readers {
                    self.readers += 1;
                    (self.spawn_reader)(self.shared.clone());
                }
                let (done, result) = channel();
                if let Some(jobs) = &self.jobs {
                    let _ = jobs.send(Job { input, done });
                }
                result
            });
            self.queue.push_back((item, result));
        }
    }

    fn wait(&self, result: &Receiver<Loaded<R>>) -> Result<Loaded<R>, Stopped> {
        loop {
            if self.stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
                return Err(Stopped);
            }
            match result.recv_timeout(POLL) {
                Ok(loaded) => return Ok(loaded),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => unreachable!("读线程总会送回结果"),
            }
        }
    }
}

impl<X, J, R, I> Iterator for ReadAhead<'_, X, J, R, I>
where
    J: Send + 'static,
    R: Send + 'static,
    I: Iterator<Item = (X, Option<J>)>,
{
    type Item = Result<(X, Option<R>), Stopped>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.held > 0 {
            lock(&self.shared.memory).used -= std::mem::take(&mut self.held);
            self.shared.memory_changed.notify_all();
        }
        self.fill();
        let (item, result) = self.queue.pop_front()?;
        let Some(result) = result else {
            return Some(Ok((item, None)));
        };
        match self.wait(&result) {
            Err(stopped) => Some(Err(stopped)),
            Ok(loaded) => {
                self.held = loaded.cost;
                match loaded.result {
                    Ok(value) => Some(Ok((item, Some(value)))),
                    Err(panic) => resume_unwind(panic),
                }
            }
        }
    }
}

impl<X, J, R, I> Drop for ReadAhead<'_, X, J, R, I> {
    fn drop(&mut self) {
        // 在锁里改，免得读线程刚检查完、还没睡下就错过通知。
        {
            let _memory = lock(&self.shared.memory);
            self.shared.abandoned.store(true, Ordering::Relaxed);
        }
        self.shared.memory_changed.notify_all();
        self.jobs = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    fn jobs(count: u64) -> impl Iterator<Item = (u64, Option<u64>)> {
        (0..count).map(|i| (i, (i % 7 != 3).then_some(i)))
    }

    #[test]
    fn results_come_back_in_order() {
        let reads = ReadAhead::new(
            jobs(500),
            4,
            None,
            |_| 0,
            || {
                |i: u64| {
                    std::thread::sleep(Duration::from_micros(i * 37 % 300));
                    i * 2
                }
            },
        );
        let got: Vec<_> = reads.map(|read| read.unwrap()).collect();
        let want: Vec<_> = jobs(500).map(|(i, job)| (i, job.map(|j| j * 2))).collect();
        assert_eq!(got, want);
    }

    /// 同时占用的内存不超过上限，比上限还大的文件也能读完。
    #[test]
    fn memory_stays_within_the_limit() {
        let in_use = Arc::new(Mutex::new((0u64, 0u64)));
        let cost = |i: &u64| {
            if *i == 5 {
                MAX_BYTES * 2
            } else {
                MAX_BYTES / 3
            }
        };
        let seen = in_use.clone();
        let reads = ReadAhead::new((0..40).map(|i| (i, Some(i))), 8, None, cost, move || {
            let seen = seen.clone();
            move |i: u64| {
                let mut seen = seen.lock().unwrap();
                seen.0 += 1;
                seen.1 = seen.1.max(seen.0);
                i
            }
        });
        let mut count = 0;
        for read in reads {
            assert_eq!(read.unwrap().1, Some(count));
            count += 1;
            in_use.lock().unwrap().0 -= 1;
        }
        assert_eq!(count, 40);
        // 占位要等取下一项时才还，所以这里最多三个。
        assert!(in_use.lock().unwrap().1 <= 3);
    }

    #[test]
    fn stopping_does_not_wait_for_slow_files() {
        let stop = AtomicBool::new(false);
        let (release, wait) = channel::<()>();
        let wait = Arc::new(Mutex::new(wait));
        let started = Arc::new(AtomicUsize::new(0));
        let mut reads = ReadAhead::new((0..100).map(|i| (i, Some(i))), 2, Some(&stop), |_| 0, {
            let started = started.clone();
            move || {
                let (wait, started) = (wait.clone(), started.clone());
                move |i: u64| {
                    started.fetch_add(1, Ordering::Relaxed);
                    if i > 0 {
                        let _ = wait.lock().unwrap().recv();
                    }
                    i
                }
            }
        });
        assert_eq!(reads.next(), Some(Ok((0, Some(0)))));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::Relaxed);
            });
            let start = Instant::now();
            assert_eq!(reads.next(), Some(Err(Stopped)));
            assert!(start.elapsed() < Duration::from_secs(5));
        });
        drop(reads);
        drop(release);
        std::thread::sleep(Duration::from_millis(100));
        assert!(started.load(Ordering::Relaxed) <= 4, "剩下的文件不该再读");
    }

    #[test]
    fn panics_reach_the_caller() {
        let mut reads = ReadAhead::new(
            [((), Some(1))],
            2,
            None,
            |_| 0,
            || |_: i32| -> i32 { panic!("boom") },
        );
        assert!(catch_unwind(AssertUnwindSafe(|| reads.next())).is_err());
    }

    #[test]
    fn an_explicit_thread_count_is_used_as_is() {
        let rules = |read_threads| IndexRules {
            read_threads,
            ..IndexRules::default()
        };
        assert_eq!(thread_count(&rules(12), []), 12);
        assert!((1..=MAX_AUTO_THREADS).contains(&thread_count(&rules(0), [])));
    }
}
