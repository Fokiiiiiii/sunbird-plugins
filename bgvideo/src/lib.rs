//! Port of the BetterDiscord plugin "BgVideo" (../BgVideo.plugin.js, 1.3.7).
//!
//! Same settings, defaults, units and en/ja strings (by Discord's locale). The media itself is
//! drawn behind Phoenix's window by the library in `native/`, which this plugin loads and
//! configures; the transparent background is a theme that clears Discord's base surfaces
//! and keeps cards, dialogs and inputs, as BD's CSS does.
//!
//! BD's sliders are in a dialog opened from the settings page; a value set there is kept in
//! storage and wins over the number field until that field is changed.
//! Host limits: settings pages have no custom editors, file pickers or a way to write a setting
//! back, so the recent list is a button, and BD's "Browse",
//! "Reset settings", status line, media cache and debug logging have no equivalent. AVPlayer
//! cannot play YouTube embeds, so YouTube links are refused with a toast.

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   appearance::{
      Look,
      theme_css,
   },
   discord::get as discord_get,
   host::{
      defer,
      sleep,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   native,
   settings::{
      Choice,
      Kind,
      Select,
      Spec,
      SwitchSpec,
      Value,
      define,
      get,
   },
   storage,
   types::Place,
   ui::{
      Align,
      Choice as Row,
      Component,
      Dialog,
      DialogSize,
      Mounted,
      Node,
      Slider,
      Space,
      Stack,
      Text,
      TextStyle,
      choose,
      open_dialog,
      toast,
   },
};

const APPLIED: &str = "mediaUrl";
const RECENT: &str = "recentSources";
/// The library, pinned by hash when the release is built.
const LIBRARY_URL: Option<&str> = option_env!("BGVIDEO_NATIVE_MACOS_ARM64_URL");
const LIBRARY_SHA256: Option<&str> = option_env!("BGVIDEO_NATIVE_MACOS_ARM64_SHA256");
const MAX_RECENT: usize = 5;
/// Slider tags are `TAG_SLIDER..`, in `SLIDERS` order.
const TAG_SLIDER: u32 = 10;
const TAG_DIALOG: u32 = 20;

/// Setting key, its section, unit, BD's default, minimum, maximum and step.
const SLIDERS: [(&str, &str, &str, f32, f32, f32, f32); 5] = [
   ("opacity", "appearance", "%", 30.0, 0.0, 100.0, 1.0),
   ("blur", "appearance", "px", 1.2, 0.0, 20.0, 0.1),
   ("brightness", "appearance", "%", 88.0, 0.0, 200.0, 1.0),
   ("saturate", "appearance", "%", 108.0, 0.0, 300.0, 1.0),
   ("stallThresholdSeconds", "advanced", "s", 5.0, 1.0, 30.0, 1.0),
];

const MEDIA_EXTENSIONS: [&str; 11] = [
   "mp4", "webm", "ogv", "ogg", "png", "jpg", "jpeg", "gif", "webp", "avif", "bmp",
];
const YOUTUBE_HOSTS: [&str; 5] = [
   "youtube.com",
   "m.youtube.com",
   "music.youtube.com",
   "youtu.be",
   "youtube-nocookie.com",
];

/// Discord's base surfaces; BD's CSS clears the same ones and keeps dialogs and cards.
// Direct tokens only: alias names (`bg-primary`, `background-secondary`, ...) make the theme
// engine derive modal/card/input/popout colors from them, which turns dialogs see-through.
const CLEARED_SURFACES: [&str; 7] = [
   "background-base-lowest",
   "background-base-lower",
   "background-base-low",
   "background-secondary-alt",
   "chat-background-default",
   "channel-background-default",
   "home-background",
];

// ---- strings (BD's STRINGS table, en/ja) ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
   En,
   Ja,
}

thread_local! {
   static LIBRARY: Cell<Option<u32>> = const { Cell::new(None) };
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
   /// The open slider dialog and its value labels, in `SLIDERS` order.
   static DIALOG: RefCell<Option<(Mounted, Vec<Node>)>> = const { RefCell::new(None) };
}

