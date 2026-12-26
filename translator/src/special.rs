//! BD's "languages" that are not languages: binary, braille, morse and hexadecimal.

use crate::tables::{
   BRAILLE_DECODE,
   BRAILLE_ENCODE,
   MORSE_DECODE,
   MORSE_ENCODE,
};

pub const SPECIAL: [(&str, &str); 4] =
   [("binary", "Binary"), ("braille", "Braille 6-dot"), ("morse", "Morse"), ("hex", "Hexadecimal")];

pub fn is_special(id: &str) -> bool {
   SPECIAL.iter().any(|(code, _)| *code == id)
}

fn mapped(table: &[(char, &str)], c: char) -> String {
   let lower = c.to_lowercase().next().unwrap_or(c);
   table.iter().find(|(k, _)| *k == lower).map_or_else(|| c.to_string(), |(_, v)| (*v).to_owned())
}

pub fn encode_special(id: &str, text: &str) -> String {
   match id {
      "binary" => text.bytes().map(|b| format!("{b:08b}")).collect::<Vec<_>>().join(" "),
      "hex" => text.chars().map(|c| format!("0x{:02X}", u32::from(c))).collect::<Vec<_>>().join(" "),
      "morse" => text
         .lines()
         .map(|line| {
            line
               .chars()
               .map(|c| if c == ' ' { "/".to_owned() } else { mapped(&MORSE_ENCODE, c) })
               .collect::<Vec<_>>()
               .join(" ")
         })
         .collect::<Vec<_>>()
         .join("\n"),
      _ => text.chars().map(|c| mapped(&BRAILLE_ENCODE, c)).collect(),
   }
}

pub fn decode_as(id: &str, text: &str) -> String {
   match id {
      "binary" => {
         let bits: Vec<u8> = text
            .replace('\n', "00001010")
            .replace('\r', "00001101")
            .replace('\t', "00001001")
            .bytes()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
         let bytes: Vec<u8> = bits
            .chunks_exact(8)
            .filter_map(|chunk| u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 2).ok())
            .collect();
         String::from_utf8_lossy(&bytes).into_owned()
      },
      "hex" => text
         .split_whitespace()
         .map(|part| part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")).unwrap_or(part))
         .filter(|part| part.len() == 2)
         .filter_map(|part| u8::from_str_radix(part, 16).ok())
         .map(char::from)
         .collect(),
      "morse" => text
         .replace(['_', '-'], "−")
         .replace('.', "·")
         .replace(['\r', '\t'], "")
         .split(['/', '|', '\n'])
         .map(|word| {
            word
               .trim()
               .split(' ')
               .map(|code| MORSE_DECODE.iter().find(|(m, _)| *m == code).map_or(code, |(_, c)| c))
               .collect::<String>()
         })
         .collect::<Vec<_>>()
         .join(" ")
         .trim()
         .to_owned(),
      _ => text.chars().map(|c| mapped(&BRAILLE_DECODE, c)).collect(),
   }
}

/// BD's checkForSpecialCase: the special language `text` is written in, decoded.
pub fn decode_special(text: &str) -> Option<(&'static str, String)> {
   let compact: String = text.split_whitespace().collect();
   if compact.is_empty() {
      return None;
   }
   let hex = || {
      let chars: Vec<char> = compact.chars().collect();
      chars.len() % 4 == 0
         && chars
            .chunks(4)
            .all(|c| c[0] == '0' && c[1] == 'x' && c[2].is_ascii_hexdigit() && c[3].is_ascii_hexdigit())
   };
   let id = if compact.chars().all(|c| matches!(c, '0' | '1')) {
      "binary"
   } else if compact.chars().all(|c| matches!(c, '\u{2801}'..='\u{283F}')) {
      "braille"
   } else if compact.chars().all(|c| matches!(c, '/' | '|' | '·' | '−' | '.' | '_' | '-')) {
      "morse"
   } else if hex() {
      "hex"
   } else {
      return None;
   };
   Some((id, decode_as(id, text)))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn special_round_trips() {
      assert_eq!(decode_special(&encode_special("binary", "hi")).unwrap().1, "hi");
      assert_eq!(decode_special(&encode_special("hex", "hi")).unwrap().1, "hi");
      assert_eq!(decode_special(&encode_special("morse", "sos sos")).unwrap().1, "sos sos");
      assert_eq!(decode_special(&encode_special("braille", "abc")).unwrap().1, "abc");
      assert!(decode_special("hello there").is_none());
   }
}
