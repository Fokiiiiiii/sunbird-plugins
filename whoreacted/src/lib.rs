//! Port of the BetterDiscord plugin "WhoReacted" (../WhoReacted.plugin.js, 1.1.0).
//!
//! Same settings, defaults, ranges, filters, thresholds, visible-only loading and strings (en/ja
//! by Discord's locale). Phoenix decorates a message with text, not images, so instead of avatars
//! in each pill every reaction gets a line under its message (`👍 Alice, Bob +3`), and a click on
//! a line lists its reactors with their avatars. BD's overlap and gap sliders and its settings
//! preview only shape the inline avatars, so they have no equivalent.

mod pure;

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::VecDeque,
};

use pure::{
   avatar_url,
   encode,
   exceeds,
   line,
   split_count,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
      get as discord_get,
      observe,
   },
   entities::{
      Body,
      Message,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      current_user,
      defer,
      sleep,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      Slider as Range,
      SwitchSpec,
      Value,
      define_page as define,
      get,
   },
   stores::drawn_message,
   ui::{
      Align,
      ClickSpot,
      Component,
      Decorator,
      Dialog,
      DialogSize,
      Image,
      Mounted,
      Node,
      Piece,
      Rendered,
      Scroll,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
      add_message_click,
      clicked_decoration,
      clicked_on,
      decorate,
      open_dialog,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
};

const MAX_CACHE: usize = 1000;
const FETCH_INTERVAL_MS: u32 = 300;
const FETCHED_MAX: usize = 500;
const RETRIES: u32 = 120;
/// `deferred`.
const TAG_LOCALE: u32 = 1;
const TAG_DRAIN: u32 = 2;
/// Gateway events, in `EVENTS` order; from `TAG_RELATIONSHIP` the block list changed.
const TAG_REMOVE: u32 = 1;
const TAG_REMOVE_ALL: u32 = 2;
const TAG_REMOVE_EMOJI: u32 = 3;
const TAG_RELATIONSHIP: u32 = 4;
const EVENTS: [&str; 6] = [
   "MESSAGE_REACTION_ADD",
   "MESSAGE_REACTION_REMOVE",
   "MESSAGE_REACTION_REMOVE_ALL",
   "MESSAGE_REACTION_REMOVE_EMOJI",
   "RELATIONSHIP_ADD",
   "RELATIONSHIP_REMOVE",
];

// ---- strings (BD's STRINGS table, en/ja) ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
   En,
   Ja,
}

fn t(key: &str) -> &'static str {
   let ja = LANG.get() == Lang::Ja;
   match key {
      "max" if ja => "アバター: 1つのリアクションに表示する数",
      "max" => "Avatars: Avatars per reaction",
      "avatarSize" if ja => "アバター: サイズ",
      "avatarSize" => "Avatars: Size",
      "avatarSizeNote" if ja => "行をクリックして開く一覧のアバターの大きさです。",
      "avatarSizeNote" => "The size of the avatars in the list a click on a line opens.",
      "hideSelf" if ja => "表示しない人: 自分",
      "hideSelf" => "Hide: Yourself",
      "hideBots" if ja => "表示しない人: ボット",
      "hideBots" => "Hide: Bots",
      "hideBlocked" if ja => "表示しない人: ブロック中のユーザー",
      "hideBlocked" => "Hide: Blocked users",
      "autoFetch" if ja => "読み込み: リアクションした人を自動で読み込む",
      "autoFetch" => "Loading: Load reactors automatically",
      "autoFetchNote" if ja => "画面に見えているリアクションだけを1件ずつ読み込み、マウスを乗せなくても表示します。",
      "autoFetchNote" => "Loads who reacted for the reactions on screen, one request at a time, so they show without hovering.",
      "emojiThreshold" if ja => "リアクションが多いメッセージ: 絵文字の種類",
      "emojiThreshold" => "Messages with many reactions: Kinds of emoji",
      "emojiThresholdNote" if ja => "絵文字の種類がこの数を超えるメッセージでは表示しません。（0 でオフ）",
      "emojiThresholdNote" => "Hide reactors on messages with more kinds of emoji than this. (0 = Off)",
      "reactionsTotalThreshold" if ja => "リアクションが多いメッセージ: リアクションの合計",
      "reactionsTotalThreshold" => "Messages with many reactions: Total reactions",
      "reactionsTotalThresholdNote" if ja => "リアクションの合計がこの数を超えるメッセージでは表示しません。（0 でオフ）",
      "reactionsTotalThresholdNote" => "Hide reactors on messages with more reactions in total than this. (0 = Off)",
      "reactionsPerEmojiThreshold" if ja => "リアクションが多いメッセージ: 1つの絵文字のリアクション数",
      "reactionsPerEmojiThreshold" => "Messages with many reactions: Reactions on one emoji",
      "reactionsPerEmojiThresholdNote" if ja => "1つの絵文字のリアクションがこの数を超えると表示しません。（0 でオフ）",
      "reactionsPerEmojiThresholdNote" => "Hide reactors when a single emoji has more reactions than this. (0 = Off)",
      _ => "",
   }
}

