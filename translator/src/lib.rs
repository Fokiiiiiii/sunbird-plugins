//! Port of the BetterDiscord plugin "Translator" (DevilBro, 2.8.6).
//!
//! Same settings, defaults, engines' requests, exceptions, prefixes, popout modal, per-server and
//! per-channel languages, icons and en/ja strings (by Discord's locale). Received messages are
//! translated in place, as BD does, by feeding Discord a MESSAGE_UPDATE with the new content;
//! "(translated)" is drawn under them and a click on it names the languages (BD's tooltip). Sent
//! messages are translated before they go out: `on-send` is sync, so the message is held back and
//! sent again from `deferred` once translated (or untranslated if every engine fails, as BD does).
//!
//! Host limits against BD: the textarea button sits beside the emoji button (the host decides) and
//! has no right click; menu and toolbar rows draw Discord's "Language" icon; no favorite
//! languages, no search on selected text, and of an embed only the title is translated.

mod dialog;
mod engines;
mod languages;
mod special;
mod tables;

use std::cell::{
   Cell,
   RefCell,
};

use engines::{
   ENGINES,
   OAI_ENDPOINT,
   OAI_MODEL,
   engine_name,
   error_keys,
   json_string,
   lists,
};
use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use languages::LANGUAGES;
use special::{
   SPECIAL,
   decode_as,
   decode_special,
   encode_special,
   is_special,
};
use sunbird::plugin::{
   discord::get as discord_get,
   discord_write::{
      Write,
      WriteMethod,
      send as discord_send,
   },
   entities::Message,
   host::{
      defer,
      sleep,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   rewrite::enqueue_update,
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
   types::{
      Icon,
      Place,
   },
   ui::{
      Action,
      Button,
      ButtonStyle,
      Choice as Row,
      ClickSpot,
      Component,
      Decorator,
      MenuSide,
      MessageAction,
      Mounted,
      Node,
      Piece,
      Rendered,
      add_message_action,
      add_message_button,
      add_message_click,
      clicked_on,
      current_place,
      decorate,
      insert_composer,
      mount,
      toast,
   },
};
use sunbird_sdk::{
   Decoration,
   Slot,
};

const ENABLED_STATES: &str = "translationEnabledStates";
const MAX_TRANSLATED: usize = 512;
/// Message rows.
const TAG_TRANSLATE: u32 = 0;
const TAG_UNTRANSLATE: u32 = 1;
/// The textarea button.
const TAG_BUTTON: u32 = 0;
/// `deferred`.
const TAG_SEND: u32 = 1;
const TAG_LOCALE: u32 = 2;
const TAG_WATCH: u32 = 3;
const LOCALE_TRIES: u32 = 120;
/// The decorator under a message's content.
const TAG_BELOW: u32 = 1;

/// Setting key, label, whether it is an output language, default: received then sent.
const CHOICES: [(&str, &str, bool, &str); 4] = [
   ("receivedInput", "language_choice_input_received", false, "auto"),
   ("receivedOutput", "language_choice_output_received", true, "$discord"),
   ("sentInput", "language_choice_input_sent", false, "auto"),
   ("sentOutput", "language_choice_output_sent", true, "$discord"),
];

const REGIONS: [(&str, &str); 41] = [
   ("australiacentral", "Australia Central"), ("australiacentral2", "Australia Central 2"),
   ("australiaeast", "Australia East"), ("australiasoutheast", "Australia Southeast"),
   ("brazilsouth", "Brazil South"), ("canadacentral", "Canada Central"), ("canadaeast", "Canada East"),
   ("centralindia", "Central India"), ("centralus", "Central US"), ("eastasia", "East Asia"),
   ("eastus", "East US"), ("eastus2", "East US 2"), ("francecentral", "France Central"),
   ("francesouth", "France South"), ("germanynorth", "Germany North"),
   ("germanywestcentral", "Germany West Central"), ("global", "Global"), ("japaneast", "Japan East"),
   ("japanwest", "Japan West"), ("koreacentral", "Korea Central"), ("koreasouth", "Korea South"),
   ("northcentralus", "North Central US"), ("northeurope", "North Europe"), ("norwayeast", "Norway East"),
   ("norwaywest", "Norway West"), ("southafricanorth", "South Africa North"),
   ("southafricawest", "South Africa West"), ("southcentralus", "South Central US"),
   ("southindia", "South India"), ("southeastasia", "Southeast Asia"),
   ("switzerlandnorth", "Switzerland North"), ("switzerlandwest", "Switzerland West"),
   ("uaecentral", "UAE Central"), ("uaenorth", "UAE North"), ("uksouth", "UK South"), ("ukwest", "UK West"),
   ("westcentralus", "West Central US"), ("westeurope", "West Europe"), ("westindia", "West India"),
   ("westus", "West US"), ("westus2", "West US 2"),
];

// ---- strings (BD's `labels`, en and ja) ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
   En,
   Ja,
}

