//! BD's popout settings modal, opened by the textarea button.

use std::cell::RefCell;

use crate::{
   CHOICES,
   Scope,
   backup_engine,
   cycle_scope,
   engines::{
      ENGINES,
      lists,
   },
   exports::sunbird::plugin::ui_handler::Event,
   is_enabled,
   language_name,
   languages::LANGUAGES,
   primary_engine,
   raw_choice,
   read_bool,
   refresh_button,
   save_choice,
   scope,
   set_chosen,
   special::SPECIAL,
   sunbird::plugin::{
      settings::{
         self,
         Value,
      },
      types::{
         Icon,
         Place,
      },
      ui::{
         Align,
         Button,
         ButtonStyle,
         Component,
         Dialog,
         DialogSize,
         Mounted,
         Node,
         Select,
         SelectEntry,
         Space,
         Stack,
         Text,
         TextStyle,
         Toggle,
         UiError,
         current_place,
         open_dialog,
      },
   },
   t,
   toggle,
   word_starts,
};

const TAG_ROOT: u32 = 100;
const TAG_ENABLED: u32 = 101;
const TAG_SEND_ORIGINAL: u32 = 102;
const TAG_SHOW_ORIGINAL: u32 = 103;
const TAG_ENGINE: u32 = 104;
const TAG_BACKUP: u32 = 105;
/// Plus 1 for sent messages.
const TAG_SCOPE: u32 = 110;
/// Plus 1 for sent messages.
const TAG_SWAP: u32 = 112;
/// Plus the index into `CHOICES`.
const TAG_LANGUAGE: u32 = 120;

const DANGER: u32 = 0xF2_3F_42;
const WARNING: u32 = 0xF0_B2_32;
const LOCKED: &str = "M18 8h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm-6 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zm3.1-9H8.9V6c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2z";
const UNLOCKED: &str = "M12 17c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm6-9h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6h1.9c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm0 12H6V10h12v10z";
/// BD's swap arrows.
const SWAP: &str = "M 0, 10.515 c 0, 2.892, 1.183, 5.521, 3.155, 7.361 L 0, 21.031 h 7.887 V 13.144 l -2.892, 2.892 C 3.549, 14.722, 2.629, 12.75, 2.629, 10.515 c 0 -3.418, 2.235 -6.309, 5.258 -7.492 v -2.629 C 3.418, 1.577, 0, 5.652, 0, 10.515 z M 21.031, 0 H 13.144 v 7.887 l 2.892 -2.892 C 17.482, 6.309, 18.402, 8.281, 18.402, 10.515 c 0, 3.418 -2.235, 6.309 -5.258, 7.492 V 20.768 c 4.469 -1.183, 7.887 -5.258, 7.887 -10.121 c 0 -2.892 -1.183 -5.521 -3.155 -7.361 L 21.031, 0 z";

struct Open {
   _mounted: Mounted,
   root:     Node,
   body:     Node,
}

thread_local! {
   static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn svg(size: u32, path: &str) -> Icon {
   Icon::Svg(format!(
      "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\"><path fill=\"#000\" d=\"{path}\"/></svg>"
   ))
}

fn column() -> Component {
   Component::Column(Stack {
      gap:   Space::Sm,
      align: Align::Stretch,
      wrap:  false,
   })
}

fn add(parent: &Node, component: &Component) -> Result<(), UiError> {
   parent.insert(&Node::create(TAG_ROOT, component)?, None);
   Ok(())
}

fn label(parent: &Node, value: String) -> Result<(), UiError> {
   add(
      parent,
      &Component::Text(Text {
         value,
         style: TextStyle::Label,
         color: None,
      }),
   )
}

fn select(parent: &Node, tag: u32, entries: Vec<(String, String)>, selected: String) -> Result<(), UiError> {
   let node = Node::create_select(tag, &Select {
      entries:  entries.into_iter().map(|(value, label)| SelectEntry { value, label }).collect(),
      selected: Some(selected),
   })?;
   parent.insert(&node, None);
   Ok(())
}

fn switch(parent: &Node, tag: u32, key: &str, on: bool) -> Result<(), UiError> {
   let node = Node::create(tag, &Component::Toggle(Toggle { label: t(key).to_owned(), on }))?;
   parent.insert(&node, None);
   Ok(())
}

/// The languages either engine takes, as BD lists them: backup-only ones carry its warning mark.
fn language_entries(place: &Place, sent: bool, output: bool) -> Vec<(String, String)> {
   let (primary, backup) = (primary_engine(), backup_engine());
   let backup_only = |id: &str| !lists(&primary, id);
   let input_is_backup_only = output && {
      let input = raw_choice(place, sent, false);
      LANGUAGES.iter().any(|(id, _)| *id == input) && backup_only(&input)
   };
   let auto = (!output).then(|| ("auto".to_owned(), t("detect_language").to_owned()));
   let discord = std::iter::once(("$discord".to_owned(), language_name("$discord")));
   let languages = LANGUAGES
      .iter()
      .filter(|(id, _)| lists(&primary, id) || lists(&backup, id))
      .filter(|(id, _)| !input_is_backup_only || backup_only(id))
      .map(|(id, name)| {
         let mark = if backup_only(id) { " ⚠" } else { "" };
         ((*id).to_owned(), format!("{name}{mark}"))
      });
   let special = SPECIAL.iter().map(|(id, name)| ((*id).to_owned(), (*name).to_owned()));
   auto.into_iter().chain(discord).chain(languages).chain(special).collect()
}

fn language_row(parent: &Node, place: &Place, sent: bool, output: bool) -> Result<(), UiError> {
   let index = usize::from(sent) * 2 + usize::from(output);
   let title = format!("{}: ", t(CHOICES[index].1));
   if output {
      let row = Node::create(TAG_ROOT, &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }))?;
      label(&row, title)?;
      let (tip, path, color) = match scope(place, sent) {
         Scope::Channel => ("language_selection_channel", LOCKED, Some(DANGER)),
         Scope::Server => ("language_selection_server", LOCKED, Some(WARNING)),
         Scope::Global => ("language_selection_global", UNLOCKED, None),
      };
      let lock = Node::create(TAG_SCOPE + u32::from(sent), &Component::Button(Button {
         label:    t(tip).to_owned(),
         icon:     Some(svg(24, path)),
         style:    ButtonStyle::Icon,
         active:   color.is_some(),
         disabled: false,
      }))?;
      if color.is_some() {
         let _ = lock.set_active_color(color);
      }
      row.insert(&lock, None);
      add_swap(&row, sent)?;
      parent.insert(&row, None);
   } else {
      label(parent, title)?;
   }
   select(
      parent,
      TAG_LANGUAGE + index as u32,
      language_entries(place, sent, output),
      raw_choice(place, sent, output),
   )
}