fn more(n: u32) -> String {
   if LANG.get() == Lang::Ja { format!("ほか{n}人") } else { format!("{n} more") }
}

// ---- settings (BD's defaults and slider ranges) ----

/// (key, default, min, max, step)
const NUMBERS: [(&str, f64, f64, f64, f64); 5] = [
   ("max", 6.0, 1.0, 20.0, 1.0),
   ("avatarSize", 20.0, 8.0, 48.0, 1.0),
   ("emojiThreshold", 10.0, 0.0, 20.0, 1.0),
   ("reactionsTotalThreshold", 500.0, 0.0, 10000.0, 10.0),
   ("reactionsPerEmojiThreshold", 100.0, 0.0, 500.0, 5.0),
];

fn number_range(key: &str) -> (f64, f64, f64, f64) {
   NUMBERS
      .iter()
      .find(|n| n.0 == key)
      .map_or((0.0, 0.0, 0.0, 1.0), |&(_, default, min, max, step)| (default, min, max, step))
}

fn field(key: &str, note: Option<&str>, kind: FieldKind) -> Field {
   Field {
      key: key.to_owned(),
      title: t(key).to_owned(),
      description: note.map(|k| t(k).to_owned()),
      kind,
   }
}

fn slider(key: &str, note: Option<&str>) -> Field {
   let (default, min, max, step) = number_range(key);
   field(key, note, FieldKind::Slider(Range { default, min, max, step }))
}

fn switch(key: &str, note: Option<&str>, default: bool) -> Field {
   field(key, note, FieldKind::Basic(Kind::Switch(SwitchSpec { default, holds: None })))
}

fn define_page() {
   define(&[
      slider("max", None),
      slider("avatarSize", Some("avatarSizeNote")),
      switch("hideSelf", None, false),
      switch("hideBots", None, false),
      switch("hideBlocked", None, false),
      switch("autoFetch", Some("autoFetchNote"), true),
      slider("emojiThreshold", Some("emojiThresholdNote")),
      slider("reactionsTotalThreshold", Some("reactionsTotalThresholdNote")),
      slider("reactionsPerEmojiThreshold", Some("reactionsPerEmojiThresholdNote")),
   ]);
}

fn setting_bool(key: &str, default: bool) -> bool {
   match get(key) {
      Value::Switch(b) => b,
      _ => default,
   }
}

/// A number setting clamped to BD's slider range.
fn setting_u32(key: &str) -> u32 {
   let (default, min, max, _) = number_range(key);
   let value = match get(key) {
      Value::Number(n) if n.is_finite() => n,
      _ => default,
   };
   value.round().clamp(min, max) as u32
}

// ---- state ----

#[derive(Clone)]
struct Reactor {
   id:     u64,
   name:   String,
   bot:    bool,
   avatar: String,
}

#[derive(Clone)]
struct Emoji {
   /// As the reactions endpoint takes it: `name` or `name:id`.
   key:   String,
   /// As markup, so custom emojis draw as images.
   label: String,
   /// As plain text.
   title: String,
}

/// One of BD's pills: an emoji's normal and super reactions are apart.
struct Reaction {
   emoji: Emoji,
   burst: bool,
   count: u32,
   users: Vec<Reactor>,
}

struct Entry {
   message:   u64,
   channel:   u64,
   reactions: Vec<Reaction>,
}

