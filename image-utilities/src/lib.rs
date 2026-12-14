//! Port of the BetterDiscord plugin "ImageUtilities" (DevilBro, 5.7.1): its context menu
//! entries for media, with the same rows, order, labels (en/ja by Discord's locale), URL
//! clean-up, places and reverse image search engines.
//!
//! "View Image" opens the picture in a dialog, and GIFs in the picker get the same actions on
//! right click. Phoenix has no hook into its image viewer, no image clipboard and no file
//! access, so BD's zoom lens, gallery, resizing, NSFW blur and "Copy / Save as" have no
//! equivalent. Phoenix's own
//! viewer saves and copies media; the "User Avatars" switch also unlocks that for avatars.
//! Group DM icons and stream previews have no menu to hang a row on.

use std::cell::{
   Cell,
   RefCell,
};

use sunbird::plugin::{
   discord::get as discord_get,
   entities::Message,
   http::open_url,
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      Hold,
      Kind,
      Spec,
      SwitchSpec,
      Value,
      define,
      get,
   },
   host::{
      defer,
      sleep,
   },
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      GifAction,
      Image,
      MenuTarget,
      MessageAction,
      Mounted,
      Node,
      PickedGif,
      ProfileTab,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_gif_action,
      add_menu_action,
      add_message_action,
      add_profile_tab,
      choose,
      copy as clipboard_copy,
      current_place,
      mount,
      open_dialog,
      toast,
   },
};
use exports::sunbird::plugin::ui_handler::Event;
use sunbird_sdk::{
   Slot,
   Tweak,
};

const TAG_MESSAGE: u32 = 0;
const TAG_USER: u32 = 1;
const TAG_GUILD: u32 = 2;
/// The avatar page's button, on builds without a menu on people.
const TAG_AVATAR_BUTTON: u32 = 3;
const TAG_LOCALE: u32 = 4;
const TAG_VIEWER: u32 = 5;
const TAG_GIF: u32 = 6;
/// Attachments carry no size, so the viewer draws into a fixed box.
const VIEWER_SIZE: u32 = 512;
const PICTURE_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M21 19V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2zM8.5 13.5l2.5 3 3.5-4.5 4.5 6H5l3.5-4.5z"/></svg>"##;
const LOCALE_TRIES: u32 = 120;

/// BD's `fileTypes`: extension, searchable, video.
const FILE_TYPES: [(&str, bool, bool); 16] = [
   ("3gp", false, true),
   ("avi", false, true),
   ("flv", false, true),
   ("jpeg", true, false),
   ("jpg", true, false),
   ("gif", true, false),
   ("mov", false, true),
   ("mp4", false, true),
   ("mpeg-1", false, true),
   ("mpeg-2", false, true),
   ("ogg", false, true),
   ("png", true, false),
   ("svg", false, false),
   ("webm", false, true),
   ("webp", true, false),
   ("wmv", false, true),
];

/// BD's `defaults.engines` without `_all`: key, name, URL prefix, raw (not encoded).
const ENGINES: [(&str, &str, &str, bool); 12] = [
   ("Baidu", "Baidu", "http://image.baidu.com/pcdutu?queryImageUrl=", false),
   ("Bing", "Bing", "https://www.bing.com/images/search?view=detailv2&iss=sbi&FORM=IRSBIQ&q=imgurl:", false),
   ("Google", "Google", "https://www.google.com/searchbyimage?sbisrc=cr_1&image_url=", false),
   ("GoogleLens", "Google Lens", "https://lens.google.com/uploadbyurl?url=", false),
   ("ImgOps", "ImgOps", "https://imgops.com/specialized+reverse/", true),
   ("IQDB", "IQDB", "https://iqdb.org/?url=", false),
   ("Reddit", "Reddit", "http://karmadecay.com/search?q=", false),
   ("SauceNAO", "SauceNAO", "https://saucenao.com/search.php?db=999&url=", false),
   ("Sogou", "Sogou", "http://pic.sogou.com/ris?flag=1&drag=0&flag=1&query=", false),
   ("TinEye", "TinEye", "https://tineye.com/search?url=", false),
   ("WhatAnime", "WhatAnime", "https://trace.moe/?url=", false),
   ("Yandex", "Yandex", "https://yandex.com/images/search?rpt=imageview&url=", false),
];

