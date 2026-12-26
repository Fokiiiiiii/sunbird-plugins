//! Port of the BetterDiscord plugin "Translator" (DevilBro, 2.8.6).
//!
//! Same settings, defaults, engines' requests, exceptions, prefixes and en/ja strings (by
//! Discord's locale). Received messages are translated in place, as BD does, by feeding Discord a
//! MESSAGE_UPDATE with the new content; "(translated)" is drawn under them. Sent messages are
//! translated before they go out: `on-send` is sync, so the message is held back and sent again
//! from `deferred` once translated (or untranslated if every engine fails, as BD does).
//!
//! The textarea button opens a dialog with BD's popout choices (on/off and the four languages);
//! builds without Discord's controls toggle translation instead. A language picked there is kept
//! in storage and wins over the settings page until that setting is changed.
//! Host limits: no right-click or per-channel language overrides. Microsoft, iTranslate, Yandex,
//! Papago and Baidu are not ported.

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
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
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
      fetch,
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
      Align,
      Button,
      ButtonStyle,
      Checkbox,
      Choice as Row,
      Component,
      Decorator,
      Dialog,
      DialogSize,
      MessageAction,
      Mounted,
      Node,
      Piece,
      Rendered,
      Select as UiSelect,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      add_message_action,
      current_place,
      decorate,
      insert_composer,
      mount,
      open_dialog,
      toast,
   },
};
use sunbird_sdk::{
   Decoration,
   Slot,
};

const ENABLED_STATES: &str = "translationEnabledStates";
const MAX_TRANSLATED: usize = 512;
const TAG_TRANSLATE: u32 = 0;
const TAG_UNTRANSLATE: u32 = 1;
const TAG_SEND: u32 = 1;
const TAG_LOCALE: u32 = 2;
const LOCALE_TRIES: u32 = 120;
const TAG_TOGGLE: u32 = 10;
/// The dialog's four language selects are `TAG_CHOICE..TAG_CHOICE + 4`, in `CHOICES` order.
const TAG_CHOICE: u32 = 11;
const TAG_DIALOG: u32 = 15;
const TAG_BELOW: u32 = 1;

/// Setting key, label, whether it is an output language, default.
const CHOICES: [(&str, &str, bool, &str); 4] = [
   ("receivedInput", "language_choice_input_received", false, "auto"),
   ("receivedOutput", "language_choice_output_received", true, "$discord"),
   ("sentInput", "language_choice_input_sent", false, "auto"),
   ("sentOutput", "language_choice_output_sent", true, "$discord"),
];

const GOOGLE_LANGUAGES: &[(&str, &str)] = &[
   ("af", "Afrikaans"), ("am", "Amharic"), ("ar", "Arabic"), ("az", "Azerbaijani"),
   ("be", "Belarusian"), ("bg", "Bulgarian"), ("bn", "Bengali"), ("bs", "Bosnian"),
   ("ca", "Catalan"), ("ceb", "Cebuano"), ("co", "Corsican"), ("cs", "Czech"), ("cy", "Welsh"),
   ("da", "Danish"), ("de", "German"), ("el", "Greek"), ("en", "English"), ("eo", "Esperanto"),
   ("es", "Spanish"), ("et", "Estonian"), ("eu", "Basque"), ("fa", "Persian"),
   ("fi", "Finnish"), ("fr", "French"), ("fy", "Frisian"), ("ga", "Irish"),
   ("gd", "Scottish Gaelic"), ("gl", "Galician"), ("gu", "Gujarati"), ("ha", "Hausa"),
   ("haw", "Hawaiian"), ("hi", "Hindi"), ("hmn", "Hmong"), ("hr", "Croatian"),
   ("ht", "Haitian Creole"), ("hu", "Hungarian"), ("hy", "Armenian"), ("id", "Indonesian"),
   ("ig", "Igbo"), ("is", "Icelandic"), ("it", "Italian"), ("iw", "Hebrew"),
   ("ja", "Japanese"), ("jw", "Javanese"), ("ka", "Georgian"), ("kk", "Kazakh"),
   ("km", "Khmer"), ("kn", "Kannada"), ("ko", "Korean"), ("ku", "Kurdish"), ("ky", "Kyrgyz"),
   ("la", "Latin"), ("lb", "Luxembourgish"), ("lo", "Lao"), ("lt", "Lithuanian"),
   ("lv", "Latvian"), ("mg", "Malagasy"), ("mi", "Maori"), ("mk", "Macedonian"),
   ("ml", "Malayalam"), ("mn", "Mongolian"), ("mr", "Marathi"), ("ms", "Malay"),
   ("mt", "Maltese"), ("my", "Burmese"), ("ne", "Nepali"), ("nl", "Dutch"),
   ("no", "Norwegian"), ("ny", "Chichewa"), ("or", "Odia"), ("pa", "Punjabi"),
   ("pl", "Polish"), ("ps", "Pashto"), ("pt", "Portuguese"), ("ro", "Romanian"),
   ("ru", "Russian"), ("rw", "Kinyarwanda"), ("sd", "Sindhi"), ("si", "Sinhala"),
   ("sk", "Slovak"), ("sl", "Slovenian"), ("sm", "Samoan"), ("sn", "Shona"), ("so", "Somali"),
   ("sq", "Albanian"), ("sr", "Serbian"), ("st", "Sesotho"), ("su", "Sundanese"),
   ("sv", "Swedish"), ("sw", "Swahili"), ("ta", "Tamil"), ("te", "Telugu"), ("tg", "Tajik"),
   ("th", "Thai"), ("tk", "Turkmen"), ("tl", "Filipino"), ("tr", "Turkish"), ("tt", "Tatar"),
   ("ug", "Uyghur"), ("uk", "Ukrainian"), ("ur", "Urdu"), ("uz", "Uzbek"),
   ("vi", "Vietnamese"), ("xh", "Xhosa"), ("yi", "Yiddish"), ("yo", "Yoruba"),
   ("zh-CN", "Chinese (Simplified)"), ("zh-TW", "Chinese (Traditional)"), ("zu", "Zulu"),
];
const DEEPL_LANGUAGES: [&str; 29] = [
   "bg", "cs", "da", "de", "en", "el", "es", "et", "fi", "fr", "hu", "id", "it", "ja", "ko", "lt",
   "lv", "nl", "no", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "zh",
];
const SPECIAL: [(&str, &str); 4] =
   [("binary", "Binary"), ("braille", "Braille 6-dot"), ("morse", "Morse"), ("hex", "Hexadecimal")];