const STRINGS: &[(&str, &str, &str)] = &[
   ("mediaUrl", "Background URL or file", "背景のURL・ファイル"),
   ("mediaUrlHint", "Media URL, YouTube link, or local file (up to 200 MiB).", "動画・画像・YouTubeのURL、またはローカルファイル（200MiBまで）。"),
   ("recentSources", "Recent backgrounds", "最近使った背景"),
   ("transparentBackground", "Make Discord's background transparent", "Discordの背景を透明にする"),
   ("transparentBackgroundHint", "Keep cards and dialogs readable.", "カードとダイアログの背景は残します。"),
   ("apply", "Apply", "適用"),
   ("preview", "Preview", "プレビュー"),
   ("appearance", "Appearance", "見た目"),
   ("sliders", "Adjust with sliders", "スライダーで調整"),
   ("opacity", "Opacity", "不透明度"),
   ("blur", "Blur", "ぼかし"),
   ("blurHint", "Higher values use more GPU.", "大きいほどGPUの負荷が増えます。"),
   ("brightness", "Brightness", "明るさ"),
   ("saturate", "Saturation", "彩度"),
   ("playback", "Playback", "再生"),
   ("autoplay", "Autoplay", "自動再生"),
   ("loop", "Loop", "ループ"),
   ("muted", "Muted", "ミュート"),
   ("advanced", "Advanced", "詳細"),
   ("reducedMotion", "When reduced motion is on", "「視差効果を減らす」がオンのとき"),
   ("reducedMotionHint", "Follows the system's reduce motion setting.", "OSの「視差効果を減らす」設定に従います。"),
   ("pauseVideo", "Pause video, hide animated images", "動画を止め、動く画像は隠す"),
   ("hideMedia", "Hide the background", "背景を隠す"),
   ("ignoreMotion", "Keep playing", "そのまま再生"),
   ("pauseWhenHidden", "Pause while Discord is hidden", "Discordが見えていないときは止める"),
   ("pauseWhenHiddenHint", "Saves CPU and GPU.", "CPU・GPUの使用を抑えます。"),
   ("autoRecover", "Restart stalled videos", "止まった動画を再開する"),
   ("autoRecoverHint", "Up to 3 restarts per minute.", "1分に3回まで再開します。"),
   ("stallThreshold", "Wait before restarting", "再開までの待ち時間"),
   ("stallThresholdHint", "Seconds before retrying.", "再開までの秒数。"),
   ("statusPreview", "Previewing, not saved", "プレビュー中（未保存）"),
   ("invalidUrl", "Use an http(s) media or YouTube URL, or an absolute path to a supported video or image.", "動画・画像・YouTubeのhttp(s)リンク、または対応する動画・画像ファイルの絶対パスを入力してください。"),
   ("noSource", "Enter a URL and press Apply.", "URLを入力して「適用」を押してください。"),
   ("applied", "Background applied.", "背景を適用しました。"),
   ("removed", "Background removed.", "背景を外しました。"),
   // Not in BD: Phoenix plays media with AVPlayer, which has no YouTube embed.
   ("youtubeUnsupported", "YouTube backgrounds can't play in Discord Phoenix.", "Discord PhoenixではYouTubeの背景は再生できません。"),
];

fn t(key: &str) -> &'static str {
   let ja = LANG.get() == Lang::Ja;
   STRINGS
      .iter()
      .find(|(k, ..)| *k == key)
      .map_or("", |(_, en, jp)| if ja { jp } else { en })
}

/// BD's slider names show their unit; Phoenix's number fields have none, so it goes in the title.
fn titled(category: &str, key: &str, unit: &str) -> String {
   let unit = if unit.is_empty() { String::new() } else { format!(" ({unit})") };
   format!("{}: {}{unit}", t(category), t(key))
}

fn switch(key: &str, title: String, note: Option<&str>, default: bool) -> Spec {
   Spec {
      key:         key.to_owned(),
      title,
      description: note.map(|n| t(n).to_owned()),
      kind:        Kind::Switch(SwitchSpec {
         default,
         holds: None,
      }),
   }
}