thread_local! {
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static CACHE: RefCell<VecDeque<Entry>> = const { RefCell::new(VecDeque::new()) };
   static BLOCKED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
   static FETCHED: RefCell<VecDeque<(u64, String, bool)>> = const { RefCell::new(VecDeque::new()) };
   static QUEUE: RefCell<VecDeque<(u64, u64, String, bool)>> = const { RefCell::new(VecDeque::new()) };
   static BUSY: Cell<bool> = const { Cell::new(false) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static CLICK: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static DIALOG: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   static SUBS: RefCell<Vec<Subscription>> = const { RefCell::new(Vec::new()) };
   static OBSERVER: RefCell<Option<Interceptor>> = const { RefCell::new(None) };
}

fn invalidate(message: Option<u64>) {
   DECORATOR.with_borrow(|d| {
      if let Some(d) = d {
         d.invalidate(message);
      }
   });
}

fn emoji_of(emoji: &Json) -> Emoji {
   let name = emoji.get("name").and_then(|v| v.text()).unwrap_or_default();
   match emoji.get("id").and_then(|v| v.text()).filter(|id| !id.is_empty()) {
      Some(id) => {
         let animated = emoji.get("animated").and_then(|v| v.boolean()).unwrap_or(false);
         Emoji {
            key:   format!("{name}:{id}"),
            label: format!("<{}:{name}:{id}>", if animated { "a" } else { "" }),
            title: format!(":{name}:"),
         }
      },
      None => Emoji { key: name.clone(), label: name.clone(), title: name },
   }
}

fn user_of(user: &Json) -> Option<Reactor> {
   let id = user.get("id")?.unsigned()?;
   let text = |key: &str| user.get(key).and_then(|v| v.text()).filter(|s| !s.is_empty());
   Some(Reactor {
      id,
      name: text("global_name").or_else(|| text("username")).unwrap_or_else(|| id.to_string()),
      bot: user.get("bot").and_then(|v| v.boolean()).unwrap_or(false),
      avatar: avatar_url(id, text("avatar").as_deref(), &text("discriminator").unwrap_or_default()),
   })
}

/// The pills of a message's `reactions`.
fn pills(reactions: &Json) -> Vec<(Emoji, bool, u32)> {
   let number = |value: &Json, key: &str| value.get(key).and_then(|n| n.unsigned()).map(|n| n as u32);
   let mut pills = Vec::new();
   for reaction in reactions.items() {
      let Some(emoji) = reaction.get("emoji").map(|e| emoji_of(&e)) else {
         continue;
      };
      let details = reaction.get("count_details");
      let (normal, burst) = split_count(
         number(&reaction, "count").unwrap_or(0),
         details.as_ref().and_then(|d| number(d, "normal")),
         details.as_ref().and_then(|d| number(d, "burst")),
      );
      if normal > 0 {
         pills.push((emoji.clone(), false, normal));
      }
      if burst > 0 {
         pills.push((emoji, true, burst));
      }
   }
   pills
}

/// Records a message's pills, keeping the people already loaded.
fn store(message: u64, channel: u64, pills: Vec<(Emoji, bool, u32)>) {
   CACHE.with_borrow_mut(|cache| {
      let at = cache.iter().position(|e| e.message == message);
      let mut old = at.and_then(|at| cache.remove(at)).map(|e| e.reactions).unwrap_or_default();
      let reactions = pills
         .into_iter()
         .map(|(emoji, burst, count)| {
            let users = old
               .iter()
               .position(|r| r.emoji.key == emoji.key && r.burst == burst)
               .map(|i| old.swap_remove(i).users)
               .unwrap_or_default();
            Reaction { emoji, burst, count, users }
         })
         .collect();
      if cache.len() >= MAX_CACHE {
         cache.pop_front();
      }
      cache.push_back(Entry { message, channel, reactions });
   });
}

/// The reactions of a message no response has told us about, from Discord's drawn copy.
fn seed(message: u64) {
   if CACHE.with_borrow(|c| c.iter().any(|e| e.message == message)) {
      return;
   }
   let Some(drawn) = drawn_message(message) else {
      return;
   };
   if let Some(channel) = drawn.channel() {
      store(message, channel, drawn.json().get("reactions").map(|r| pills(&r)).unwrap_or_default());
   }
}

fn update(message: u64, f: impl FnOnce(&mut Entry)) {
   CACHE.with_borrow_mut(|cache| {
      if let Some(entry) = cache.iter_mut().find(|e| e.message == message) {
         f(entry);
      }
   });
}

// ---- BD's rules ----

/// BD's `_exceedsReactionThresholds`.
fn hidden(entry: &Entry) -> bool {
   let mut kinds: Vec<(&str, u32)> = Vec::new();
   for reaction in &entry.reactions {
      match kinds.iter_mut().find(|k| k.0 == reaction.emoji.key) {
         Some(kind) => kind.1 += reaction.count,
         None => kinds.push((&reaction.emoji.key, reaction.count)),
      }
   }
   let counts: Vec<u32> = kinds.iter().map(|k| k.1).collect();
   exceeds(
      &counts,
      setting_u32("emojiThreshold"),
      setting_u32("reactionsTotalThreshold"),
      setting_u32("reactionsPerEmojiThreshold"),
   )
}

fn visible(users: &[Reactor]) -> Vec<&Reactor> {
   let me = current_user();
   let (no_self, no_bots, no_blocked) =
      (setting_bool("hideSelf", false), setting_bool("hideBots", false), setting_bool("hideBlocked", false));
   BLOCKED.with_borrow(|blocked| {
      users
         .iter()
         .filter(|u| !(no_self && me == Some(u.id)))
         .filter(|u| !(no_bots && u.bot))
         .filter(|u| !(no_blocked && blocked.contains(&u.id)))
         .collect()
   })
}

// ---- loading (BD's fetch queue: what is on screen, one request at a time, 300 ms apart) ----

fn first_fetch(message: u64, key: &str, burst: bool) -> bool {
   FETCHED.with_borrow_mut(|done| {
      if done.iter().any(|(m, k, b)| *m == message && k == key && *b == burst) {
         return false;
      }
      if done.len() >= FETCHED_MAX {
         done.pop_front();
      }
      done.push_back((message, key.to_owned(), burst));
      true
   })
}

fn forget(message: u64, key: &str, burst: bool) {
   FETCHED.with_borrow_mut(|done| done.retain(|(m, k, b)| !(*m == message && k == key && *b == burst)));
}

/// Queues the people of a drawn message that are not loaded yet.
fn want(entry: &Entry) {
   if !setting_bool("autoFetch", true) {
      return;
   }
   let max = setting_u32("max");
   for reaction in &entry.reactions {
      if reaction.users.len() < reaction.count.min(max) as usize
         && first_fetch(entry.message, &reaction.emoji.key, reaction.burst)
      {
         let wanted = (entry.channel, entry.message, reaction.emoji.key.clone(), reaction.burst);
         QUEUE.with_borrow_mut(|q| q.push_back(wanted));
      }
   }
}

async fn fetch(channel: u64, message: u64, key: &str, burst: bool) {
   let path = format!(
      "/channels/{channel}/messages/{message}/reactions/{}?limit=100&type={}",
      encode(key),
      u8::from(burst)
   );
   for _ in 0..2 {
      let resp = match discord_get(path.clone()).await {
         Ok(resp) => resp,
         Err(err) => {
            write(Level::Warn, &format!("reactors: {err:?}"));
            break;
         },
      };
      if resp.status == 429 {
         let wait = Json::parse(&resp.body).and_then(|j| j.get("retry_after")?.number()).unwrap_or(5.0);
         sleep((wait * 1000.0).clamp(1000.0, 60_000.0) as u32).await;
         continue;
      }
      if resp.status != 200 {
         write(Level::Warn, &format!("reactors: HTTP {}", resp.status));
         return;
      }
      let users: Vec<Reactor> =
         Json::parse(&resp.body).map(|j| j.items().iter().filter_map(user_of).collect()).unwrap_or_default();
      update(message, |entry| {
         if let Some(reaction) = entry.reactions.iter_mut().find(|r| r.emoji.key == key && r.burst == burst) {
            reaction.count = reaction.count.max(users.len() as u32);
            reaction.users = users;
         }
      });
      invalidate(Some(message));
      return;
   }
   // Not loaded (rate limit or no connection): a later draw asks again.
   forget(message, key, burst);
}

async fn drain() {
   if BUSY.replace(true) {
      return;
   }
   // Newest first, as BD: what was drawn last is what is being looked at.
   while let Some((channel, message, key, burst)) = QUEUE.with_borrow_mut(VecDeque::pop_back) {
      fetch(channel, message, &key, burst).await;
      sleep(FETCH_INTERVAL_MS).await;
   }
   BUSY.set(false);
}

async fn load_blocked() {
   let Ok(resp) = discord_get("/users/@me/relationships".to_owned()).await else {
      return;
   };
   let ids = Json::parse(&resp.body)
      .map(|j| {
         j.items()
            .iter()
            .filter(|r| r.get("type").and_then(|v| v.integer()) == Some(2))
            .filter_map(|r| r.get("id")?.unsigned())
            .collect()
      })
      .unwrap_or_default();
   BLOCKED.set(ids);
}

// ---- the list a click opens ----

fn label(value: String, style: TextStyle) -> Result<Node, UiError> {
   Node::create(0, &Component::Text(Text { value, style, color: None }))
}

/// The people of one line with their avatars. False when there is no such line.
fn show_reactors(message: u64, at: usize) -> Result<bool, UiError> {
   let found = CACHE.with_borrow(|cache| {
      let reaction = cache.iter().find(|e| e.message == message)?.reactions.get(at)?;
      let users: Vec<Reactor> = visible(&reaction.users).into_iter().cloned().collect();
      Some((format!("{} {}", reaction.emoji.title, reaction.count), reaction.count, users))
   });
   let Some((title, count, users)) = found else {
      return Ok(false);
   };
   let list = Node::create(0, &Component::Scroll(Scroll { max_height: Some(420), columns: 1 }))?;
   let size = setting_u32("avatarSize");
   let remaining = count.saturating_sub(users.len() as u32);
   for user in users {
      let row = Node::create(0, &Component::Row(Stack { gap: Space::Sm, align: Align::Center, wrap: false }))?;
      row.insert(&Node::create(0, &Component::Image(Image { url: user.avatar, width: size, height: size }))?, None);
      row.insert(&label(user.name, TextStyle::Body)?, None);
      list.insert(&row, None);
   }
   if remaining > 0 {
      list.insert(&label(format!("+{remaining} ({})", more(remaining)), TextStyle::Muted)?, None);
   }
   let dialog = Dialog { title, subtitle: None, size: DialogSize::Small };
   DIALOG.set(Some(open_dialog(&dialog, &list, None)?));
   Ok(true)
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
      invalidate(None);
   }
   true
}

