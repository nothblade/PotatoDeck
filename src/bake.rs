//! The bitmaps of one picture in one place, made once for each `Recipe` and kept, never made while painting:
//! a helper thread works on the pixels, one frame after the other, and until a new frame is there the last
//! one stays on the deck. While a slider is dragged there is one such thread at most for the picture. It
//! ends its frame, which is shown, and the next one starts with the newest numbers.

use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex, Weak};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::draw::Gfx;
use crate::theme::{bitmap_of, tell_news, Frames};
use crate::treat::{make, settled, Recipe};

/// The deck's window, which is painted again when a frame is there.
static DECK: AtomicIsize = AtomicIsize::new(0);

pub fn set_deck(deck: HWND) {
    DECK.store(deck.0 as isize, Ordering::Relaxed);
}

fn paint_again() {
    let deck = DECK.load(Ordering::Relaxed);
    if deck != 0 {
        let _ = unsafe { windows::Win32::Graphics::Gdi::InvalidateRect(HWND(deck as *mut core::ffi::c_void), None, false) };
    }
}

/// One frame is worked on at a time, whoever asked: that keeps the memory needed small. In the order of asking,
/// so that a long GIF does not hold up the others.
static LINE: Mutex<(u64, u64)> = Mutex::new((0, 0));
static NEXT: Condvar = Condvar::new();

struct Turn;

impl Turn {
    fn wait() -> Turn {
        let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
        let mine = line.0;
        line.0 += 1;
        while line.1 != mine {
            line = NEXT.wait(line).unwrap_or_else(|e| e.into_inner());
        }
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        LINE.lock().unwrap_or_else(|e| e.into_inner()).1 += 1;
        NEXT.notify_all();
    }
}

/// A frame's number, its width, height and pixels (none: the frame's own).
type Made = (usize, u32, u32, Option<Vec<u8>>);

struct Job {
    frames: Arc<Frames>,
    recipe: Recipe,
    stop: Arc<AtomicBool>,
    done: Receiver<Made>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Job {
    /// Makes every frame, beginning with `first`.
    fn start(frames: Arc<Frames>, first: usize, recipe: Recipe) -> Option<Job> {
        let stop = Arc::new(AtomicBool::new(false));
        // Few of them wait to be fetched: they are large.
        let (tx, done) = sync_channel::<Made>(1);
        let (all, stopped) = (frames.clone(), stop.clone());
        std::thread::Builder::new()
            .name("deck picture".into())
            .spawn(move || {
                // The sound goes before the picture.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                let n = all.frames.len();
                // One colour for all frames, found before the first.
                let found = std::panic::catch_unwind(|| {
                    let _turn = Turn::wait();
                    if stopped.load(Ordering::Relaxed) { None } else { settled(&all.frames, all.w, all.h, &recipe).ok() }
                });
                let Ok(Some(recipe)) = found else {
                    drop((tx, all));
                    return paint_again();
                };
                for i in (0..n).map(|i| (first + i) % n) {
                    let one = std::panic::catch_unwind(|| {
                        let _turn = Turn::wait();
                        if stopped.load(Ordering::Relaxed) {
                            return None;
                        }
                        make(&all.frames[i], all.w, all.h, &recipe).ok()
                    });
                    let Ok(Some((w, h, px))) = one else { break };
                    if tx.send((i, w, h, px)).is_err() {
                        break;
                    }
                    paint_again();
                }
                // The deck sees that nothing more comes: it may have to begin anew.
                drop((tx, all));
                paint_again();
            })
            .ok()?;
        Some(Job { frames, recipe, stop, done })
    }

    fn is_for(&self, frames: &Arc<Frames>, recipe: &Recipe) -> bool {
        Arc::ptr_eq(&self.frames, frames) && self.recipe == *recipe
    }
}

/// A bitmap and the number that tells its pixels from others (see `Gfx::picture`).
pub type Shown = (ID2D1Bitmap, [u64; 2]);

#[derive(Default)]
pub struct Bake {
    path: RefCell<String>,
    /// What `made` was made from and how, and that as a number.
    from: RefCell<Option<(Weak<Frames>, Recipe)>>,
    sign: Cell<u64>,
    /// One for each frame.
    made: RefCell<Vec<Option<ID2D1Bitmap>>>,
    last: RefCell<Option<Shown>>,
    job: RefCell<Option<Job>>,
    /// It could not be done (no memory): not tried again before something changes.
    failed: Cell<bool>,
}

fn sign_of(recipe: &Recipe) -> u64 {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(recipe)
}

impl Bake {
    /// They are those of this picture made after this recipe (or are being made).
    pub fn is_for(&self, path: &str, frames: &Arc<Frames>, recipe: &Recipe) -> bool {
        self.from.borrow().as_ref().is_some_and(|(from, how)| how == recipe && from.as_ptr() == Arc::as_ptr(frames)) && self.of(path)
    }

