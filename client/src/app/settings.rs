//! Every choice in one list, and the pages that link an account.

use crate::place::{Place, SIZES};
use super::*;

/// What the window's owner has to do, because the app does not hold the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Size(i32),
    /// The next panel size, or the one before.
    Panel(i32),
    Top,
    Home,
    Update,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Head(&'static str),
    Theme,
    List,
    Photos,
    /// What loads in the chat by itself.
    Media,
    Size,
    PanelSize,
    HideWindow,
    HidePanel,
    Seen,
    /// Tell WhatsApp what was read here.
    Tell,
    /// Screenshots, on Windows, which takes them by itself.
    Shots,
    Ready,
    Fold,
    Archived,
    Nudge,
    Count,
    Account(Net),
    Pin,
    /// What is saved from a network that is not linked.
    Erase(Net),
    // These belong to one chat.
    Pinned,
    Mute,
    Archive,
    Unseen,
    Find,
    EraseChat,
    Top,
    Opens,
    Home,
    Update,
}

pub(super) struct Settings {
    pub at: Row,
    /// The chat whose options these are, or none for the settings.
    room: Option<String>,
    /// The row that waits for `y`.
    pub sure: bool,
    /// The first line on screen.
    top: usize,
    /// Where each row was drawn.
    spots: Vec<(u16, Row)>,
}

fn yes(on: bool) -> String {
    if on { "yes" } else { "no" }.to_string()
}

impl App {
    fn setting_rows(&self) -> Vec<Row> {
        if self.settings.as_ref().is_some_and(|settings| settings.room.is_some()) {
            return vec![Row::Head(concat!("only on this ", word!(computer))), Row::Pinned, Row::Mute, Row::Archive, Row::Unseen, Row::Find, Row::EraseChat];
        }
        let mut rows = vec![Row::Head("look"), Row::Theme, Row::List, Row::Fold, Row::Photos, Row::Media];
        if self.shelf {
            rows.push(Row::Size);
            if self.panel {
                rows.push(Row::PanelSize);
            }
        }
        rows.extend([Row::Head("privacy"), Row::HideWindow]);
        if self.shelf {
            rows.push(Row::HidePanel);
        }
        if cfg!(target_os = "windows") {
            rows.push(Row::Shots);
        }
        rows.extend([Row::Seen, Row::Tell, Row::Head("messages"), Row::Ready, Row::Nudge]);
        if !self.archived.is_empty() {
            rows.push(Row::Archived);
        }
        if self.shelf {
            rows.push(Row::Count);
        }
        rows.push(Row::Head("accounts"));
        for net in Net::ALL {
            rows.push(Row::Account(net));
            if self.can_erase(net) {
                rows.push(Row::Erase(net));
            }
        }
        if self.pin_later {
            rows.push(Row::Pin);
        }
        if self.shelf {
            rows.extend([Row::Head(if self.panel { "this panel" } else { "this window" }), Row::Top]);
            if self.panel {
                rows.push(Row::Opens);
            }
            rows.extend([Row::Home, Row::Update]);
        }
        rows
    }