// ---- strings: BD's labels plus the Discord strings it borrows, en/ja ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
   En,
   Ja,
}

thread_local! {
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static GIF_ACTION: RefCell<Option<GifAction>> = const { RefCell::new(None) };
   static VIEWER: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   /// Where menus on people and servers are missing (arm64 macOS): a profile tab for avatars
   /// and a channel header button for the server icon.
   static FALLBACKS: RefCell<Fallbacks> = const { RefCell::new(Fallbacks { tab: None, header: None, page: None }) };
}

const STRINGS: &[(&str, &str, &str)] = &[
   ("context_imageactions", "Image Actions", "画像アクション"),
   ("context_videoactions", "Video Actions", "ビデオ アクション"),
   ("VIEW_IMAGE", "View Image", "画像を表示"),
   ("context_searchwith", "Search {{var0}} with ...", "{{var0}} を...で検索"),
   ("submenu_disabled", "All disabled", "すべて無効"),
   ("COPY_LINK", "Copy Link", "リンクをコピー"),
   ("COPY_MEDIA_LINK", "Copy Media Link", "メディアリンクをコピー"),
   ("OPEN_LINK", "Open Link", "リンクを開く"),
   ("LINK_COPIED", "Link copied!", "リンクをコピーしました！"),
   ("IMAGE", "Image", "画像"),
   ("VIDEO", "Video", "動画"),
   ("ALL", "All", "すべて"),
   ("SERVER_PROFILE", "Server Profile", "サーバープロフィール"),
   ("guildicon", "Server Icon", "サーバーアイコン"),
   ("guildbanner", "Server Banner", "サーバーバナー"),
   ("USER_AVATAR", "Avatar", "アバター"),
   ("NOT_IN_SERVER", "Open a server channel first", "サーバーのチャンネルを開いてください"),
];

fn t(key: &str) -> &'static str {
   let ja = LANG.get() == Lang::Ja;
   STRINGS
      .iter()
      .find(|(k, ..)| *k == key)
      .map_or("", |(_, en, jp)| if ja { jp } else { en })
}

// ---- settings: BD's "Context Menu Settings" ----

fn switch(key: String, title: String, default: bool, holds: Option<Hold>) -> Spec {
   Spec {
      key,
      title,
      description: None,
      kind: Kind::Switch(SwitchSpec { default, holds }),
   }
}

fn define_page() {
   const PLACES: &str = "Add additional Context Menu Entry for";
   let mut specs = vec![
      switch(
         "places.userAvatars".to_owned(),
         format!("{PLACES}: User Avatars"),
         true,
         Some(Hold::Tweak(Tweak::SaveAvatars.name().to_owned())),
      ),
      switch("places.guildIcons".to_owned(), format!("{PLACES}: Server Icons"), true, None),
      switch("places.emojis".to_owned(), format!("{PLACES}: Custom Emojis/Emotes"), true, None),
   ];
   specs.extend(ENGINES.iter().map(|(key, name, ..)| {
      switch(format!("engines.{key}"), format!("Reverse Image Search Engines: {name}"), true, None)
   }));
   define(&specs);
}

fn enabled(key: &str) -> bool {
   !matches!(get(key), Value::Switch(false))
}

// ---- URLs (BD's filterUrls, isValid, removeSizeInUrl, removeFormatInUrl) ----

struct Media {
   /// What the image shows from: BD's `file`.
   file:           String,
   /// Where it links to: BD's `original`.
   original:       String,
   file_type:      &'static str,
   guild_specific: bool,
}

fn path_of(url: &str) -> &str {
   let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
   let path = rest.find('/').map_or("", |at| &rest[at..]);
   path.split(['?', '#']).next().unwrap_or(path)
}

fn file_type(url: &str) -> Option<(&'static str, bool, bool)> {
   let path = path_of(url).to_ascii_lowercase();
   FILE_TYPES
      .iter()
      .find(|(ext, ..)| path.ends_with(&format!(".{ext}")) || path.ends_with(&format!("/{ext}")))
      .copied()
}