const ENGINES: [(&str, &str); 4] = [
   ("googleapi", "Google"),
   ("deepl", "DeepL"),
   ("deepseek", "DeepSeek"),
   ("oaicompat", "OAI Compatible"),
];
const OAI_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
const OAI_MODEL: &str = "gpt-3.5-turbo";
const MORSE: [(char, &str); 46] = [
   ('a', ".-"), ('b', "-..."), ('c', "-.-."), ('d', "-.."), ('e', "."), ('f', "..-."),
   ('g', "--."), ('h', "...."), ('i', ".."), ('j', ".---"), ('k', "-.-"), ('l', ".-.."),
   ('m', "--"), ('n', "-."), ('o', "---"), ('p', ".--."), ('q', "--.-"), ('r', ".-."),
   ('s', "..."), ('t', "-"), ('u', "..-"), ('v', "...-"), ('w', ".--"), ('x', "-..-"),
   ('y', "-.--"), ('z', "--.."), ('0', "-----"), ('1', ".----"), ('2', "..---"),
   ('3', "...--"), ('4', "....-"), ('5', "....."), ('6', "-...."), ('7', "--..."),
   ('8', "---.."), ('9', "----."), ('.', ".-.-.-"), (',', "--..--"), ('?', "..--.."),
   ('!', "-.-.--"), ('\'', ".----."), ('/', "-..-."), (':', "---..."), ('=', "-...-"),
   ('+', ".-.-."), ('-', "-....-"),
];
const BRAILLE: &str = "⠁⠃⠉⠙⠑⠋⠛⠓⠊⠚⠅⠇⠍⠝⠕⠏⠟⠗⠎⠞⠥⠧⠺⠭⠽⠵";

// ---- strings (BD's `labels`, en and ja) ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
   En,
   Ja,
}