    /// The name of a row, what it is set to, and one line about it.
    fn setting_row(&self, row: Row) -> Result<(&'static str, String, &'static str)> {
        let room = self.settings.as_ref().and_then(|settings| settings.room.as_deref()).unwrap_or("");
        let linked = |net: Net| self.account(net) != "not linked";
        Ok(match row {
            Row::Head(name) => (name, String::new(), ""),
            Row::Theme => ("theme", self.theme().name.to_string(), "left and right try them on"),
            Row::List => ("chat list", if self.tall == 2 { "compact" } else { "roomy" }.to_string(), "space between chats"),
            Row::Photos if self.theme().shades.is_empty() => ("photos", "full color".to_string(), "this theme has no retro photos"),
            Row::Photos => ("photos", if self.retro { "retro" } else { "full color" }.to_string(), "retro uses the theme's few colors"),
            Row::Media => {
                let (_, name, about) = Loads::ALL[self.loads as usize];
                ("media in chats", name.to_string(), about)
            }
            Row::Opens => ("panel opens", if self.stays_put()? { "where you left it" } else { "under the icon" }.to_string(), "after you move it"),
            Row::Size => {
                let zoom = self.zoom()?;
                ("text size", if zoom == 0 { "normal".to_string() } else { format!("{zoom:+}") }, if self.panel { "the panel grows with it" } else { "left is smaller, right is bigger" })
            }
            Row::PanelSize => ("panel size", self.panel_size()?, "or drag an edge of the panel"),
            Row::HideWindow => ("hide words in window", yes(self.hides[0]), "shown only under the pointer"),
            Row::HidePanel => ("hide words in panel", yes(self.hides[1]), "shown only under the pointer"),
            Row::Seen => ("keep who has seen", yes(self.shows_seen), concat!("stays on this ", word!(computer), ". no erases it")),
            Row::Tell => ("tell WhatsApp I read", yes(self.tells), "clears it on your phone. blue ticks"),
            Row::Shots => ("allow screenshots", yes(!self.shy), "Recall and shared screens see still too"),
            Row::Ready => ("type right away", yes(self.ready), "opening a chat starts a message"),
            Row::Fold => ("fold chat list", yes(self.folded), "a wide window shows only the chat"),
            Row::Archived => ("show archived", yes(self.shows_archived), "until still closes"),
            Row::Erase(_) => ("  saved messages", "delete".to_string(), concat!("from this ", word!(computer), ". it asks first")),
            Row::Pinned => ("keep at the top", yes(self.pinned.contains(room)), "above newer chats"),
            Row::Mute => ("mute", yes(self.muted.contains(room)), "no nudge, and no count"),
            Row::Archive => ("archive", yes(self.archived.contains(room)), "out of the list until someone writes"),
            Row::Unseen => ("mark unseen", String::new(), "the network is not told"),
            Row::Find => ("find in this chat", String::new(), "looks for words"),
            Row::EraseChat => ("delete this chat", String::new(), concat!("from this ", word!(computer), ". it asks first")),
            Row::Nudge => ("nudge", yes(self.nudges), word!(nudge)),
            Row::Count => ("unread count", yes(self.counts), concat!("in the ", word!(tray), " and the ", word!(dock))),
            Row::Account(net) => (net.name(), self.account(net).to_string(), if linked(net) { "enter unlinks it. it asks first" } else { "enter links it" }),
            Row::Pin => ("Messenger history", "skipped".to_string(), "enter asks for the PIN next time"),
            Row::Top if self.panel && self.setting("panel-loose")?.as_deref() != Some("yes") => ("keep on top", "yes".to_string(), "move the panel first to change this"),
            Row::Top => {
                let kept = self.setting(if self.panel { "panel-top" } else { "window-top" })?;
                ("keep on top", yes(kept.map_or(self.panel, |kept| kept == "yes")), "above other windows")
            }
            Row::Home => ("reset position", String::new(), "and size"),
            Row::Update => ("update still", String::new(), "rebuilds still, then restarts it"),
        })
    }

    /// The first line of the icon's menu, and whether a click on it helps.
    pub fn menu_status(&self) -> (String, bool) {
        let are = |word: &str| Net::ALL.into_iter().filter(|net| self.account(*net) == word).map(Net::name).collect::<Vec<_>>();
        let offline = are("offline");
        if are("not linked").len() == Net::ALL.len() {
            ("Link an account".to_string(), true)
        } else if !offline.is_empty() {
            (format!("Reconnect {}", offline.join(", ")), true)
        } else if !are("connecting").is_empty() {
            ("Connecting...".to_string(), false)
        } else if !are("unlinking").is_empty() {
            ("Unlinking...".to_string(), false)
        } else {
            ("Connected".to_string(), false)
        }
    }