const STRINGS: &[(&str, &str, &str)] = &[
   ("settings", "Settings", "設定"),
   ("translation_below", "Show the Translation under the Message and keep the Original", "元のメッセージを残して、翻訳を下に表示します"),
   ("backup_engine", "Backup-Translator", "バックアップ翻訳者"),
   ("context_messagetranslateoption", "Translate Message", "メッセージの翻訳"),
   ("context_messageuntranslateoption", "Untranslate Message", "メッセージの翻訳解除"),
   ("detect_language", "Detect Language", "言語を検出"),
   ("error_dailylimit", "Daily Request Limit reached.", "1 日のリクエスト上限に達しました。"),
   ("error_hourlylimit", "Hourly Request Limit reached.", "1 時間あたりのリクエスト制限に達しました。"),
   ("error_keyoutdated", "API-Key outdated.", "API キーが古くなっています。"),
   ("error_monthlylimit", "Monthly Request Limit reached.", "月間リクエスト制限に達しました。"),
   ("error_serverdown", "Translation Server might be offline.", "翻訳サーバーがオフラインになっている可能性があります。"),
   ("exception_text", "Words starting with {{var0}} will be ignored", "{{var0}} で始まる単語は無視されます"),
   ("general_addQuickTranslateButton", "Adds a Quick Translate Button in the Message Actions Bar", "メッセージアクションバーにクイック翻訳ボタンを追加します"),
   ("general_addTranslateButton", "Adds a Translate Button to the Channel Textarea", "チャンネルのテキストエリアに翻訳ボタンを追加します"),
   ("general_sendOriginalMessage", "Also sends the original Message when translating your sent Message", "送信したメッセージを翻訳するときに元のメッセージも送信します"),
   ("general_showOriginalMessage", "Also shows the original Message when translating a received Message", "受信したメッセージを翻訳するときに元のメッセージも表示します"),
   ("general_usePerChatTranslation", "Enables/Disables the Translator Button State per Channel and not globally", "グローバルではなく、チャネルごとに翻訳者ボタンの状態を有効/無効にします"),
   ("language_choice_input_received", "Input Language in received Messages", "受信メッセージの入力言語"),
   ("language_choice_input_sent", "Input Language in your sent Messages", "送信メッセージの入力言語"),
   ("language_choice_output_received", "Output Language in received Messages", "受信メッセージの出力言語"),
   ("language_choice_output_sent", "Output Language in your sent Messages", "送信メッセージの出力言語"),
   ("language_selection_channel", "Language Selection will be changed specifically for this Channel", "言語の選択は、このチャンネル専用に変更されます"),
   ("language_selection_global", "Language Selection will be changed for all Servers", "すべてのサーバーの言語選択が変更されます"),
   ("language_selection_server", "Language Selection will be changed specifically for this Server", "言語の選択は、このサーバー専用に変更されます"),
   ("prefixes_enable_text", "Prefixes that enable translation with specific language (e.g. $fr, $de, $jp)", "特定の言語で翻訳を可能にするプレフィックス（例：$fr, $de, $jp）"),
   ("toast_translating", "Translating", "翻訳"),
   ("toast_translating_failed", "Failed to translate", "翻訳に失敗しました"),
   ("toast_translating_tryanother", "Try another Translator", "別の翻訳者を試す"),
   ("translate_your_message", "Translate your Messages before sending", "送信する前にメッセージを翻訳する"),
   ("translated_watermark", "translated", "翻訳済み"),
   ("translator_engine", "Translator", "翻訳者"),
   ("please_wait", "Please wait...", "お待ちください..."),
   ("send_failed", "Could not send the message; it is back in the textarea.", "メッセージを送信できなかったため、入力欄に戻しました。"),
];

fn t(key: &str) -> &'static str {
   let ja = LANG.get() == Lang::Ja;
   STRINGS
      .iter()
      .find(|(k, ..)| *k == key)
      .map_or("", |(_, en, jp)| if ja { jp } else { en })
}

// ---- state ----

struct Translated {
   id:       u64,
   original: String,
   /// The embed titles that were replaced, by embed.
   titles:   Vec<Option<String>>,
   label:    String,
   /// The translation, when it is drawn under the message rather than replacing it.
   below:    Option<String>,
}

struct Outgoing {
   id:       u64,
   channel:  u64,
   original: String,
   body:     String,
   forced:   Option<String>,
}

struct Handles {
   _send:     SendHook,
   _click:    Option<Mounted>,
   _actions:  Vec<Action>,
   decorator: Decorator,
   markup:    Decorator,
   button:    Option<(Node, Mounted)>,
}

thread_local! {
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static LOCALE: RefCell<String> = RefCell::new("en".to_owned());
   static TRANSLATED: RefCell<Vec<Translated>> = const { RefCell::new(Vec::new()) };
   static PENDING: RefCell<Vec<Outgoing>> = const { RefCell::new(Vec::new()) };
   static NEXT: Cell<u64> = const { Cell::new(1) };
   static HANDLES: RefCell<Option<Handles>> = const { RefCell::new(None) };
   /// The channel the textarea button was last drawn for.
   static CHANNEL: Cell<Option<u64>> = const { Cell::new(None) };
}

// ---- settings (BD's panel, in order, with BD's defaults) ----

fn read_bool(key: &str, default: bool) -> bool {
   match get(key) {
      Value::Switch(on) => on,
      _ => default,
   }
}

fn read_text(key: &str, default: &str) -> String {
   match get(key) {
      Value::Text(text) if !text.trim().is_empty() => text.trim().to_owned(),
      _ => default.to_owned(),
   }
}

fn spec(key: &str, title: &str, description: Option<String>, kind: Kind) -> Spec {
   Spec {
      key: key.to_owned(),
      title: title.to_owned(),
      description,
      kind,
   }
}

fn switch(key: &str, title: &str, default: bool) -> Spec {
   spec(key, title, None, Kind::Switch(SwitchSpec {
      default,
      holds: None,
   }))
}

fn secret(key: &str, title: &str) -> Spec {
   spec(key, title, None, Kind::Secret(String::new()))
}

