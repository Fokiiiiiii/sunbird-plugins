//! The logic that makes no host call, so that `host_tests.rs` can test it natively.

fn is_emoji(c: char) -> bool {
   matches!(u32::from(c), 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0xFE0F | 0x200D)
}

/// BD's removeExceptions: the text with `{{n}}` for each kept part, the kept parts, and whether
/// anything is left to translate.
pub fn remove_exceptions(text: &str, sent: bool, starts: &[String]) -> (String, Vec<String>, bool) {
   let mut excepts = Vec::new();
   let mut words = Vec::new();
   let mut translatable = false;
   if sent {
      for word in text.split(' ') {
         let kept = word.chars().any(is_emoji)
            || ["<@!", "<#", ":", "<:", "<a:", "@", "#"].iter().any(|p| word.starts_with(p))
            // A word start alone is not one, or `add_exceptions` would drop it.
            || word.chars().count() > 1 && starts.iter().any(|s| word.starts_with(s.as_str()));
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

/// BD's addExceptions.
pub fn add_exceptions(mut text: String, excepts: &[String], starts: &[String]) -> String {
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

/// The original as BD quotes it under a translation.
pub fn quoted(original: &str) -> String {
   let lines = original.split('\n').collect::<Vec<_>>().join("*\n> *");
   format!("\n\n> *{lines}*").replace("> **\n", "> \n")
}

/// Discord's locale as a Google code, for BD's `$discord`.
pub fn locale_language(locale: &str) -> String {
   match locale {
      l if l.starts_with("zh-TW") => "zh-TW".to_owned(),
      l if l.starts_with("zh") => "zh-CN".to_owned(),
      l if l.starts_with("he") => "iw".to_owned(),
      l => l.split('-').next().unwrap_or("en").to_owned(),
   }
}

/// Baidu signs requests with MD5.
pub fn md5(data: &[u8]) -> String {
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
   fn placeholders_survive_engine_spacing() {
      let mention = ["<@1>".to_owned()];
      assert_eq!(find_placeholder("a ｛ {0 } } b", 0), Some((2, 12)));
      assert_eq!(add_exceptions("hi {{0}} x".to_owned(), &mention, &[]), "hi <@1> x");
      assert_eq!(add_exceptions("hi".to_owned(), &mention, &[]), "hi <@1>");
   }

   #[test]
   fn received_keeps_tags_and_emojis() {
      let (text, excepts, any) = remove_exceptions("hey <@123> 😀😀 ok", false, &[]);
      assert_eq!(excepts, vec!["<@123>".to_owned(), "😀😀".to_owned()]);
      assert!(text.contains("{{0}}") && text.contains("{{1}}") && any);
      assert!(!remove_exceptions("<:a:1>", false, &[]).2);
      assert!(remove_exceptions("a < b", false, &[]).1.is_empty());
   }

   #[test]
   fn sent_words_with_a_word_start_are_kept_without_it() {
      let starts = ["!".to_owned()];
      let (text, excepts, any) = remove_exceptions("say !hello", true, &starts);
      assert!(any);
      assert_eq!(add_exceptions(text, &excepts, &starts), "say hello");
      assert!(remove_exceptions("wow !", true, &starts).1.is_empty());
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