    /// Does what `menu_status` offers. Returns whether there is something to see.
    pub fn fix_status(&mut self) -> bool {
        let none = Net::ALL.into_iter().all(|net| self.account(net) == "not linked");
        if none {
            self.settings = None;
            self.open_settings_at(Row::Account(Net::WhatsApp));
        } else {
            self.connect();
        }
        none
    }

    pub fn can_write(&self) -> bool {
        self.links.iter().any(|link| link.live)
    }

    /// Starts a message to someone new, from anywhere. A draft stays with its chat.
    pub fn new_message(&mut self) {
        if !self.can_write() || self.linking.is_some() || self.history_pin.is_some() || self.beginning.is_some() || self.recording.is_some() {
            return;
        }
        self.close_photo();
        self.stop_writing();
        self.unpick();
        (self.settings, self.help, self.typing, self.pane) = (None, false, false, Pane::List);
        self.rest();
        self.beginning = Some(Beginning::Pick);
    }

    /// Text size steps from normal. The panel and the window each have their own.
    pub fn zoom(&self) -> Result<i32> {
        let own = self.setting(if self.panel { "panel-zoom" } else { "window-zoom" })?;
        // Once there was one for both.
        let kept = if own.is_some() { own } else { self.setting("zoom")? };
        Ok(kept.and_then(|zoom| zoom.parse().ok()).unwrap_or(0).clamp(-7, 7))
    }

    /// Whether a moved panel opens where it was left, not under its icon.
    pub fn stays_put(&self) -> Result<bool> {
        Ok(self.setting("panel-stays")?.as_deref() == Some("yes"))
    }

    /// The name of the panel's size, or "custom" after an edge was dragged.
    pub fn panel_size(&self) -> Result<String> {
        if let Some(name) = self.setting("panel-size")?.filter(|name| !name.is_empty()) {
            return Ok(name);
        }
        let (first, w, h) = SIZES[0];
        let place = self.setting("panel-place")?.as_deref().and_then(Place::parse);
        Ok(if place.is_none_or(|place| (place.w, place.h) == (w, h)) { first } else { "custom" }.to_string())
    }