    pub fn of(&self, path: &str) -> bool {
        *self.path.borrow() == path
    }

    /// A bitmap could not be made: there is nothing new to show before something changes.
    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// There may be room now for what had none.
    pub fn try_again(&self) {
        self.fail(false);
    }

    /// The settings window says so when it changes.
    fn fail(&self, failed: bool) {
        if self.failed.replace(failed) != failed {
            tell_news();
        }
    }

    #[cfg(test)]
    pub fn pretend(&self, path: &str, frames: &Arc<Frames>, recipe: Recipe) {
        *self.path.borrow_mut() = path.to_string();
        *self.from.borrow_mut() = Some((Arc::downgrade(frames), recipe));
    }

    /// New ones, which show what these showed last until they have something of their own.
    pub fn after(&self) -> Bake {
        Bake { path: self.path.clone(), last: self.last.clone(), ..Default::default() }
    }

    /// Frame `shown` of the picture `path`, made after the recipe; or the frame that was there last, while
    /// this one is being made. None: nothing to show (yet).
    pub fn get(&self, g: &Gfx, path: &str, frames: &Arc<Frames>, shown: usize, recipe: Recipe) -> Option<Shown> {
        if *self.path.borrow() != path {
            self.clear();
            *self.path.borrow_mut() = path.to_string();
        }
        let same = self.from.borrow().as_ref().is_some_and(|(from, how)| from.as_ptr() == Arc::as_ptr(frames) && *how == recipe);
        let mut made = self.made.borrow_mut();
        if !same {
            made.clear();
            made.resize(frames.frames.len(), None);
            *self.from.borrow_mut() = Some((Arc::downgrade(frames), recipe));
            self.sign.set(sign_of(&recipe));
            self.fail(false);
        }
        if let Some(Some(bitmap)) = made.get(shown) {
            let new = (bitmap.clone(), self.id(frames, shown));
            // Taken on also while the others are still being made.
            if self.job.borrow().is_none() {
                return Some(new);
            }
        }
        self.fetch(g, frames, &recipe, &mut made);
        let mut last = self.last.borrow_mut();
        if made.get(shown)?.is_none() && !self.failed.get() {
            if recipe.quick() || DECK.load(Ordering::Relaxed) == 0 {
                let source = &frames.frames[shown];
                match settled(&frames.frames, frames.w, frames.h, &recipe).and_then(|recipe| make(source, frames.w, frames.h, &recipe)).and_then(|(w, h, px)| unsafe { bitmap_of(g, w, h, px.as_deref().unwrap_or(source)) }) {
                    Ok(bitmap) => made[shown] = Some(bitmap),
                    Err(_) => self.fail(true),
                }
            } else if self.job.borrow().is_none() {
                let job = Job::start(frames.clone(), shown, recipe);
                self.fail(job.is_none());
                *self.job.borrow_mut() = job;
            }
        }
        if let Some(bitmap) = &made[shown] {
            *last = Some((bitmap.clone(), self.id(frames, shown)));
        }
        last.clone()
    }

    fn id(&self, frames: &Frames, shown: usize) -> [u64; 2] {
        [frames.frames[shown].as_ptr() as u64, self.sign.get()]
    }

    /// Takes what the helper thread has made.
    fn fetch(&self, g: &Gfx, frames: &Arc<Frames>, recipe: &Recipe, made: &mut [Option<ID2D1Bitmap>]) {
        let mut slot = self.job.borrow_mut();
        let Some(job) = slot.as_ref() else { return };
        let wanted = job.is_for(frames, recipe);
        if !wanted {
            job.stop.store(true, Ordering::Relaxed);
        }
        match job.done.try_recv() {
            Ok((i, w, h, px)) => {
                let source = &job.frames.frames[i];
                let bitmap = unsafe { bitmap_of(g, w, h, px.as_deref().unwrap_or(source)) }.ok();
                self.fail(wanted && bitmap.is_none());
                if let Some(bitmap) = bitmap {
                    *self.last.borrow_mut() = Some((bitmap.clone(), [source.as_ptr() as u64, sign_of(&job.recipe)]));
                    if wanted {
                        made[i] = Some(bitmap);
                    }
                }
                // Of an older one no more than this is wanted.
                if !wanted || self.failed.get() {
                    *slot = None;
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.fail(wanted && made.iter().any(|one| one.is_none()));
                *slot = None;
            }
        }
    }

    /// Lets go of everything: another picture is shown, or the bitmaps' render target is gone.
    pub fn clear(&self) {
        self.job.replace(None);
        self.last.replace(None);
        self.from.replace(None);
        self.made.borrow_mut().clear();
        self.failed.set(false);
        self.path.borrow_mut().clear();
    }
}
