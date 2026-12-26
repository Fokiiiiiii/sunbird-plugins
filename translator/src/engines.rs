//! BD's translation engines. BD ships its own API keys for Microsoft, DeepL, Yandex, Papago and
//! Baidu; those are not copied here, so each of these needs your own key.

use crate::{
   languages::{
      BAIDU,
      ITRANSLATE_EXTRA,
      LANGUAGES,
      MICROSOFT,
      PAPAGO,
      YANDEX,
   },
   language_name,
   read_bool,
   read_text,
   sunbird::plugin::{
      http::{
         Method,
         Request,
         fetch,
      },
      json::Value as Json,
   },
};

pub const ENGINES: [(&str, &str); 9] = [
   ("googleapi", "Google"),
   ("microsoft", "Microsoft"),
   ("deepl", "DeepL"),
   ("deepseek", "DeepSeek"),
   ("oaicompat", "OAI Compatible"),
   ("itranslate", "iTranslate"),
   ("yandex", "Yandex"),
   ("papago", "Papago"),
   ("baidu", "Baidu"),
];
pub const OAI_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";
pub const OAI_MODEL: &str = "gpt-3.5-turbo";
const DEEPL_LANGUAGES: [&str; 29] = [
   "bg", "cs", "da", "de", "en", "el", "es", "et", "fi", "fr", "hu", "id", "it", "ja", "ko", "lt",
   "lv", "nl", "no", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "zh",
];

/// The translation and, when the engine says, the detected input language. The error is the HTTP
/// status (or the engine's own code), 0 when there was none.
pub type Translation = Result<(String, Option<String>), u16>;

pub fn engine_name(engine: &str) -> &str {
   ENGINES.iter().find(|(id, _)| *id == engine).map_or(engine, |(_, name)| name)
}

/// Whether `engine` lists the language `code`.
pub fn lists(engine: &str, code: &str) -> bool {
   let google = || LANGUAGES.iter().any(|(id, _)| *id == code);
   match engine {
      "googleapi" | "deepseek" | "oaicompat" => google(),
      "microsoft" => MICROSOFT.contains(&code),
      "deepl" => DEEPL_LANGUAGES.contains(&code.split('-').next().unwrap_or(code)),
      "itranslate" => ITRANSLATE_EXTRA.contains(&code) || google(),
      "yandex" => YANDEX.contains(&code),
      "papago" => PAPAGO.contains(&code),
      "baidu" => BAIDU.contains(&code),
      _ => false,
   }
}

/// BD's error toasts for a failed request, as label keys.
pub fn error_keys(engine: &str, status: u16) -> &'static [&'static str] {
   match (engine, status) {
      ("googleapi" | "papago", 429) => &["error_hourlylimit"],
      ("microsoft", 403 | 429) | ("deepl", 429 | 456) | ("deepseek" | "oaicompat" | "itranslate", 429) => {
         &["error_dailylimit"]
      },
      ("microsoft", 401) | ("deepl" | "itranslate", 403) | ("deepseek" | "oaicompat", 401 | 403) => {
         &["error_keyoutdated"]
      },
      ("yandex", 408) | ("baidu", 54004) => &["error_monthlylimit"],
      ("yandex" | "papago", _) => &["error_serverdown", "error_keyoutdated"],
      _ => &["error_serverdown"],
   }
}

pub async fn run(engine: &str, text: &str, input: &str, output: &str) -> Translation {
   let result = match engine {
      "googleapi" => google(text, input, output).await,
      "microsoft" => microsoft(text, input, output).await,
      "deepl" => deepl(text, input, output).await,
      "itranslate" => itranslate(text, input, output).await,
      "yandex" => yandex(text, input, output).await,
      "papago" => papago(text, input, output).await,
      "baidu" => baidu(text, input, output).await,
      _ => chat(engine, text, input, output).await,
   };
   result.and_then(|(text, detected)| if text.trim().is_empty() { Err(0) } else { Ok((text, detected)) })
}