fn add_swap(row: &Node, sent: bool) -> Result<(), UiError> {
   let swap = Node::create(TAG_SWAP + u32::from(sent), &Component::Button(Button {
      label:    "⇄".to_owned(),
      icon:     Some(svg(21, SWAP)),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   }))?;
   row.insert(&swap, None);
   Ok(())
}

fn body() -> Result<Node, UiError> {
   let place = current_place();
   let body = Node::create(TAG_ROOT, &column())?;
   let starts = word_starts();
   if !starts.is_empty() {
      let list = starts.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
      label(&body, t("exception_text").replace("{{var0}}", &list))?;
      add(&body, &Component::Divider)?;
   }
   for sent in [false, true] {
      for output in [false, true] {
         language_row(&body, &place, sent, output)?;
      }
      add(&body, &Component::Divider)?;
   }
   let primary = primary_engine();
   let engines = || ENGINES.iter().map(|(id, name)| ((*id).to_owned(), (*name).to_owned()));
   label(&body, t("translator_engine").to_owned())?;
   select(&body, TAG_ENGINE, engines().collect(), primary.clone())?;
   label(&body, t("backup_engine").to_owned())?;
   let backups = std::iter::once(("----".to_owned(), "----".to_owned()))
      .chain(engines().filter(|(id, _)| *id != primary));
   select(&body, TAG_BACKUP, backups.collect(), backup_engine())?;
   switch(&body, TAG_SEND_ORIGINAL, "general_sendOriginalMessage", read_bool("sendOriginalMessage", false))?;
   switch(&body, TAG_SHOW_ORIGINAL, "general_showOriginalMessage", read_bool("showOriginalMessage", false))?;
   switch(&body, TAG_ENABLED, "translate_your_message", is_enabled(place.channel))?;
   Ok(body)
}

pub fn open() -> Result<(), UiError> {
   let root = Node::create(TAG_ROOT, &column())?;
   let body = body()?;
   root.insert(&body, None);
   let mounted = open_dialog(
      &Dialog {
         title:    t("settings").to_owned(),
         subtitle: None,
         size:     DialogSize::Large,
      },
      &root,
      None,
   )?;
   OPEN.set(Some(Open { _mounted: mounted, root, body }));
   Ok(())
}

/// Draws the dialog again after a choice that changes what it shows.
fn redraw() {
   OPEN.with_borrow_mut(|open| {
      let Some(open) = open else {
         return;
      };
      if let Ok(body) = body() {
         open.root.remove(&open.body);
         open.root.insert(&body, None);
         open.body = body;
      }
   });
}

pub fn event(tag: u32, event: Event) {
   let place = current_place();
   match event {
      Event::Toggled(on) if tag == TAG_ENABLED => {
         if is_enabled(place.channel) != on {
            toggle(place.channel);
         }
      },
      Event::Toggled(on) if tag == TAG_SEND_ORIGINAL => {
         settings::set("sendOriginalMessage", &Value::Switch(on));
      },
      Event::Toggled(on) if tag == TAG_SHOW_ORIGINAL => {
         settings::set("showOriginalMessage", &Value::Switch(on));
      },
      Event::Input(value) if tag == TAG_ENGINE || tag == TAG_BACKUP => {
         set_chosen(if tag == TAG_ENGINE { "translator" } else { "backup" }, &value);
         redraw();
         refresh_button();
      },
      Event::Input(value) if tag >= TAG_LANGUAGE => {
         let index = (tag - TAG_LANGUAGE) as usize;
         save_choice(&place, index >= 2, index % 2 == 1, &value);
         redraw();
         refresh_button();
      },
      Event::Press if tag == TAG_SCOPE || tag == TAG_SCOPE + 1 => {
         cycle_scope(&place, tag != TAG_SCOPE);
         redraw();
         refresh_button();
      },
      Event::Press if tag == TAG_SWAP || tag == TAG_SWAP + 1 => {
         let sent = tag != TAG_SWAP;
         let input = raw_choice(&place, sent, false);
         let output = raw_choice(&place, sent, true);
         let input = if input == "auto" { "en".to_owned() } else { input };
         save_choice(&place, sent, false, &output);
         save_choice(&place, sent, true, &input);
         redraw();
         refresh_button();
      },
      Event::Dismissed if tag == TAG_ROOT => OPEN.set(None),
      _ => {},
   }
}
