//! Port of the BetterDiscord plugin "WhoReacted" (../WhoReacted.plugin.js, 1.1.0).
//!
//! Same settings, defaults, filters, thresholds, auto-loading and strings (en/ja by Discord's
//! locale). Phoenix draws plugin decorations under a message as text on Desktop (icons only
//! in member/author/channel decorations), so instead of avatars inside each reaction pill
//! the reactors show under the message as `👍 Alice, Bob +3`. The avatar size, overlap and
//! gap sliders and the settings preview only shape BD's avatars, so they have no equivalent.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::VecDeque,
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
   entities::Body,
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
      Kind,
      Spec,
      SwitchSpec,
      Value,
      define,
      get,
   },
   ui::{
      Decorator,
      Piece,
      Rendered,
      decorate,
   },
};
use sunbird_sdk::{
   Api,
   Decoration,
};

const MAX_CACHE: usize = 500;
const FETCH_INTERVAL_MS: u32 = 300;
const FETCHED_MAX: usize = 500;
const TAG_RETRY: u32 = 1;
const RETRIES: u32 = 120;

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
      "hideSelf" if ja => "表示しない人: 自分",
      "hideSelf" => "Hide: Yourself",
      "hideBots" if ja => "表示しない人: ボット",
      "hideBots" => "Hide: Bots",
      "hideBlocked" if ja => "表示しない人: ブロック中のユーザー",
      "hideBlocked" => "Hide: Blocked users",
      "autoFetch" if ja => "読み込み: リアクションした人を自動で読み込む",
      "autoFetch" => "Loading: Load reactors automatically",
      "autoFetchNote" if ja => "画面に見えているリアクションだけを1件ずつ読み込み、マウスを乗せなくてもアバターを表示します。",
      "autoFetchNote" => "Loads who reacted for the reactions on screen, one request at a time, so avatars show without hovering.",
      "emojiThreshold" if ja => "リアクションが多いメッセージ: 絵文字の種類",
      "emojiThreshold" => "Messages with many reactions: Kinds of emoji",
      "emojiThresholdNote" if ja => "絵文字の種類がこの数を超えるメッセージではアバターを表示しません。（0 でオフ）",
      "emojiThresholdNote" => "Hide avatars on messages with more kinds of emoji than this. (0 = Off)",
      "reactionsTotalThreshold" if ja => "リアクションが多いメッセージ: リアクションの合計",
      "reactionsTotalThreshold" => "Messages with many reactions: Total reactions",
      "reactionsTotalThresholdNote" if ja => "リアクションの合計がこの数を超えるメッセージではアバターを表示しません。（0 でオフ）",
      "reactionsTotalThresholdNote" => "Hide avatars on messages with more reactions in total than this. (0 = Off)",
      "reactionsPerEmojiThreshold" if ja => "リアクションが多いメッセージ: 1つの絵文字のリアクション数",
      "reactionsPerEmojiThreshold" => "Messages with many reactions: Reactions on one emoji",
      "reactionsPerEmojiThresholdNote" if ja => "1つの絵文字のリアクションがこの数を超えるとアバターを表示しません。（0 でオフ）",
      "reactionsPerEmojiThresholdNote" => "Hide avatars when a single emoji has more reactions than this. (0 = Off)",
      _ => "",
   }
}

fn more(n: u32) -> String {
   if LANG.get() == Lang::Ja { format!("ほか{n}人") } else { format!("{n} more") }
}

// ---- settings (BD's defaults and slider ranges) ----

/// (key, default, min, max)
const NUMBERS: [(&str, f64, f64, f64); 4] = [
   ("max", 6.0, 1.0, 20.0),
   ("emojiThreshold", 10.0, 0.0, 20.0),
   ("reactionsTotalThreshold", 500.0, 0.0, 10000.0),
   ("reactionsPerEmojiThreshold", 100.0, 0.0, 500.0),
];