fn number(key: &str, title: String, note: Option<&str>, default: f64) -> Spec {
   Spec {
      key: key.to_owned(),
      title,
      description: note.map(|n| t(n).to_owned()),
      kind: Kind::Number(default),
   }
}

fn button(key: &str, title: &str) -> Spec {
   Spec {
      key:         key.to_owned(),
      title:       title.to_owned(),
      description: None,
      kind:        Kind::Button(None),
   }
}

/// BD's `buildSettingsPanel`, in order, with BD's defaults.
fn define_page() {
   define(&[
      Spec {
         key:         "mediaUrlDraft".to_owned(),
         title:       t("mediaUrl").to_owned(),
         description: Some(t("mediaUrlHint").to_owned()),
         kind:        Kind::Text(String::new()),
      },
      button("apply", t("apply")),
      button("preview", t("preview")),
      button("recentSources", t("recentSources")),
      button("sliders", t("sliders")),
      number("opacity", titled("appearance", "opacity", "%"), None, 30.0),
      number("blur", titled("appearance", "blur", "px"), Some("blurHint"), 1.2),
      number("brightness", titled("appearance", "brightness", "%"), None, 88.0),
      number("saturate", titled("appearance", "saturate", "%"), None, 108.0),
      switch(
         "transparentBackground",
         format!("{}: {}", t("appearance"), t("transparentBackground")),
         Some("transparentBackgroundHint"),
         true,
      ),
      switch("youtubeAutoplay", titled("playback", "autoplay", ""), None, true),
      switch("youtubeLoop", titled("playback", "loop", ""), None, true),
      switch("youtubeMuted", titled("playback", "muted", ""), None, true),
      Spec {
         key:         "reducedMotionBehavior".to_owned(),
         title:       titled("advanced", "reducedMotion", ""),
         description: Some(t("reducedMotionHint").to_owned()),
         kind:        Kind::Select(Select {
            options: [
               ("pauseVideo", "pauseVideo"),
               ("hideMedia", "hideMedia"),
               ("ignore", "ignoreMotion"),
            ]
            .into_iter()
            .map(|(value, label)| {
               Choice {
                  value: value.to_owned(),
                  label: t(label).to_owned(),
               }
            })
            .collect(),
            default: "pauseVideo".to_owned(),
         }),
      },
      switch(
         "pauseWhenHidden",
         titled("advanced", "pauseWhenHidden", ""),
         Some("pauseWhenHiddenHint"),
         true,
      ),
      switch(
         "autoRecoverPlayback",
         titled("advanced", "autoRecover", ""),
         Some("autoRecoverHint"),
         true,
      ),
      number(
         "stallThresholdSeconds",
         titled("advanced", "stallThreshold", "s"),
         Some("stallThresholdHint"),
         5.0,
      ),
   ]);
}

fn read_bool(key: &str) -> bool {
   !matches!(get(key), Value::Switch(false))
}

fn read_number(key: &str, default: f64, min: f64, max: f64) -> f64 {
   let slid = storage::get(&format!("slider.{key}")).and_then(|v| v.parse::<f64>().ok());
   match slid.map_or_else(|| get(key), Value::Number) {
      Value::Number(n) if n.is_finite() => n.clamp(min, max),
      _ => default,
   }
}

fn read_text(key: &str) -> String {
   match get(key) {
      Value::Text(text) => text.trim().to_owned(),
      _ => String::new(),
   }
}

// ---- sources (BD's resolveMediaSource) ----

#[derive(PartialEq, Eq)]
enum Source {
   Media,
   YouTube,
}

