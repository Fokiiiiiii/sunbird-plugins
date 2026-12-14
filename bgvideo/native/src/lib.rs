//! Native half of the BgVideo port: draws the background behind Phoenix's GPUI window, as
//! BD's `#bgVideo-wrapper` sits behind `#app-mount`. The WASM plugin loads it and sends BD's
//! settings through [`set_config`]; a worker applies them on the main thread.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      atomic::{
         AtomicBool,
         AtomicU32,
         Ordering,
      },
   },
   thread,
   time::Duration,
};

const TICK_SECONDS: f64 = 0.8;
const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp"];
/// BD: "Up to 3 restarts per minute."
const MAX_RECOVERIES_PER_MINUTE: u32 = 3;

pub type Reply = unsafe extern "C" fn(slot: *mut c_void, bytes: *const u8, len: usize);

#[repr(C)]
pub struct Api {
   pub version: u32,
   pub context: usize,
   pub log:     unsafe extern "C" fn(context: usize, level: u32, text: *const u8, len: usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReducedMotion {
   PauseVideo,
   HideMedia,
   Ignore,
}

/// BD's settings that shape the background, in BD's units: opacity, brightness and saturate
/// as factors, blur in px, the stall wait in seconds.
#[derive(Clone)]
struct Config {
   url:            String,
   opacity:        f64,
   blur:           f64,
   brightness:     f64,
   saturate:       f64,
   autoplay:       bool,
   looping:        bool,
   muted:          bool,
   reduced_motion: ReducedMotion,
   pause_hidden:   bool,
   auto_recover:   bool,
   stall_seconds:  f64,
}

/// `url|opacity|blur|brightness|saturate|autoplay|loop|muted|reducedMotion|pauseWhenHidden|autoRecover|stallSeconds`,
/// with BD's defaults for anything missing.
fn parse_config(text: &str) -> Config {
   let fields: Vec<&str> = text.split('|').collect();
   let num = |i: usize, default: f64, min: f64, max: f64| {
      fields
         .get(i)
         .and_then(|v| v.trim().parse::<f64>().ok())
         .filter(|v| v.is_finite())
         .map_or(default, |v| v.clamp(min, max))
   };
   let flag = |i: usize, default: bool| fields.get(i).map_or(default, |v| v.trim() == "1");
   Config {
      url:            fields.first().map_or("", |v| v.trim()).to_owned(),
      opacity:        num(1, 0.3, 0.0, 1.0),
      blur:           num(2, 1.2, 0.0, 20.0),
      brightness:     num(3, 0.88, 0.0, 2.0),
      saturate:       num(4, 1.08, 0.0, 3.0),
      autoplay:       flag(5, true),
      looping:        flag(6, true),
      muted:          flag(7, true),
      reduced_motion: match fields.get(8).map(|v| v.trim()) {
         Some("hideMedia") => ReducedMotion::HideMedia,
         Some("ignore") => ReducedMotion::Ignore,
         _ => ReducedMotion::PauseVideo,
      },
      pause_hidden:   flag(9, true),
      auto_recover:   flag(10, true),
      stall_seconds:  num(11, 5.0, 1.0, 30.0),
   }
}

/// Only ordinary titled windows get the background. The game overlay is borderless and floats
/// above the game, so a video behind it would cover the game.
fn wants_background(level: isize, style_mask: usize) -> bool {
   // NSNormalWindowLevel, NSWindowStyleMaskTitled.
   level == 0 && style_mask & 1 != 0
}

fn is_image(url: &str) -> bool {
   let path = url.split(['?', '#']).next().unwrap_or(url);
   path
      .rsplit_once('.')
      .is_some_and(|(_, ext)| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn store_config(next: Config) {
   if let Ok(mut guard) = CONFIG.lock() {
      // A new source, or looping switched, needs a new player; everything else is applied live.
      let rebuild = guard
         .as_ref()
         .is_none_or(|old| old.url != next.url || old.looping != next.looping);
      *guard = Some(next);
      if rebuild {
         DIRTY.store(true, Ordering::SeqCst);
      }
   }
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
/// Odd while running; a worker leaves once it changes.
static GENERATION: AtomicU32 = AtomicU32::new(0);
static DIRTY: AtomicBool = AtomicBool::new(false);
/// One instruction of GPUI's renderer: as compiled, and making its clear transparent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ClearPatch {
   at:          usize,
   opaque:      u32,
   transparent: u32,
}

const FMOV_D1_ONE: u32 = 0x1e6e_1001;
/// `fmov d1, d0`: d0 is the 0.0 set just before.
const FMOV_D1_D0: u32 = 0x1e60_4001;
/// `fmov s0, wzr`
const FMOV_S0_ZERO: u32 = 0x1e27_03e0;

/// `ldrb wN,[xM,#off]; cmp wN,#0` at `i`: returns the load's `(off, xM)`.
fn flag_test(code: &[u32], i: usize) -> Option<(u32, u32)> {
   let (ldrb, cmp) = (*code.get(i)?, *code.get(i + 1)?);
   let is_ldrb = ldrb & 0xffc0_0000 == 0x3940_0000;
   let is_cmp_zero = cmp & 0xffff_fc1f == 0x7100_001f && (cmp >> 5) & 0x1f == ldrb & 0x1f;
   (is_ldrb && is_cmp_zero).then_some(((ldrb >> 10) & 0xfff, (ldrb >> 5) & 0x1f))
}

/// GPUI's Metal renderer paints `(0,0,0,opaque ? 1 : 0)` from a bool it caches, not from the
/// layer, so its black hides the video under every transparent surface. It does so twice: the
/// clear of a whole frame (`movi v0.2d,#0; fmov d1,#1.0; fcsel d0,d1,d0,ne`) and, a little
/// further on, the clear of just the damaged region on a partial redraw such as a hover
/// (`fcsel s0,sA,sB,ne`). Both or neither: only unique matches are patched. Opaque layers
/// ignore alpha, so only the window made non-opaque changes.
fn find_clear_patches(code: &[u32]) -> Option<[ClearPatch; 2]> {
   const TAIL: [u32; 3] = [0x6f00_e400, FMOV_D1_ONE, 0x1e60_1c20];
   let mut full = code.windows(5).enumerate().filter_map(|(i, w)| {
      (w[2..] == TAIL).then_some((i, flag_test(code, i)?))
   });
   let (start, flag) = full.next()?;
   if full.next().is_some() {
      return None;
   }
   let end = code.len().min(start + 1024);
   let mut partial = (start + 5..end.saturating_sub(2)).filter(|&i| {
      let select = code[i + 2];
      // `fcsel s0, _, _, ne`
      flag_test(code, i) == Some(flag) && select & 0xffe0_fc1f == 0x1e20_1c00
   });
   let at = partial.next()? + 2;
   if partial.next().is_some() {
      return None;
   }
   Some([
      ClearPatch {
         at:          start + 3,
         opaque:      FMOV_D1_ONE,
         transparent: FMOV_D1_D0,
      },
      ClearPatch {
         at,
         opaque: code[at],
         transparent: FMOV_S0_ZERO,
      },
   ])
}

// `send!` already wraps its call in `unsafe`, so the arguments' own blocks look redundant.
#[cfg(target_os = "macos")]
#[allow(unused_unsafe)]
mod macos {
   use std::{
      ffi::{
         CStr,
         CString,
         c_char,
         c_void,
      },
      ptr,
      sync::{
         Mutex,
         atomic::Ordering,
      },
      time::Instant,
   };

   use super::{
      CONFIG,
      Config,
      DIRTY,
      MAX_RECOVERIES_PER_MINUTE,
      ReducedMotion,
      TICK_SECONDS,
      is_image,
      wants_background,
   };

   type Id = *mut c_void;
   type Sel = *mut c_void;
   type Class = *mut c_void;

   #[repr(C)]
   #[derive(Clone, Copy)]
   struct CGPoint {
      x: f64,
      y: f64,
   }

   #[repr(C)]
   #[derive(Clone, Copy)]
   struct CGSize {
      width:  f64,
      height: f64,
   }

   #[repr(C)]
   #[derive(Clone, Copy)]
   struct CGRect {
      origin: CGPoint,
      size:   CGSize,
   }

   #[link(name = "objc")]
   unsafe extern "C" {
      fn objc_getClass(name: *const c_char) -> Class;
      fn sel_registerName(name: *const c_char) -> Sel;
      fn objc_msgSend();
      fn objc_autoreleasePoolPush() -> *mut c_void;
      fn objc_autoreleasePoolPop(pool: *mut c_void);
   }

   // One block links every framework this file messages.
   #[allow(clippy::duplicated_attributes)]
   #[link(name = "Foundation", kind = "framework")]
   #[link(name = "AppKit", kind = "framework")]
   #[link(name = "AVFoundation", kind = "framework")]
   #[link(name = "QuartzCore", kind = "framework")]
   #[link(name = "CoreImage", kind = "framework")]
   #[link(name = "CoreMedia", kind = "framework")]
   unsafe extern "C" {
      static _dispatch_main_q: c_void;
      fn dispatch_async_f(
         queue: *const c_void,
         context: *mut c_void,
         work: unsafe extern "C" fn(*mut c_void),
      );
      static AVLayerVideoGravityResizeAspectFill: Id;
   }

   unsafe extern "C" {
      fn _dyld_image_count() -> u32;
      fn _dyld_get_image_header(index: u32) -> *const c_void;
      fn getsectiondata(
         header: *const c_void,
         segment: *const c_char,
         section: *const c_char,
         size: *mut usize,
      ) -> *mut u8;
   }

   unsafe extern "C" {
      static mach_task_self_: u32;
      fn vm_protect(task: u32, address: usize, size: usize, set_max: u32, prot: i32) -> i32;
      fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
      fn sys_icache_invalidate(start: *mut c_void, len: usize);
      fn task_threads(task: u32, threads: *mut *mut u32, count: *mut u32) -> i32;
      fn mach_thread_self() -> u32;
      fn thread_suspend(thread: u32) -> i32;
      fn thread_resume(thread: u32) -> i32;
      fn mach_port_deallocate(task: u32, name: u32) -> i32;
   }

   pub fn supported() -> bool {
      clear_patches().is_some()
   }

   /// GPUI's clear instructions by address, looked up once while they are still unpatched.
   fn clear_patches() -> Option<[super::ClearPatch; 2]> {
      static SITES: std::sync::OnceLock<Option<[super::ClearPatch; 2]>> = std::sync::OnceLock::new();
      *SITES.get_or_init(|| {
         let code = main_code();
         super::find_clear_patches(code).map(|sites| {
            sites.map(|p| super::ClearPatch {
               at: code.as_ptr() as usize + p.at * 4,
               ..p
            })
         })
      })
   }

   /// Writes one instruction the way Sunbird's own hooks do: a signed `__TEXT` page only
   /// takes write as a private copy (`VM_PROT_COPY`), which is not executable until restored,
   /// so every other thread is suspended meanwhile and nothing allocates in between.
   unsafe fn write_instruction(site: usize, value: u32) -> bool {
      const READ: i32 = 1;
      const WRITE: i32 = 2;
      const EXECUTE: i32 = 4;
      const COPY: i32 = 0x10;
      const PAGE: usize = 0x4000;
      let page = site & !(PAGE - 1);
      unsafe {
         let task = mach_task_self_;
         let this = mach_thread_self();
         let (mut threads, mut count) = (ptr::null_mut::<u32>(), 0u32);
         if task_threads(task, &mut threads, &mut count) != 0 {
            mach_port_deallocate(task, this);
            return false;
         }
         let list = std::slice::from_raw_parts(threads, count as usize);
         for &thread in list.iter().filter(|&&t| t != this) {
            thread_suspend(thread);
         }
         let ok = vm_protect(task, page, PAGE, 0, READ | WRITE | COPY) == 0;
         if ok {
            (site as *mut u32).write_volatile(value);
            sys_icache_invalidate(page as *mut c_void, PAGE);
         }
         vm_protect(task, page, PAGE, 0, READ | EXECUTE);
         for &thread in list.iter().filter(|&&t| t != this) {
            thread_resume(thread);
         }
         for &thread in list {
            mach_port_deallocate(task, thread);
         }
         mach_port_deallocate(task, this);
         vm_deallocate(task, threads as usize, count as usize * std::mem::size_of::<u32>());
         ok
      }
   }

   /// GPUI clears to transparent only while a background is shown.
   unsafe fn set_transparent_clear(on: bool) {
      let Some(sites) = clear_patches() else {
         return;
      };
      for site in sites {
         let (from, to) = if on {
            (site.opaque, site.transparent)
         } else {
            (site.transparent, site.opaque)
         };
         // SAFETY: `at` is an instruction inside the mapped main executable.
         if unsafe { (site.at as *const u32).read_volatile() } == from {
            unsafe { write_instruction(site.at, to) };
         }
      }
   }

   /// The main executable's `__TEXT,__text`, as instructions.
   pub fn main_code() -> &'static [u32] {
      const MH_EXECUTE: u32 = 2;
      // Inserted libraries come before the executable, so find it by file type.
      // SAFETY: dyld returns mapped Mach-O headers; `filetype` is the u32 at offset 12.
      let header = (0..unsafe { _dyld_image_count() })
         .map(|i| unsafe { _dyld_get_image_header(i) })
         .find(|&h| !h.is_null() && unsafe { (h as *const u32).add(3).read() } == MH_EXECUTE);
      let Some(header) = header else {
         return &[];
      };
      let mut size = 0usize;
      // SAFETY: `header` is the executable's; the names are NUL-terminated.
      let data =
         unsafe { getsectiondata(header, c"__TEXT".as_ptr(), c"__text".as_ptr(), &mut size) };
      if data.is_null() || !(data as usize).is_multiple_of(4) {
         return &[];
      }
      // SAFETY: dyld keeps the section mapped for the life of the process.
      unsafe { std::slice::from_raw_parts(data as *const u32, size / 4) }
   }

   /// `objc_msgSend` cast to the method's real signature.
   macro_rules! send {
      ($obj:expr, $sel:literal $(, $arg:expr => $ty:ty)* ; $ret:ty) => {{
         let f: unsafe extern "C" fn(Id, Sel $(, $ty)*) -> $ret =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
         unsafe { f($obj, sel(concat!($sel, "\0").as_bytes()) $(, $arg)*) }
      }};
   }

   unsafe fn cls(name: &[u8]) -> Class {
      unsafe { objc_getClass(name.as_ptr() as *const c_char) }
   }

   fn sel(name: &[u8]) -> Sel {
      unsafe { sel_registerName(name.as_ptr() as *const c_char) }
   }

   unsafe fn nsstring(text: &str) -> Id {
      let Ok(cstr) = CString::new(text) else {
         return ptr::null_mut();
      };
      let ptr = cstr.as_ptr();
      send!(unsafe { cls(b"NSString\0") }, "stringWithUTF8String:", ptr => *const c_char; Id)
   }

   unsafe fn number(value: f64) -> Id {
      send!(unsafe { cls(b"NSNumber\0") }, "numberWithDouble:", value => f64; Id)
   }

   /// BD takes a media URL or an absolute local path.
   unsafe fn nsurl(source: &str) -> Id {
      let text = unsafe { nsstring(source) };
      if text.is_null() {
         return ptr::null_mut();
      }
      let class = unsafe { cls(b"NSURL\0") };
      if source.starts_with('/') {
         send!(class, "fileURLWithPath:", text => Id; Id)
      } else {
         send!(class, "URLWithString:", text => Id; Id)
      }
   }

   struct Entry {
      window:    usize,
      host:      usize,
      layer:     usize,
      player:    usize,
      looper:    usize,
      image:     usize,
      filters:   (f64, f64, f64),
      stalled:   f64,
   }

   static ENTRIES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
   /// The current image source's bytes (a retained `NSData`, 0 when loading failed).
   static IMAGE: Mutex<Option<(String, usize)>> = Mutex::new(None);
   static RECOVERIES: Mutex<Option<(Instant, u32)>> = Mutex::new(None);

   /// BD's limit: up to 3 restarts in a one-minute window.
   fn take_recovery() -> bool {
      let Ok(mut guard) = RECOVERIES.lock() else {
         return false;
      };
      let now = Instant::now();
      let (start, count) = match *guard {
         Some((start, count)) if now.duration_since(start).as_secs() < 60 => (start, count),
         _ => (now, 0),
      };
      if count >= MAX_RECOVERIES_PER_MINUTE {
         *guard = Some((start, count));
         return false;
      }
      *guard = Some((start, count + 1));
      true
   }

   unsafe fn class_name(obj: Id) -> String {
      let name = send!(obj, "className"; Id);
      if name.is_null() {
         return String::new();
      }
      let utf8 = send!(name, "UTF8String"; *const c_char);
      if utf8.is_null() {
         return String::new();
      }
      unsafe { CStr::from_ptr(utf8) }.to_string_lossy().into_owned()
   }

   unsafe fn make_gpui_transparent(content_view: Id) {
      let subviews = send!(content_view, "subviews"; Id);
      if subviews.is_null() {
         return;
      }
      let count = send!(subviews, "count"; usize);
      for i in 0..count {
         let view = send!(subviews, "objectAtIndex:", i => usize; Id);
         if view.is_null() {
            continue;
         }
         let layer = send!(view, "layer"; Id);
         if !layer.is_null() && unsafe { class_name(layer) }.contains("CAMetalLayer") {
            send!(layer, "setOpaque:", false => bool; ());
         }
      }
   }

   unsafe fn release(obj: usize) {
      if obj != 0 {
         send!(obj as Id, "release"; ());
      }
   }

   unsafe fn clear_entries() {
      let Ok(mut list) = ENTRIES.lock() else {
         return;
      };
      for entry in list.drain(..) {
         if entry.player != 0 {
            send!(entry.player as Id, "pause"; ());
         }
         if entry.looper != 0 {
            send!(entry.looper as Id, "disableLooping"; ());
         }
         if entry.host != 0 {
            send!(entry.host as Id, "removeFromSuperview"; ());
         }
         unsafe {
            release(entry.player);
            release(entry.looper);
            release(entry.image);
            release(entry.host);
         }
      }
   }

   /// BD's CSS `filter: blur() saturate() brightness()` on the wrapper, as Core Image filters.
   unsafe fn set_filters(layer: Id, cfg: &Config) {
      let list = send!(unsafe { cls(b"NSMutableArray\0") }, "array"; Id);
      let add = |name: &str, key: &str, value: f64| {
         let name = unsafe { nsstring(name) };
         let filter = send!(unsafe { cls(b"CIFilter\0") }, "filterWithName:", name => Id; Id);
         if filter.is_null() {
            return;
         }
         send!(filter, "setDefaults"; ());
         let (value, key) = unsafe { (number(value), nsstring(key)) };
         send!(filter, "setValue:forKey:", value => Id, key => Id; ());
         send!(list, "addObject:", filter => Id; ());
      };
      if cfg.blur > 0.0 {
         add("CIGaussianBlur", "inputRadius", cfg.blur);
      }
      if cfg.saturate != 1.0 {
         add("CIColorControls", "inputSaturation", cfg.saturate);
      }
      if cfg.brightness != 1.0 {
         // CSS brightness() scales linearly; exposure in stops is the same scale as log2.
         add("CIExposureAdjust", "inputEV", cfg.brightness.max(0.001).log2());
      }
      send!(layer, "setFilters:", list => Id; ());
   }

   unsafe fn create(cfg: &Config, window: Id, content: Id, bounds: CGRect) -> Option<Entry> {
      let image_data = if is_image(&cfg.url) {
         let guard = IMAGE.lock().ok()?;
         match guard.as_ref() {
            Some((url, data)) if *url == cfg.url && *data != 0 => *data,
            _ => return None,
         }
      } else {
         0
      };

      let host = send!(send!(unsafe { cls(b"NSView\0") }, "alloc"; Id), "initWithFrame:", bounds => CGRect; Id);
      if host.is_null() {
         return None;
      }
      send!(host, "setWantsLayer:", true => bool; ());
      send!(host, "setAutoresizingMask:", 18usize => usize; ());

      let (layer, player, looper, image) = if image_data != 0 {
         let image = send!(send!(unsafe { cls(b"NSImage\0") }, "alloc"; Id), "initWithData:", image_data as Id => Id; Id);
         if image.is_null() {
            unsafe { release(host as usize) };
            return None;
         }
         let layer = send!(unsafe { cls(b"CALayer\0") }, "layer"; Id);
         send!(layer, "setContents:", image => Id; ());
         let gravity = unsafe { nsstring("resizeAspectFill") };
         send!(layer, "setContentsGravity:", gravity => Id; ());
         (layer, ptr::null_mut(), ptr::null_mut(), image)
      } else {
         let url = unsafe { nsurl(&cfg.url) };
         if url.is_null() {
            unsafe { release(host as usize) };
            return None;
         }
         let item = send!(unsafe { cls(b"AVPlayerItem\0") }, "playerItemWithURL:", url => Id; Id);
         let player = send!(send!(unsafe { cls(b"AVQueuePlayer\0") }, "alloc"; Id), "init"; Id);
         if item.is_null() || player.is_null() {
            unsafe { release(host as usize) };
            return None;
         }
         send!(player, "setMuted:", cfg.muted => bool; ());
         let looper = if cfg.looping {
            let looper = send!(unsafe { cls(b"AVPlayerLooper\0") }, "playerLooperWithPlayer:templateItem:", player => Id, item => Id; Id);
            if !looper.is_null() {
               send!(looper, "retain"; Id);
            }
            looper
         } else {
            send!(player, "insertItem:afterItem:", item => Id, ptr::null_mut::<c_void>() => Id; ());
            ptr::null_mut()
         };
         let layer = send!(unsafe { cls(b"AVPlayerLayer\0") }, "playerLayerWithPlayer:", player => Id; Id);
         send!(layer, "setVideoGravity:", unsafe { AVLayerVideoGravityResizeAspectFill } => Id; ());
         (layer, player, looper, ptr::null_mut())
      };

      send!(layer, "setFrame:", bounds => CGRect; ());
      send!(host, "setLayer:", layer => Id; ());
      send!(host, "setLayerUsesCoreImageFilters:", true => bool; ());

      let subviews = send!(content, "subviews"; Id);
      let first = if !subviews.is_null() && send!(subviews, "count"; usize) > 0 {
         send!(subviews, "objectAtIndex:", 0usize => usize; Id)
      } else {
         ptr::null_mut()
      };
      // NSWindowBelow: under GPUI's Metal view.
      send!(content, "addSubview:positioned:relativeTo:", host => Id, -1isize => isize, first => Id; ());

      Some(Entry {
         window: window as usize,
         host: host as usize,
         layer: layer as usize,
         player: player as usize,
         looper: looper as usize,
         image: image as usize,
         filters: (f64::NAN, f64::NAN, f64::NAN),
         stalled: 0.0,
      })
   }

   /// Opacity, filters, mute, reduced motion, pause-when-hidden and stall recovery: BD's
   /// `applyFilters`, `applyPlaybackSettings`, `applyReducedMotion`, `applyVisibilityState`
   /// and `scheduleVideoRecovery`.
   unsafe fn update(entry: &mut Entry, cfg: &Config, bounds: CGRect, visible: bool, reduce_motion: bool) {
      let host = entry.host as Id;
      let layer = entry.layer as Id;
      send!(host, "setFrame:", bounds => CGRect; ());
      send!(layer, "setFrame:", bounds => CGRect; ());
      send!(layer, "setOpacity:", cfg.opacity as f32 => f32; ());
      let filters = (cfg.blur, cfg.saturate, cfg.brightness);
      if entry.filters != filters {
         unsafe { set_filters(layer, cfg) };
         entry.filters = filters;
      }
      let hide = reduce_motion && cfg.reduced_motion == ReducedMotion::HideMedia;
      send!(host, "setHidden:", hide => bool; ());

      if entry.player == 0 {
         return;
      }
      let player = entry.player as Id;
      send!(player, "setMuted:", cfg.muted => bool; ());
      let motion_pause = reduce_motion && cfg.reduced_motion == ReducedMotion::PauseVideo;
      let should_play = cfg.autoplay && !hide && !motion_pause && (visible || !cfg.pause_hidden);
      // AVPlayerTimeControlStatus: 0 paused, 1 waiting to play, 2 playing.
      let status = send!(player, "timeControlStatus"; isize);
      if !should_play {
         if status != 0 {
            send!(player, "pause"; ());
         }
         entry.stalled = 0.0;
         return;
      }
      match status {
         0 => send!(player, "play"; ()),
         1 => entry.stalled += TICK_SECONDS,
         _ => entry.stalled = 0.0,
      }
      if cfg.auto_recover && entry.stalled >= cfg.stall_seconds {
         entry.stalled = 0.0;
         if take_recovery() {
            DIRTY.store(true, Ordering::SeqCst);
         }
      }
   }

   unsafe extern "C" fn apply_on_main(_ctx: *mut c_void) {
      let cfg = CONFIG.lock().ok().and_then(|g| g.clone());
      if DIRTY.swap(false, Ordering::SeqCst) {
         unsafe { clear_entries() };
      }
      let Some(cfg) = cfg.filter(|c| !c.url.is_empty()) else {
         unsafe { clear_entries() };
         unsafe { set_transparent_clear(false) };
         return;
      };
      unsafe { set_transparent_clear(true) };

      let app = send!(unsafe { cls(b"NSApplication\0") }, "sharedApplication"; Id);
      if app.is_null() {
         return;
      }
      let workspace = send!(unsafe { cls(b"NSWorkspace\0") }, "sharedWorkspace"; Id);
      let reduce_motion = !workspace.is_null() && send!(workspace, "accessibilityDisplayShouldReduceMotion"; bool);
      let app_hidden = send!(app, "isHidden"; bool);
      let windows = send!(app, "windows"; Id);
      if windows.is_null() {
         return;
      }
      let Ok(mut list) = ENTRIES.lock() else {
         return;
      };
      for i in 0..send!(windows, "count"; usize) {
         let win = send!(windows, "objectAtIndex:", i => usize; Id);
         if win.is_null() || !send!(win, "isVisible"; bool) {
            continue;
         }
         if !wants_background(send!(win, "level"; isize), send!(win, "styleMask"; usize)) {
            continue;
         }
         let content = send!(win, "contentView"; Id);
         if content.is_null() {
            continue;
         }
         let bounds = send!(content, "bounds"; CGRect);
         if bounds.size.width < 200.0 || bounds.size.height < 200.0 {
            continue;
         }
         unsafe { make_gpui_transparent(content) };

         // NSWindowOcclusionStateVisible = 1 << 1.
         let visible = !app_hidden && send!(win, "occlusionState"; usize) & 2 != 0;
         let entry = match list.iter().position(|e| e.window == win as usize) {
            Some(at) => &mut list[at],
            None => {
               let Some(entry) = (unsafe { create(&cfg, win, content, bounds) }) else {
                  continue;
               };
               list.push(entry);
               list.last_mut().expect("just pushed")
            },
         };
         unsafe { update(entry, &cfg, bounds, visible, reduce_motion) };
      }
   }

   /// Downloads an image source off the main thread, once per URL.
   pub fn prefetch_image() {
      let Some(url) = CONFIG.lock().ok().and_then(|g| g.as_ref().map(|c| c.url.clone())) else {
         return;
      };
      if url.is_empty() || !is_image(&url) {
         return;
      }
      if IMAGE.lock().ok().is_some_and(|g| g.as_ref().is_some_and(|(u, _)| *u == url)) {
         return;
      }
      let data = unsafe {
         let pool = objc_autoreleasePoolPush();
         let ns_url = nsurl(&url);
         let data = if ns_url.is_null() {
            ptr::null_mut()
         } else {
            send!(send!(cls(b"NSData\0"), "alloc"; Id), "initWithContentsOfURL:", ns_url => Id; Id)
         };
         objc_autoreleasePoolPop(pool);
         data as usize
      };
      if let Ok(mut guard) = IMAGE.lock()
         && let Some((_, old)) = guard.replace((url, data))
      {
         unsafe { release(old) };
      }
      DIRTY.store(true, Ordering::SeqCst);
   }

   pub fn tick() {
      unsafe {
         dispatch_async_f(&_dispatch_main_q as *const c_void, ptr::null_mut(), apply_on_main);
      }
   }

   pub fn shutdown() {
      unsafe extern "C" fn clear_on_main(_ctx: *mut c_void) {
         unsafe { clear_entries() };
         unsafe { set_transparent_clear(false) };
      }
      unsafe {
         dispatch_async_f(&_dispatch_main_q as *const c_void, ptr::null_mut(), clear_on_main);
      }
   }
}

fn start_worker() {
   let generation = GENERATION.load(Ordering::SeqCst);
   if generation % 2 == 1 {
      return;
   }
   let mine = generation + 1;
   GENERATION.store(mine, Ordering::SeqCst);
   thread::spawn(move || {
      while GENERATION.load(Ordering::SeqCst) == mine {
         #[cfg(target_os = "macos")]
         {
            macos::prefetch_image();
            macos::tick();
         }
         thread::sleep(Duration::from_secs_f64(TICK_SECONDS));
      }
   });
}

/// # Safety
///
/// `api` is null or points to Sunbird's `Api` for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sunbird_native_init(api: *const Api) -> i32 {
   // SAFETY: Sunbird passes its table, which starts with the version.
   let Some(api) = (unsafe { api.as_ref() }).filter(|api| api.version == 1) else {
      return -1;
   };
   #[cfg(target_os = "macos")]
   if !macos::supported() {
      let text = "GPUI's clear was not found in this Discord build; the background stays hidden";
      // SAFETY: `log` reads `len` bytes of `text`.
      unsafe { (api.log)(api.context, 1, text.as_ptr(), text.len()) };
   }
   start_worker();
   0
}

#[unsafe(no_mangle)]
pub extern "C" fn sunbird_native_unload() {
   let generation = GENERATION.load(Ordering::SeqCst);
   if generation % 2 == 1 {
      GENERATION.store(generation + 1, Ordering::SeqCst);
   }
   #[cfg(target_os = "macos")]
   macos::shutdown();
}

/// BD's settings from the plugin, as [`parse_config`] reads them.
///
/// # Safety
///
/// `arg` is null or points to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn set_config(arg: *const u8, len: usize, _reply: Reply, _slot: *mut c_void) {
   if arg.is_null() || len == 0 {
      return;
   }
   let slice = unsafe { std::slice::from_raw_parts(arg, len) };
   store_config(parse_config(&String::from_utf8_lossy(slice)));
   #[cfg(target_os = "macos")]
   macos::tick();
}

#[cfg(test)]
mod tests {
   use super::{
      ClearPatch,
      FMOV_D1_D0,
      FMOV_D1_ONE,
      FMOV_S0_ZERO,
      find_clear_patches,
      wants_background,
   };