fn region_select() -> Spec {
   let options = REGIONS
      .iter()
      .map(|(value, label)| Choice {
         value: (*value).to_owned(),
         label: (*label).to_owned(),
      })
      .collect();
   spec("microsoftRegion", "Microsoft: Region", None, Kind::Select(Select {
      options,
      default: "global".to_owned(),
   }))
}

fn define_page() {
   define(&[
      switch("addTranslateButton", t("general_addTranslateButton"), true),
      switch("addQuickTranslateButton", t("general_addQuickTranslateButton"), true),
      switch("usePerChatTranslation", t("general_usePerChatTranslation"), true),
      switch("sendOriginalMessage", t("general_sendOriginalMessage"), false),
      switch("showOriginalMessage", t("general_showOriginalMessage"), false),
      switch("useSpoilerInOriginal", "Use Spoilers instead of Quotes for the original Message Text", false),
      switch("translationBelow", t("translation_below"), false),
      secret("microsoftKey", "Microsoft API Key"),
      region_select(),
      secret("deeplKey", "DeepL API Key"),
      switch("deeplPaid", "DeepL: Paid Version", false),
      secret("deepseekKey", "DeepSeek API Key"),
      secret("oaicompatKey", "OAI Compatible API Key"),
      spec("oaicompatEndpoint", "OAI Compatible Endpoint", None, Kind::Text(OAI_ENDPOINT.to_owned())),
      spec("oaicompatModel", "OAI Compatible Model", None, Kind::Text(OAI_MODEL.to_owned())),
      secret("itranslateKey", "iTranslate API Key"),
      secret("yandexKey", "Yandex API Key"),
      secret("papagoKey", "Papago API Key (id secret)"),
      secret("baiduKey", "Baidu API Key (appid key)"),
      spec(
         "wordStart",
         &t("exception_text").replace("{{var0}}", "…"),
         Some("Comma separated, at most 3".to_owned()),
         Kind::Text("!".to_owned()),
      ),
      spec(
         "prefixes",
         t("prefixes_enable_text"),
         Some("prefix=language, comma separated".to_owned()),
         Kind::Text("$fr=fr, $de=de, $es=es, $jp=ja".to_owned()),
      ),
   ]);
}

fn word_starts() -> Vec<String> {
   read_text("wordStart", "!")
      .split(',')
      .map(|s| s.trim().to_owned())
      .filter(|s| !s.is_empty())
      .take(3)
      .collect()
}

fn prefixes() -> Vec<(String, String)> {
   read_text("prefixes", "$fr=fr, $de=de, $es=es, $jp=ja")
      .split(',')
      .filter_map(|pair| {
         let (prefix, lang) = pair.split_once('=')?;
         let (prefix, lang) = (prefix.trim(), lang.trim());
         (!prefix.is_empty() && !lang.is_empty()).then(|| (prefix.to_owned(), lang.to_owned()))
      })
      .collect()
}

// ---- languages and engines ----

fn language_name(id: &str) -> String {
   match id {
      "auto" => t("detect_language").to_owned(),
      "$discord" => format!("Discord ({})", language_name(&resolve_output(id.to_owned()))),
      _ => LANGUAGES
         .iter()
         .chain(SPECIAL.iter())
         .find(|(code, _)| *code == id)
         .map_or_else(|| id.to_owned(), |(_, name)| (*name).to_owned()),
   }
}

/// Discord's locale as a Google code, for BD's `$discord`.
fn locale_language(locale: &str) -> String {
   match locale {
      l if l.starts_with("zh-TW") => "zh-TW".to_owned(),
      l if l.starts_with("zh") => "zh-CN".to_owned(),
      l if l.starts_with("he") => "iw".to_owned(),
      l => l.split('-').next().unwrap_or("en").to_owned(),
   }
}

fn resolve_output(choice: String) -> String {
   if choice == "$discord" {
      locale_language(&LOCALE.with_borrow(Clone::clone))
   } else {
      choice
   }
}

/// A value picked in the dialog, else `default`.
fn chosen(key: &str, default: &str) -> String {
   storage::get(&format!("choice.{key}"))
      .filter(|value| !value.is_empty())
      .unwrap_or_else(|| read_text(key, default))
}

fn set_chosen(key: &str, value: &str) {
   store(&format!("choice.{key}"), value);
}

fn store(key: &str, value: &str) {
   if let Err(err) = storage::set(key, value) {
      write(Level::Warn, &format!("saving {key}: {err:?}"));
   }
}

fn primary_engine() -> String {
   chosen("translator", "googleapi")
}

/// BD never lets the backup be the translator itself.
fn backup_engine() -> String {
   let primary = primary_engine();
   let backup = chosen("backup", "----");
   if backup != primary {
      return backup;
   }
   ENGINES.iter().map(|(id, _)| *id).find(|id| *id != primary).unwrap_or("----").to_owned()
}

/// Where a place's languages are kept: BD's channelLanguages, guildLanguages or the defaults.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
   Global,
   Server,
   Channel,
}

fn scope_key(place: &Place, sent: bool, scope: Scope) -> Option<String> {
   let side = if sent { "sent" } else { "received" };
   let channel = place.channel?;
   match scope {
      Scope::Global => None,
      Scope::Server => {
         let guild = place.guild.map_or_else(|| "@me".to_owned(), |g| g.to_string());
         Some(format!("lang.g.{guild}.{side}"))
      },
      Scope::Channel => Some(format!("lang.c.{channel}.{side}")),
   }
}