fn has_media_extension(path: &str) -> bool {
   path
      .rsplit_once('.')
      .filter(|(_, ext)| !ext.contains('/'))
      .is_some_and(|(_, ext)| MEDIA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn resolve(url: &str) -> Option<Source> {
   // The native config is `|`-separated.
   if url.is_empty() || url.contains('|') {
      return None;
   }
   let local = url
      .strip_prefix("file://localhost")
      .or_else(|| url.strip_prefix("file://"))
      .unwrap_or(url);
   if local.starts_with('/') {
      let bare = !local.contains(['?', '#']) || !url.starts_with("file:");
      return (bare && has_media_extension(local)).then_some(Source::Media);
   }
   let rest = url
      .strip_prefix("https://")
      .or_else(|| url.strip_prefix("http://"))?;
   let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
   let (authority, tail) = rest.split_at(end);
   if authority.is_empty() || authority.contains('@') {
      return None;
   }
   let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
   let host = host.strip_prefix("www.").unwrap_or(&host);
   if YOUTUBE_HOSTS.contains(&host) {
      let names_video = tail.contains("v=")
         || tail.contains("list=")
         || (host == "youtu.be" && tail.len() > 1)
         || ["/embed/", "/v/", "/shorts/", "/live/"].iter().any(|p| tail.starts_with(p));
      return names_video.then_some(Source::YouTube);
   }
   let path = tail.split(['?', '#']).next().unwrap_or("");
   has_media_extension(path).then_some(Source::Media)
}

// ---- storage (JSON text, as BD's `BdApi.Data`) ----

fn json_string(text: &str) -> String {
   let mut out = String::from("\"");
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn save(key: &str, json: &str) {
   if let Err(err) = storage::set(key, json) {
      write(Level::Warn, &format!("saving {key}: {err:?}"));
   }
}

fn applied() -> String {
   storage::get(APPLIED)
      .and_then(|text| Json::parse(&text)?.text())
      .unwrap_or_default()
}

fn recent() -> Vec<String> {
   storage::get(RECENT)
      .and_then(|text| Json::parse(&text))
      .map(|list| list.items().iter().filter_map(|item| item.text()).collect())
      .unwrap_or_default()
}

/// BD's `rememberSource`: newest first, no duplicates, five at most.
fn remember(url: &str) {
   let mut list = recent();
   list.retain(|item| item != url);
   list.insert(0, url.to_owned());
   list.truncate(MAX_RECENT);
   let items: Vec<String> = list.iter().map(|item| json_string(item)).collect();
   save(RECENT, &format!("[{}]", items.join(",")));
}

// ---- output ----

/// What `native/` reads, in its field order.
fn push_native(url: &str) {
   let flag = |key| if read_bool(key) { "1" } else { "0" };
   let reduced = match read_text("reducedMotionBehavior").as_str() {
      "hideMedia" => "hideMedia",
      "ignore" => "ignore",
      _ => "pauseVideo",
   };
   let payload = format!(
      "{url}|{}|{}|{}|{}|{}|{}|{}|{reduced}|{}|{}|{}",
      read_number("opacity", 30.0, 0.0, 100.0) / 100.0,
      read_number("blur", 1.2, 0.0, 20.0),
      read_number("brightness", 88.0, 0.0, 200.0) / 100.0,
      read_number("saturate", 108.0, 0.0, 300.0) / 100.0,
      flag("youtubeAutoplay"),
      flag("youtubeLoop"),
      flag("youtubeMuted"),
      flag("pauseWhenHidden"),
      flag("autoRecoverPlayback"),
      read_number("stallThresholdSeconds", 5.0, 1.0, 30.0),
   );
   let Some(library) = LIBRARY.get() else {
      return;
   };
   if let Err(err) = native::call(library, "set_config", payload.as_bytes()) {
      write(Level::Warn, &format!("configuring the background: {err}"));
   }
}

fn slider_label(at: usize, value: f64) -> Component {
   let (key, category, unit, ..) = SLIDERS[at];
   let key = if key == "stallThresholdSeconds" { "stallThreshold" } else { key };
   Component::Text(Text {
      value: format!("{}: {value}", titled(category, key, unit)),
      style: TextStyle::Label,
      color: None,
   })
}

/// BD's sliders. `Err` on builds without Discord's controls.
fn slider_dialog() -> Result<(Mounted, Vec<Node>), String> {
   let fail = |err| format!("{err:?}");
   let root = Node::create(TAG_DIALOG, &Component::Column(Stack {
      gap:   Space::Sm,
      align: Align::Stretch,
      wrap:  false,
   }))
   .map_err(fail)?;
   let mut labels = Vec::new();
   for (at, (tag, (key, _, _, default, min, max, step))) in (TAG_SLIDER..).zip(SLIDERS).enumerate() {
      let value = read_number(key, f64::from(default), f64::from(min), f64::from(max));
      let label = Node::create(TAG_DIALOG, &slider_label(at, value)).map_err(fail)?;
      root.insert(&label, None);
      labels.push(label);
      let slider = Node::create_slider(tag, &Slider {
         min,
         max,
         step,
         value: value as f32,
         marks: vec![],
      })
      .map_err(fail)?;
      root.insert(&slider, None);
   }
   let mounted = open_dialog(
      &Dialog {
         title:    t("sliders").to_owned(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )
   .map_err(fail)?;
   Ok((mounted, labels))
}

fn slide(tag: u32, text: &str) {
   let Some(at) = tag.checked_sub(TAG_SLIDER).map(|i| i as usize).filter(|i| *i < SLIDERS.len()) else {
      return;
   };
   let Ok(value) = text.parse::<f64>() else {
      return;
   };
   // Round to the slider's step, so 1.2 doesn't read back as 1.2000000476837158.
   let value = (value * 10.0).round() / 10.0;
   save(&format!("slider.{}", SLIDERS[at].0), &value.to_string());
   DIALOG.with_borrow(|dialog| {
      if let Some(label) = dialog.as_ref().and_then(|(_, labels)| labels.get(at)) {
         let _ = label.update(&slider_label(at, value));
      }
   });
   push_native(&applied());
}

fn apply_transparency() {
   if !read_bool("transparentBackground") {
      LOOK.set(None);
      return;
   }
   let vars: String = CLEARED_SURFACES
      .iter()
      .map(|token| format!("--{token}: rgba(0, 0, 0, 0); "))
      .collect();
   match theme_css(&format!(":root {{ {vars}}}")) {
      Ok(look) => LOOK.set(Some(look)),
      Err(err) => write(Level::Warn, &format!("transparent background: {err:?}")),
   }
}

/// BD's Apply: an empty field removes the background, anything else must resolve.
fn apply(url: &str) {
   match resolve(url) {
      _ if url.is_empty() => {
         save(APPLIED, "\"\"");
         push_native("");
         toast(t("removed"));
      },
      Some(Source::Media) => {
         save(APPLIED, &json_string(url));
         remember(url);
         push_native(url);
         toast(t("applied"));
      },
      Some(Source::YouTube) => toast(t("youtubeUnsupported")),
      None => toast(t("invalidUrl")),
   }
}

fn preview(url: &str) {
   match resolve(url) {
      Some(Source::Media) => {
         push_native(url);
         toast(t("statusPreview"));
      },
      Some(Source::YouTube) => toast(t("youtubeUnsupported")),
      None if url.is_empty() => toast(t("noSource")),
      None => toast(t("invalidUrl")),
   }
}

// ---- Discord's locale, as BD reads `document.documentElement.lang` ----

fn base64_decode(text: &str) -> Vec<u8> {
   let mut out = Vec::new();
   let (mut acc, mut bits) = (0u32, 0u32);
   for byte in text.bytes() {
      let v = match byte {
         b'A'..=b'Z' => byte - b'A',
         b'a'..=b'z' => byte - b'a' + 26,
         b'0'..=b'9' => byte - b'0' + 52,
         b'+' | b'-' => 62,
         b'/' | b'_' => 63,
         _ => break,
      };
      acc = (acc << 6) | u32::from(v);
      bits += 6;
      if bits >= 8 {
         bits -= 8;
         out.push((acc >> bits) as u8);
      }
   }
   out
}

fn varint(buf: &[u8], at: &mut usize) -> Option<u64> {
   let mut value = 0;
   for shift in (0..64).step_by(7) {
      let byte = *buf.get(*at)?;
      *at += 1;
      value |= u64::from(byte & 0x7f) << shift;
      if byte & 0x80 == 0 {
         return Some(value);
      }
   }
   None
}

/// The bytes of length-delimited field `number`, last occurrence.
fn bytes_of(buf: &[u8], number: u64) -> Option<&[u8]> {
   let (mut at, mut found) = (0, None);
   while at < buf.len() {
      let key = varint(buf, &mut at)?;
      match key & 7 {
         0 => {
            varint(buf, &mut at)?;
         },
         1 => at += 8,
         2 => {
            let len = usize::try_from(varint(buf, &mut at)?).ok()?;
            let bytes = buf.get(at..at + len)?;
            at += len;
            if key >> 3 == number {
               found = Some(bytes);
            }
         },
         5 => at += 4,
         _ => return None,
      }
   }
   found
}

/// False until the session is up.
async fn load_locale() -> bool {
   let Ok(resp) = discord_get("/users/@me/settings-proto/1".to_owned()).await else {
      return false;
   };
   let Some(proto) = Json::parse(&resp.body).and_then(|j| j.get("settings")?.text()).map(|b| base64_decode(&b)) else {
      return true;
   };
   // localization (12) -> locale (1, a StringValue) -> value (1)
   let locale = bytes_of(&proto, 12).and_then(|l| bytes_of(l, 1)).and_then(|w| bytes_of(w, 1));
   if locale.is_some_and(|l| l.starts_with(b"ja")) {
      LANG.set(Lang::Ja);
      define_page();
   }
   true
}

struct BgVideo;

#[sunbird_sdk::plugin(
   grants: [discord_read, native],
   description: "Plays a looping video or image behind Discord's window",
   version: "1.4.0",
   author: "Fokiiiiiii",
   platform: ["macos-arm64"],
   warning: "Downloads and runs native code inside Discord, which patches two of its drawing instructions so the video shows through",
)]
impl Plugin for BgVideo {
   async fn init() -> Result<(), String> {
      define_page();
      let (url, sha256) = LIBRARY_URL.zip(LIBRARY_SHA256).ok_or("no native library in this build")?;
      LIBRARY.set(Some(native::load(url.to_owned(), sha256.to_owned()).await?));
      apply_transparency();
      push_native(&applied());
      if !load_locale().await {
         defer(1, 0);
      }
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      for _ in 0..120 {
         sleep(1000).await;
         if load_locale().await {
            return;
         }
      }
   }

   async fn setting_changed(key: String, _value: Value) {
      if SLIDERS.iter().any(|(slider, ..)| *slider == key) {
         save(&format!("slider.{key}"), "");
      }
      match key.as_str() {
         // A draft until Apply, as BD's source editor.
         "mediaUrlDraft" => {},
         "transparentBackground" => apply_transparency(),
         _ => push_native(&applied()),
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match event {
         Event::Input(value) => slide(tag, &value),
         Event::Dismissed if tag == TAG_DIALOG => DIALOG.set(None),
         _ => {},
      }
   }

   async fn setting_pressed(key: String) {
      match key.as_str() {
         "sliders" => match slider_dialog() {
            Ok(dialog) => DIALOG.set(Some(dialog)),
            Err(err) => {
               write(Level::Warn, &format!("sliders: {err}"));
               toast(&err);
            },
         },
         "apply" => apply(&read_text("mediaUrlDraft")),
         "preview" => preview(&read_text("mediaUrlDraft")),
         "recentSources" => {
            let list = recent();
            if list.is_empty() {
               toast(t("noSource"));
               return;
            }
            let rows = list
               .iter()
               .map(|url| {
                  Row {
                     label:  url.clone(),
                     icon:   None,
                     danger: false,
                  }
               })
               .collect::<Vec<_>>();
            if let Some(at) = choose(Some(t("recentSources").to_owned()), None, rows).await
               && let Some(url) = list.get(at as usize)
            {
               apply(url);
            }
         },
         _ => {},
      }
   }
}