/// Discord's external proxy wraps the real URL after `/https/` or `/http/`.
fn unproxied(url: &str) -> String {
   if !url.contains("images-ext-1.discordapp.net/external/")
      && !url.contains("images-ext-2.discordapp.net/external/")
   {
      return url.to_owned();
   }
   if let Some((_, rest)) = url.rsplit_once("/https/") {
      return format!("https://{rest}");
   }
   if let Some((_, rest)) = url.rsplit_once("/http/") {
      return format!("http://{rest}");
   }
   url.to_owned()
}

/// `(file, original)` pairs to media rows, dropping unknown types and repeats.
fn filter_urls(urls: Vec<(String, String)>) -> Vec<Media> {
   let mut seen: Vec<String> = Vec::new();
   let mut out = Vec::new();
   for (src, original) in urls {
      if src.is_empty() || seen.contains(&src) {
         continue;
      }
      let file = unproxied(&src);
      let Some((ext, ..)) = file_type(&file) else {
         continue;
      };
      seen.push(src.clone());
      out.push(Media {
         guild_specific: src.starts_with("https://cdn.discordapp.com/guilds/") && src.contains("/users/"),
         file,
         original,
         file_type: ext,
      });
   }
   out
}

fn remove_size(url: &str) -> &str {
   let cut = ["width=", "height=", "size="]
      .iter()
      .flat_map(|key| ["?", "&"].map(|sep| url.find(&format!("{sep}{key}"))))
      .flatten()
      .min()
      .unwrap_or(url.len());
   &url[..cut]
}

fn remove_format(url: &str) -> String {
   let mut out = String::with_capacity(url.len());
   let mut rest = url;
   while let Some(at) = rest.find("format=") {
      out.push_str(&rest[..at]);
      let after = &rest[at + "format=".len()..];
      let letters = after.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(after.len());
      if letters == 0 {
         out.push_str("format=");
         rest = after;
         continue;
      }
      rest = after[letters..].strip_prefix('&').unwrap_or(&after[letters..]);
   }
   out.push_str(rest);
   out
}

/// What BD's "Copy Link" rows put on the clipboard.
fn clean_link(url: &str) -> String {
   let url = remove_format(remove_size(url));
   if url.contains("discordapp.com/avatars/") || url.contains("discordapp.com/icons/") {
      format!("{url}?size=4096")
   } else {
      url
   }
}

/// `encodeURIComponent`.
fn percent_encode(input: &str) -> String {
   input
      .bytes()
      .map(|b| match b {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
            (b as char).to_string()
         },
         _ => format!("%{b:02X}"),
      })
      .collect()
}

// ---- where media comes from ----

/// `<:name:id>` and `<a:name:id>` in a message's text.
fn custom_emojis(content: &str) -> Vec<(String, String)> {
   let mut out = Vec::new();
   let mut rest = content;
   while let Some(at) = rest.find('<') {
      rest = &rest[at + 1..];
      let Some(end) = rest.find('>') else {
         break;
      };
      let inner = &rest[..end];
      let animated = inner.starts_with("a:");
      let parts: Vec<&str> = inner.strip_prefix('a').unwrap_or(inner).split(':').collect();
      if let ["", name, id] = parts.as_slice()
         && !name.is_empty()
         && !id.is_empty()
         && id.bytes().all(|b| b.is_ascii_digit())
      {
         let url = format!(
            "https://cdn.discordapp.com/emojis/{id}.{}",
            if animated { "gif" } else { "png" }
         );
         out.push((url.clone(), url));
      }
      rest = &rest[end..];
   }
   out
}