/// The input and output kept under a server's or a channel's own key.
fn scoped(place: &Place, sent: bool, scope: Scope) -> Option<(String, String)> {
   let value = storage::get(&scope_key(place, sent, scope)?)?;
   let (input, output) = value.split_once('|')?;
   Some((input.to_owned(), output.to_owned()))
}

fn scope(place: &Place, sent: bool) -> Scope {
   [Scope::Channel, Scope::Server]
      .into_iter()
      .find(|&s| scoped(place, sent, s).is_some())
      .unwrap_or(Scope::Global)
}

fn global_choice(sent: bool, output: bool) -> String {
   let (key, _, _, default) = CHOICES[usize::from(sent) * 2 + usize::from(output)];
   chosen(key, default)
}

/// BD's getLanguageChoice: the language picked for `place`, as stored (`$discord` unresolved).
fn raw_choice(place: &Place, sent: bool, output: bool) -> String {
   let choice = scoped(place, sent, scope(place, sent))
      .map_or_else(|| global_choice(sent, output), |(i, o)| if output { o } else { i });
   let known = matches!(choice.as_str(), "auto" | "$discord")
      || is_special(&choice)
      || lists(&primary_engine(), &choice)
      || lists(&backup_engine(), &choice);
   let choice = if known { choice } else { "auto".to_owned() };
   if output && choice == "auto" { "en".to_owned() } else { choice }
}

fn language(place: &Place, sent: bool, output: bool) -> String {
   resolve_output(raw_choice(place, sent, output))
}

fn save_choice(place: &Place, sent: bool, output: bool, value: &str) {
   let scope = scope(place, sent);
   let Some(key) = scope_key(place, sent, scope) else {
      set_chosen(CHOICES[usize::from(sent) * 2 + usize::from(output)].0, value);
      return;
   };
   let (mut input, mut out) = scoped(place, sent, scope).unwrap_or_default();
   if output {
      value.clone_into(&mut out);
   } else {
      value.clone_into(&mut input);
   }
   store(&key, &format!("{input}|{out}"));
}

/// BD's lock button: all servers, then this server, then this channel.
fn cycle_scope(place: &Place, sent: bool) {
   let (from, to) = match scope(place, sent) {
      Scope::Global => (None, Some(Scope::Server)),
      Scope::Server => (Some(Scope::Server), Some(Scope::Channel)),
      Scope::Channel => (Some(Scope::Channel), None),
   };
   if let Some(key) = from.and_then(|s| scope_key(place, sent, s)) {
      store(&key, "");
   }
   if let Some(key) = to.and_then(|s| scope_key(place, sent, s)) {
      store(&key, &format!("{}|{}", global_choice(sent, false), global_choice(sent, true)));
   }
}

// ---- exceptions (BD's removeExceptions / addExceptions) ----

fn is_emoji(c: char) -> bool {
   matches!(u32::from(c), 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D)
}

/// The text with `{{n}}` for each kept part, the kept parts, and whether anything is left to translate.
fn remove_exceptions(text: &str, sent: bool) -> (String, Vec<String>, bool) {
   let mut excepts = Vec::new();
   let mut words = Vec::new();
   let mut translatable = false;
   if sent {
      let starts = word_starts();
      for word in text.split(' ') {
         let kept = word.chars().any(is_emoji)
            || ["<@!", "<#", ":", "<:", "<a:", "@", "#"].iter().any(|p| word.starts_with(p))
            || starts.iter().any(|s| word.starts_with(s.as_str()));
         if kept {
            words.push(format!("{{{{{}}}}}", excepts.len()));
            excepts.push(word.to_owned());
         } else {
            translatable = true;
            words.push(word.to_owned());
         }
      }
   } else {
      // `<...>` tags (mentions, custom emojis, timestamps) and runs of emojis are kept.
      let mut parts: Vec<(String, bool)> = Vec::new();
      let mut rest = text;
      while let Some(c) = rest.chars().next() {
         let tag = (c == '<')
            .then(|| rest.find('>'))
            .flatten()
            .filter(|&end| !rest[..end].contains(char::is_whitespace));
         let (piece, kept) = match tag {
            Some(end) => (&rest[..=end], true),
            None => (&rest[..c.len_utf8()], is_emoji(c)),
         };
         match parts.last_mut() {
            Some((text, k)) if *k == kept => text.push_str(piece),
            _ => parts.push((piece.to_owned(), kept)),
         }
         rest = &rest[piece.len()..];
      }
      for (part, kept) in parts {
         if kept {
            words.push(format!("{{{{{}}}}}", excepts.len()));
            excepts.push(part);
         } else {
            translatable |= !part.trim().is_empty();
            words.push(part);
         }
      }
   }
   (words.join(" "), excepts, translatable)
}

/// Where `{{n}}` is in `text`, allowing the spaces and full-width braces engines turn it into.
fn find_placeholder(text: &str, n: usize) -> Option<(usize, usize)> {
   let open = |c: char| c == '{' || c == '｛';
   let close = |c: char| c == '}' || c == '｝';
   let digits = n.to_string();
   for (start, c) in text.char_indices() {
      if !open(c) {
         continue;
      }
      let mut rest = text[start + c.len_utf8()..].trim_start();
      let Some(c2) = rest.chars().next().filter(|&c| open(c)) else {
         continue;
      };
      rest = rest[c2.len_utf8()..].trim_start();
      let Some(after) = rest.strip_prefix(digits.as_str()) else {
         continue;
      };
      rest = after.trim_start();
      let Some(c3) = rest.chars().next().filter(|&c| close(c)) else {
         continue;
      };
      rest = rest[c3.len_utf8()..].trim_start();
      let Some(c4) = rest.chars().next().filter(|&c| close(c)) else {
         continue;
      };
      let end = text.len() - rest.len() + c4.len_utf8();
      return Some((start, end));
   }
   None
}