struct WhoReacted;

#[sunbird_sdk::plugin(
   grants: [gateway, discord_read],
   description: "Shows who reacted under each message; click a line for their avatars",
   version: "1.2.0",
   min_sunbird: "2026.12.19.2012",
   author: "Fokiiiiiii (modernized rewrite), jaimeadf (original)",
)]
impl Plugin for WhoReacted {
   async fn init() -> Result<(), String> {
      define_page();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      let mut subs = Vec::new();
      for (tag, event) in (0_u32..).zip(EVENTS) {
         subs.push(subscribe(tag, event, all).map_err(|e| format!("{e:?}"))?);
      }
      SUBS.set(subs);
      OBSERVER.set(Some(observe(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      })));
      DECORATOR.set(Some(
         decorate(0, Decoration::MessageContentMarkup.name(), 0).map_err(|e| e.name().to_owned())?,
      ));
      CLICK.set(Some(add_message_click(0).map_err(|e| e.name().to_owned())?));
      if load_locale().await {
         load_blocked().await;
      } else {
         defer(TAG_LOCALE, 0);
      }
      Ok(())
   }

   async fn deferred(tag: u32, _id: u64) {
      if tag == TAG_DRAIN {
         drain().await;
         return;
      }
      // The locale and blocked list, once the session is up.
      for _ in 0..RETRIES {
         sleep(1000).await;
         if load_locale().await {
            load_blocked().await;
            return;
         }
      }
   }

   async fn setting_changed(key: String, _value: Value) {
      if key == "hideBlocked" {
         load_blocked().await;
      }
      if key == "autoFetch" {
         QUEUE.with_borrow_mut(VecDeque::clear);
         FETCHED.with_borrow_mut(VecDeque::clear);
      }
      invalidate(None);
   }

   /// Messages Discord loads: their reaction counts.
   async fn discord_response(_tag: u32, request: Request, status: u16, body: &Body) {
      let (200, Some(channel), Some(json)) = (status, request.channel, body.json()) else {
         return;
      };
      for message in json.items() {
         let Some(id) = message.get("id").and_then(|v| v.unsigned()) else {
            continue;
         };
         let pills = message.get("reactions").map(|r| pills(&r)).unwrap_or_default();
         if !pills.is_empty() || CACHE.with_borrow(|c| c.iter().any(|e| e.message == id)) {
            store(id, channel, pills);
            invalidate(Some(id));
         }
      }
   }

   async fn gateway_event(tag: u32, payload: &Payload) {
      if tag >= TAG_RELATIONSHIP {
         load_blocked().await;
         invalidate(None);
         return;
      }
      let json = payload.json();
      let Some(message) = json.get("message_id").and_then(|v| v.unsigned()) else {
         return;
      };
      // A message not drawn yet is read whole when it is.
      if tag == TAG_REMOVE_ALL {
         update(message, |entry| entry.reactions.clear());
      } else {
         let Some(emoji) = json.get("emoji").map(|e| emoji_of(&e)) else {
            return;
         };
         if tag == TAG_REMOVE_EMOJI {
            update(message, |entry| entry.reactions.retain(|r| r.emoji.key != emoji.key));
         } else {
            let Some(user) = json.get("user_id").and_then(|v| v.unsigned()) else {
               return;
            };
            let burst = json.get("type").and_then(|v| v.integer()) == Some(1)
               || json.get("burst").and_then(|v| v.boolean()) == Some(true);
            let same = |r: &Reaction| r.emoji.key == emoji.key && r.burst == burst;
            if tag == TAG_REMOVE {
               update(message, |entry| {
                  if let Some(reaction) = entry.reactions.iter_mut().find(|r| same(r)) {
                     reaction.users.retain(|u| u.id != user);
                     reaction.count = reaction.count.saturating_sub(1);
                  }
                  entry.reactions.retain(|r| r.count > 0);
               });
            } else {
               let reactor = json.get("member").and_then(|m| m.get("user")).and_then(|u| user_of(&u));
               update(message, |entry| {
                  let at = entry.reactions.iter().position(|r| same(r)).unwrap_or_else(|| {
                     entry.reactions.push(Reaction { emoji: emoji.clone(), burst, count: 0, users: Vec::new() });
                     entry.reactions.len() - 1
                  });
                  let reaction = &mut entry.reactions[at];
                  if reaction.users.iter().any(|u| u.id == user) {
                     return;
                  }
                  reaction.count += 1;
                  match reactor {
                     Some(reactor) => reaction.users.push(reactor),
                     // A reaction in a DM carries no member, so the next draw loads who it was.
                     None => forget(message, &emoji.key, burst),
                  }
               });
            }
         }
      }
      invalidate(Some(message));
   }

   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      seed(id);
      let pieces = CACHE.with_borrow(|cache| {
         let entry = cache.iter().find(|e| e.message == id)?;
         if hidden(entry) {
            return None;
         }
         want(entry);
         let max = setting_u32("max") as usize;
         Some(
            entry
               .reactions
               .iter()
               .map(|r| {
                  let names: Vec<&str> = visible(&r.users).iter().map(|u| u.name.as_str()).collect();
                  let label =
                     if r.burst { format!("✨{}", r.emoji.label) } else { r.emoji.label.clone() };
                  Piece {
                     text:  line(&label, &names, r.count, max),
                     color: None,
                     icons: Vec::new(),
                  }
               })
               .collect::<Vec<_>>(),
         )
      })?;
      if !BUSY.get() && !QUEUE.with_borrow(VecDeque::is_empty) {
         defer(TAG_DRAIN, 0);
      }
      (!pieces.is_empty()).then_some(Rendered { pieces, tint: None })
   }

   /// A click on a line lists its people with their avatars.
   fn message_clicked(_tag: u32, message: &Message) -> bool {
      if !matches!(clicked_on(), ClickSpot::Decoration) {
         return false;
      }
      let (Some(id), Some(clicked)) = (message.id(), clicked_decoration()) else {
         return false;
      };
      show_reactors(id, clicked.piece as usize).unwrap_or_else(|err| {
         write(Level::Warn, &format!("reactors list: {err:?}"));
         false
      })
   }
}
