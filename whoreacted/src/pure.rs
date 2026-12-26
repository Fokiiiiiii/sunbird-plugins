//! The logic that makes no host call, so that `host_tests.rs` can test it natively.

/// Backslashes what Discord's markup reads, so a name shows as written.
pub fn escape(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   for c in text.chars() {
      if "\\*_~`|<>@[]():#".contains(c) {
         out.push('\\');
      }
      out.push(c);
   }
   out
}

/// A user's avatar, or Discord's default one, as BD picks it.
pub fn avatar_url(id: u64, hash: Option<&str>, discriminator: &str) -> String {
   match hash {
      Some(hash) if !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
         format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=64")
      },
      _ => {
         let index = match discriminator.parse::<u64>() {
            Ok(d) if d != 0 => d % 5,
            _ => (id >> 22) % 6,
         };
         format!("https://cdn.discordapp.com/embed/avatars/{index}.png")
      },
   }
}

/// An emoji as the reactions endpoint takes it in its path.
pub fn encode(input: &str) -> String {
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

/// A reaction's count as BD's two pills: normal and super.
pub fn split_count(total: u32, normal: Option<u32>, burst: Option<u32>) -> (u32, u32) {
   let burst = burst.unwrap_or(0);
   (normal.unwrap_or_else(|| total.saturating_sub(burst)), burst)
}

/// BD's `_Reactors` as a line of markup: up to `max` names, then `+N` for the rest of the count.
pub fn line(label: &str, names: &[&str], count: u32, max: usize) -> String {
   let shown: Vec<String> = names.iter().take(max.min(count as usize)).map(|name| escape(name)).collect();
   let remaining = (count as usize).saturating_sub(shown.len());
   let mut parts = vec![label.to_owned()];
   if !shown.is_empty() {
      parts.push(shown.join(", "));
   }
   if remaining > 0 {
      parts.push(format!("+{remaining}"));
   }
   parts.join(" ")
}

/// BD's thresholds over the count of each emoji: too many kinds, too many in total, or too many
/// on one. A threshold of 0 is off.
pub fn exceeds(counts: &[u32], kinds: u32, total: u32, per_emoji: u32) -> bool {
   (kinds > 0 && counts.len() > kinds as usize)
      || (total > 0 && counts.iter().sum::<u32>() > total)
      || (per_emoji > 0 && counts.iter().any(|&count| count > per_emoji))
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names_show_as_written() {
      assert_eq!(escape("a_b*c <@1>"), "a\\_b\\*c \\<\\@1\\>");
   }

   #[test]
   fn avatars_fall_back_to_the_default() {
      assert_eq!(avatar_url(1, Some("a_1f"), "0"), "https://cdn.discordapp.com/avatars/1/a_1f.png?size=64");
      assert_eq!(avatar_url(7 << 22, None, "0"), "https://cdn.discordapp.com/embed/avatars/1.png");
      assert_eq!(avatar_url(1, Some("../x"), "0007"), "https://cdn.discordapp.com/embed/avatars/2.png");
   }

   #[test]
   fn emojis_are_encoded_for_the_path() {
      assert_eq!(encode("👍"), "%F0%9F%91%8D");
      assert_eq!(encode("kappa:12"), "kappa:12");
   }

   #[test]
   fn super_reactions_are_counted_apart() {
      assert_eq!(split_count(5, None, None), (5, 0));
      assert_eq!(split_count(5, None, Some(2)), (3, 2));
      assert_eq!(split_count(5, Some(4), Some(1)), (4, 1));
   }

   #[test]
   fn a_line_ends_with_the_rest_of_the_count() {
      assert_eq!(line("👍", &["a", "b", "c"], 5, 2), "👍 a, b +3");
      assert_eq!(line("👍", &[], 2, 6), "👍 +2");
      assert_eq!(line("👍", &["a"], 1, 6), "👍 a");
   }

   #[test]
   fn thresholds_of_zero_are_off() {
      assert!(!exceeds(&[500, 500], 0, 0, 0));
      assert!(exceeds(&[1, 1], 1, 0, 0));
      assert!(exceeds(&[3, 3], 0, 5, 0));
      assert!(exceeds(&[3], 0, 0, 2));
      assert!(!exceeds(&[2], 1, 2, 2));
   }
}