fn add_exceptions(mut text: String, excepts: &[String]) -> String {
   let starts = word_starts();
   for (n, except) in excepts.iter().enumerate() {
      let except = if starts.iter().any(|s| except.starts_with(s.as_str())) {
         except.chars().skip(1).collect()
      } else {
         except.clone()
      };
      match find_placeholder(&text, n) {
         Some((start, end)) => text.replace_range(start..end, &except),
         None => {
            text.push(' ');
            text.push_str(&except);
         },
      }
   }
   text
}

// ---- translating ----

struct Done {
   text:   String,
   input:  String,
   output: String,
}

fn error_toast(engine: &str, status: u16) -> String {
   let reason = error_keys(engine, status).iter().map(|key| t(key)).collect::<Vec<_>>().join("/");
   format!("{}. {}. {reason}", t("toast_translating_failed"), t("toast_translating_tryanother"))
}

/// BD's translateText. `None` when there is nothing to translate, it came back unchanged or every
/// engine failed (each failure has had its toast).
async fn translate_text(text: &str, sent: bool, forced: Option<String>) -> Option<Done> {
   let (mut stripped, excepts, translatable) = remove_exceptions(text.trim(), sent);
   let place = current_place();
   let mut input = language(&place, sent, false);
   let output = forced.unwrap_or_else(|| language(&place, sent, true));
   if !translatable || input == output {
      return None;
   }
   let special = if is_special(&input) {
      Some((input.clone(), decode_as(&input, &stripped)))
   } else if input == "auto" {
      decode_special(&stripped).map(|(id, decoded)| (id.to_owned(), decoded))
   } else {
      None
   };
   let is_decoded = special.is_some();
   let mut input_name = None;
   if let Some((id, decoded)) = special {
      input_name = Some(language_name(&id));
      stripped = decoded;
      "auto".clone_into(&mut input);
   }
   let translated = if is_special(&output) {
      encode_special(&output, &stripped)
   } else {
      let mut result = None;
      for engine in [primary_engine(), backup_engine()] {
         let takes = is_decoded || input == "auto" || (lists(&engine, &input) && lists(&engine, &output));
         if !takes || !ENGINES.iter().any(|(id, _)| *id == engine) {
            continue;
         }
         toast(&format!("{} ({}) - {}", t("toast_translating"), engine_name(&engine), t("please_wait")));
         match engines::run(&engine, &stripped, &input, &output).await {
            Ok(found) => {
               result = Some(found);
               break;
            },
            Err(status) => {
               write(Level::Warn, &format!("{engine}: {status}"));
               toast(&error_toast(&engine, status));
            },
         }
      }
      let (text, detected) = result?;
      if let Some(detected) = detected {
         input = detected;
      }
      text
   };
   let translated = add_exceptions(translated, &excepts);
   if translated.trim() == text.trim() {
      return None;
   }
   Some(Done {
      text:   translated,
      input:  input_name.unwrap_or_else(|| language_name(&input)),
      output: language_name(&output),
   })
}

/// The translation followed by the original, quoted or spoilered, as BD formats both directions.
fn with_original(translation: &str, original: &str) -> String {
   let original = if read_bool("useSpoilerInOriginal", false) {
      format!("\n\n||{original}||")
   } else {
      quoted(original)
   };
   format!("{translation}{original}")
}

fn quoted(original: &str) -> String {
   let lines = original.split('\n').collect::<Vec<_>>().join("*\n> *");
   format!("\n\n> *{lines}*").replace("> **\n", "> \n")
}

// ---- received messages ----

fn is_translated(id: u64) -> bool {
   TRANSLATED.with_borrow(|list| list.iter().any(|entry| entry.id == id))
}

fn publish(copy: &Message) {
   if let Err(err) = enqueue_update(copy) {
      write(Level::Warn, &format!("enqueue update: {err:?}"));
   }
}

fn set_content(copy: &Message, text: &str) {
   if let Err(err) = copy.set_content(text) {
      write(Level::Warn, &format!("set content: {err:?}"));
   }
}

fn invalidate(id: u64) {
   HANDLES.with_borrow(|handles| {
      if let Some(handles) = handles {
         handles.decorator.invalidate(Some(id));
         handles.markup.invalidate(Some(id));
      }
   });
}