const STRINGS: [(&str, &str, &str); 26] = [
   ("language_dialog_title", "Translator Settings", "翻訳の設定"),
   ("translation_below", "Show the Translation under the Message and keep the Original", "元のメッセージを残して、翻訳を下に表示します"),
   ("backup_engine", "Backup-Translator", "バックアップ翻訳者"),
   ("context_messagetranslateoption", "Translate Message", "メッセージの翻訳"),
   ("context_messageuntranslateoption", "Untranslate Message", "メッセージの翻訳解除"),
   ("detect_language", "Detect Language", "言語を検出"),
   ("error_serverdown", "Translation Server might be offline.", "翻訳サーバーがオフラインになっている可能性があります。"),
   ("exception_text", "Words starting with {{var0}} will be ignored", "{{var0}} で始まる単語は無視されます"),
   ("general_addTranslateButton", "Adds a Translate Button to the Channel Textarea", "チャンネルのテキストエリアに翻訳ボタンを追加します"),
   ("general_sendOriginalMessage", "Also sends the original Message when translating your sent Message", "送信したメッセージを翻訳するときに元のメッセージも送信します"),
   ("general_showOriginalMessage", "Also shows the original Message when translating a received Message", "受信したメッセージを翻訳するときに元のメッセージも表示します"),
   ("general_usePerChatTranslation", "Enables/Disables the Translator Button State per Channel and not globally", "グローバルではなく、チャネルごとに翻訳者ボタンの状態を有効/無効にします"),
   ("language_choice_input_received", "Input Language in received Messages", "受信メッセージの入力言語"),
   ("language_choice_input_sent", "Input Language in your sent Messages", "送信メッセージの入力言語"),
   ("language_choice_output_received", "Output Language in received Messages", "受信メッセージの出力言語"),
   ("language_choice_output_sent", "Output Language in your sent Messages", "送信メッセージの出力言語"),
   ("prefixes_enable_text", "Prefixes that enable translation with specific language (e.g. $fr, $de, $jp)", "特定の言語で翻訳を可能にするプレフィックス（例：$fr, $de, $jp）"),
   ("toast_translating", "Translating", "翻訳"),
   ("toast_translating_failed", "Failed to translate", "翻訳に失敗しました"),
   ("toast_translating_tryanother", "Try another Translator", "別の翻訳者を試す"),
   ("translate_your_message", "Translate your Messages before sending", "送信する前にメッセージを翻訳する"),
   ("translated_watermark", "translated", "翻訳済み"),
   ("translator_engine", "Translator", "翻訳者"),
   ("please_wait", "Please wait...", "お待ちください..."),
   ("discord_language", "Discord Language", "Discord の言語"),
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
   _actions:  Vec<Action>,
   decorator: Decorator,
   markup:    Decorator,
   button:    Option<(Node, Mounted)>,
   /// The open language dialog and the channel it was opened in.
   dialog:    Option<(Mounted, Option<u64>)>,
}