fn message_media(message: &Message) -> Vec<Media> {
   let mut urls = Vec::new();
   for attachment in message.attachments() {
      let Some(url) = attachment.url() else {
         continue;
      };
      urls.push((attachment.proxy_url().unwrap_or_else(|| url.clone()), url));
   }
   for embed in message.embeds() {
      // BD links image/video embeds to the posted link, other embeds' media to themselves.
      let link = embed.url().filter(|_| matches!(embed.kind().as_deref(), Some("image" | "video" | "gifv")));
      for media in [embed.image(), embed.video(), embed.thumbnail()].into_iter().flatten() {
         let Some(url) = media.url() else {
            continue;
         };
         urls.push((media.proxy_url().unwrap_or_else(|| url.clone()), link.clone().unwrap_or(url)));
      }
   }
   if enabled("places.emojis") {
      urls.extend(custom_emojis(&message.content().unwrap_or_default()));
   }
   filter_urls(urls)
}

fn is_animated(hash: &str) -> bool {
   hash.starts_with("a_")
}

fn same(urls: Vec<String>) -> Vec<(String, String)> {
   urls.into_iter().map(|url| (url.clone(), url)).collect()
}

/// BD's `getAvatarURL(null, 4096)` as PNG plus the GIF when animated, then the server profile's.
async fn avatar_media(user: u64) -> Vec<Media> {
   let mut urls = Vec::new();
   if let Some(json) = fetch(format!("/users/{user}")).await {
      match json.get("avatar").and_then(|a| a.text()) {
         Some(hash) => {
            let base = format!("https://cdn.discordapp.com/avatars/{user}/{hash}");
            urls.push(format!("{base}.png?size=4096"));
            if is_animated(&hash) {
               urls.push(format!("{base}.gif?size=4096"));
            }
         },
         None => {
            let legacy = json
               .get("discriminator")
               .and_then(|d| d.text())
               .and_then(|d| d.parse::<u64>().ok())
               .filter(|d| *d != 0);
            let index = legacy.map_or((user >> 22) % 6, |d| d % 5);
            urls.push(format!("https://cdn.discordapp.com/embed/avatars/{index}.png"));
         },
      }
   }
   if let Some(guild) = current_place().guild {
      let member = fetch(format!("/guilds/{guild}/members/{user}")).await;
      if let Some(hash) = member.and_then(|m| m.get("avatar")?.text()) {
         let base = format!("https://cdn.discordapp.com/guilds/{guild}/users/{user}/avatars/{hash}");
         urls.push(format!("{base}.png?size=4096"));
         if is_animated(&hash) {
            urls.push(format!("{base}.gif?size=4096"));
         }
      }
   }
   filter_urls(same(urls))
}

async fn guild_icon_media(guild: u64) -> Vec<Media> {
   let Some(json) = fetch(format!("/guilds/{guild}")).await else {
      return Vec::new();
   };
   // BD offers the banner on the server header, which has no menu of its own here.
   let mut urls = Vec::new();
   for (key, folder) in [("icon", "icons"), ("banner", "banners")] {
      let Some(hash) = json.get(key).and_then(|hash| hash.text()) else {
         continue;
      };
      let base = format!("https://cdn.discordapp.com/{folder}/{guild}/{hash}");
      urls.push(format!("{base}.png?size=4096"));
      if is_animated(&hash) {
         urls.push(format!("{base}.gif?size=4096"));
      }
   }
   filter_urls(same(urls))
}

async fn fetch(path: String) -> Option<Json> {
   match discord_get(path.clone()).await {
      Ok(resp) if (200..300).contains(&resp.status) => Json::parse(&resp.body),
      Ok(resp) => {
         write(Level::Info, &format!("GET {path}: {}", resp.status));
         None
      },
      Err(err) => {
         write(Level::Warn, &format!("GET {path}: {err:?}"));
         None
      },
   }
}

// ---- BD's createSubMenus / createUrlMenu, as pickers ----

fn row(label: impl Into<String>, danger: bool) -> Choice {
   Choice {
      label: label.into(),
      icon: None,
      danger,
   }
}

fn open(url: &str) {
   if let Err(err) = open_url(url) {
      write(Level::Warn, &format!("open {url}: {err:?}"));
   }
}

type Engine = (&'static str, &'static str, &'static str, bool);

fn enabled_engines() -> Vec<&'static Engine> {
   ENGINES.iter().filter(|(key, ..)| enabled(&format!("engines.{key}"))).collect()
}