async fn translate_received(message: &Message, untranslate: bool) {
   let Some(id) = message.id() else {
      return;
   };
   let copy = match message.detach() {
      Ok(copy) => copy,
      Err(err) => {
         write(Level::Warn, &format!("detach: {err:?}"));
         return;
      },
   };
   if untranslate {
      let removed = TRANSLATED.with_borrow_mut(|list| {
         let at = list.iter().position(|entry| entry.id == id)?;
         Some(list.remove(at))
      });
      if let Some(entry) = removed {
         if entry.below.is_none() {
            set_content(&copy, &entry.original);
         }
         for (embed, title) in copy.embeds().iter().zip(entry.titles) {
            if let Some(title) = title {
               let _ = embed.set_title(&title);
            }
         }
         publish(&copy);
         invalidate(id);
      }
      return;
   }
   let content = message.content().unwrap_or_default();
   let body = if content.trim().is_empty() {
      None
   } else {
      translate_text(&content, false, None).await
   };
   let mut titles = Vec::new();
   let mut from_title = None;
   for embed in copy.embeds() {
      let mut replaced = None;
      if let Some(title) = embed.title()
         && let Some(done) = translate_text(&title, false, None).await
         && embed.set_title(&done.text).is_ok()
      {
         replaced = Some(title);
         from_title.get_or_insert(done);
      }
      titles.push(replaced);
   }
   let Some((input, output)) = body.as_ref().or(from_title.as_ref()).map(|d| (d.input.clone(), d.output.clone())) else {
      return;
   };
   let below = read_bool("translationBelow", false);
   let text = body.map(|done| {
      if !below && read_bool("showOriginalMessage", false) {
         with_original(&done.text, &content)
      } else {
         done.text
      }
   });
   if !below && let Some(text) = &text {
      set_content(&copy, text);
   }
   publish(&copy);
   TRANSLATED.with_borrow_mut(|list| {
      if list.len() >= MAX_TRANSLATED {
         list.remove(0);
      }
      list.push(Translated {
         id,
         original: content,
         titles,
         label: format!("{input} ➝ {output}"),
         below: text.filter(|_| below),
      });
   });
   invalidate(id);
}

// ---- sent messages and the textarea button ----

fn enabled_states() -> Vec<String> {
   storage::get(ENABLED_STATES)
      .and_then(|json| Json::parse(&json))
      .map(|list| list.items().iter().filter_map(Json::text).collect())
      .unwrap_or_default()
}

fn state_key(channel: Option<u64>) -> Option<String> {
   if read_bool("usePerChatTranslation", true) {
      channel.map(|c| c.to_string())
   } else {
      Some("global".to_owned())
   }
}

fn is_enabled(channel: Option<u64>) -> bool {
   state_key(channel).is_some_and(|key| enabled_states().contains(&key))
}

/// Discord's danger red, as `0xRRGGBB`.
const DANGER: u32 = 0xF2_3F_42;

fn translate_icon() -> Icon {
   Icon::Svg(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="#000" d="m 9.6568988,1.9999999 c -1.141416,0 -0.951614,1.2688185 -0.951614,1.2688185 v 0.6505173 h -5.392479 c 0,0 -1.2688185,-0.1898024 -1.2688185,0.9516139 0,1.1414159 1.2688185,0.9516139 1.2688185,0.9516139 H 12.426863 C 12.695162,7.2780713 11.349082,9.1398691 9.7646988,10.765256 8.6555628,9.6878231 7.4332858,8.3134878 6.8664892,7.065981 6.6161862,6.515072 5.9881318,6.6956414 5.7283935,6.9736693 5.1836529,7.5567679 5.5785907,8.592173 6.0833902,9.3409331 c 0.246901,0.366224 1.3724726,1.5182279 2.4570966,2.5995909 -1.6322361,1.477469 -3.154699,2.550028 -3.154699,2.550028 0,0 -1.0769951,0.696378 -0.322161,1.552568 0.7548319,0.856187 1.5810669,-0.125147 1.5810669,-0.125147 0,0 1.5136611,-1.082765 3.2203701,-2.6696 0.5195872,0.508635 0.8970952,0.874172 0.8970952,0.874172 0,0 0.82821,0.985394 1.582925,0.09231 0.754714,-0.893081 -0.354377,-1.545753 -0.354377,-1.545753 0.0097,0.03486 -0.34186,-0.224086 -0.864878,-0.666625 1.804964,-1.884163 3.470802,-4.1622897 3.47686,-6.1799145 h 1.398302 c 0,0 1.268819,0.2176541 1.268819,-0.9516139 0,-1.1692683 -1.268819,-0.9516139 -1.268819,-0.9516139 H 10.608512 V 3.2688184 c 0,0 0.189804,-1.2688185 -0.9516132,-1.2688185 z M 15.056812,10.104826 10.536646,22 h 2.379035 l 0.964624,-2.537637 h 4.732049 L 19.576978,22 h 2.379035 L 17.435847,10.104826 Z m 1.189517,3.130537 1.643021,4.323772 h -3.286042 z"/></svg>"##
         .to_owned(),
   )
}

/// While translating, the button's tooltip names the sent languages, as BD's does.
fn button_look(place: &Place) -> Component {
   let on = is_enabled(place.channel);
   let label = if on {
      format!(
         "{} ➝ {}",
         language_name(&language(place, true, false)),
         language_name(&language(place, true, true))
      )
   } else {
      t("translate_your_message").to_owned()
   };
   Component::Button(Button {
      label,
      icon: Some(translate_icon()),
      style: ButtonStyle::Icon,
      active: on,
      disabled: false,
   })
}

fn refresh_button() {
   let look = button_look(&current_place());
   HANDLES.with_borrow(|handles| {
      if let Some((node, _)) = handles.as_ref().and_then(|h| h.button.as_ref()) {
         let _ = node.update(&look);
      }
   });
}

fn mount_button() -> Option<(Node, Mounted)> {
   if !read_bool("addTranslateButton", true) {
      return None;
   }
   let node = Node::create(TAG_BUTTON, &button_look(&current_place())).ok()?;
   // BD draws the icon in `--status-danger` while a channel is translating.
   let _ = node.set_active_color(Some(DANGER));
   match mount(Slot::ComposerActions.name(), &node) {
      Ok(mounted) => Some((node, mounted)),
      Err(err) => {
         write(Level::Info, &format!("no textarea button: {err:?}"));
         None
      },
   }
}