thread_local! {
   static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
   static LOCALE: RefCell<String> = RefCell::new("en".to_owned());
   static TRANSLATED: RefCell<Vec<Translated>> = const { RefCell::new(Vec::new()) };
   static PENDING: RefCell<Vec<Outgoing>> = const { RefCell::new(Vec::new()) };
   static NEXT: Cell<u64> = const { Cell::new(1) };
   static HANDLES: RefCell<Option<Handles>> = const { RefCell::new(None) };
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

fn select(key: &str, title: &str, options: Vec<Choice>, default: &str) -> Spec {
   spec(key, title, None, Kind::Select(Select {
      options,
      default: default.to_owned(),
   }))
}

fn choice(value: &str, label: &str) -> Choice {
   Choice {
      value: value.to_owned(),
      label: label.to_owned(),
   }
}

fn language_choices(output: bool) -> Vec<Choice> {
   let first = if output {
      choice("$discord", t("discord_language"))
   } else {
      choice("auto", t("detect_language"))
   };
   let specials = SPECIAL.iter().filter(|_| output).map(|(id, name)| choice(id, name));
   std::iter::once(first)
      .chain(GOOGLE_LANGUAGES.iter().map(|(id, name)| choice(id, name)))
      .chain(specials)
      .collect()
}

fn engine_choices(backup: bool) -> Vec<Choice> {
   let none = backup.then(|| choice("----", "----"));
   none.into_iter().chain(ENGINES.iter().map(|(id, name)| choice(id, name))).collect()
}

fn define_page() {
   define(&[
      switch("addTranslateButton", t("general_addTranslateButton"), true),
      switch("usePerChatTranslation", t("general_usePerChatTranslation"), true),
      switch("sendOriginalMessage", t("general_sendOriginalMessage"), false),
      switch("showOriginalMessage", t("general_showOriginalMessage"), false),
      switch("useSpoilerInOriginal", "Use Spoilers instead of Quotes for the original Message Text", false),
      switch("translationBelow", t("translation_below"), false),
      select("receivedInput", t("language_choice_input_received"), language_choices(false), "auto"),
      select("receivedOutput", t("language_choice_output_received"), language_choices(true), "$discord"),
      select("sentInput", t("language_choice_input_sent"), language_choices(false), "auto"),
      select("sentOutput", t("language_choice_output_sent"), language_choices(true), "$discord"),
      select("translator", t("translator_engine"), engine_choices(false), "googleapi"),
      select("backup", t("backup_engine"), engine_choices(true), "----"),
      spec("deeplKey", "DeepL API Key", None, Kind::Secret(String::new())),
      switch("deeplPaid", "DeepL: Paid Version", false),
      spec("deepseekKey", "DeepSeek API Key", None, Kind::Secret(String::new())),
      spec("oaicompatKey", "OAI Compatible API Key", None, Kind::Secret(String::new())),
      spec("oaicompatEndpoint", "OAI Compatible Endpoint", None, Kind::Text(OAI_ENDPOINT.to_owned())),
      spec("oaicompatModel", "OAI Compatible Model", None, Kind::Text(OAI_MODEL.to_owned())),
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

// ---- languages ----

fn language_name(id: &str) -> String {
   GOOGLE_LANGUAGES
      .iter()
      .chain(SPECIAL.iter())
      .find(|(code, _)| *code == id)
      .map_or_else(|| id.to_owned(), |(_, name)| (*name).to_owned())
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

fn is_special(id: &str) -> bool {
   SPECIAL.iter().any(|(code, _)| *code == id)
}

fn engine_supports(engine: &str, input: &str, output: &str) -> bool {
   let base = |code: &str| code.split('-').next().unwrap_or(code).to_owned();
   match engine {
      "deepl" => {
         (input == "auto" || DEEPL_LANGUAGES.contains(&base(input).as_str()))
            && DEEPL_LANGUAGES.contains(&base(output).as_str())
      },
      "googleapi" | "deepseek" | "oaicompat" => true,
      _ => false,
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

// ---- special languages (BD's string2binary & co.) ----

fn encode_special(id: &str, text: &str) -> String {
   match id {
      "binary" => text.bytes().map(|b| format!("{b:08b}")).collect::<Vec<_>>().join(" "),
      "hex" => text.bytes().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "),
      "morse" => text
         .to_lowercase()
         .split_whitespace()
         .map(|word| {
            word.chars()
               .filter_map(|c| MORSE.iter().find(|(k, _)| *k == c).map(|(_, m)| *m))
               .collect::<Vec<_>>()
               .join(" ")
         })
         .collect::<Vec<_>>()
         .join(" / "),
      _ => text
         .to_lowercase()
         .chars()
         .map(|c| match c {
            'a'..='z' => BRAILLE.chars().nth((c as u8 - b'a') as usize).unwrap_or(c),
            c => c,
         })
         .collect(),
   }
}

/// BD's checkForSpecialCase: the special language `text` is written in, decoded.
fn decode_special(text: &str) -> Option<(&'static str, String)> {
   let tokens: Vec<&str> = text.split_whitespace().collect();
   if tokens.is_empty() {
      return None;
   }
   let bytes_in = |radix: u32, len: usize| -> Option<String> {
      let bytes = tokens
         .iter()
         .map(|t| (t.len() == len).then(|| u8::from_str_radix(t, radix).ok()).flatten())
         .collect::<Option<Vec<u8>>>()?;
      Some(String::from_utf8_lossy(&bytes).into_owned())
   };
   if let Some(decoded) = bytes_in(2, 8) {
      return Some(("binary", decoded));
   }
   if tokens.len() > 1
      && let Some(decoded) = bytes_in(16, 2)
   {
      return Some(("hex", decoded));
   }
   if text.chars().all(|c| matches!(c, '.' | '-' | '/' | ' ')) && text.contains(['.', '-']) {
      let decoded = text
         .split('/')
         .map(|word| {
            word.split_whitespace()
               .filter_map(|code| MORSE.iter().find(|(_, m)| *m == code).map(|(k, _)| *k))
               .collect::<String>()
         })
         .collect::<Vec<_>>()
         .join(" ");
      return Some(("morse", decoded));
   }
   if text.chars().all(|c| c == ' ' || BRAILLE.contains(c)) {
      let decoded = text
         .chars()
         .map(|c| BRAILLE.chars().position(|b| b == c).map_or(c, |i| (b'a' + i as u8) as char))
         .collect();
      return Some(("braille", decoded));
   }
   None
}

// ---- engines ----

fn json_string(text: &str) -> String {
   let mut out = String::from("\"");
   for c in text.chars() {
      match c {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
         c => out.push(c),
      }
   }
   out.push('"');
   out
}

fn percent_encode(input: &str) -> String {
   input
      .bytes()
      .map(|b| match b {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
         _ => format!("%{b:02X}"),
      })
      .collect()
}

async fn request(
   method: HttpMethod,
   url: String,
   headers: Vec<(&str, String)>,
   body: Option<String>,
) -> Result<Json, String> {
   let response = fetch(HttpRequest {
      method,
      url,
      headers: headers.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
      body: body.map(String::into_bytes),
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   Json::parse(&String::from_utf8_lossy(&response.body)).ok_or_else(|| "bad JSON".to_owned())
}

/// The translation and, when the engine says, the detected input language.
async fn google(text: &str, input: &str, output: &str) -> Result<(String, Option<String>), String> {
   // `client=gtx` (what BD sends) got 429 for requests from outside a browser; `at` did not.
   // POST because a long message overflows the URL.
   let url = format!(
      "https://translate.googleapis.com/translate_a/single?client=at&dt=t&dj=1&source=input&sl={}&tl={}",
      percent_encode(input),
      percent_encode(output)
   );
   let headers = vec![("Content-Type", "application/x-www-form-urlencoded".to_owned())];
   let body = request(HttpMethod::Post, url, headers, Some(format!("q={}", percent_encode(text)))).await?;
   let translation = body
      .get("sentences")
      .map(|s| s.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|s| s.get("trans")?.text())
      .collect::<String>();
   Ok((translation, body.get("src").and_then(|s| s.text())))
}

fn deepl_code(code: &str, target: bool) -> String {
   let base = code.split('-').next().unwrap_or(code).to_ascii_uppercase();
   match (base.as_str(), target) {
      ("EN", true) => "EN-US".to_owned(),
      ("PT", true) => "PT-PT".to_owned(),
      ("NO", _) => "NB".to_owned(),
      _ => base,
   }
}

async fn deepl(text: &str, input: &str, output: &str) -> Result<(String, Option<String>), String> {
   let host = if read_bool("deeplPaid", false) { "api.deepl.com" } else { "api-free.deepl.com" };
   let source = if input == "auto" {
      String::new()
   } else {
      format!(",\"source_lang\":{}", json_string(&deepl_code(input, false)))
   };
   let body = format!(
      "{{\"text\":[{}],\"target_lang\":{}{source}}}",
      json_string(text),
      json_string(&deepl_code(output, true))
   );
   let headers = vec![
      ("Authorization", format!("DeepL-Auth-Key {}", read_text("deeplKey", ""))),
      ("Content-Type", "application/json".to_owned()),
   ];
   let body = request(HttpMethod::Post, format!("https://{host}/v2/translate"), headers, Some(body)).await?;
   let first = body.get("translations").and_then(|t| t.items().into_iter().next()).ok_or("no translation")?;
   let detected = first.get("detected_source_language").and_then(|l| l.text()).map(|l| l.to_lowercase());
   Ok((first.get("text").and_then(|t| t.text()).unwrap_or_default(), detected))
}

/// BD's deepSeekTranslate / openAiCompatibleTranslate: the same prompt to a chat completion.
async fn chat(engine: &str, text: &str, input: &str, output: &str) -> Result<(String, Option<String>), String> {
   let (url, key, model) = if engine == "deepseek" {
      ("https://api.deepseek.com/v1/chat/completions".to_owned(), read_text("deepseekKey", ""), "deepseek-v4-flash".to_owned())
   } else {
      (read_text("oaicompatEndpoint", OAI_ENDPOINT), read_text("oaicompatKey", ""), read_text("oaicompatModel", OAI_MODEL))
   };
   let from = if input == "auto" { String::new() } else { format!("{} ", language_name(input)) };
   let flat = text.replace('\n', " [NEWLINE] ").split_whitespace().collect::<Vec<_>>().join(" ");
   let prompt = format!(
      "You are a professional localization expert. Translate the following {from}content to {} following these rules:\n\
       1. Return ONLY the translation without any explanations\n\
       2. Use natural, fluent language\n\
       3. Maintain consistent terminology for technical/game terms\n\
       4. Preserve the original tone and style\n\
       5. Use concise sentence structures\n\
       6. Handle numbers/units/proper nouns correctly\n\
       7. Use community-approved expressions for game content\n\
       8. Convert [NEWLINE] markers to actual line breaks (don't show them literally)\n\n\
       Text to translate:\n{flat}",
      language_name(output)
   );
   let body = format!(
      "{{\"model\":{},\"messages\":[{{\"role\":\"system\",\"content\":\"You are a senior bilingual localization specialist\"}},{{\"role\":\"user\",\"content\":{}}}],\"temperature\":0.2,\"top_p\":0.8}}",
      json_string(&model),
      json_string(&prompt)
   );
   let headers = vec![("Content-Type", "application/json".to_owned()), ("Authorization", format!("Bearer {key}"))];
   let body = request(HttpMethod::Post, url, headers, Some(body)).await?;
   let content = body
      .get("choices")
      .and_then(|c| c.items().into_iter().next())
      .and_then(|c| c.get("message")?.get("content")?.text())
      .ok_or("no choice")?;
   Ok((content.replace("[NEWLINE]", "\n"), None))
}

async fn run_engine(engine: &str, text: &str, input: &str, output: &str) -> Result<(String, Option<String>), String> {
   let name = ENGINES.iter().find(|(id, _)| *id == engine).map_or(engine, |(_, n)| n);
   toast(&format!("{} ({name}) - {}", t("toast_translating"), t("please_wait")));
   let result = match engine {
      "googleapi" => google(text, input, output).await,
      "deepl" => deepl(text, input, output).await,
      _ => chat(engine, text, input, output).await,
   };
   result.and_then(|(text, detected)| {
      if text.trim().is_empty() { Err("empty".to_owned()) } else { Ok((text, detected)) }
   })
}

struct Done {
   text:   String,
   input:  String,
   output: String,
}

/// BD's translateText. `Ok(None)` when there is nothing to translate or it came back unchanged.
async fn translate_text(text: &str, sent: bool, forced: Option<String>) -> Result<Option<Done>, String> {
   let (mut stripped, excepts, translatable) = remove_exceptions(text.trim(), sent);
   let mut input = chosen(if sent { "sentInput" } else { "receivedInput" }, "auto");
   let output = forced.unwrap_or_else(|| resolve_output(chosen(if sent { "sentOutput" } else { "receivedOutput" }, "$discord")));
   if !translatable || input == output {
      return Ok(None);
   }
   let mut input_name = None;
   if input == "auto"
      && let Some((special, decoded)) = decode_special(&stripped)
   {
      input_name = Some(language_name(special));
      stripped = decoded;
   }
   let translated = if is_special(&output) {
      encode_special(&output, &stripped)
   } else {
      let primary = read_text("translator", "googleapi");
      let backup = read_text("backup", "----");
      let mut last = primary.clone();
      let mut result = Err(String::new());
      for engine in [primary, backup] {
         if !engine_supports(&engine, &input, &output) {
            continue;
         }
         last.clone_from(&engine);
         result = run_engine(&engine, &stripped, &input, &output).await;
         match &result {
            Ok(_) => break,
            Err(err) => write(Level::Warn, &format!("{engine}: {err}")),
         }
      }
      let name = ENGINES.iter().find(|(id, _)| *id == last).map_or(last.as_str(), |(_, n)| n);
      let (text, detected) = result.map_err(|_| {
         format!("{} ({name}) - {}. {}", t("toast_translating_failed"), t("toast_translating_tryanother"), t("error_serverdown"))
      })?;
      if let Some(detected) = detected {
         input = detected;
      }
      text
   };
   let translated = add_exceptions(translated, &excepts);
   if translated.trim() == text.trim() {
      return Ok(None);
   }
   let input = input_name.unwrap_or_else(|| {
      if input == "auto" { t("detect_language").to_owned() } else { language_name(&input) }
   });
   Ok(Some(Done {
      text: translated,
      input,
      output: language_name(&output),
   }))
}

/// The translation followed by the original, quoted or spoilered, as BD formats both directions.
fn with_original(translation: &str, original: &str) -> String {
   if read_bool("useSpoilerInOriginal", false) {
      format!("{translation}\n\n||{original}||")
   } else {
      let quoted = original
         .lines()
         .filter(|l| !l.trim().is_empty())
         .map(|l| format!("> *{l}*"))
         .collect::<Vec<_>>()
         .join("\n");
      format!("{translation}\n\n{quoted}")
   }
}

// ---- received messages ----

fn is_translated(id: u64) -> bool {
   TRANSLATED.with_borrow(|list| list.iter().any(|entry| entry.id == id))
}

fn show(copy: &Message, text: &str) {
   if let Err(err) = copy.set_content(text) {
      write(Level::Warn, &format!("set content: {err:?}"));
   } else if let Err(err) = enqueue_update(copy) {
      write(Level::Warn, &format!("enqueue update: {err:?}"));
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
            show(&copy, &entry.original);
         }
         invalidate(id);
      }
      return;
   }
   let content = message.content().unwrap_or_default();
   match translate_text(&content, false, None).await {
      Ok(Some(done)) => {
         let below = read_bool("translationBelow", false);
         let text = if !below && read_bool("showOriginalMessage", false) {
            with_original(&done.text, &content)
         } else {
            done.text
         };
         TRANSLATED.with_borrow_mut(|list| {
            if list.len() >= MAX_TRANSLATED {
               list.remove(0);
            }
            list.push(Translated {
               id,
               original: content,
               label: format!("{} ➝ {}", done.input, done.output),
               below: below.then(|| text.clone()),
            });
         });
         if !below {
            show(&copy, &text);
         }
         invalidate(id);
      },
      Ok(None) => {},
      Err(err) => toast(&err),
   }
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

fn button_look(on: bool) -> Component {
   Component::Button(Button {
      label:    t("translate_your_message").to_owned(),
      icon:     Some(translate_icon()),
      style:    ButtonStyle::Icon,
      active:   on,
      disabled: false,
   })
}

fn mount_button() -> Option<(Node, Mounted)> {
   if !read_bool("addTranslateButton", true) {
      return None;
   }
   let node = Node::create(0, &button_look(is_enabled(current_place().channel))).ok()?;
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

/// A language picked in the dialog, else the settings page's.
fn chosen(key: &str, default: &str) -> String {
   storage::get(&format!("choice.{key}"))
      .filter(|value| !value.is_empty())
      .unwrap_or_else(|| read_text(key, default))
}

fn set_chosen(key: &str, value: &str) {
   if let Err(err) = storage::set(&format!("choice.{key}"), value) {
      write(Level::Warn, &format!("saving {key}: {err:?}"));
   }
}

/// BD's textarea popout. `Err` on builds without Discord's controls.
fn language_dialog(channel: Option<u64>) -> Result<Mounted, String> {
   let fail = |err| format!("{err:?}");
   let root = Node::create(TAG_DIALOG, &Component::Column(Stack {
      gap:   Space::Sm,
      align: Align::Stretch,
      wrap:  false,
   }))
   .map_err(fail)?;
   let enabled = Node::create_checkbox(TAG_TOGGLE, &Checkbox {
      label:   t("translate_your_message").to_owned(),
      checked: is_enabled(channel),
   })
   .map_err(fail)?;
   root.insert(&enabled, None);
   for (tag, (key, label, output, default)) in (TAG_CHOICE..).zip(CHOICES) {
      let title = Node::create(TAG_DIALOG, &Component::Text(Text {
         value: t(label).to_owned(),
         style: TextStyle::Label,
         color: None,
      }))
      .map_err(fail)?;
      root.insert(&title, None);
      let select = Node::create_select(tag, &UiSelect {
         entries:  language_choices(output)
            .into_iter()
            .map(|c| SelectEntry {
               value: c.value,
               label: c.label,
            })
            .collect(),
         selected: Some(chosen(key, default)),
      })
      .map_err(fail)?;
      root.insert(&select, None);
   }
   open_dialog(
      &Dialog {
         title:    t("language_dialog_title").to_owned(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      None,
   )
   .map_err(fail)
}

fn open_languages(channel: Option<u64>) {
   match language_dialog(channel) {
      Ok(mounted) => HANDLES.with_borrow_mut(|handles| {
         if let Some(handles) = handles {
            handles.dialog = Some((mounted, channel));
         }
      }),
      Err(err) => {
         write(Level::Info, &format!("no language dialog: {err}"));
         toggle(channel);
      },
   }
}

fn dialog_event(tag: u32, event: Event) {
   match event {
      Event::Toggled(on) if tag == TAG_TOGGLE => {
         let channel = HANDLES.with_borrow(|h| h.as_ref().and_then(|h| h.dialog.as_ref()?.1));
         if is_enabled(channel) != on {
            toggle(channel);
         }
      },
      Event::Input(value) => {
         if let Some((key, ..)) = tag.checked_sub(TAG_CHOICE).and_then(|i| CHOICES.get(i as usize)) {
            set_chosen(key, &value);
         }
      },
      Event::Dismissed if tag == TAG_DIALOG => HANDLES.with_borrow_mut(|handles| {
         if let Some(handles) = handles {
            handles.dialog = None;
         }
      }),
      _ => {},
   }
}

fn toggle(channel: Option<u64>) {
   let Some(key) = state_key(channel) else {
      return;
   };
   let mut states = enabled_states();
   let on = !states.contains(&key);
   if on {
      states.push(key);
   } else {
      states.retain(|state| *state != key);
   }
   let json = format!("[{}]", states.iter().map(|s| json_string(s)).collect::<Vec<_>>().join(","));
   if let Err(err) = storage::set(ENABLED_STATES, &json) {
      write(Level::Warn, &format!("saving {ENABLED_STATES}: {err:?}"));
   }
   HANDLES.with_borrow(|handles| {
      if let Some((node, _)) = handles.as_ref().and_then(|h| h.button.as_ref()) {
         let _ = node.update(&button_look(on));
      }
   });
}

/// BD's onSubmit: a prefix forces its language, else the button state decides.
fn outgoing(text: &str, channel: u64) -> Option<(String, Option<String>)> {
   for (prefix, lang) in prefixes() {
      if let Some(rest) = text.strip_prefix(prefix.as_str())
         && (rest.is_empty() || rest.starts_with(char::is_whitespace))
      {
         return Some((rest.trim_start().to_owned(), Some(lang)));
      }
   }
   is_enabled(Some(channel)).then(|| (text.to_owned(), None))
}

async fn send_outgoing(out: Outgoing) {
   let content = match translate_text(&out.body, true, out.forced).await {
      Ok(Some(done)) if read_bool("sendOriginalMessage", false) => with_original(&done.text, &out.body),
      Ok(Some(done)) => done.text,
      Ok(None) => out.body.clone(),
      Err(err) => {
         toast(&err);
         out.body.clone()
      },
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
   let actions = register_actions();
   let button = mount_button();
   HANDLES.with_borrow_mut(|handles| {
      if let Some(handles) = handles {
         if let Ok(actions) = actions {
            handles._actions = actions;
         }
         handles.button = button;
      }
   });
}

fn register_actions() -> Result<Vec<Action>, String> {
   [(TAG_TRANSLATE, "context_messagetranslateoption"), (TAG_UNTRANSLATE, "context_messageuntranslateoption")]
      .into_iter()
      .map(|(tag, label)| {
         add_message_action(tag, &MessageAction {
            row:         Row {
               label:  t(label).to_owned(),
               icon:   Some(translate_icon()),
               danger: false,
            },
            priority:    0,
            conditional: true,
            children:    vec![],
         })
         .map_err(|err| format!("{err:?}"))
      })
      .collect()
}

struct Translator;

#[sunbird_sdk::plugin(
   grants: [discord_write, rewrite, messages, http],
   description: "Allows you to translate incoming and your outgoing Messages within the Chat",
   version: "2.9.1",
   author: "Fokiiiiiii (port), DevilBro (original)",
)]
impl Plugin for Translator {
   async fn init() -> Result<(), String> {
      let known = load_locale().await;
      define_page();
      let decorator = decorate(0, Decoration::MessageContent.name(), 0).map_err(|err| format!("{err:?}"))?;
      let handles = Handles {
         _send: hook_send(0),
         _actions: register_actions()?,
         decorator,
         markup: decorate(TAG_BELOW, Decoration::MessageContentMarkup.name(), 0).map_err(|err| format!("{err:?}"))?,
         button: mount_button(),
         dialog: None,
      };
      HANDLES.set(Some(handles));
      if !known {
         defer(TAG_LOCALE, 0);
      }
      Ok(())
   }

   async fn setting_changed(key: String, _value: Value) {
      if CHOICES.iter().any(|(choice, ..)| *choice == key) {
         set_chosen(&key, "");
      }
      if key == "addTranslateButton" || key == "usePerChatTranslation" {
         let button = mount_button();
         HANDLES.with_borrow_mut(|handles| {
            if let Some(handles) = handles {
               handles.button = button;
            }
         });
      }
   }

   async fn ui_event(tag: u32, event: Event, place: Place) {
      match event {
         Event::Press => open_languages(place.channel),
         event => dialog_event(tag, event),
      }
   }

   fn action_visible(tag: u32, message: &Message) -> bool {
      let translated = message.id().is_some_and(is_translated);
      if tag == TAG_UNTRANSLATE {
         translated
      } else {
         !translated && message.content().is_some_and(|c| !c.trim().is_empty())
      }
   }

   async fn message_action(tag: u32, _child: Option<u32>, message: &Message) {
      translate_received(message, tag == TAG_UNTRANSLATE).await;
   }

   fn render(tag: u32, id: u64) -> Option<Rendered> {
      TRANSLATED.with_borrow(|list| {
         let entry = list.iter().find(|entry| entry.id == id)?;
         let text = if tag == TAG_BELOW {
            entry.below.clone()?
         } else {
            format!("({}) {}", t("translated_watermark"), entry.label)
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
   fn locale_maps_to_google_codes() {
      assert_eq!(locale_language("ja"), "ja");
      assert_eq!(locale_language("en-US"), "en");
      assert_eq!(locale_language("zh-TW"), "zh-TW");
      assert_eq!(locale_language("zh-CN"), "zh-CN");
   }
}