fn run_engine(engine: &Engine, media: &Media) {
   let (_, _, prefix, raw) = *engine;
   let query = if raw { media.original.clone() } else { percent_encode(&media.original) };
   open(&format!("{prefix}{query}"));
}

/// BD's search submenu: "All" in red, then each enabled engine.
async fn search(media: &Media, title: String) {
   let engines = enabled_engines();
   if let [only] = engines.as_slice() {
      run_engine(only, media);
      return;
   }
   let rows = std::iter::once(row(t("ALL"), true))
      .chain(engines.iter().map(|(_, name, ..)| row(*name, false)))
      .collect();
   match choose(Some(title), None, rows).await {
      Some(0) => engines.iter().for_each(|engine| run_engine(engine, media)),
      Some(at) => {
         if let Some(engine) = engines.get(at as usize - 1) {
            run_engine(engine, media);
         }
      },
      None => {},
   }
}

enum Row {
   View,
   CopyLink,
   CopyMediaLink,
   OpenLink,
   Search,
}

/// The picture and its type and address in a large dialog.
fn view(media: &Media) -> Result<Mounted, UiError> {
   let root = Node::create(TAG_VIEWER, &Component::Column(Stack {
      gap:   Space::Md,
      align: Align::Center,
      wrap:  false,
   }))?;
   let image = Node::create(TAG_VIEWER, &Component::Image(Image {
      url:    media.file.clone(),
      width:  VIEWER_SIZE,
      height: VIEWER_SIZE,
   }))?;
   let details = Node::create(TAG_VIEWER, &Component::Text(Text {
      value: format!("{} · {}", media.file_type.to_ascii_uppercase(), clean_link(&media.original)),
      style: TextStyle::Muted,
      color: None,
   }))?;
   root.insert(&image, None);
   root.insert(&details, None);
   open_dialog(
      &Dialog {
         title:    t("context_imageactions").to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      None,
   )
}

async fn url_menu(media: &Media) {
   let (_, searchable, video) = file_type(&media.file).unwrap_or(("", false, false));
   let kind = if video { t("VIDEO") } else { t("IMAGE") };
   let engines = enabled_engines();
   let search_label = t("context_searchwith").replace("{{var0}}", kind);
   let mut rows = Vec::new();
   // The image node draws pictures, not video; `searchable` is BD's list of those.
   if searchable {
      rows.push((Row::View, t("VIEW_IMAGE").to_owned()));
   }
   if !media.original.starts_with("data:") {
      rows.push((Row::CopyLink, t("COPY_LINK").to_owned()));
   }
   if media.file != media.original {
      rows.push((Row::CopyMediaLink, t("COPY_MEDIA_LINK").to_owned()));
   }
   if !media.original.starts_with("data:") {
      rows.push((Row::OpenLink, t("OPEN_LINK").to_owned()));
   }
   if searchable && !engines.is_empty() {
      let label = match engines.as_slice() {
         [(_, name, ..)] => search_label.replace("...", name),
         _ => search_label.clone(),
      };
      rows.push((Row::Search, label));
   }
   let title = if video { t("context_videoactions") } else { t("context_imageactions") };
   let labels = rows.iter().map(|(_, label)| row(label.clone(), false)).collect();
   let picked = choose(Some(title.to_owned()), None, labels).await;
   let Some((action, _)) = picked.and_then(|at| rows.get(at as usize)) else {
      return;
   };
   match action {
      Row::View => match view(media) {
         Ok(mounted) => VIEWER.set(Some(mounted)),
         Err(err) => {
            write(Level::Warn, &format!("viewer: {}", err.name()));
            open(&media.file);
         },
      },
      Row::CopyLink => {
         clipboard_copy(&clean_link(&media.original));
         toast(t("LINK_COPIED"));
      },
      Row::CopyMediaLink => {
         clipboard_copy(&clean_link(&media.file));
         toast(t("LINK_COPIED"));
      },
      Row::OpenLink => open(&media.original),
      Row::Search => search(media, search_label).await,
   }
}

/// One medium goes straight to its rows; several first get one row each, labeled as BD does.
async fn media_menu(media: Vec<Media>, prefix: Option<&str>) {
   let picked = match media.as_slice() {
      [] => return,
      [_] => 0,
      [first, ..] => {
         let rows = media
            .iter()
            .map(|m| {
               let parts = [
                  m.guild_specific.then(|| t("SERVER_PROFILE").to_owned()),
                  if m.file.contains("/banners/") { Some(t("guildbanner").to_owned()) } else { prefix.map(str::to_owned) },
                  Some(m.file_type.to_ascii_uppercase()),
               ];
               row(parts.into_iter().flatten().collect::<Vec<_>>().join(" "), false)
            })
            .collect();
         let video = file_type(&first.file).is_some_and(|(.., video)| video);
         let title = if video { t("context_videoactions") } else { t("context_imageactions") };
         match choose(Some(title.to_owned()), None, rows).await {
            Some(at) => at as usize,
            None => return,
         }
      },
   };
   if let Some(medium) = media.get(picked) {
      url_menu(medium).await;
   }
}

fn image_icon() -> Icon {
   Icon::Svg(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="M21 19V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2ZM8.5 13.5l2.5 3 3.5-4.5 4.5 6H5l3.5-4.5Z"/></svg>"##
         .to_owned(),
   )
}

fn entry() -> MessageAction {
   MessageAction {
      row:         Choice {
         label:  t("context_imageactions").to_owned(),
         icon:   Some(image_icon()),
         danger: false,
      },
      priority:    0,
      conditional: true,
      children:    Vec::new(),
   }
}

/// The rows carry localized labels, so they are added again once the locale is known.
struct Fallbacks {
   tab:    Option<ProfileTab>,
   header: Option<(Node, Mounted)>,
   page:   Option<(u64, Node, Mounted)>,
}

fn register() {
   ACTIONS.set(Vec::new());
   FALLBACKS.with_borrow_mut(|f| *f = Fallbacks { tab: None, header: None, page: None });
   let mut actions = Vec::new();
   match add_message_action(TAG_MESSAGE, &entry()) {
      Ok(action) => actions.push(action),
      Err(err) => write(Level::Warn, &format!("message action: {}", err.name())),
   }
   for (tag, target) in [(TAG_USER, MenuTarget::User), (TAG_GUILD, MenuTarget::Guild)] {
      match add_menu_action(tag, target, &entry()) {
         Ok(action) => actions.push(action),
         Err(UiError::NotOnThisPlatform) => fallback(target),
         Err(err) => write(Level::Warn, &format!("menu action: {}", err.name())),
      }
   }
   ACTIONS.set(actions);
   let row = entry().row;
   match add_gif_action(TAG_GIF, &row) {
      Ok(action) => GIF_ACTION.set(Some(action)),
      Err(err) => write(Level::Info, &format!("GIF menu: {}", err.name())),
   }
}

fn fallback(target: MenuTarget) {
   match target {
      MenuTarget::User if enabled("places.userAvatars") => {
         match add_profile_tab(TAG_USER, t("USER_AVATAR"), 0) {
            Ok(tab) => FALLBACKS.with_borrow_mut(|f| f.tab = Some(tab)),
            Err(err) => write(Level::Warn, &format!("avatar tab: {}", err.name())),
         }
      },
      MenuTarget::Guild if enabled("places.guildIcons") => {
         let button = Component::Button(Button {
            label:    t("guildicon").to_owned(),
            icon:     Some(Icon::Svg(PICTURE_SVG.to_owned())),
            style:    ButtonStyle::Icon,
            active:   false,
            disabled: false,
         });
         let mounted = Node::create(TAG_GUILD, &button)
            .map_err(|err| err.name())
            .and_then(|node| mount(Slot::HeaderActions.name(), &node).map(|m| (node, m)).map_err(|err| err.name()));
         match mounted {
            Ok(header) => FALLBACKS.with_borrow_mut(|f| f.header = Some(header)),
            Err(err) => write(Level::Warn, &format!("server icon button: {err}")),
         }
      },
      _ => {},
   }
}

/// The avatar page: the avatar and BD's "Image Actions" for it.
async fn show_avatar_page(user: u64) {
   let media = avatar_media(user).await;
   let Some(first) = media.first() else {
      return;
   };
   let page = (|| -> Result<(Node, Mounted), UiError> {
      let stack = Stack { gap: Space::Md, align: Align::Center, wrap: false };
      let root = Node::create(TAG_USER, &Component::Column(stack))?;
      let image = Node::create(TAG_USER, &Component::Image(Image { url: first.file.clone(), width: 256, height: 256 }))?;
      let button = Node::create(TAG_AVATAR_BUTTON, &Component::Button(Button {
         label:    t("context_imageactions").to_owned(),
         icon:     None,
         style:    ButtonStyle::Primary,
         active:   false,
         disabled: false,
      }))?;
      root.insert(&image, None);
      root.insert(&button, None);
      let mounted = FALLBACKS
         .with_borrow(|f| f.tab.as_ref().map(|tab| tab.show(user, &root)))
         .ok_or(UiError::NotOnThisPlatform)??;
      Ok((root, mounted))
   })();
   match page {
      Ok((root, mounted)) => FALLBACKS.with_borrow_mut(|f| f.page = Some((user, root, mounted))),
      Err(err) => write(Level::Warn, &format!("avatar page: {}", err.name())),
   }
}

// ---- Discord's locale, as BDFDB reads it ----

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
      register();
   }
   true
}