fn toggle(channel: Option<u64>) {
   let Some(key) = state_key(channel) else {
      return;
   };
   let mut states = enabled_states();
   if states.contains(&key) {
      states.retain(|state| *state != key);
   } else {
      states.push(key);
   }
   let json = format!("[{}]", states.iter().map(|s| json_string(s)).collect::<Vec<_>>().join(","));
   store(ENABLED_STATES, &json);
   refresh_button();
}

/// BD's onSubmit: a prefix forces its language, else the button state decides.
fn outgoing(text: &str, channel: u64) -> Option<(String, Option<String>)> {
   let trimmed = text.trim();
   for (prefix, lang) in prefixes() {
      if let Some(rest) = trimmed.strip_prefix(prefix.as_str()) {
         return Some((rest.trim().to_owned(), Some(lang)));
      }
   }
   is_enabled(Some(channel)).then(|| (text.to_owned(), None))
}

async fn send_outgoing(out: Outgoing) {
   let content = match translate_text(&out.body, true, out.forced).await {
      Some(done) if read_bool("sendOriginalMessage", false) => with_original(&done.text, &out.body),
      Some(done) => done.text,
      None => out.body.clone(),
   };
   let nonce = format!("{}", out.id);
   let body = format!("{{\"content\":{},\"nonce\":{},\"tts\":false}}", json_string(&content), json_string(&nonce));
   let sent = discord_send(Write {
      method: WriteMethod::Post,
      path:   format!("/channels/{}/messages", out.channel),
      body:   Some(body),
   })
   .await;
   let ok = matches!(&sent, Ok(response) if (200..300).contains(&response.status));
   if !ok {
      write(Level::Warn, &format!("send: {:?}", sent.map(|r| r.status)));
      toast(t("send_failed"));
      let _ = insert_composer(&out.original);
   }
}

// ---- Discord's locale, as BD reads it ----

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

/// Discord's locale from settings-proto 1 (`localization` is field 12). False until the session is up.
async fn load_locale() -> bool {
   let Ok(resp) = discord_get("/users/@me/settings-proto/1".to_owned()).await else {
      return false;
   };
   let Some(proto) = Json::parse(&resp.body).and_then(|j| j.get("settings")?.text()).map(|b| base64_decode(&b)) else {
      return false;
   };
   // localization (12) -> locale (1, a StringValue) -> value (1)
   let locale = bytes_of(&proto, 12)
      .and_then(|l| bytes_of(l, 1))
      .and_then(|w| bytes_of(w, 1))
      .map(|l| String::from_utf8_lossy(l).into_owned())
      .unwrap_or_else(|| "en-US".to_owned());
   LANG.set(if locale.starts_with("ja") { Lang::Ja } else { Lang::En });
   LOCALE.set(locale);
   true
}

/// Labels follow the locale, so the page, actions and button are redone once it is known.
fn relabel() {
   define_page();
   remount_actions();
   remount_button();
}

fn remount_button() {
   let button = mount_button();
   HANDLES.with_borrow_mut(|handles| {
      if let Some(handles) = handles {
         handles.button = button;
      }
   });
}

fn remount_actions() {
   let actions = register_actions();
   HANDLES.with_borrow_mut(|handles| {
      if let (Some(handles), Ok(actions)) = (handles, actions) {
         handles._actions = actions;
      }
   });
}