fn define_page() {
   let number = |key: &str, note: Option<&str>| {
      let default = NUMBERS.iter().find(|n| n.0 == key).map_or(0.0, |n| n.1);
      Spec {
         key:         key.to_owned(),
         title:       t(key).to_owned(),
         description: note.map(|k| t(k).to_owned()),
         kind:        Kind::Number(default),
      }
   };
   let switch = |key: &str, note: Option<&str>, default: bool| {
      Spec {
         key:         key.to_owned(),
         title:       t(key).to_owned(),
         description: note.map(|k| t(k).to_owned()),
         kind:        Kind::Switch(SwitchSpec {
            default,
            holds: None,
         }),
      }
   };
   define(&[
      number("max", None),
      switch("hideSelf", None, false),
      switch("hideBots", None, false),
      switch("hideBlocked", None, false),
      switch("autoFetch", Some("autoFetchNote"), true),
      number("emojiThreshold", Some("emojiThresholdNote")),
      number("reactionsTotalThreshold", Some("reactionsTotalThresholdNote")),
      number("reactionsPerEmojiThreshold", Some("reactionsPerEmojiThresholdNote")),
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
   let (_, default, min, max) = NUMBERS.iter().copied().find(|n| n.0 == key).unwrap_or((key, 0.0, 0.0, 0.0));
   let value = match get(key) {
      Value::Number(n) if n.is_finite() => n,
      _ => default,
   };
   value.round().clamp(min, max) as u32
}

// ---- state ----

#[derive(Clone)]
struct Reactor {
   id:   u64,
   name: String,
   bot:  bool,
}

struct Reaction {
   /// The emoji as the reactions endpoint takes it: `name` or `name:id`.
   key:   String,
   label: String,
   count: u32,
   users: Vec<Reactor>,
}

struct Entry {
   message:   u64,
   reactions: Vec<Reaction>,
}

thread_local! {
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static CACHE: RefCell<VecDeque<Entry>> = const { RefCell::new(VecDeque::new()) };
   static BLOCKED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
   static FETCHED: RefCell<VecDeque<(u64, String)>> = const { RefCell::new(VecDeque::new()) };
   static QUEUE: RefCell<VecDeque<(u64, u64, String)>> = const { RefCell::new(VecDeque::new()) };
   static BUSY: Cell<bool> = const { Cell::new(false) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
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

fn emoji_of(emoji: &Json) -> (String, String) {
   let name = emoji.get("name").and_then(|v| v.text()).unwrap_or_default();
   match emoji.get("id").and_then(|v| v.text()).filter(|id| !id.is_empty()) {
      Some(id) => (format!("{name}:{id}"), format!(":{name}:")),
      None => (name.clone(), name),
   }
}

fn user_of(user: &Json) -> Option<Reactor> {
   let id = user.get("id")?.unsigned()?;
   let name = user
      .get("global_name")
      .and_then(|v| v.text())
      .filter(|s| !s.is_empty())
      .or_else(|| user.get("username").and_then(|v| v.text()))
      .unwrap_or_else(|| id.to_string());
   let bot = user.get("bot").and_then(|v| v.boolean()).unwrap_or(false);
   Some(Reactor {
      id,
      name,
      bot,
   })
}

/// Runs `f` on the message's entry, making it when `channel` is known.
fn with_entry<R>(message: u64, channel: Option<u64>, f: impl FnOnce(&mut Entry) -> R) -> Option<R> {
   CACHE.with_borrow_mut(|cache| {
      if let Some(entry) = cache.iter_mut().find(|e| e.message == message) {
         return Some(f(entry));
      }
      channel?;
      if cache.len() >= MAX_CACHE {
         cache.pop_front();
      }
      cache.push_back(Entry {
         message,
         reactions: Vec::new(),
      });
      cache.back_mut().map(f)
   })
}

fn reaction_mut<'a>(entry: &'a mut Entry, key: &str, label: &str) -> &'a mut Reaction {
   if let Some(at) = entry.reactions.iter().position(|r| r.key == key) {
      return &mut entry.reactions[at];
   }
   entry.reactions.push(Reaction {
      key:   key.to_owned(),
      label: label.to_owned(),
      count: 0,
      users: Vec::new(),
   });
   entry.reactions.last_mut().expect("just pushed")
}

// ---- BD's rules ----

/// BD's `_isHidden`: too many kinds, too many in total, or too many on one emoji.
fn hidden(entry: &Entry) -> bool {
   let kinds = setting_u32("emojiThreshold");
   if kinds > 0 && entry.reactions.len() > kinds as usize {
      return true;
   }
   let total = setting_u32("reactionsTotalThreshold");
   if total > 0 && entry.reactions.iter().map(|r| r.count).sum::<u32>() > total {
      return true;
   }
   let per = setting_u32("reactionsPerEmojiThreshold");
   per > 0 && entry.reactions.iter().any(|r| r.count > per)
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

/// BD's `_Reactors`: up to `max` people, then `+N` for the rest of the reaction's count.
fn line(reaction: &Reaction, max: usize) -> Option<String> {
   let users = visible(&reaction.users);
   let shown: Vec<&str> = users.iter().take(max.min(reaction.count as usize)).map(|u| u.name.as_str()).collect();
   let remaining = (reaction.count as usize).saturating_sub(shown.len());
   if shown.is_empty() && remaining == 0 {
      return None;
   }
   let mut text = format!("{} {}", reaction.label, shown.join(", "));
   if remaining > 0 {
      text.push_str(&format!(" +{remaining} ({})", more(remaining as u32)));
   }
   Some(text)
}

fn render_entry(entry: &Entry) -> Option<Rendered> {
   if hidden(entry) {
      return None;
   }
   let max = setting_u32("max") as usize;
   // Without any loaded person there is nothing BD would draw either.
   let lines: Vec<String> = entry
      .reactions
      .iter()
      .filter(|r| !visible(&r.users).is_empty())
      .filter_map(|r| line(r, max))
      .collect();
   if lines.is_empty() {
      return None;
   }
   Some(Rendered {
      pieces: vec![Piece {
         text:  lines.join("   "),
         color: None,
         icons: Vec::new(),
      }],
      tint:   None,
   })
}

// ---- loading (BD's fetch queue: one request at a time, 300 ms apart) ----

fn first_fetch(message: u64, key: &str) -> bool {
   FETCHED.with_borrow_mut(|done| {
      if done.iter().any(|(m, k)| *m == message && k == key) {
         return false;
      }
      if done.len() >= FETCHED_MAX {
         done.pop_front();
      }
      done.push_back((message, key.to_owned()));
      true
   })
}

fn enqueue(channel: u64, message: u64, key: String) {
   if setting_bool("autoFetch", true) && first_fetch(message, &key) {
      QUEUE.with_borrow_mut(|q| q.push_back((channel, message, key)));
   }
}

fn encode(input: &str) -> String {
   input
      .bytes()
      .map(|b| {
         if b.is_ascii_alphanumeric() || b"-_.~:".contains(&b) {
            (b as char).to_string()
         } else {
            format!("%{b:02X}")
         }
      })
      .collect()
}

async fn fetch(channel: u64, message: u64, key: &str) {
   let limit = (setting_u32("max") * 2).min(100);
   let path = format!("/channels/{channel}/messages/{message}/reactions/{}?limit={limit}", encode(key));
   for _ in 0..2 {
      let resp = match discord_get(path.clone()).await {
         Ok(resp) => resp,
         Err(err) => {
            write(Level::Warn, &format!("reactors: {err:?}"));
            return;
         },
      };
      if resp.status == 429 {
         let wait = Json::parse(&resp.body).and_then(|j| j.get("retry_after")?.number()).unwrap_or(5.0);
         sleep((wait * 1000.0).clamp(1000.0, 60_000.0) as u32).await;
         continue;
      }
      if resp.status != 200 {
         return;
      }
      let users: Vec<Reactor> =
         Json::parse(&resp.body).map(|j| j.items().iter().filter_map(user_of).collect()).unwrap_or_default();
      with_entry(message, Some(channel), |entry| {
         let reaction = reaction_mut(entry, key, key);
         reaction.count = reaction.count.max(users.len() as u32);
         reaction.users = users;
      });
      invalidate(Some(message));
      return;
   }
}

async fn drain() {
   if BUSY.replace(true) {
      return;
   }
   while let Some((channel, message, key)) = QUEUE.with_borrow_mut(VecDeque::pop_front) {
      fetch(channel, message, &key).await;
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
   description: "Shows the names of the people who reacted under each message",
   version: "1.1.0",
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
      let add = subscribe(0, "MESSAGE_REACTION_ADD", all).map_err(|e| format!("{e:?}"))?;
      let remove = subscribe(1, "MESSAGE_REACTION_REMOVE", all).map_err(|e| format!("{e:?}"))?;
      SUBS.set(vec![add, remove]);
      OBSERVER.set(Some(observe(0, &Route {
         method:   Some(Method::Get),
         endpoint: Api::Messages.into(),
      })));
      DECORATOR.set(Some(decorate(0, Decoration::MessageContent.name(), 0).map_err(|e| e.name().to_owned())?));
      if load_locale().await {
         load_blocked().await;
      } else {
         defer(TAG_RETRY, 0);
      }
      Ok(())
   }

   /// The locale and blocked list, once the session is up.
   async fn deferred(_tag: u32, _id: u64) {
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
      invalidate(None);
   }

   /// Messages Discord loads: their reaction counts, and reactors to load.
   async fn discord_response(_tag: u32, request: Request, status: u16, body: &Body) {
      let (200, Some(channel), Some(json)) = (status, request.channel, body.json()) else {
         return;
      };
      for message in json.items() {
         let Some(id) = message.get("id").and_then(|v| v.unsigned()) else {
            continue;
         };
         let reactions = message.get("reactions").map(|r| r.items()).unwrap_or_default();
         if reactions.is_empty() {
            continue;
         }
         let keys: Vec<String> = with_entry(id, Some(channel), |entry| {
            reactions
               .iter()
               .filter_map(|r| {
                  let (key, label) = emoji_of(&r.get("emoji")?);
                  let count = r.get("count").and_then(|v| v.unsigned()).unwrap_or(0) as u32;
                  let reaction = reaction_mut(entry, &key, &label);
                  reaction.label = label;
                  reaction.count = count;
                  Some(key)
               })
               .collect::<Vec<_>>()
         })
         .unwrap_or_default();
         let skip = CACHE.with_borrow(|c| c.iter().find(|e| e.message == id).is_some_and(hidden));
         if !skip {
            for key in keys {
               enqueue(channel, id, key);
            }
         }
         invalidate(Some(id));
      }
      drain().await;
   }

   async fn gateway_event(tag: u32, payload: &Payload) {
      let json = payload.json();
      let (Some(message), Some(user)) =
         (json.get("message_id").and_then(|v| v.unsigned()), json.get("user_id").and_then(|v| v.unsigned()))
      else {
         return;
      };
      let channel = json.get("channel_id").and_then(|v| v.unsigned());
      let Some((key, label)) = json.get("emoji").map(|e| emoji_of(&e)) else {
         return;
      };
      if tag == 1 {
         with_entry(message, None, |entry| {
            let reaction = reaction_mut(entry, &key, &label);
            reaction.users.retain(|u| u.id != user);
            reaction.count = reaction.count.saturating_sub(1);
            entry.reactions.retain(|r| r.count > 0);
         });
         invalidate(Some(message));
         return;
      }
      let reactor = json.get("member").and_then(|m| m.get("user")).and_then(|u| user_of(&u));
      let known = with_entry(message, channel, |entry| {
         let reaction = reaction_mut(entry, &key, &label);
         if reaction.users.iter().any(|u| u.id == user) {
            return true;
         }
         reaction.count += 1;
         match reactor {
            Some(reactor) => {
               reaction.users.push(reactor);
               true
            },
            None => false,
         }
      });
      invalidate(Some(message));
      // A reaction in a DM carries no member, so load who it was.
      if known == Some(false)
         && let Some(channel) = channel
      {
         FETCHED.with_borrow_mut(|done| done.retain(|(m, k)| !(*m == message && *k == key)));
         enqueue(channel, message, key);
         drain().await;
      }
   }

   fn render(_tag: u32, id: u64) -> Option<Rendered> {
      CACHE.with_borrow(|cache| cache.iter().find(|e| e.message == id).and_then(render_entry))
   }
}