    pub(super) fn account(&self, net: Net) -> &'static str {
        match &self.links[net as usize] {
            _ if self.leaving.is_some_and(|(leaving, _)| leaving == net) => "unlinking",
            Link { live: true, .. } => "live",
            Link { notes: Some(_), unlinked: false, .. } => "connecting",
            Link { unlinked: false, .. } if net.has_session() => "offline",
            _ => "not linked",
        }
    }

    /// Shows the settings, unless something else is waiting for an answer.
    pub fn open_settings(&mut self) {
        self.settings = None;
        self.open_settings_at(Row::Theme);
    }

    /// Shows what can be done with the open chat.
    pub(super) fn open_chat_options(&mut self) {
        let Some(room) = self.open.clone().filter(|room| self.chats.iter().any(|chat| chat.room_id == *room)) else { return };
        if self.settings.is_none() {
            self.open_settings_at(Row::Pinned);
            if let Some(settings) = &mut self.settings {
                settings.room = Some(room);
            }
        }
    }

    fn can_erase(&self, net: Net) -> bool {
        self.account(net) == "not linked" && self.chats.iter().any(|chat| net.owns(&chat.room_id))
    }

    /// Points at the saved messages of a network that was just unlinked. It does not ask by itself,
    /// because a `y` meant for another question would delete them.
    pub(super) fn offer_erase(&mut self, net: Net) {
        if self.can_erase(net)
            && let Some(settings) = self.settings.as_mut().filter(|settings| settings.at == Row::Account(net) && !settings.sure)
        {
            settings.at = Row::Erase(net);
        }
    }

    /// Turns a choice about one chat on or off, and keeps it.
    pub(super) fn flip(&mut self, what: Row, room: &str) -> Result<()> {
        let (set, name) = match what {
            Row::Pinned => (&mut self.pinned, "pin"),
            Row::Archive => (&mut self.archived, "archive"),
            _ => (&mut self.muted, "mute"),
        };
        let on = !set.remove(room) && set.insert(room.to_string());
        self.store.set(&format!("{name}:{room}"), yes(on).as_str())
    }

    /// Deletes saved chats whose id is `id`, or starts with it.
    fn erase(&mut self, id: &str, whole: bool) -> Result<()> {
        self.store.erase(id, whole)?;
        let goes = |room: &str| if whole { room.starts_with(id) } else { room == id };
        for set in [&mut self.pinned, &mut self.archived, &mut self.muted] {
            set.retain(|room| !goes(room));
        }
        self.drafts.retain(|room, _| !goes(room));
        self.pending.retain(|pending| !goes(&pending.room));
        self.compose.take_if(|compose| goes(&compose.room));
        self.begun.take_if(|(_, compose)| goes(&compose.room));
        self.untold.retain(|untold| !goes(untold.read["chat"].as_str().unwrap_or("")));
        self.end_search();
        self.found = None;
        self.reload()
    }

    pub(super) fn open_settings_at(&mut self, at: Row) {
        let busy = self.linking.is_some() || self.history_pin.is_some() || self.beginning.is_some() || self.recording.is_some() || self.viewing.is_some();
        if busy || self.settings.is_some() {
            return;
        }
        self.help = false;
        self.rest();
        self.settings = Some(Settings { at, room: None, sure: false, top: 0, spots: Vec::new() });
    }

    /// Whether an update can start now. If words would be lost, it asks on screen instead.
    pub fn may_update(&mut self) -> bool {
        if !self.loses_words() {
            return true;
        }
        self.settings = None;
        self.open_settings_at(Row::Update);
        match &mut self.settings {
            Some(settings) => settings.sure = true,
            None => self.status = "finish this first, then update".to_string(),
        }
        false
    }

    fn close_settings(&mut self) -> Result<()> {
        self.settings = None;
        self.seen()
    }

    pub(super) fn settings_key(&mut self, key: Key) -> Result<()> {
        let Some((at, sure)) = self.settings.as_ref().map(|settings| (settings.at, settings.sure)) else { return Ok(()) };
        if sure {
            if let Some(settings) = &mut self.settings {
                settings.sure = false;
            }
            return if key == Key::Char('y') { self.agree(at) } else { Ok(()) };
        }
        let rows: Vec<Row> = self.setting_rows().into_iter().filter(|row| !matches!(row, Row::Head(_))).collect();
        let now = rows.iter().position(|row| *row == at).unwrap_or(0);
        let to = match key {
            Key::Esc | Key::Char(',' | '.' | 'q') => return self.close_settings(),
            Key::Up | Key::Char('k') => now.saturating_sub(1),
            Key::Down | Key::Char('j') | Key::Tab => now + 1,
            Key::PageUp | Key::Home => 0,
            Key::PageDown | Key::End => rows.len(),
            Key::Left | Key::Char('h') => return self.change(rows[now], -1),
            Key::Right | Key::Char('l') => return self.change(rows[now], 1),
            // Enter also does what cannot be turned back with an arrow.
            Key::Enter | Key::Space => return self.change(rows[now], 0),
            _ => now,
        };
        if to != now {
            self.slid = Some((Slide::Settings, to < now, Instant::now()));
        }
        if let Some(settings) = &mut self.settings {
            settings.at = rows[to.min(rows.len() - 1)];
        }
        Ok(())
    }

    /// `by` is an arrow, or 0 for enter or a click.
    pub(super) fn change(&mut self, row: Row, by: i32) -> Result<()> {
        let keep = |on: bool| if on { "yes" } else { "no" };
        match row {
            Row::Theme => {
                self.look = (self.look + if by < 0 { THEMES.len() - 1 } else { 1 }) % THEMES.len();
                self.laid_out = 0;
                // See-through pictures were drawn on the old background.
                let ground = self.ground();
                self.media.retain(|_, reel| !matches!(reel, Ok(reel) if reel.ground.is_some_and(|old| old != ground)));
                self.store.set("theme", self.theme().name)?;
            }
            Row::List => {
                self.tall = 5 - self.tall;
                self.store.set("compact", keep(self.tall == 2))?;
            }
            Row::Photos if self.theme().shades.is_empty() => self.status = "this theme has no retro photos".to_string(),
            Row::Photos => {
                self.retro = !self.retro;
                self.store.set("retro", keep(self.retro))?;
            }
            Row::Media => {
                let count = Loads::ALL.len();
                let (loads, name, _) = Loads::ALL[(self.loads as usize + if by < 0 { count - 1 } else { 1 }) % count];
                self.loads = loads;
                self.media.clear();
                self.wanted.clear();
                self.laid_out = 0;
                self.store.set("media", name)?;
            }
            Row::Opens => self.store.set("panel-stays", keep(!self.stays_put()?))?,
            Row::HideWindow => {
                self.hides[0] = !self.hides[0];
                self.store.set("hide-window", keep(self.hides[0]))?;
            }
            Row::HidePanel => {
                self.hides[1] = !self.hides[1];
                self.store.set("hide-panel", keep(self.hides[1]))?;
            }
            Row::Shots => {
                self.shy = !self.shy;
                self.store.set("screenshots", keep(!self.shy))?;
            }
            Row::Ready => {
                self.ready = !self.ready;
                self.store.set("ready", keep(self.ready))?;
            }
            Row::Fold => self.fold()?,
            Row::Archived => self.shows_archived = !self.shows_archived,
            Row::Pinned | Row::Mute | Row::Archive => {
                if let Some(room) = self.settings.as_ref().and_then(|settings| settings.room.clone()) {
                    self.flip(row, &room)?;
                    self.reload()?;
                }
            }
            Row::Nudge => {
                self.nudges = !self.nudges;
                self.store.set("nudges", keep(self.nudges))?;
            }
            Row::Count => {
                self.counts = !self.counts;
                self.store.set("count", keep(self.counts))?;
            }
            Row::Seen if !self.shows_seen => {
                self.shows_seen = true;
                self.store.keep_seen(true)?;
                self.reload()?;
            }
            Row::Tell if self.tells => {
                self.tells = false;
                self.untold.clear();
                self.store.set("tell-read", "no")?;
            }
            Row::Size => self.wish = Some(Wish::Size(if by < 0 { -1 } else { 1 })),
            Row::PanelSize => self.wish = Some(Wish::Panel(if by < 0 { -1 } else { 1 })),
            Row::Top => self.wish = Some(Wish::Top),
            // An arrow only tries a setting on. What follows does more than that.
            _ if by != 0 && row != Row::Seen => {}
            Row::Unseen => {
                self.settings = None;
                self.stop_writing();
                self.unsee()?;
            }
            Row::Find => {
                let room = self.settings.take().and_then(|settings| settings.room);
                self.stop_writing();
                self.end_search();
                (self.typing, self.within, self.pane) = (true, room, Pane::List);
            }
            Row::Home => self.wish = Some(Wish::Home),
            Row::Update if !self.loses_words() => self.wish = Some(Wish::Update),
            Row::Pin => {
                self.pin_later = false;
                self.store.set("history-pin", "")?;
                self.status = "asks when Messenger connects again".to_string();
                if let Some(settings) = &mut self.settings {
                    settings.at = Row::Account(Net::Messenger);
                }
            }
            Row::Account(net) if self.account(net) == "not linked" => self.linking = Some(Linking::Warn(net)),
            Row::Account(_) if self.leaving.is_some() => {}
            Row::Seen | Row::Tell | Row::Update | Row::Account(_) | Row::Erase(_) | Row::EraseChat => {
                if let Some(settings) = &mut self.settings {
                    settings.sure = true;
                }
            }
            Row::Head(_) => {}
        }
        Ok(())
    }

    /// What the row warns about before `y`.
    pub(super) fn warning(&self, row: Row) -> &'static str {
        match row {
            Row::Erase(Net::WhatsApp) => concat!("Delete the saved WhatsApp messages from this ", word!(computer), "? Your phone keeps its own. Linking again brings back only some."),
            Row::Erase(Net::Instagram) => concat!("Delete the saved Instagram messages from this ", word!(computer), "? Your account keeps its own. Linking again brings back only some."),
            Row::Erase(Net::Messenger) => concat!("Delete the saved Messenger messages from this ", word!(computer), "? Your account keeps its own. Linking again brings back only some."),
            Row::Erase(Net::Signal) => concat!("Delete the saved Signal messages from this ", word!(computer), "? Your phone keeps its own. Linking again does not bring them back."),
            Row::Erase(Net::SimpleX) => concat!("Delete the saved SimpleX messages from this ", word!(computer), "? The other person keeps theirs."),
            // SimpleX's program keeps its own copy, and has no phone.
            Row::EraseChat if self.settings.as_ref().and_then(|settings| settings.room.as_deref()).is_some_and(|room| Net::SimpleX.owns(room)) => {
                concat!("Delete this chat from still? There is no undo. SimpleX's own file on this ", word!(computer), " keeps a copy until you unlink SimpleX.")
            }
            Row::EraseChat => concat!("Delete this chat from this ", word!(computer), "? There is no undo. Your phone and the other person keep theirs."),
            Row::Seen => "This erases who has seen your messages, and when.",
            Row::Tell => "Opening a WhatsApp chat here will clear it on your phone. People will also see blue ticks, unless read receipts are off in WhatsApp's own privacy settings.",
            Row::Update => "still will restart. Unsent messages will be lost.",
            Row::Account(Net::WhatsApp) => concat!("This logs still out of WhatsApp. Linking again needs your phone. Saved messages stay on this ", word!(computer), "."),
            Row::Account(Net::SimpleX) => concat!("This deletes the SimpleX profile on this ", word!(computer), ". There is no undo, and the people you talk to there need a new invitation. Saved messages stay."),
            Row::Account(Net::Signal) => concat!("This logs still out of Signal. Linking again needs your phone. Saved messages stay on this ", word!(computer), "."),
            Row::Account(Net::Instagram | Net::Messenger) => "This deletes the login here, but Meta keeps it open until you log it out: Settings, Accounts Center, Password and security, Where you're logged in. Saved messages stay.",
            _ => "",
        }
    }

    fn agree(&mut self, row: Row) -> Result<()> {
        match row {
            Row::Seen => {
                self.shows_seen = false;
                self.store.keep_seen(false)?;
                self.status = "forgot who has seen your messages".to_string();
                self.reload()?;
            }
            Row::Tell => {
                self.tells = true;
                self.store.set("tell-read", "yes")?;
            }
            Row::Update => self.wish = Some(Wish::Update),
            Row::Erase(net) => {
                // It may have been linked again meanwhile.
                if self.can_erase(net) {
                    self.erase(&format!("!{}", net.prefix()), true)?;
                    self.status = format!("deleted the saved {} messages", net.name());
                }
                if let Some(settings) = &mut self.settings {
                    settings.at = Row::Account(net);
                }
            }
            Row::EraseChat => {
                if let Some(room) = self.settings.take().and_then(|settings| settings.room) {
                    self.erase(&room, false)?;
                    self.status = concat!("deleted from this ", word!(computer)).to_string();
                }
            }
            Row::Account(net) => {
                self.leaving = Some((net, false));
                // Only one connection may use the login, so the open one ends first. `ended` goes on from there.
                match self.links[net as usize].asks.take() {
                    Some(asks) if self.links[net as usize].notes.is_some() => drop(asks.send(Ask::Stop)),
                    _ => self.unlink(net),
                }
                self.status = format!("unlinking {}", net.name());
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn unlink(&mut self, net: Net) {
        self.leaving = Some((net, true));
        self.start(net, Mode::Unlink);
        self.status = format!("unlinking {}", net.name());
    }

    pub(super) fn settings_click(&mut self, x: u16, y: u16) -> Result<()> {
        let on = |spot: &Choice| y == spot.y && (spot.x..spot.x + spot.w).contains(&x);
        if self.back.as_ref().is_some_and(on) {
            return self.close_settings();
        }
        if let Some(key) = self.buttons.iter().find(|(spot, _)| on(spot)).map(|(spot, _)| spot.key) {
            return self.settings_key(key);
        }
        let Some(settings) = &mut self.settings else { return Ok(()) };
        if std::mem::take(&mut settings.sure) {
            return Ok(());
        }
        let Some(row) = settings.spots.iter().find(|(spot, _)| *spot == y).map(|(_, row)| *row) else { return Ok(()) };
        settings.at = row;
        self.change(row, 0)
    }

    pub(super) fn draw_settings(&mut self, buf: &mut Buffer, area: Rect) -> Result<()> {
        let look = self.theme();
        let rows = self.setting_rows();
        let Some(Settings { at, sure, top, room, .. }) = &self.settings else { return Ok(()) };
        let (at, sure, top) = (*at, *sure, *top);
        let title = match room {
            Some(room) => one_line(self.chats.iter().find(|chat| chat.room_id == *room).map_or("", |chat| &chat.name)),
            None => "settings".to_string(),
        };
        let w = area.width.min(56);
        let x = area.x + (area.width - w) / 2;
        let label = "< back";
        put(buf, x + 1, area.y, label, label.len(), Style::new().fg(look.on_accent).bg(look.accent));
        self.back = Some(Choice { x: x + 1, y: area.y, w: label.len() as u16, key: Key::Esc });
        put(buf, x + 9, area.y, &cut(&title, usize::from(w) - 10), usize::from(w) - 10, Style::new().fg(look.accent).add_modifier(Modifier::BOLD));
        let mut notes = if sure { wrap(self.warning(at), usize::from(w) - 2) } else { vec![self.setting_row(at)?.2.to_string()] };
        if sure {
            notes.push(String::new());
        }
        let foot = (notes.len() as u16).min(area.height - 2);
        let list = Rect { y: area.y + 1, height: area.height - foot - 2, ..area };
        // A blank line before each heading, when they all fit.
        let heads = rows.iter().filter(|row| matches!(row, Row::Head(_))).count();
        let airy = rows.len() + heads <= usize::from(list.height);
        let lines: Vec<Option<Row>> = rows.iter().flat_map(|row| if airy && matches!(row, Row::Head(_)) { vec![None, Some(*row)] } else { vec![Some(*row)] }).collect();
        let now = lines.iter().position(|row| *row == Some(at)).unwrap_or(0);
        let fits = usize::from(list.height).max(1);
        // The heading above the first row comes along.
        let top = top.clamp((now + 1).saturating_sub(fits), now.saturating_sub(1).max((now + 1).saturating_sub(fits))).min(lines.len().saturating_sub(fits));
        self.draw_slide(buf, Slide::Settings, (x + w - 1, list), (top, fits, lines.len()));
        let mut spots = Vec::new();
        for (y, row) in (list.y..list.bottom()).zip(lines.iter().skip(top)) {
            let Some(row) = *row else { continue };
            let (name, value, _) = self.setting_row(row)?;
            if let Row::Head(_) = row {
                put(buf, x + 1, y, name, usize::from(w) - 2, Style::new().fg(look.dim));
                continue;
            }
            if row == at {
                buf.set_style(Rect { x, y, width: w, height: 1 }, Style::new().bg(look.lift));
                put(buf, x, y, "▌", 1, Style::new().fg(look.accent));
            }
            put(buf, x + 3, y, name, usize::from(w) - 4, Style::new().fg(look.text));
            put(buf, x + w - value.width() as u16 - 1, y, &value, value.width(), Style::new().fg(look.accent));
            spots.push((y, row));
        }
        if top + fits < lines.len() {
            put(buf, x + w - 5, area.bottom() - foot - 1, "more", 4, Style::new().fg(look.dim));
        }
        for (y, note) in (area.bottom() - foot..).zip(&notes) {
            put(buf, x + 1, y, note, usize::from(w) - 1, Style::new().fg(if sure { look.accent } else { look.dim }));
        }
        if sure {
            let y = area.bottom() - 1;
            let yes = match at {
                Row::Seen => " y erase ",
                Row::Tell => " y turn on ",
                Row::Update => " y update ",
                Row::Erase(_) | Row::EraseChat => " y delete ",
                _ => " y unlink ",
            };
            let w = yes.len() as u16;
            put(buf, x + 1, y, yes, yes.len(), Style::new().fg(look.on_accent).bg(look.accent));
            put(buf, x + w + 3, y, "esc keep", 8, Style::new().fg(look.text));
            self.buttons.push((Choice { x: x + 1, y, w, key: Key::Char('y') }, None));
            self.buttons.push((Choice { x: x + w + 3, y, w: 8, key: Key::Esc }, None));
        }
        if let Some(settings) = &mut self.settings {
            (settings.top, settings.spots) = (top, spots);
        }
        Ok(())
    }
}

/// Whole words, at most `wide` to a line.
fn wrap(text: &str, wide: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let last = lines.last_mut().unwrap();
        if !last.is_empty() && last.width() + 1 + word.width() > wide {
            lines.push(word.to_string());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

/// A page of words in the middle of the screen. Lines that do not fit are wrapped, so a warning is never cut.
/// Returns the words that press a key when clicked.
pub(super) fn draw_page(buf: &mut Buffer, area: Rect, look: &Theme, lines: &[String], left: bool) -> Vec<Choice> {
    const GAP: &str = "     ";
    let wide = usize::from(area.width.saturating_sub(2)).max(1);
    let mut page: Vec<String> = Vec::new();
    for line in lines {
        let line = line.trim_end();
        if line.width() <= wide {
            page.push(line.to_string());
        } else if line.contains(GAP) {
            page.extend(line.split(GAP).flat_map(|part| wrap(part.trim(), wide)));
        } else {
            page.extend(wrap(line, wide));
        }
    }
    if page.len() > usize::from(area.height) {
        page.retain(|line| !line.is_empty());
    }
    page.truncate(area.height.into());
    let most = page.iter().map(|line| line.width()).max().unwrap_or(0) as u16;
    let top = area.y + (area.height - page.len() as u16) / 2;
    let mut choices = Vec::new();
    for (y, line) in (top..).zip(&page) {
        let w = if left { most } else { line.width() as u16 };
        let x = area.x + area.width.saturating_sub(w) / 2;
        put(buf, x, y, line, area.width.into(), Style::new().fg(if y == top { look.accent } else { look.text }));
        let mut spot = |from: usize, w: usize, key| choices.push(Choice { x: x + from as u16, y, w: w as u16, key });
        if let Some(at) = line.find("esc goes back") {
            spot(at, 13, Key::Esc);
        }
        if line.starts_with("enter ") {
            spot(0, line.find(GAP).unwrap_or(line.len()), Key::Enter);
        }
        if line.starts_with("c  ") {
            spot(0, line.len(), Key::Char('c'));
        }
        if !left && let Some(n @ '1'..='3') = line.chars().next() && line[1..].starts_with("  ") {
            spot(0, line.len(), Key::Char(n));
        }
    }
    choices
}