/// The message menu rows, after Copy Text as BD puts them, and BD's quick button on hover.
fn register_actions() -> Result<Vec<Action>, String> {
   let quick = read_bool("addQuickTranslateButton", true);
   let mut actions = Vec::new();
   for (tag, label) in [(TAG_TRANSLATE, "context_messagetranslateoption"), (TAG_UNTRANSLATE, "context_messageuntranslateoption")] {
      let action = MessageAction {
         row:         Row {
            label:  t(label).to_owned(),
            // Menus and the toolbar draw Discord's own icons only.
            icon:   Some(Icon::Mana("Language".to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
         children:    vec![],
      };
      let row = add_message_action(tag, &action).map_err(|err| format!("{err:?}"))?;
      if let Err(err) = row.place(MenuSide::After, "copy-text") {
         write(Level::Info, &format!("menu position: {err:?}"));
      }
      actions.push(row);
      if quick {
         match add_message_button(tag, &action) {
            Ok(button) => actions.push(button),
            Err(err) => write(Level::Info, &format!("no quick translate button: {err:?}")),
         }
      }
   }
   Ok(actions)
}

struct Translator;

#[sunbird_sdk::plugin(
   grants: [discord_write, rewrite, messages, http],
   description: "Allows you to translate incoming and your outgoing Messages within the Chat",
   version: "2.10.0",
   author: "Fokiiiiiii (port), DevilBro (original)",
)]
impl Plugin for Translator {
   async fn init() -> Result<(), String> {
      let known = load_locale().await;
      define_page();
      let decorator = decorate(0, Decoration::MessageContent.name(), 0).map_err(|err| format!("{err:?}"))?;
      let handles = Handles {
         _send: hook_send(0),
         _click: add_message_click(0).ok(),
         _actions: register_actions()?,
         decorator,
         markup: decorate(TAG_BELOW, Decoration::MessageContentMarkup.name(), 0).map_err(|err| format!("{err:?}"))?,
         button: mount_button(),
      };
      HANDLES.set(Some(handles));
      if !known {
         defer(TAG_LOCALE, 0);
      }
      defer(TAG_WATCH, 0);
      Ok(())
   }

   async fn setting_changed(key: String, _value: Value) {
      match key.as_str() {
         "addTranslateButton" | "usePerChatTranslation" => remount_button(),
         "addQuickTranslateButton" => remount_actions(),
         _ => {},
      }
   }

   async fn ui_event(tag: u32, event: Event, place: Place) {
      match event {
         Event::Press if tag == TAG_BUTTON => {
            if let Err(err) = dialog::open() {
               write(Level::Info, &format!("no settings dialog: {err:?}"));
               toggle(place.channel);
            }
         },
         event => dialog::event(tag, event),
      }
   }

   fn action_visible(tag: u32, message: &Message) -> bool {
      let translated = message.id().is_some_and(is_translated);
      if tag == TAG_UNTRANSLATE {
         translated
      } else {
         !translated
            && (message.content().is_some_and(|c| !c.trim().is_empty())
               || message.embeds().iter().any(|e| e.title().is_some()))
      }
   }

   async fn message_action(tag: u32, _child: Option<u32>, message: &Message) {
      translate_received(message, tag == TAG_UNTRANSLATE).await;
   }

   /// A click on "(translated)" or the translation under it names the languages.
   fn message_clicked(_tag: u32, message: &Message) -> bool {
      if !matches!(clicked_on(), ClickSpot::Decoration) {
         return false;
      }
      let label = message.id().and_then(|id| {
         TRANSLATED.with_borrow(|list| list.iter().find(|entry| entry.id == id).map(|entry| entry.label.clone()))
      });
      label.inspect(|label| toast(label)).is_some()
   }

   fn render(tag: u32, id: u64) -> Option<Rendered> {
      TRANSLATED.with_borrow(|list| {
         let entry = list.iter().find(|entry| entry.id == id)?;
         let text = if tag == TAG_BELOW {
            entry.below.clone()?
         } else {
            format!("({})", t("translated_watermark"))
         };
         Some(Rendered {
            pieces: vec![Piece {
               text,
               color: None,
               icons: vec![],
            }],
            tint:   None,
         })
      })
   }

   fn send(_tag: u32, text: String, place: Place) -> Verdict {
      let Some(channel) = place.channel else {
         return Verdict::Keep;
      };
      let Some((body, forced)) = outgoing(&text, channel) else {
         return Verdict::Keep;
      };
      if body.trim().is_empty() {
         return Verdict::Keep;
      }
      let id = NEXT.get();
      NEXT.set(id + 1);
      PENDING.with_borrow_mut(|pending| {
         pending.push(Outgoing {
            id,
            channel,
            original: text,
            body,
            forced,
         });
      });
      defer(TAG_SEND, id);
      Verdict::Drop
   }

   async fn deferred(tag: u32, id: u64) {
      if tag == TAG_WATCH {
         // The host has no channel-switch event, and the button's red state is per channel.
         sleep(500).await;
         let channel = current_place().channel;
         if CHANNEL.replace(channel) != channel {
            refresh_button();
         }
         defer(TAG_WATCH, 0);
         return;
      }
      if tag == TAG_LOCALE {
         for _ in 0..LOCALE_TRIES {
            sleep(1000).await;
            if load_locale().await {
               relabel();
               return;
            }
         }
         return;
      }
      let out = PENDING.with_borrow_mut(|pending| {
         let at = pending.iter().position(|out| out.id == id)?;
         Some(pending.remove(at))
      });
      if let Some(out) = out {
         send_outgoing(out).await;
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn placeholders_survive_engine_spacing() {
      assert_eq!(find_placeholder("a ｛ {0 } } b", 0), Some((2, 12)));
      assert_eq!(add_exceptions("hi {{0}} x".to_owned(), &["<@1>".to_owned()]), "hi <@1> x");
      assert_eq!(add_exceptions("hi".to_owned(), &["<@1>".to_owned()]), "hi <@1>");
   }

   #[test]
   fn received_keeps_tags_and_emojis() {
      let (text, excepts, any) = remove_exceptions("hey <@123> 😀😀 ok", false);
      assert_eq!(excepts, vec!["<@123>".to_owned(), "😀😀".to_owned()]);
      assert!(text.contains("{{0}}") && text.contains("{{1}}") && any);
      assert!(!remove_exceptions("<:a:1>", false).2);
      assert!(remove_exceptions("a < b", false).1.is_empty());
   }

   #[test]
   fn special_round_trips() {
      assert_eq!(decode_special(&encode_special("binary", "hi")).unwrap().1, "hi");
      assert_eq!(decode_special(&encode_special("hex", "hi")).unwrap().1, "hi");
      assert_eq!(decode_special(&encode_special("morse", "sos sos")).unwrap().1, "sos sos");
      assert_eq!(decode_special(&encode_special("braille", "abc")).unwrap().1, "abc");
      assert!(decode_special("hello there").is_none());
   }

   #[test]
   fn originals_are_quoted_as_bd_does() {
      assert_eq!(quoted("a\n\nb"), "\n\n> *a*\n> \n> *b*");
   }

   #[test]
   fn locale_maps_to_google_codes() {
      assert_eq!(locale_language("ja"), "ja");
      assert_eq!(locale_language("en-US"), "en");
      assert_eq!(locale_language("zh-TW"), "zh-TW");
      assert_eq!(locale_language("zh-CN"), "zh-CN");
   }
}