   /// Discord Phoenix 0.1.0-dev.20261202: `ldrb w8,[x21,#0x9db]; cmp w8,#0` and the two
   /// selects that read it.
   const FULL: [u32; 5] = [0x3967_6ea8, 0x7100_011f, 0x6f00_e400, 0x1e6e_1001, 0x1e60_1c20];
   const PARTIAL: [u32; 3] = [0x3967_6ea8, 0x7100_011f, 0x1e29_1d40];
   const NOP: u32 = 0xd503_201f;

#[test]
   fn leaves_the_overlay_alone() {
      // The main window: normal level, titled with a full-size content view.
      assert!(wants_background(0, 1 | 2 | 4 | 8 | (1 << 15)));
      // Borderless, or floating above other apps.
      assert!(!wants_background(0, 0));
      assert!(!wants_background(1000, 1));
   }

   #[test]
   fn finds_both_clears() {
      let code = [&FULL[..], &[NOP], &PARTIAL].concat();
      assert_eq!(
         find_clear_patches(&code),
         Some([
            ClearPatch {
               at:          3,
               opaque:      FMOV_D1_ONE,
               transparent: FMOV_D1_D0,
            },
            ClearPatch {
               at:          8,
               opaque:      0x1e29_1d40,
               transparent: FMOV_S0_ZERO,
            },
         ])
      );
   }

   #[test]
   fn patches_nothing_unless_both_are_unique() {
      assert_eq!(find_clear_patches(&FULL), None);
      assert_eq!(find_clear_patches(&[&FULL[..], &FULL, &PARTIAL].concat()), None);
      assert_eq!(find_clear_patches(&[&FULL[..], &PARTIAL, &PARTIAL].concat()), None);
      let mut other_flag = PARTIAL;
      other_flag[0] = 0x3967_72a8; // a different offset
      assert_eq!(find_clear_patches(&[&FULL[..], &other_flag].concat()), None);
   }
}