pub fn json_string(text: &str) -> String {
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

fn form(pairs: &[(&str, &str)]) -> String {
   pairs.iter().map(|(k, v)| format!("{k}={}", percent_encode(v))).collect::<Vec<_>>().join("&")
}

async fn send(method: Method, url: String, headers: Vec<(&str, String)>, body: Option<String>) -> Result<(u16, String), u16> {
   let response = fetch(Request {
      method,
      url,
      headers: headers.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
      body: body.map(String::into_bytes),
   })
   .await
   .map_err(|_| 0_u16)?;
   Ok((response.status, String::from_utf8_lossy(&response.body).into_owned()))
}

async fn request(method: Method, url: String, headers: Vec<(&str, String)>, body: Option<String>) -> Result<Json, u16> {
   let (status, body) = send(method, url, headers, body).await?;
   if status != 200 {
      return Err(status);
   }
   Json::parse(&body).ok_or(0)
}

fn text_of(value: &Json, key: &str) -> Option<String> {
   value.get(key)?.text()
}

const FORM: &str = "application/x-www-form-urlencoded";

async fn google(text: &str, input: &str, output: &str) -> Translation {
   // `client=gtx` (what BD sends) got 429 for requests from outside a browser; `at` did not.
   // POST because a long message overflows the URL.
   let url = format!(
      "https://translate.googleapis.com/translate_a/single?client=at&dt=t&dj=1&source=input&sl={}&tl={}",
      percent_encode(input),
      percent_encode(output)
   );
   let headers = vec![("Content-Type", FORM.to_owned())];
   let body = request(Method::Post, url, headers, Some(form(&[("q", text)]))).await?;
   let translation = body
      .get("sentences")
      .map(|s| s.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|s| text_of(s, "trans"))
      .collect::<String>();
   Ok((translation, text_of(&body, "src")))
}

async fn microsoft(text: &str, input: &str, output: &str) -> Translation {
   // BD's parser table.
   let code = |id: &str| match id {
      "zh-CN" => "zh-Hans".to_owned(),
      "zh-TW" => "zh-Hant".to_owned(),
      id => percent_encode(id),
   };
   let mut url = format!("https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&to={}", code(output));
   if input != "auto" {
      url.push_str(&format!("&from={}", code(input)));
   }
   let headers = vec![
      ("Content-Type", "application/json".to_owned()),
      ("Ocp-Apim-Subscription-Key", read_text("microsoftKey", "")),
      ("Ocp-Apim-Subscription-Region", read_text("microsoftRegion", "global")),
   ];
   let body = format!("[{{\"Text\":{}}}]", json_string(text));
   let body = request(Method::Post, url, headers, Some(body)).await?;
   let first = body.items().into_iter().next().ok_or(0_u16)?;
   let translation = first
      .get("translations")
      .map(|t| t.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|t| text_of(t, "text"))
      .collect::<String>();
   let detected = first.get("detectedLanguage").and_then(|d| text_of(&d, "language")).map(|l| l.to_lowercase());
   Ok((translation, detected))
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

async fn deepl(text: &str, input: &str, output: &str) -> Translation {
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
   let body = request(Method::Post, format!("https://{host}/v2/translate"), headers, Some(body)).await?;
   let first = body.get("translations").and_then(|t| t.items().into_iter().next()).ok_or(0_u16)?;
   let detected = text_of(&first, "detected_source_language").map(|l| l.to_lowercase());
   Ok((text_of(&first, "text").unwrap_or_default(), detected))
}

/// BD's deepSeekTranslate / openAiCompatibleTranslate: the same prompt to a chat completion.
async fn chat(engine: &str, text: &str, input: &str, output: &str) -> Translation {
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
   let body = request(Method::Post, url, headers, Some(body)).await?;
   let content = body
      .get("choices")
      .and_then(|c| c.items().into_iter().next())
      .and_then(|c| text_of(&c.get("message")?, "content"))
      .ok_or(0_u16)?;
   Ok((content.replace("[NEWLINE]", "\n"), None))
}

async fn itranslate(text: &str, input: &str, output: &str) -> Translation {
   let mut key = read_text("itranslateKey", "");
   if key.is_empty() {
      // As BD: the web app's own key.
      let url = "https://www.itranslate.com/js/webapp/main.js".to_owned();
      let (_, script) = send(Method::Get, url, vec![], None).await?;
      key = script
         .split_once("var API_KEY = \"")
         .and_then(|(_, rest)| rest.split_once('"'))
         .map(|(key, _)| key.to_owned())
         .ok_or(0_u16)?;
   }
   let body = format!(
      "{{\"source\":{{\"dialect\":{},\"text\":{}}},\"target\":{{\"dialect\":{}}}}}",
      json_string(input),
      json_string(text),
      json_string(output)
   );
   let headers = vec![("Content-Type", "application/json".to_owned()), ("API-KEY", key)];
   let url = "https://web-api.itranslateapp.com/v3/texts/translate".to_owned();
   let body = request(Method::Post, url, headers, Some(body)).await?;
   let translation = body.get("target").and_then(|t| text_of(&t, "text")).ok_or(0_u16)?;
   Ok((translation, body.get("source").and_then(|s| text_of(&s, "dialect"))))
}

fn xml_unescape(text: &str) -> String {
   text
      .replace("&lt;", "<")
      .replace("&gt;", ">")
      .replace("&quot;", "\"")
      .replace("&apos;", "'")
      .replace("&amp;", "&")
}

async fn yandex(text: &str, input: &str, output: &str) -> Translation {
   let lang = if input == "auto" { output.to_owned() } else { format!("{input}-{output}") };
   let key = read_text("yandexKey", "");
   let body = form(&[("key", &key), ("text", text), ("lang", &lang), ("options", "1")]);
   let headers = vec![("Content-Type", FORM.to_owned())];
   let url = "https://translate.yandex.net/api/v1.5/tr/translate".to_owned();
   let (status, xml) = send(Method::Post, url, headers, Some(body)).await?;
   if status != 200 {
      return Err(if xml.contains("code=\"408\"") { 408 } else { status });
   }
   let translation = xml
      .split_once("<text>")
      .and_then(|(_, rest)| rest.split_once("</text>"))
      .map(|(text, _)| xml_unescape(text))
      .ok_or(0_u16)?;
   let detected = xml
      .split_once("<detected lang=\"")
      .and_then(|(_, rest)| rest.split_once('"'))
      .map(|(lang, _)| lang.to_owned());
   Ok((translation, detected))
}

async fn papago(text: &str, input: &str, output: &str) -> Translation {
   let credentials = read_text("papagoKey", "");
   let (id, secret) = credentials.split_once(' ').ok_or(401_u16)?;
   let headers = || {
      vec![
         ("X-Naver-Client-Id", id.to_owned()),
         ("X-Naver-Client-Secret", secret.trim().to_owned()),
         ("Content-Type", FORM.to_owned()),
      ]
   };
   let mut source = input.to_owned();
   if input == "auto" {
      let url = "https://openapi.naver.com/v1/papago/detectLangs".to_owned();
      let found = request(Method::Post, url, headers(), Some(form(&[("query", text)]))).await;
      source = found.ok().and_then(|body| text_of(&body, "langCode")).unwrap_or_else(|| "en".to_owned());
   }
   let body = form(&[("source", &source), ("target", output), ("text", text)]);
   let url = "https://openapi.naver.com/v1/papago/n2mt".to_owned();
   let body = request(Method::Post, url, headers(), Some(body)).await?;
   let message = body.get("message").ok_or(0_u16)?;
   let translation = message
      .get("body")
      .or_else(|| message.get("result"))
      .and_then(|r| text_of(&r, "translatedText"))
      .ok_or(0_u16)?;
   Ok((translation, Some(source)))
}

async fn baidu(text: &str, input: &str, output: &str) -> Translation {
   // BD's parser table.
   let code = |id: &str| {
      let mapped = match id {
         "ar" => "ara",
         "bg" => "bul",
         "da" => "dan",
         "es" => "spa",
         "et" => "est",
         "fi" => "fin",
         "fr" => "fra",
         "ja" => "jp",
         "ko" => "kor",
         "ro" => "rom",
         "sl" => "slo",
         "sv" => "swe",
         "vi" => "vie",
         "zh" => "wyw",
         "zh-CN" => "zh",
         "zh-TW" => "cht",
         other => other,
      };
      mapped.to_owned()
   };
   let credentials = read_text("baiduKey", "");
   let mut parts = credentials.split_whitespace();
   let (appid, second) = (parts.next().ok_or(401_u16)?, parts.next().ok_or(401_u16)?);
   let secret = parts.next().unwrap_or(second);
   let salt = text.len().to_string();
   let sign = md5(format!("{appid}{text}{salt}{secret}").as_bytes());
   let body = form(&[
      ("from", &code(input)),
      ("to", &code(output)),
      ("q", text),
      ("appid", appid),
      ("salt", &salt),
      ("sign", &sign),
   ]);
   let headers = vec![("Content-Type", FORM.to_owned())];
   let url = "https://fanyi-api.baidu.com/api/trans/vip/translate".to_owned();
   let body = request(Method::Post, url, headers, Some(body)).await?;
   if let Some(error) = text_of(&body, "error_code") {
      return Err(error.parse().unwrap_or(0));
   }
   let translation = body
      .get("trans_result")
      .map(|r| r.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|r| text_of(r, "dst"))
      .collect::<Vec<_>>()
      .join("\n");
   Ok((translation, None))
}

/// Baidu signs requests with MD5.
fn md5(data: &[u8]) -> String {
   const SHIFTS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
   let mut message = data.to_vec();
   message.push(0x80);
   while message.len() % 64 != 56 {
      message.push(0);
   }
   message.extend_from_slice(&(data.len() as u64 * 8).to_le_bytes());
   let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
   for block in message.chunks_exact(64) {
      let words: Vec<u32> = block.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
      let [mut a, mut b, mut c, mut d] = state;
      for i in 0..64 {
         let (mix, at) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
         };
         let constant = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
         let sum = a.wrapping_add(mix).wrapping_add(constant).wrapping_add(words[at]);
         (a, d, c) = (d, c, b);
         b = b.wrapping_add(sum.rotate_left(SHIFTS[i / 16][i % 4]));
      }
      for (kept, add) in state.iter_mut().zip([a, b, c, d]) {
         *kept = kept.wrapping_add(add);
      }
   }
   state.iter().flat_map(|word| word.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn md5_matches_rfc_1321() {
      assert_eq!(md5(b""), "d41d8cd98f00b204e9800998ecf8427e");
      assert_eq!(md5(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
      assert_eq!(
         md5(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
         "57edf4a22be3c955ac49da2e2107b67a"
      );
   }
}