struct ImageUtilities;

#[sunbird_sdk::plugin(
   grants: [http, discord_read],
   description: "Adds context menu actions for images, videos, avatars, server icons and banners: copy link, open link and reverse image search",
   version: "5.8.0",
   author: "Fokiiiiiii (port), DevilBro (original)",
)]
impl Plugin for ImageUtilities {
   async fn init() -> Result<(), String> {
      define_page();
      register();
      if !load_locale().await {
         defer(TAG_LOCALE, 0);
      }
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      for _ in 0..LOCALE_TRIES {
         sleep(1000).await;
         if load_locale().await {
            return;
         }
      }
   }

   async fn setting_changed(key: String, _value: Value) {
      if key.starts_with("places.") {
         register();
      }
   }

   async fn ui_event(tag: u32, event: Event, place: Place) {
      match (tag, event) {
         (TAG_USER, Event::Opened(user)) => show_avatar_page(user).await,
         (TAG_VIEWER, Event::Dismissed) => VIEWER.set(None),
         (TAG_AVATAR_BUTTON, Event::Press) => {
            let user = FALLBACKS.with_borrow(|f| f.page.as_ref().map(|(user, ..)| *user));
            if let Some(user) = user {
               media_menu(avatar_media(user).await, None).await;
            }
         },
         (TAG_GUILD, Event::Press) => match place.guild.or(current_place().guild) {
            Some(guild) => media_menu(guild_icon_media(guild).await, Some(t("guildicon"))).await,
            None => toast(t("NOT_IN_SERVER")),
         },
         _ => {},
      }
   }

   async fn gif_action(_tag: u32, gif: PickedGif) {
      // `src` is the media the picker plays; `url` is its web page.
      let url = gif.src.unwrap_or(gif.url);
      media_menu(filter_urls(same(vec![url])), None).await;
   }

   fn action_visible(_tag: u32, message: &Message) -> bool {
      !message_media(message).is_empty()
   }

   async fn message_action(_tag: u32, _child: Option<u32>, message: &Message) {
      media_menu(message_media(message), None).await;
   }

   fn menu_action_visible(_tag: u32, target: MenuTarget, _id: u64) -> bool {
      match target {
         MenuTarget::User => enabled("places.userAvatars"),
         MenuTarget::Guild => enabled("places.guildIcons"),
         MenuTarget::Channel => false,
      }
   }

   async fn menu_action(_tag: u32, _child: Option<u32>, target: MenuTarget, id: u64) {
      match target {
         MenuTarget::User => media_menu(avatar_media(id).await, None).await,
         MenuTarget::Guild => media_menu(guild_icon_media(id).await, Some(t("guildicon"))).await,
         MenuTarget::Channel => {},
      }
   }
}
