//! The chat app: a chat list beside a thread. It draws into character cells once,
//! and the terminal and the pixel window both show those cells.

mod settings;
mod wide;

use crate::brand;
use crate::edit::{self, Editor, Step};
use crate::files::{self, Outgoing};
use crate::icons::Icon;
use crate::input::{Key, Mods};
use crate::parse::{Item, Kind, OpenGate};
use crate::preview;
use crate::reel::{self, Film, Reel};
use crate::private::printable;
use crate::people;
use crate::store::{Hit, Person, Reach, Readers, Shared, Store, Summary, CHAT_WINDOW};
use crate::theme::{self, Theme, THEMES};
use crate::helper::SignIn;
use crate::links;
use crate::login;
use crate::voice;
use crate::whatsapp::{self, Ask, Mode, Net, Note, Photo};
use anyhow::Result;
use image::RgbImage;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use wide::{is_pdf, Drawn, Wide};
pub use settings::Wish;
use settings::{Row as Setting, Settings};

const LIST_W: u16 = 32;
/// How long before a face that never came is asked for again.
const FACE_AGAIN: Duration = Duration::from_secs(10 * 60);
/// Below this width only one pane fits.
const TWO_PANES: u16 = 72;
const TEXT_MAX: usize = 80;
const PIC_COLS: u32 = 40;
const PIC_ROWS: u32 = 15;
const MOST_HITS: usize = 50;
/// Messages WhatsApp is told about at once. The newest stands for the older ones.
const MOST_TOLD: usize = 200;
/// How long WhatsApp has to confirm that before it is told again.
const TOLD: Duration = Duration::from_secs(90);
const EMOJI: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];
/// The shortest thread pane with room to write.
const WRITE_H: u16 = 12;
const CURSOR: char = '▏';
const WHEEL: i64 = 3;
/// Most lines of a message being written that show at once.
const SHEET_H: usize = 5;
const DOUBLE: Duration = Duration::from_millis(crate::shelf::DOUBLE_CLICK_MS);
const PLAYING: &str = "playing. esc stops";
const ROLLING: &str = "playing. click for full size, esc stops";
/// Messages from one person within this time share a heading.
const GROUP_MS: i64 = 5 * 60 * 1000;
/// Downloads the chat may have going by itself. The bridge's queue has room for eight, so one a person asks for gets in.
const MOST_FETCHES: usize = 3;
/// Anything that says it is larger waits for `o`.
const MOST_AUTO: u64 = 8 * 1024 * 1024;
/// The same for a video, when videos may load by themselves. The bridges stop any download here too.
const MOST_FILM: u64 = 32 * 1024 * 1024;
/// Decoded media kept for parts of the chat that are off the screen.
const MOST_MEDIA: usize = 128 * 1024 * 1024;
/// The eye in the window's own pixels, as a left and a right half. A terminal shows letters.
pub const EYE_OPEN: &str = "\u{e000}\u{e001}";
pub const EYE_SHUT: &str = "\u{e002}\u{e003}";
/// Its corner of the top line, with a space on each side.
const EYE_W: u16 = 5;
const SIZER_W: u16 = 4;
const BEAT: Duration = Duration::from_millis(80);
/// How long the scroll bar stays after the last move.
const SLID: Duration = Duration::from_millis(1200);
const IDLE: Duration = Duration::from_millis(250);
/// How long a message in the bottom line stays once nothing depends on it.
const SAID: Duration = Duration::from_secs(20);
const EXPIRY_CHECK: Duration = Duration::from_secs(30);

/// The address book's state.
struct People {
    /// Everyone, and below, those that match what was typed after `/`.
    all: Vec<Person>,
    list: Vec<Person>,
    filter: String,
    typing: bool,
    /// The note being written about the chosen person, until it is saved.
    note: Option<String>,
    /// While you pick someone to join to a card, that card's chat.
    joining: Option<String>,
    /// What the chosen person shares with you, worked out once per person.
    shared: Option<(String, Shared)>,
    /// Set when drawn: the groups and links on the card, and where a click lands.
    spots: Vec<(Choice, Target)>,
    at: usize,
    top: usize,
    /// On a narrow screen, the card covers the list.
    card: bool,
    /// Set when drawn: whether the list and the card are side by side.
    wide: bool,
    /// Set when drawn: the first line of each person shown, and who it is.
    rows: Vec<(u16, usize)>,
}

/// Where a click on the card goes.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Chat(String),
    Link(String),
    /// Put this person on the chosen person's card.
    Join(String),
    /// Take this person off the card they were joined to.
    Separate(String),
}

impl People {
    /// Keeps those that match the filter by name, number, or about line, and the same person chosen.
    fn refilter(&mut self) {
        let chosen = self.list.get(self.at).map(|person| person.room_id.clone());
        let words = self.filter.to_lowercase();
        // A number is matched by its digits, however it is spaced, with or without the 0 a local number starts with.
        let number = words.chars().all(|c| c.is_ascii_digit() || c == '+' || c == ' ');
        let digits: String = words.chars().filter(char::is_ascii_digit).collect();
        self.list = self
            .all
            .iter()
            .filter(|person| {
                words.is_empty()
                    || person.note.to_lowercase().contains(&words)
                    || person.everyone().any(|one| {
                        one.name.to_lowercase().contains(&words)
                            || one.about.to_lowercase().contains(&words)
                            || one.handle.to_lowercase().contains(&words)
                            || (number && !digits.is_empty() && one.phone.contains(digits.strip_prefix('0').unwrap_or(&digits)))
                    })
            })
            .cloned()
            .collect();
        self.at = chosen.and_then(|room| self.list.iter().position(|person| person.room_id == room)).unwrap_or(0);
        self.top = self.top.min(self.at);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pane {
    List,
    Thread,
}

/// One line of the list: a chat, or a message that was found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Chat(usize),
    Hit(usize),
}

/// One network's connection.
struct Link {
    net: Net,
    notes: Option<mpsc::Receiver<Note>>,
    asks: Option<mpsc::Sender<Ask>>,
    live: bool,
    unlinked: bool,
}

/// What was scrolled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slide {
    List,
    Thread,
    Settings,
}

/// The screen for linking a network.
enum Linking {
    Pick,
    Warn(Net),
    Wait(Net),
    /// The code to scan.
    Code(Net, Vec<String>),
    /// Something to type for Telegram: its API keys, or the account's password.
    Typed { net: Net, asks: Typing, text: String, wrong: bool },
    /// The sign-in window is open, or was closed.
    Browser(Net, bool),
    /// The steps for copying a login, and what was wrong with the last try.
    Login(Net, String),
}

impl Linking {
    fn net(&self) -> Option<Net> {
        match self {
            Linking::Pick => None,
            Linking::Warn(net) | Linking::Wait(net) | Linking::Browser(net, _) | Linking::Login(net, _) | Linking::Code(net, _) | Linking::Typed { net, .. } => Some(*net),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Typing {
    Keys,
    Password,
}

/// A Telegram API ID and hash typed as `12345 0123456789abcdef0123456789abcdef`, as JSON for the bridge.
fn telegram_keys(text: &str) -> Option<Value> {
    let mut parts = text.split_whitespace();
    let (id, hash) = (parts.next()?, parts.next()?);
    let id: u32 = id.parse().ok().filter(|id| *id > 0)?;
    let hash = hash.to_ascii_lowercase();
    (parts.next().is_none() && hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| json!({"api_id": id, "api_hash": hash}))
}

/// A message being written. It belongs to one chat and goes nowhere else.
struct Compose {
    room: String,
    text: Editor,
    /// The message being answered, by event id.
    reply: Option<String>,
    /// The message of yours being changed, by event id.
    edit: Option<String>,
    /// This is the first message of a chat still has not seen.
    fresh: bool,
    /// Messenger only: whether that new chat is encrypted. Chosen once.
    secret: Option<bool>,
    file: Option<Outgoing>,
    /// The text is the path of a file to attach. The message so far waits here.
    path: Option<Editor>,
}

/// What is being done to the picked message.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Nothing,
    React,
    Delete,
}

/// A word in the row under the thread that a click can press.
#[derive(Clone, Copy)]
struct Choice {
    x: u16,
    y: u16,
    w: u16,
    key: Key,
}

/// One of those words, before it has a place on screen.
struct Piece {
    label: String,
    key: Key,
}

/// One network on the list's account row.
struct AccountSpot {
    x: u16,
    y: u16,
    w: u16,
    net: Net,
}

/// A message handed to a bridge and not yet in the log. Memory only, so a crash cannot invent a sent message.
struct Pending {
    n: u64,
    /// `Sending`, or `Failed` or `Unsure` when it waits for the person to decide.
    state: Icon,
    /// The message it answers, by event id.
    reply: Option<String>,
    /// What was attached. The bytes are not kept.
    file: Option<String>,
    room: String,
    words: String,
    edit: Option<String>,
    /// The newest message of ours in this room when the words were handed over.
    tip: Option<String>,
}

impl Pending {
    fn stuck(&self) -> bool {
        self.state != Icon::Sending
    }

    fn text(&self) -> String {
        match &self.file {
            Some(file) => one_line(&format!("[{file}] {}", self.words)).trim_end().to_string(),
            None => one_line(&self.words),
        }
    }
}

/// What to do with bytes that were asked for.
enum Arrival {
    Save(String),
    Play { video: bool },
    /// Pages on the screen.
    Read,
}

/// Starting a chat that is not in the list yet.
#[derive(Clone)]
enum Beginning {
    Pick,
    Who { net: Net, text: String },
    /// Messenger asks this once, before the first message.
    Way { who: String },
}

/// One line of the thread.
enum Row {
    Gap,
    Day(String),
    /// Where unread messages start.
    New,
    /// `block` is the width of the whole message. Yours is pushed to the right by it.
    Text { item: usize, mine: bool, block: u16, bar: Color, icon: Option<Icon>, text: String, style: Style },
    Heading { mine: bool, tone: Color, name: String, time: String },
    Picture { mine: bool, block: u16, bar: Color, item: usize, part: u16, cols: u16, rows: u16 },
}

/// Where a picture sits, in cells. `top` is negative when its start is scrolled away.
pub struct Placed {
    pub event_id: String,
    pub x: u16,
    pub top: i32,
    pub cols: u16,
    pub rows: u16,
    pub clip: Rect,
    /// A video that waits for a click.
    pub play: bool,
}

/// A chat that was read here, until WhatsApp has heard.
struct Untold {
    read: Value,
    /// When it was last handed over, and how often.
    asked: Option<Instant>,
    tries: u8,
}

/// What the chat loads without a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loads {
    Nothing,
    Pictures,
    /// Videos too. They loop without sound.
    Videos,
}

impl Loads {
    const ALL: [(Self, &str, &str); 3] = [
        (Self::Nothing, "on click", "nothing loads until you click it"),
        (Self::Pictures, "photos and gifs", "videos wait for a click"),
        (Self::Videos, "videos too", "videos loop silently. click for sound"),
    ];
}

/// Where the message being written was drawn.
struct Sheet {
    /// Empty when it is not on screen.
    area: Rect,
    /// The first line shown, when there are more than fit.
    top: usize,
    /// The cells a line wraps at.
    width: usize,
}

/// An event id, and what came of its bytes.
type Decoded = (String, std::result::Result<Reel, String>);

pub struct App {
    store: Store,
    version: i64,
    chats: Vec<Summary>,
    open: Option<String>,
    items: Vec<Item>,
    rows: Vec<Row>,
    /// The width `rows` was laid out for. Zero means it has to be done again.
    laid_out: u16,
    /// Lines between the bottom of the screen and the newest line.
    up: usize,
    pane: Pane,
    filter: String,
    typing: bool,
    /// Messages that contain the words being looked for.
    hits: Vec<Hit>,
    /// The words changed, so the next tick searches again.
    look_up: bool,
    /// The found message that is open, the line it starts on, and whether to scroll there.
    found: Option<String>,
    found_row: usize,
    jump: bool,
    /// How many of the newest events are loaded.
    depth: i64,
    status: String,
    links: [Link; Net::COUNT],
    /// False while another window is in front, so nothing is marked read unseen.
    looking: bool,
    /// The first message that was unread when the chat was opened.
    new_from: Option<String>,
    look: usize,
    /// Lines per chat in the list: 3 with space between, 2 without.
    tall: u16,
    /// Photos in the theme's few colors rather than their own.
    retro: bool,
    help: bool,
    /// The first key on the help screen, and on its next page when they do not all fit.
    help_page: (usize, usize),
    /// The photo filling the screen, by event id.
    viewing: Option<String>,
    /// That photo at full size once it has arrived, or why it has not. Only one is kept.
    full: Option<std::result::Result<Photo, String>>,
    /// The map or PDF filling the screen.
    wide: Option<Wide>,
    /// Goes up whenever that should look different.
    turn: u64,
    /// The helper is at work on one.
    drawing: bool,
    drawn: (mpsc::Sender<Drawn>, mpsc::Receiver<Drawn>),
    /// The sign-in window.
    signing: Option<(Net, SignIn)>,
    /// The browser name the bridge asked the sign-in window to use.
    agent: Option<String>,
    compose: Option<Compose>,
    /// Unsent words, by chat. They are forgotten when still closes.
    drafts: HashMap<String, String>,
    /// What is on its way, by number: the chat, the words to give back, and the message being edited.
    sending: HashMap<u64, (String, String, Option<String>)>,
    sent: u64,
    /// Opening a chat starts a message.
    ready: bool,
    pinned: HashSet<String>,
    /// Out of the list until someone writes.
    archived: HashSet<String>,
    shows_archived: bool,
    /// The chat list goes away while a chat is in use.
    folded: bool,
    /// The message actions apply to, by event id.
    picked: Option<String>,
    doing: Doing,
    /// Which message each line of the thread on screen belongs to.
    lines: Vec<(u16, usize)>,
    /// Where each link on the screen is: x, y, width, and the link.
    spans: Vec<(u16, u16, u16, String)>,
    /// The action and reaction words drawn under the thread.
    choices: Vec<Choice>,
    /// "< chats" on a narrow screen, where the list is not beside the thread.
    back: Option<Choice>,
    /// The account row under the list title. A click shows only that network.
    accounts: Vec<AccountSpot>,
    /// Words that press a key when clicked: find, attach, and a message that did not go.
    /// The last has the number of that message.
    buttons: Vec<(Choice, Option<u64>)>,
    /// The writing line, where a click starts a message.
    writer: Option<Choice>,
    /// The lines being written, as last drawn.
    sheet: Sheet,
    /// The last press there, when it was, and how many came in a row.
    tapped: Option<((u16, u16), Instant, u8)>,
    /// A press there is still held.
    selecting: bool,
    /// How far the other people in the open chat got.
    readers: Readers,
    /// Whether WhatsApp is told what was read here. Off until the person says so.
    tells: bool,
    /// What was read here and WhatsApp has not confirmed.
    untold: Vec<Untold>,
    told: u64,
    /// Whether to show that someone saw a message.
    shows_seen: bool,
    /// The only chat a search looks in.
    within: Option<String>,
    /// None shows every network.
    only: Option<Net>,
    /// Sends the log has not absorbed yet. Drawn under the thread, then dropped.
    pending: Vec<Pending>,
    /// The first message of a new chat, until the network answers.
    begun: Option<(u64, Compose)>,
    /// A download in flight: its event id, and whether it is saved or played.
    saving: Option<(String, Arrival)>,
    recording: Option<voice::Recording>,
    /// A finished recording a test hands over. Nothing listens to the microphone.
    supplied: Option<(Vec<u8>, u32)>,
    speaker: voice::Speaker,
    muted: HashSet<String>,
    /// Whether a new message may ask for attention, and whether one has.
    nudges: bool,
    nudge: bool,
    linking: Option<Linking>,
    settings: Option<Settings>,
    /// The address book, open over the chats.
    people: Option<People>,
    /// For whoever holds the window.
    wish: Option<Wish>,
    /// The network being unlinked, and whether its open connection has ended.
    leaving: Option<(Net, bool)>,
    /// Networks whose connection ended by itself.
    lost: [bool; Net::COUNT],
    /// The bottom line as last seen, and since when.
    said: (String, Instant),
    /// `q` was pressed once while something unsent would be lost.
    quitting: bool,
    /// Whether the menu bar shows how many messages are unread.
    counts: bool,
    beginning: Option<Beginning>,
    /// Digits typed for Messenger's backup, or none when that screen is closed.
    history_pin: Option<String>,
    /// Esc was pressed, so the PIN is not asked again this install.
    pin_later: bool,
    today: String,
    checked: Instant,
    pictures: HashMap<String, Option<RgbImage>>,
    /// Faces in the address book as images, by `face:` and the person's chat, with the look and levels they were made from.
    face_images: HashMap<String, (String, RgbImage)>,
    /// Photos, gifs, and stickers in the open chat, or why one could not be had. Memory only.
    media: HashMap<String, std::result::Result<Reel, String>>,
    loads: Loads,
    /// Gifs and stickers a person clicked, because they do not load by themselves.
    wanted: HashSet<String>,
    /// What is being downloaded or decoded for the chat, by event id.
    fetching: HashSet<String>,
    /// People whose face was asked for, and when. An ask that got no answer is tried again later.
    faced: HashMap<String, Instant>,
    /// Downloads whose message changed on the way. Their bytes are dropped and asked for again.
    outdated: HashSet<String>,
    /// The part of `fetching` whose bytes are here.
    decoding: HashSet<String>,
    decoded: (mpsc::Sender<Decoded>, mpsc::Receiver<Decoded>),
    /// The media on screen, covered or not.
    shown: Vec<String>,
    /// Whether something uncovered on screen loops.
    moving: bool,
    video: Option<(String, Film)>,
    began: Instant,
    beat: u128,
    /// Whether messages are hidden until the pointer is on them: in a window, and in the menu panel.
    hides: [bool; 2],
    /// The eye that turns that on and off, when it is on screen.
    eye: Option<(u16, u16)>,
    /// Drawn in the menu panel, not in a window.
    panel: bool,
    /// Started from the menu bar, so the panel and the window can trade places.
    shelf: bool,
    /// `[+]` or `[-]` in the top line, and whether it was pressed.
    sizer: Option<u16>,
    resize: bool,
    pointer: Option<(u16, u16)>,
    pub placed: Vec<Placed>,
    list_area: Rect,
    list_top: usize,
    /// The last scroll: whether it went up, and when. The bar shows until `SLID` later.
    slid: Option<(Slide, bool, Instant)>,
    thread_area: Rect,
}

impl App {
    pub fn new(store: Store) -> Result<Self> {
        let mut app = Self {
            version: store.version()?,
            store,
            chats: Vec::new(),
            open: None,
            items: Vec::new(),
            rows: Vec::new(),
            laid_out: 0,
            up: 0,
            pane: Pane::List,
            filter: String::new(),
            typing: false,
            hits: Vec::new(),
            look_up: false,
            found: None,
            found_row: 0,
            jump: false,
            depth: CHAT_WINDOW,
            status: "saved messages".to_string(),
            links: Net::ALL.map(|net| Link { net, notes: None, asks: None, live: false, unlinked: false }),
            looking: true,
            new_from: None,
            look: 0,
            tall: 3,
            retro: false,
            help: false,
            help_page: (0, 0),
            viewing: None,
            full: None,
            wide: None,
            turn: 0,
            drawing: false,
            drawn: mpsc::channel(),
            signing: None,
            agent: None,
            compose: None,
            drafts: HashMap::new(),
            sending: HashMap::new(),
            sent: 0,
            ready: false,
            pinned: HashSet::new(),
            archived: HashSet::new(),
            shows_archived: false,
            folded: false,
            picked: None,
            doing: Doing::Nothing,
            lines: Vec::new(),
            spans: Vec::new(),
            choices: Vec::new(),
            back: None,
            accounts: Vec::new(),
            buttons: Vec::new(),
            writer: None,
            sheet: Sheet { area: Rect::ZERO, top: 0, width: TEXT_MAX },
            tapped: None,
            selecting: false,
            readers: Readers::default(),
            tells: false,
            untold: Vec::new(),
            told: 0,
            shows_seen: true,
            within: None,
            only: None,
            pending: Vec::new(),
            begun: None,
            saving: None,
            recording: None,
            supplied: None,
            speaker: voice::Speaker::new(),
            muted: HashSet::new(),
            nudges: true,
            nudge: false,
            linking: None,
            settings: None,
            people: None,
            wish: None,
            leaving: None,
            lost: [false; Net::COUNT],
            said: (String::new(), Instant::now()),
            quitting: false,
            counts: true,
            beginning: None,
            history_pin: None,
            pin_later: false,
            today: String::new(),
            checked: Instant::now(),
            pictures: HashMap::new(),
            face_images: HashMap::new(),
            media: HashMap::new(),
            loads: Loads::Videos,
            wanted: HashSet::new(),
            fetching: HashSet::new(),
            faced: HashMap::new(),
            outdated: HashSet::new(),
            decoding: HashSet::new(),
            decoded: mpsc::channel(),
            shown: Vec::new(),
            moving: false,
            video: None,
            began: Instant::now(),
            beat: 0,
            hides: [false, true],
            eye: None,
            panel: false,
            shelf: false,
            sizer: None,
            resize: false,
            pointer: None,
            placed: Vec::new(),
            list_area: Rect::ZERO,
            list_top: 0,
            slid: None,
            thread_area: Rect::ZERO,
        };
        for (name, value) in app.store.settings()? {
            match name.as_str() {
                "theme" => drop(app.wear(&value)),
                "compact" => app.tall = if value == "yes" { 2 } else { 3 },
                "retro" => app.retro = value == "yes",
                "media" => app.loads = Loads::ALL.iter().find(|(_, name, _)| *name == value).map_or(Loads::Videos, |(loads, ..)| *loads),
                "hide-window" => app.hides[0] = value == "yes",
                "hide-panel" => app.hides[1] = value == "yes",
                "folded" => app.folded = value == "yes",
                "nudges" => app.nudges = value != "no",
                "count" => app.counts = value != "no",
                "seen-marks" => app.shows_seen = value != "no",
                "tell-read" => app.tells = value == "yes",
                "history-pin" => app.pin_later = value == "later",
                _ if value == "yes" && name.starts_with("mute:") => drop(app.muted.insert(name[5..].to_string())),
                _ if value == "yes" && name.starts_with("pin:") => drop(app.pinned.insert(name[4..].to_string())),
                _ if value == "yes" && name.starts_with("archive:") => drop(app.archived.insert(name[8..].to_string())),
                _ => {}
            }
        }
        app.reload()?;
        if let Some(first) = app.chats.first().map(|chat| chat.room_id.clone()) {
            app.show(first)?;
        }
        Ok(app)
    }

    /// Puts on a theme by name. Returns whether there is one.
    pub fn wear(&mut self, name: &str) -> bool {
        let Some(look) = THEMES.iter().position(|theme| theme.name == name) else { return false };
        self.look = look;
        self.laid_out = 0;
        true
    }

    pub fn theme(&self) -> &'static Theme {
        &THEMES[self.look]
    }

    /// The colors photos are dithered to, or none for full color.
    pub fn shades(&self) -> &'static [[u8; 3]] {
        if self.retro { self.theme().shades } else { &[] }
    }

    /// Starts every linked network's bridge in the background. They stop with this process.
    pub fn connect(&mut self) {
        for at in 0..self.links.len() {
            let Link { net, notes, .. } = &self.links[at];
            // WhatsApp is tried without a session too, to say that nothing is linked yet.
            if notes.is_none() && (net.has_session() || *net == Net::WhatsApp) {
                self.start(*net, Mode::Sync);
            }
        }
    }

    fn start(&mut self, net: Net, mode: Mode) {
        let (send, receive) = mpsc::channel();
        let (ask, asks) = mpsc::channel();
        self.links[net as usize] = Link { net, notes: Some(receive), asks: Some(ask), live: false, unlinked: false };
        self.lost[net as usize] = false;
        self.status = "connecting".to_string();
        std::thread::spawn(move || {
            if let Err(err) = whatsapp::stay(net, mode, asks, &mut |note| drop(send.send(note))) {
                let what = if mode == Mode::Unlink { "not unlinked" } else { "offline" };
                drop(send.send(Note::Text(format!("{what}: {err:#}. Press r to reconnect"))));
            }
        });
    }

    fn live(&self) -> bool {
        self.links.iter().any(|link| link.live)
    }

    /// Whether a linked network has no connection to wait for.
    fn can_reconnect(&self) -> bool {
        self.links.iter().any(|link| link.notes.is_none() && (link.net == Net::WhatsApp || link.net.has_session()))
    }

    /// Hands a request to the network that owns `id`. Returns whether it was taken.
    fn ask(&self, id: &str, ask: Ask) -> bool {
        let link = self.links.iter().find(|link| link.net.owns(id));
        link.and_then(|link| link.asks.as_ref()).is_some_and(|asks| asks.send(ask).is_ok())
    }

    /// Puts the connection back in the bottom line, unless what is there still matters.
    fn rest(&mut self) {
        let busy = self.compose.is_some() || self.recording.is_some() || self.history_pin.is_some() || self.saving.is_some() || self.leaving.is_some();
        let playing = self.speaker.playing() || self.video.is_some() || self.viewing.is_some();
        if self.live() && !busy && !playing && self.sending.is_empty() && self.lost == [false; Net::COUNT] {
            self.status = self.connection();
        }
    }

    /// Whether quitting now loses something a person wrote.
    fn loses_words(&self) -> bool {
        !self.drafts.is_empty() || !self.pending.is_empty() || !self.sending.is_empty() || self.compose.as_ref().is_some_and(|compose| !compose.text.is_empty() || compose.file.is_some())
    }

    /// The first try says that unsent words would be lost. The second one quits.
    pub fn may_quit(&mut self) -> bool {
        if self.quitting || !self.loses_words() {
            return true;
        }
        self.quitting = true;
        self.status = "unsent messages will be lost. Quit again to leave".to_string();
        false
    }

    /// What the window has to do, asked for since the last call.
    pub fn wish(&mut self) -> Option<Wish> {
        self.wish.take()
    }

    /// The number for the Dock and the menu bar.
    pub fn badge(&self) -> i64 {
        if self.counts { self.unread() } else { 0 }
    }

    /// `live`, or each network by name when there are several.
    fn connection(&self) -> String {
        let word = |link: &Link| if link.live { "live" } else { "reconnecting" };
        match self.links.iter().filter(|link| link.notes.is_some() && !link.unlinked).collect::<Vec<_>>().as_slice() {
            [link] => word(link).to_string(),
            links if links.iter().all(|link| link.live) => "live".to_string(),
            links => links.iter().map(|link| format!("{} {}", link.net.name(), word(link))).collect::<Vec<_>>().join(", "),
        }
    }

    fn hear(&mut self, net: Net, note: Note) {
        let link = &mut self.links[net as usize];
        match note {
            Note::Online(online) => {
                link.live = online;
                if online {
                    // What failed before may work now.
                    self.media.retain(|id, reel| reel.is_ok() || !net.owns(id));
                }
                self.status = self.connection();
            }
            Note::Text(text) => {
                let from = if net == Net::WhatsApp { String::new() } else { format!("{} ", net.name()) };
                self.status = format!("{from}{}", printable(&text));
            }
            Note::Read(n, done) => {
                if done {
                    self.untold.retain(|untold| untold.read["n"] != n);
                }
            }
            Note::Photo(id, photo) => {
                if self.viewing.as_ref() == Some(&id) {
                    self.full = Some(photo);
                }
            }
            Note::File(id, file) => {
                if let Some((_, arrival)) = self.saving.take_if(|(wanted, _)| *wanted == id) {
                    if self.fetching.contains(&id) && !self.decoding.contains(&id) {
                        // The chat was loading it too.
                        match &file {
                            Ok(bytes) => self.decode(id.clone(), bytes.clone()),
                            Err(_) => drop(self.fetching.remove(&id)),
                        }
                    }
                    self.status = match (arrival, file) {
                        (Arrival::Read, file) => self.read_pdf(&id, file),
                        (Arrival::Play { video: true }, Ok(bytes)) => self.roll(id, &bytes),
                        (Arrival::Play { .. }, Ok(bytes)) => {
                            // Or the end of a running video would stop this sound.
                            self.stop_video();
                            self.speaker.play(&bytes).map_or_else(|err| err.to_string(), |()| PLAYING.to_string())
                        }
                        (Arrival::Save(name), Ok(bytes)) => match files::keep(&files::downloads(), &name, &bytes) {
                            Ok(path) => {
                                // Shown in Finder, not opened.
                                let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(&path).status();
                                format!("saved {}", one_line(&path.file_name().unwrap_or_default().to_string_lossy()))
                            }
                            Err(err) => err.to_string(),
                        },
                        (_, Err(why)) => why,
                    };
                } else if self.fetching.contains(&id) {
                    match file {
                        Ok(bytes) => self.decode(id, bytes),
                        Err(why) => {
                            self.fetching.remove(&id);
                            // A full queue has room again in a moment.
                            if !why.starts_with("Too many") {
                                self.settle_media(id, Err(why));
                            }
                        }
                    }
                }
            }
            Note::Sent(n, why, room) => {
                // The bridge has the echo saved before it says sent, so the log shows the words now.
                if let Some(why) = &why {
                    self.fail(n, if why.starts_with("Not sent") || why.starts_with("still cannot") { Icon::Failed } else { Icon::Unsure });
                } else {
                    self.pending.retain(|pending| pending.n != n);
                    self.sending.remove(&n);
                    self.begun.take_if(|(begun, _)| *begun == n);
                }
                self.status = why.clone().unwrap_or_else(|| "sent".to_string());
                if why.is_none() {
                    if let Some(room) = room {
                        if self.open.as_deref() != Some(room.as_str()) {
                            drop(self.show(room));
                            self.pane = Pane::Thread;
                        }
                    }
                }
            }
            Note::Code(code) => self.advance_linking(net, Linking::Code(net, code)),
            Note::Password(wrong) => self.advance_linking(net, Linking::Typed { net, asks: Typing::Password, text: String::new(), wrong }),
            Note::Login(_) if net == Net::Telegram => {
                self.advance_linking(net, Linking::Typed { net, asks: Typing::Keys, text: String::new(), wrong: false });
            }
            Note::Login(agent) => {
                self.agent = agent;
                if self.linking.as_ref().is_some_and(|linking| linking.net() == Some(net)) {
                    self.sign_in(net);
                }
            }
            Note::Linked => {
                link.unlinked = false;
                self.signing.take_if(|(signing, _)| *signing == net);
                self.linking.take_if(|linking| linking.net() == Some(net));
            }
            Note::Unlinked => link.unlinked = true,
            Note::Pin => {
                if net == Net::Messenger && !self.pin_later && self.history_pin.is_none() {
                    self.history_pin = Some(String::new());
                    self.settings = None;
                    self.status = "Messenger PIN, six digits. A wrong one spends a try. enter opens history, esc skips.".to_string();
                }
            }
        }
    }

    /// Opens the network's own sign-in page. Without a screen for it, the login is copied by hand.
    fn sign_in(&mut self, net: Net) {
        self.linking = Some(match SignIn::open(net, self.agent.as_deref()) {
            Ok(window) => {
                self.signing = Some((net, window));
                Linking::Browser(net, true)
            }
            Err(_) => Linking::Login(net, String::new()),
        });
    }

    /// Hands the login to the bridge once the person has signed in. Returns whether the window is done.
    fn signed_in(&mut self) -> bool {
        let Some((net, login)) = self.signing.as_ref().and_then(|(net, window)| Some((*net, window.poll(Duration::ZERO)?))) else { return false };
        self.signing = None;
        let next = match (login, &self.links[net as usize].asks) {
            (Some(login), Some(asks)) => {
                let _ = asks.send(Ask::Login(login));
                Linking::Wait(net)
            }
            _ => Linking::Browser(net, false),
        };
        self.advance_linking(net, next);
        true
    }

    fn advance_linking(&mut self, net: Net, to: Linking) {
        if self.linking.as_ref().is_some_and(|linking| linking.net() == Some(net)) {
            self.linking = Some(to);
        }
    }

    /// One network's connection is over. What it was doing for the person stops too.
    fn ended(&mut self, net: Net) {
        let link = &mut self.links[net as usize];
        (link.notes, link.asks, link.live) = (None, None, false);
        let unlinked = link.unlinked;
        self.linking.take_if(|linking| linking.net() == Some(net));
        self.signing.take_if(|(signing, _)| *signing == net);
        self.saving.take_if(|(id, _)| net.owns(id));
        self.fetching.retain(|id| !net.owns(id));
        self.outdated.retain(|id| !net.owns(id));
        if unlinked {
            self.status = format!("{} is not linked. w links it", net.name());
        }
        self.lost[net as usize] = !unlinked;
        let lost: Vec<u64> = self.sending.iter().filter(|(_, (room, _, _))| net.owns(room)).map(|(n, _)| *n).collect();
        for n in lost {
            self.fail(n, Icon::Unsure);
            self.status = "The connection ended while sending. Check your phone before you send it again".to_string();
        }
        self.pending.retain(|pending| pending.stuck() || !net.owns(&pending.room));
        if self.viewing.as_ref().is_some_and(|id| net.owns(id)) && self.full.is_none() && !matches!(self.wide, Some(Wide::Map { .. })) {
            self.full = Some(Err("The connection ended. Press r, then try again".to_string()));
        }
        match self.leaving {
            Some((leaving, false)) if leaving == net && !unlinked => self.unlink(net),
            Some((leaving, _)) if leaving == net => {
                self.leaving = None;
                if unlinked {
                    let more = if net.copies_login() { ". Log it out in Accounts Center too" } else { "" };
                    self.status = format!("{} unlinked{more}", net.name());
                    self.offer_erase(net);
                }
            }
            _ => {}
        }
    }

    /// What see-through parts of a picture are drawn on.
    fn ground(&self) -> [u8; 3] {
        let Color::Rgb(r, g, b) = self.theme().ink else { unreachable!("themes are rgb") };
        [r, g, b]
    }

    /// Decodes away from the screen, so a big photo does not hold up typing.
    fn decode(&mut self, id: String, bytes: Vec<u8>) {
        self.decoding.insert(id.clone());
        let ground = self.ground();
        let moves = self.items.iter().any(|item| item.event_id == id && matches!(item.kind, Kind::Gif | Kind::Sticker | Kind::Video));
        let done = self.decoded.0.clone();
        std::thread::spawn(move || {
            let reel = std::panic::catch_unwind(|| reel::decode(&bytes, moves, ground).map_err(|err| err.to_string()));
            done.send((id, reel.unwrap_or_else(|_| Err("This cannot be shown".to_string()))))
        });
    }

    fn settle_media(&mut self, id: String, reel: std::result::Result<Reel, String>) {
        // The message or the theme changed on the way, so it is asked for again.
        if self.outdated.remove(&id) || matches!(&reel, Ok(reel) if reel.ground.is_some_and(|ground| ground != self.ground())) {
            return;
        }
        // The chat may have been left, or the message deleted, while this was on its way.
        if let Some(item) = self.items.iter().find(|item| item.event_id == id) {
            if item.thumb.is_none() {
                // Only now is its shape known.
                self.laid_out = 0;
            }
            self.media.insert(id, reel);
        }
    }

    /// Whether the chat loads this by itself. View-once media never does.
    fn comes(&self, item: &Item) -> bool {
        let most = match (item.kind, self.loads) {
            (Kind::Location | Kind::File, _) | (_, Loads::Nothing) | (Kind::Video, Loads::Pictures) => return false,
            (Kind::Video, _) => MOST_FILM,
            _ => MOST_AUTO,
        };
        !item.by_click && item.open == OpenGate::OnRequest && item.size.is_none_or(|size| size <= most)
    }

    /// Whether a click is what starts this.
    fn waits(&self, item: &Item) -> bool {
        match item.kind {
            Kind::Video => !matches!(self.media.get(&item.event_id), Some(Ok(_))) && self.video.as_ref().is_none_or(|(playing, _)| *playing != item.event_id),
            Kind::Gif | Kind::Sticker => item.open == OpenGate::OnRequest && !self.comes(item) && !matches!(self.media.get(&item.event_id), Some(Ok(_))),
            _ => false,
        }
    }

    /// Asks for what is on the screen, newest first. Nothing is asked for while still is out of sight.
    fn gather(&mut self) {
        if !self.looking || self.viewing.is_some() {
            return;
        }
        if self.media.values().flatten().map(Reel::size).sum::<usize>() > MOST_MEDIA {
            self.media.retain(|id, reel| reel.is_err() || self.shown.contains(id));
        }
        for id in self.shown.iter().rev() {
            if self.fetching.len() >= MOST_FETCHES {
                break;
            }
            let Some(item) = self.items.iter().find(|item| item.event_id == *id) else { continue };
            // One video at a time, so a photo someone opens does not wait for three.
            let film = |id: &String| self.items.iter().any(|item| item.event_id == *id && item.kind == Kind::Video);
            if item.kind == Kind::Video && self.fetching.iter().any(film) {
                continue;
            }
            if !(self.comes(item) || self.wanted.contains(id)) || self.media.contains_key(id) || self.fetching.contains(id) {
                continue;
            }
            if id.starts_with("$demo/") {
                if let Some(reel) = crate::demo::reel(item.kind) {
                    self.media.insert(id.clone(), Ok(reel));
                }
            } else if self.links.iter().any(|link| link.live && link.net.owns(id)) && self.ask(id, Ask::File(id.clone())) {
                self.fetching.insert(id.clone());
            }
        }
    }

    /// Plays a video where it sits in the chat, with its sound.
    fn roll(&mut self, id: String, bytes: &[u8]) -> String {
        self.stop_video();
        if !self.looking || self.items.iter().all(|item| item.event_id != id) {
            return self.connection();
        }
        if image::guess_format(bytes).is_ok() {
            // A real gif has no sound, and loops in the chat by itself.
            self.fetching.insert(id.clone());
            self.decode(id, bytes.to_vec());
            return "playing in the chat".to_string();
        }
        if !self.speaker.held() {
            match Film::start(bytes) {
                Ok(film) => self.video = Some((id, film)),
                Err(err) => return err.to_string(),
            }
        }
        // A picture without sound is still worth seeing.
        self.speaker.play(bytes).map_or_else(|err| format!("no sound: {err}"), |()| ROLLING.to_string())
    }

    fn stop_video(&mut self) {
        if self.video.take().is_some() {
            self.speaker.stop();
        }
    }

    /// Opens a photo, gif, map, or PDF. Starts a video, and enlarges one that plays. False for anything else.
    fn open_media(&mut self, id: &str) -> bool {
        match self.items.iter().find(|item| item.event_id == id) {
            Some(item) if !item.places.is_empty() => return self.open_map(id),
            Some(item) if item.open != OpenGate::OnRequest => return false,
            Some(item) if is_pdf(item) => self.open_pdf(id.to_string()),
            Some(item) if matches!(item.kind, Kind::Gif | Kind::Sticker) && matches!(self.media.get(id), Some(Ok(_))) => self.open_photo(id.to_string()),
            Some(item) if item.kind == Kind::Photo => self.open_photo(id.to_string()),
            Some(item) if item.kind == Kind::Video => {
                if self.video.as_ref().is_some_and(|(playing, _)| playing == id) {
                    // It goes on playing, as large as it fits.
                    self.viewing = Some(id.to_string());
                } else {
                    self.download(id.to_string(), Arrival::Play { video: true }, "Playing needs a live connection");
                }
            }
            Some(item) if self.waits(item) => {
                if id.starts_with("$demo/") || self.links.iter().any(|link| link.live && link.net.owns(id)) {
                    self.media.remove(id);
                    self.wanted.insert(id.to_string());
                } else {
                    self.status = "Playing needs a live connection".to_string();
                }
            }
            _ => return false,
        }
        true
    }

    fn download(&mut self, id: String, arrival: Arrival, offline: &str) {
        // One that is already on its way is not asked for twice.
        let coming = self.fetching.contains(&id) && !self.decoding.contains(&id);
        if coming || self.ask(&id, Ask::File(id.clone())) {
            self.saving = Some((id, arrival));
            self.status = "downloading".to_string();
        } else {
            self.status = offline.to_string();
        }
    }

    /// How long a window may wait before the next tick.
    pub fn pace(&self) -> Duration {
        if self.video.is_some() {
            Film::STEP
        } else if self.moving && self.looking {
            BEAT
        } else {
            IDLE
        }
    }

    /// Whether words and pictures are hidden here until the pointer is on them.
    pub fn covered(&self) -> bool {
        self.hides[usize::from(self.panel)]
    }

    /// The eye. The panel and the window each remember their own choice.
    pub fn blink(&mut self) -> Result<()> {
        let hide = !self.covered();
        self.hides[usize::from(self.panel)] = hide;
        self.store.set(if self.panel { "hide-panel" } else { "hide-window" }, if hide { "yes" } else { "no" })?;
        self.status = if hide { "messages hidden" } else { "messages shown" }.to_string();
        Ok(())
    }

    /// Where the pointer is, in cells. Returns whether the screen has to be drawn again.
    pub fn hover(&mut self, at: Option<(u16, u16)>) -> bool {
        std::mem::replace(&mut self.pointer, at) != at && self.covered()
    }

    /// Which surface is in front: the menu panel, or a window.
    pub fn in_panel(&mut self, panel: bool) {
        self.panel = panel;
        self.shelf = true;
        self.pointer = None;
    }

    /// Whether `[+]` or `[-]` was pressed since the last call.
    pub fn wants_resize(&mut self) -> bool {
        std::mem::take(&mut self.resize)
    }

    /// Whether the panel can be dragged from here: the top line, where nothing else is.
    pub fn grip(&self, x: u16, y: u16) -> bool {
        if self.buttons.iter().any(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)) {
            return false;
        }
        let button = |at: Option<u16>| at.is_some_and(|at| x >= at);
        let back = self.back.is_some_and(|back| y == back.y && (back.x..back.x + back.w).contains(&x));
        y == 0 && !self.help && !back && !button(self.sizer) && !button(self.eye.map(|(eye, _)| eye))
    }

    /// A choice the window keeps, such as where it sits.
    pub fn setting(&self, name: &str) -> Result<Option<String>> {
        Ok(self.store.settings()?.into_iter().find(|(saved, _)| saved == name).map(|(_, value)| value))
    }

    pub fn keep_setting(&self, name: &str, value: &str) -> Result<()> {
        self.store.set(name, value)
    }

    /// Cells at the right of the top line that belong to its buttons.
    fn corner(&self) -> u16 {
        EYE_W + if self.shelf { SIZER_W } else { 0 }
    }

    /// The panel was put away. The next person to open it sees the list, not the last chat.
    pub fn tuck(&mut self) {
        self.stop_video();
        self.close_photo();
        self.help = false;
        self.settings = None;
        self.pointer = None;
        if self.compose.is_none() && self.recording.is_none() {
            self.unpick();
            self.pane = Pane::List;
        }
    }

    /// A message did not go, or may not have. It stays in the chat until the person takes it back.
    /// An edit and the first message of a chat go back to the composer, which knows what they were for.
    fn fail(&mut self, n: u64, state: Icon) {
        let stays = self.sending.get(&n).is_some_and(|(_, _, edit)| edit.is_none()) && self.begun.as_ref().is_none_or(|(begun, _)| *begun != n);
        if let Some(pending) = self.pending.iter_mut().find(|pending| pending.n == n && stays) {
            pending.state = state;
            self.sending.remove(&n);
        } else {
            self.pending.retain(|pending| pending.n != n);
            self.give_up(n);
        }
    }

    /// The first message in the open chat that did not go.
    fn stuck(&self) -> Option<usize> {
        self.pending.iter().position(|pending| pending.stuck() && self.open.as_ref() == Some(&pending.room))
    }

    /// Puts a message that did not go back in the composer. Enter sends it, so one key cannot send it twice.
    /// Without a number, it is the first one.
    fn take_back(&mut self, n: Option<u64>) {
        let Some(at) = n.map_or_else(|| self.stuck(), |n| self.pending.iter().position(|pending| pending.n == n && pending.stuck())) else { return };
        if self.compose.as_ref().is_some_and(|compose| compose.file.is_some() || compose.edit.is_some()) {
            self.status = "send or clear this draft first".to_string();
            return;
        }
        self.stop_writing();
        if self.open.as_ref().is_some_and(|room| self.drafts.contains_key(room)) {
            self.write(None);
            self.status = "send or clear this draft first".to_string();
            return;
        }
        let pending = self.pending.remove(at);
        self.pane = Pane::Thread;
        self.write(pending.reply);
        if let Some(compose) = &mut self.compose {
            compose.text = pending.words.into();
        }
        self.status = match (pending.file, pending.state) {
            (Some(file), _) if file == "voice message" => "v records it again".to_string(),
            (Some(_), _) if self.covered() => "attach the file again".to_string(),
            (Some(file), _) => one_line(&format!("attach {file} again")),
            (_, Icon::Unsure) => "check your phone first. enter sends it again".to_string(),
            _ => "enter sends it again".to_string(),
        };
    }

    /// A mark and a word for a message of yours. None when nothing is known.
    fn fate(&self, reach: Option<Reach>) -> Option<(Icon, String)> {
        let reach = reach?;
        let (icon, word) = if reach.seen && self.shows_seen {
            let time = self.store.local_time(reach.at).ok().filter(|[date, ..]| reach.at > 0 && *date == self.today);
            (Icon::Seen, time.map_or("seen".to_string(), |[_, time, ..]| format!("seen {time}")))
        } else if reach.delivered {
            (Icon::Delivered, "delivered".to_string())
        } else {
            (Icon::Sent, "sent".to_string())
        };
        if icon == Icon::Seen || reach.seers == 0 || !self.shows_seen {
            return Some((icon, word));
        }
        let of = reach.others.map_or(String::new(), |others| format!(" of {others}"));
        Some((icon, format!("seen by {}{of}", reach.seers)))
    }

    /// The line under the thread: the picked message, else one on its way, else your message if it is the last.
    fn footer(&self) -> Option<(Icon, String)> {
        if let Some(item) = self.picked_item() {
            return if item.mine { self.fate(self.readers.reach(item.ts)) } else { None };
        }
        if self.up > 0 {
            return None;
        }
        if let Some(at) = self.stuck() {
            let pending = &self.pending[at];
            let again = if self.compose.is_some() { "click to retry" } else { "r to retry" };
            return Some(if pending.state == Icon::Failed {
                (Icon::Failed, format!("not sent. {again}"))
            } else {
                (Icon::Unsure, "not confirmed. check phone".to_string())
            });
        }
        if self.pending.iter().any(|pending| self.open.as_ref() == Some(&pending.room)) {
            return Some((Icon::Sending, "sending".to_string()));
        }
        self.items.last().filter(|item| item.mine).and_then(|item| self.fate(self.readers.reach(item.ts)))
    }

    /// Presses the key behind a clicked word.
    fn press(&mut self, key: Key, n: Option<u64>) -> Result<()> {
        if n.is_some() {
            self.take_back(n);
            return Ok(());
        }
        if key == Key::End {
            // Not the key itself: while writing, that moves the cursor.
            self.pane = Pane::Thread;
            return self.scroll(i64::MIN / 2);
        }
        if key == Key::Enter {
            // The writing line.
            if self.compose.is_none() {
                self.typing = false;
                self.pane = Pane::Thread;
                self.write(None);
                return self.seen();
            }
            return Ok(());
        }
        if key == Key::Char('a') {
            self.pane = Pane::Thread;
        }
        self.stop_writing();
        self.unpick();
        self.typing = false;
        self.key(key, Mods::default()).map(drop)
    }

    /// Gives the words of a failed send back. The first message of a chat keeps its choices.
    fn give_up(&mut self, n: u64) {
        let Some((room, text, edit)) = self.sending.remove(&n) else { return };
        match self.begun.take_if(|(begun, _)| *begun == n) {
            Some((_, compose)) if self.compose.is_none() && self.open.as_ref() == Some(&room) => {
                self.compose = Some(compose);
            }
            _ => put_back(&mut self.drafts, &mut self.compose, room, text, edit),
        }
    }

    /// Whether a chat is being started, so it is not in the list yet.
    fn starting(&self, room: &str) -> bool {
        self.compose.as_ref().is_some_and(|compose| compose.fresh && compose.room == room)
            || self.begun.as_ref().is_some_and(|(_, compose)| compose.room == room)
    }

    /// Keys on the screen for linking a network.
    fn link_key(&mut self, key: Key, mods: Mods) -> Result<()> {
        if let Some(Linking::Typed { net, asks, text, wrong }) = &mut self.linking
            && key != Key::Esc
        {
            let (net, asks) = (*net, *asks);
            match key {
                Key::Char('v') if mods.logo => text.push_str(files::pasted()?.trim()),
                Key::Char(c) if !mods.logo && !mods.ctrl => text.push(c),
                Key::Space => text.push(' '),
                Key::Backspace => drop(text.pop()),
                Key::Enter => {
                    // The password leaves the screen as it is sent.
                    let login = match asks {
                        Typing::Keys => telegram_keys(text),
                        Typing::Password => (!text.is_empty()).then(|| json!({"password": std::mem::take(text)})),
                    };
                    match login {
                        Some(login) => {
                            if let Some(asks) = &self.links[net as usize].asks {
                                let _ = asks.send(Ask::Login(login));
                            }
                            self.linking = Some(Linking::Wait(net));
                        }
                        _ => *wrong = true,
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        let Some(linking) = &self.linking else { return Ok(()) };
        match (linking, key) {
            (_, Key::Esc) => {
                // The bridge stops, so a code nobody sees any more cannot be scanned.
                let begun = !matches!(linking, Linking::Pick | Linking::Warn(_));
                if let Some(net) = linking.net().filter(|_| begun) {
                    let link = &mut self.links[net as usize];
                    if let Some(asks) = link.asks.take() {
                        let _ = asks.send(Ask::Stop);
                    }
                    (link.notes, link.unlinked) = (None, true);
                    self.status = format!("{} is not linked", net.name());
                }
                self.linking = None;
                self.signing = None;
            }
            (Linking::Browser(net, false), Key::Enter) => {
                let net = *net;
                self.sign_in(net);
            }
            (Linking::Browser(net, _), Key::Char('c')) => {
                self.linking = Some(Linking::Login(*net, String::new()));
                self.signing = None;
            }
            (Linking::Pick, Key::Char(c)) if Net::numbered(c).is_some() => {
                let link = &self.links[Net::numbered(c).map_or(0, |net| net as usize)];
                if link.notes.is_some() && !link.unlinked {
                    self.status = format!("{} is already linked", link.net.name());
                } else {
                    self.linking = Some(Linking::Warn(link.net));
                }
            }
            (Linking::Warn(net), Key::Enter) => {
                let net = *net;
                self.linking = Some(Linking::Wait(net));
                self.start(net, Mode::Link);
            }
            (Linking::Login(net, _), Key::Enter) => {
                let net = *net;
                self.linking = Some(match login::from_clipboard(net) {
                    Ok(login) => {
                        if let Some(asks) = &self.links[net as usize].asks {
                            let _ = asks.send(Ask::Login(login));
                        }
                        Linking::Wait(net)
                    }
                    Err(err) => Linking::Login(net, err.to_string()),
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// Picks up whatever the bridges did. Returns whether the screen has to be drawn again.
    pub fn tick(&mut self) -> Result<bool> {
        let mut changed = false;
        for net in Net::ALL {
            while let Some(notes) = &self.links[net as usize].notes {
                match notes.try_recv() {
                    Ok(note) => self.hear(net, note),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => self.ended(net),
                }
                changed = true;
            }
        }
        if self.links[Net::WhatsApp as usize].live {
            self.untold.retain(|untold| untold.tries < 10 || untold.asked.is_some_and(|asked| asked.elapsed() < TOLD));
            for at in 0..self.untold.len() {
                let untold = &self.untold[at];
                if untold.asked.is_none_or(|asked| asked.elapsed() >= TOLD) && self.ask("!wa/", Ask::Read(untold.read.clone())) {
                    (self.untold[at].asked, self.untold[at].tries) = (Some(Instant::now()), self.untold[at].tries + 1);
                }
            }
        }
        self.ask_faces();
        changed |= self.gather_wide() | self.signed_in();
        while let Ok((id, reel)) = self.decoded.1.try_recv() {
            self.fetching.remove(&id);
            self.decoding.remove(&id);
            self.settle_media(id, reel);
            changed = true;
        }
        let quiet = self.speaker.finished();
        let ours = self.status.starts_with("playing.") || self.status.starts_with("no sound");
        let mut over = quiet;
        if let Some((_, film)) = &mut self.video {
            let (news, ended) = film.step();
            changed |= news;
            if ended && film.frame.is_none() && ours {
                self.status = "still cannot show this video's picture".to_string();
                changed = true;
            }
            // The sound can be longer than the picture. The last frame waits for it.
            over = ended && !self.speaker.playing();
        }
        if over {
            if self.video.as_ref().is_some_and(|(id, _)| Some(id) == self.viewing.as_ref()) {
                self.close_photo();
            }
            self.stop_video();
            if self.status.starts_with("playing.") || self.status.starts_with("no sound") {
                self.status = self.connection();
            }
            changed = true;
        }
        if self.said.0 != self.status {
            self.said = (self.status.clone(), Instant::now());
        } else if self.said.1.elapsed() > SAID {
            self.rest();
            self.said.1 = Instant::now();
            changed |= self.said.0 != self.status;
        }
        changed |= self.slid.take_if(|(_, _, when)| when.elapsed() >= SLID).is_some();
        let beat = self.began.elapsed().as_millis() / BEAT.as_millis();
        changed |= std::mem::replace(&mut self.beat, beat) != beat && self.moving && self.looking;
        let waiting = self.media.len();
        self.gather();
        changed |= self.media.len() != waiting;
        let version = self.store.version()?;
        let mut stale = version != self.version;
        self.version = version;
        if self.checked.elapsed() >= EXPIRY_CHECK {
            self.checked = Instant::now();
            stale |= self.store.forget_expired()? > 0 || self.store.local_time(now_ms())?[0] != self.today;
        }
        if stale {
            self.reload()?;
        }
        let look_up = std::mem::take(&mut self.look_up) || (stale && !self.hits.is_empty());
        if look_up {
            self.search()?;
        }
        Ok(changed || stale || look_up)
    }

    fn reload(&mut self) -> Result<()> {
        self.today = self.store.local_time(now_ms())?[0].clone();
        let before = self.unread();
        let first = self.chats.is_empty();
        self.chats = self.store.summaries()?;
        // A chat can get a new id, and its choices go with it.
        for set in [&mut self.muted, &mut self.pinned, &mut self.archived] {
            set.clear();
        }
        for (name, value) in self.store.settings()? {
            for (kind, set) in crate::store::CHOICES.into_iter().zip([&mut self.muted, &mut self.pinned, &mut self.archived]) {
                if let Some(room) = name.strip_prefix(kind).filter(|_| value == "yes") {
                    set.insert(room.to_string());
                }
            }
        }
        // Someone wrote, so the chat is back.
        let back: Vec<String> = self.chats.iter().filter(|chat| chat.unread > 0 && !self.muted.contains(&chat.room_id) && self.archived.contains(&chat.room_id)).map(|chat| chat.room_id.clone()).collect();
        for room in back {
            self.flip(Setting::Archive, &room)?;
        }
        self.chats.sort_by_key(|chat| !self.pinned.contains(&chat.room_id));
        // Faces and names come in batches. The same person stays chosen.
        if let Some(people) = self.people.as_mut() {
            people.all = self.store.people()?;
            people.shared = None;
            people.refilter();
        }
        self.nudge |= self.nudges && !first && !self.looking && self.unread() > before;
        if let Some(room) = self.open.clone() {
            if self.starting(&room) || self.chats.iter().any(|chat| chat.room_id == room) {
                self.load(&room)?;
            } else {
                // The chat emptied, or its id changed from a hidden one to a number.
                self.open = None;
                self.close_photo();
                self.stop_video();
                self.media.clear();
                self.wanted.clear();
                self.stop_writing();
                self.picked = None;
                self.items.clear();
                self.pane = Pane::List;
                self.laid_out = 0;
            }
        }
        self.seen()
    }

    fn load(&mut self, room: &str) -> Result<()> {
        let before = self.rows.len();
        let old = std::mem::replace(&mut self.items, self.store.chat_to(room, self.depth)?);
        self.readers = self.store.readers(room)?;
        // A bot can put another picture in its answer.
        let was: HashMap<&str, i64> = old.iter().map(|item| (item.event_id.as_str(), item.newness)).collect();
        for item in &self.items {
            if was.get(item.event_id.as_str()).is_some_and(|newness| *newness != item.newness) {
                self.pictures.remove(&item.event_id);
                self.media.remove(&item.event_id);
                if self.fetching.contains(&item.event_id) {
                    self.outdated.insert(item.event_id.clone());
                }
            }
        }
        // A photo its sender deleted leaves the screen too.
        if self.viewing.as_ref().is_some_and(|id| self.items.iter().all(|item| item.event_id != *id)) {
            self.close_photo();
        }
        if self.picked.as_ref().is_some_and(|id| self.items.iter().all(|item| item.event_id != *id)) {
            self.unpick();
        }
        let here: HashSet<&str> = self.items.iter().map(|item| item.event_id.as_str()).collect();
        self.pictures.retain(|id, _| here.contains(id.as_str()));
        self.media.retain(|id, reel| reel.is_err() || here.contains(id.as_str()));
        if self.video.as_ref().is_some_and(|(id, _)| !here.contains(id.as_str())) {
            self.stop_video();
        }
        if self.laid_out > 0 {
            self.lay_out(self.laid_out)?;
            // Someone reading older messages stays where they are.
            if self.up > 0 {
                self.up += self.rows.len().saturating_sub(before);
            }
        }
        Ok(())
    }

    fn show(&mut self, room: String) -> Result<()> {
        if self.open.as_ref() != Some(&room) {
            self.stop_writing();
            self.unpick();
            self.up = 0;
            self.new_from = None;
            self.depth = CHAT_WINDOW;
            self.laid_out = 0;
            self.pictures.clear();
            self.stop_video();
            // What is gone for good is not asked for again.
            self.media.retain(|_, reel| matches!(reel, Err(why) if !why.contains("Try again")));
            self.load(&room)?;
            self.open = Some(room);
        }
        self.seen()
    }

    fn search(&mut self) -> Result<()> {
        // One letter matches nearly everything, but one Chinese or Japanese character is a word.
        let words = self.filter.trim();
        self.hits = if words.len() < 2 { Vec::new() } else { self.store.search(words, self.within.as_deref(), MOST_HITS)? };
        if self.typing && self.found.is_none() && self.matches().is_empty() && !self.hits.is_empty() {
            self.choose(Entry::Hit(0))?;
        }
        Ok(())
    }

    fn end_search(&mut self) {
        self.typing = false;
        self.filter.clear();
        self.hits.clear();
        self.within = None;
        self.look_up = false;
        self.list_top = 0;
    }

    fn choose(&mut self, entry: Entry) -> Result<()> {
        if self.found.take().is_some() {
            self.laid_out = 0;
        }
        match entry {
            Entry::Chat(index) => self.show(self.chats[index].room_id.clone()),
            Entry::Hit(index) => {
                let Hit { room_id, event_id, .. } = self.hits[index].clone();
                let depth = self.store.depth(&room_id, &event_id)? + 200;
                self.show(room_id.clone())?;
                if depth > self.depth {
                    self.depth = depth;
                    self.load(&room_id)?;
                }
                self.found = Some(event_id);
                self.laid_out = 0;
                self.jump = true;
                Ok(())
            }
        }
    }

    fn photos(&self) -> Vec<&str> {
        let can = |item: &&Item| match item.kind {
            Kind::Photo => item.open == OpenGate::OnRequest,
            Kind::Gif | Kind::Sticker => matches!(self.media.get(&item.event_id), Some(Ok(_))),
            _ => false,
        };
        self.items.iter().filter(can).map(|item| item.event_id.as_str()).collect()
    }

    fn open_photo(&mut self, id: String) {
        self.wide = None;
        let moves = self.items.iter().any(|item| item.event_id == id && matches!(item.kind, Kind::Gif | Kind::Sticker));
        self.full = if moves {
            // The one in the chat is all there is, and it goes on moving.
            None
        } else if id.starts_with("$demo/") {
            Some(Ok(Photo { image: crate::demo::hill(1600), bytes: Vec::new() }))
        } else if self.ask(&id, Ask::Photo(id.clone())) {
            None
        } else {
            Some(Err("Full size needs a live connection".to_string()))
        };
        self.remember_thumb(&id);
        self.viewing = Some(id);
    }

    /// The small preview is there while the rest is on its way.
    fn remember_thumb(&mut self, id: &str) {
        if let Some(item) = self.items.iter().find(|item| item.event_id == id) {
            let decode = || item.thumb.as_deref().and_then(|bytes| preview::decode_thumbnail(bytes).ok());
            self.pictures.entry(id.to_string()).or_insert_with(decode);
        }
    }

    fn close_photo(&mut self) {
        self.viewing = None;
        self.full = None;
        self.wide = None;
        self.turn += 1;
    }

    /// Keys while a photo fills the screen.
    fn photo_key(&mut self, key: Key) -> Result<()> {
        if self.wide_key(key) {
            return Ok(());
        }
        let by = match key {
            Key::Left | Key::Up | Key::Char('h' | 'k') => -1,
            Key::Right | Key::Down | Key::Char('l' | 'j') => 1,
            Key::Char('s') => {
                self.save_photo();
                return Ok(());
            }
            Key::Char('r') if self.can_reconnect() => {
                self.connect();
                return Ok(());
            }
            Key::Esc | Key::Enter | Key::Space | Key::Char('q' | 'o') => {
                self.close_photo();
                return self.seen();
            }
            _ => return Ok(()),
        };
        let photos = self.photos();
        let now = photos.iter().position(|id| Some(*id) == self.viewing.as_deref());
        let next = now.and_then(|now| now.checked_add_signed(by)).and_then(|next| photos.get(next)).map(|id| id.to_string());
        if let Some(id) = next {
            self.open_photo(id);
        }
        Ok(())
    }

    /// Writes the original file to Downloads. Nothing is ever saved without this key.
    fn save_photo(&mut self) {
        let item = self.items.iter().find(|item| Some(&item.event_id) == self.viewing.as_ref());
        if let Some(item) = item.filter(|item| matches!(item.kind, Kind::Video | Kind::Gif | Kind::Sticker)) {
            let (id, name) = (item.event_id.clone(), file_name(item));
            return self.download(id, Arrival::Save(name), "Downloading needs a live connection");
        }
        let Some(Ok(photo)) = &self.full else { return };
        if photo.bytes.is_empty() {
            self.status = "demo photos are not saved".to_string();
            return;
        }
        self.status = match save_new(&files::downloads(), &photo.bytes) {
            Ok(name) => format!("saved to Downloads as {}", one_line(&name)),
            Err(err) => format!("not saved: {err}"),
        };
    }

    /// The best version of the open photo there is so far.
    fn viewed(&self) -> Option<&RgbImage> {
        match &self.full {
            Some(Ok(photo)) => Some(&photo.image),
            _ => self.inline(self.viewing.as_ref()?),
        }
    }

    /// The best picture for a message in the chat: the playing video, the download, or the small preview.
    fn inline(&self, id: &str) -> Option<&RgbImage> {
        if id.starts_with("face:") {
            return self.face_images.get(id).map(|(_, image)| image);
        }
        if let Some((_, film)) = self.video.as_ref().filter(|(playing, _)| playing == id)
            && let Some(frame) = &film.frame
        {
            return Some(frame);
        }
        match self.media.get(id) {
            Some(Ok(reel)) => Some(reel.at(self.began.elapsed())),
            _ => self.pictures.get(id)?.as_ref(),
        }
    }

    /// Whether the window paints pictures at the screen's own resolution. Retro ones keep their big pixels.
    pub fn sharp(&self) -> bool {
        self.viewing.is_some() || self.shades().is_empty()
    }

    /// Whether a photo fills the screen.
    pub fn is_viewing(&self) -> bool {
        self.viewing.is_some()
    }

    /// A chat counts as read here when its newest line is in front of the person. WhatsApp is told only when the person turned that on.
    fn seen(&mut self) -> Result<()> {
        if self.pane != Pane::Thread || self.up > 0 || !self.looking || self.settings.is_some() || self.linking.is_some() {
            return Ok(());
        }
        let Some(chat) = self.chats.iter_mut().find(|chat| Some(&chat.room_id) == self.open.as_ref()) else {
            return Ok(());
        };
        if chat.unread > 0 {
            // The line stays until the chat is left, so it does not jump while someone reads.
            if self.new_from.is_none() {
                let mut theirs = self.items.iter().rev().filter(|item| !item.mine);
                self.new_from = theirs.nth(chat.unread as usize - 1).map(|item| item.event_id.clone());
                self.laid_out = 0;
            }
            if self.tells && Net::WhatsApp.owns(&chat.room_id) {
                let new = self.items.iter().rev().filter(|item| !item.mine).take((chat.unread as usize).min(MOST_TOLD));
                let messages: Vec<Value> = new.map(|item| json!({"id": item.event_id, "sender": item.sender})).collect();
                self.told += 1;
                self.untold.push(Untold { read: json!({"n": self.told, "chat": chat.room_id, "messages": messages}), asked: None, tries: 0 });
            }
            chat.unread = 0;
            self.store.mark_seen(&chat.room_id)?;
        }
        Ok(())
    }

    pub fn look(&mut self, looking: bool) -> Result<()> {
        self.looking = looking;
        // The end of a press may have gone to another window.
        self.selecting &= looking;
        self.seen()
    }

    /// Unread messages in chats that are not muted, for the Dock.
    pub fn unread(&self) -> i64 {
        self.chats.iter().filter(|chat| !self.muted.contains(&chat.room_id)).map(|chat| chat.unread).sum()
    }

    /// Marks the open chat unseen and leaves it, so opening it is what clears the badge. The network is not told.
    fn unsee(&mut self) -> Result<()> {
        let Some(room) = self.open.clone() else {
            self.status = "open a chat first".to_string();
            return Ok(());
        };
        if !self.store.mark_unseen(&room)? {
            self.status = "nothing to mark unseen".to_string();
            return Ok(());
        }
        self.pane = Pane::List;
        self.reload()?;
        self.status = "marked unseen".to_string();
        Ok(())
    }

    pub fn set_status(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    /// Whether a message came while the person was elsewhere. Asking clears it.
    pub fn nudged(&mut self) -> bool {
        std::mem::take(&mut self.nudge)
    }

    fn write(&mut self, reply: Option<String>) {
        let Some(room) = self.open.clone() else { return };
        let text = self.drafts.remove(&room).unwrap_or_default();
        self.unpick();
        self.compose = Some(Compose { room, text: text.into(), reply, edit: None, fresh: false, secret: None, file: None, path: None });
    }

    fn stop_writing(&mut self) {
        if let Some(compose) = self.compose.take() {
            if compose.edit.is_some() {
                return;
            }
            let text = compose.path.unwrap_or(compose.text);
            if !text.trim().is_empty() {
                self.drafts.insert(compose.room, text.into());
            }
        }
    }

    /// Text that arrives at once. A line break in it never sends.
    pub fn paste(&mut self, text: &str) {
        if self.settings.is_some() || self.linking.is_some() {
            return;
        }
        let text: String = text.replace("\r\n", "\n").replace('\r', "\n").split('\n').map(|line| printable(&line.replace('\t', " "))).collect::<Vec<_>>().join("\n");
        // A copied picture has no text, and must not delete what is selected.
        if text.is_empty() {
            return;
        }
        if let Some(compose) = &mut self.compose {
            compose.text.insert(&text);
        } else if self.typing {
            self.filter.push_str(&one_line(&text));
            self.look_up = true;
        }
    }

    /// A file dropped on the window. It still has to be confirmed.
    pub fn drop_file(&mut self, path: &std::path::Path) {
        if self.settings.is_some() || self.linking.is_some() {
            return;
        }
        if self.compose.as_ref().is_some_and(|compose| compose.edit.is_some() || compose.fresh) {
            self.status = "the first message, and an edit, are only words".to_string();
            return;
        }
        if self.compose.is_none() && self.open.is_some() && self.viewing.is_none() {
            self.pane = Pane::Thread;
            self.write(None);
        }
        if let Some(compose) = &mut self.compose {
            attach(compose, path, &mut self.status);
        }
    }

    fn write_key(&mut self, key: Key, mods: Mods) -> Result<()> {
        if self.edit_key(key, mods)? {
            return Ok(());
        }
        let Some(compose) = &mut self.compose else { return Ok(()) };
        match key {
            Key::Enter if mods.alt => compose.text.insert("\n"),
            Key::Enter if compose.path.is_some() => {
                let typed = std::mem::replace(&mut compose.text, compose.path.take().unwrap_or_default());
                if !typed.trim().is_empty() {
                    attach(compose, &files::typed_path(&typed), &mut self.status);
                }
            }
            Key::Enter => {
                if compose.file.is_none() && compose.text.trim().is_empty() {
                    return Ok(());
                }
                return self.send_written();
            }
            Key::Esc if compose.path.is_some() => {
                compose.text = compose.path.take().unwrap_or_default();
            }
            Key::Esc => self.stop_writing(),
            Key::Tab if compose.edit.is_some() || compose.fresh => {}
            Key::Tab if compose.path.is_none() => {
                compose.path = Some(std::mem::take(&mut compose.text));
            }
            Key::PageUp | Key::Up => return self.scroll(WHEEL),
            Key::PageDown | Key::Down => return self.scroll(-WHEEL),
            Key::Space => compose.text.type_in(" "),
            Key::Char(c) => {
                let letter = printable(c.encode_utf8(&mut [0; 4]));
                if !letter.is_empty() {
                    compose.text.type_in(&letter);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Keys that move the cursor, select, or delete, as in any Mac text field. A terminal keeps
    /// Command for itself, so Control does the same there. Returns whether `key` was one.
    fn edit_key(&mut self, key: Key, mods: Mods) -> Result<bool> {
        let width = self.sheet.width;
        let Some(text) = self.compose.as_mut().map(|compose| &mut compose.text) else { return Ok(false) };
        let many = edit::rows(text, width).len() > 1;
        let step = match (key, mods.logo, mods.ctrl, mods.alt) {
            (Key::Char('z' | 'Z'), true, false, false) if mods.shift => {
                text.redo();
                return Ok(true);
            }
            (Key::Char('y'), false, true, false) => {
                text.redo();
                return Ok(true);
            }
            (Key::Char('z'), true, false, false) | (Key::Char('z'), false, true, false) => {
                text.undo();
                return Ok(true);
            }
            (Key::Char('a'), true, false, false) => {
                text.select_all();
                return Ok(true);
            }
            (Key::Char(c @ ('c' | 'x')), true, false, false) => {
                if let Some(words) = text.selected() {
                    match files::copy(words) {
                        Ok(()) if c == 'x' => text.insert(""),
                        Ok(()) => {}
                        Err(err) => self.status = err.to_string(),
                    }
                }
                return Ok(true);
            }
            (Key::Backspace, false, false, false) => return Ok(erase(text, Step::Left)),
            (Key::Delete, false, false, false) | (Key::Char('d'), false, true, false) => return Ok(erase(text, Step::Right)),
            (Key::Backspace, false, false, true) | (Key::Char('w'), false, true, false) => return Ok(erase(text, Step::WordLeft)),
            (Key::Delete | Key::Char('d'), false, false, true) => return Ok(erase(text, Step::WordRight)),
            (Key::Backspace, true, false, false) | (Key::Char('u'), false, true, false) => return Ok(erase(text, Step::LineStart(width))),
            (Key::Delete, true, false, false) | (Key::Char('k'), false, true, false) => return Ok(erase(text, Step::LineEnd(width))),
            (Key::Left, false, false, false) => Step::Left,
            (Key::Right, false, false, false) => Step::Right,
            // Option with an arrow, as Terminal sends it.
            (Key::Left | Key::Char('b'), false, false, true) => Step::WordLeft,
            (Key::Right | Key::Char('f'), false, false, true) => Step::WordRight,
            (Key::Left, true, false, false) | (Key::Char('a'), false, true, false) => Step::LineStart(width),
            (Key::Right, true, false, false) | (Key::Char('e'), false, true, false) => Step::LineEnd(width),
            (Key::Home, false, false, false) | (Key::Up, true, false, false) => Step::Start,
            (Key::End, false, false, false) | (Key::Down, true, false, false) => Step::End,
            // On one line, these scroll the chat.
            (Key::Up, false, false, false) if many || mods.shift => Step::Up(width),
            (Key::Down, false, false, false) if many || mods.shift => Step::Down(width),
            _ => return Ok(false),
        };
        text.go(step, mods.shift);
        Ok(true)
    }

    /// Where in the text a cell of the writing lines is. Above or below them is one line further.
    /// A selection takes all of a line, where the cursor alone stops before its last letter.
    fn spot(&self, x: u16, y: u16, select: bool) -> Option<usize> {
        let text = &self.compose.as_ref()?.text;
        let area = self.sheet.area;
        let rows = edit::rows(text, self.sheet.width);
        let row = if y < area.y { self.sheet.top.saturating_sub(1) } else { self.sheet.top + usize::from((y - area.y).min(area.height)) };
        // Below the last line is the end.
        let Some(row) = rows.get(row) else { return Some(text.len()) };
        let x = usize::from(x.saturating_sub(area.x));
        let cells = cells(&text[row.clone()]);
        if let Some((piece, _, _)) = cells.iter().find(|(_, from, wide)| (*from..from + wide).contains(&x)) {
            return Some(row.start + piece.start);
        }
        // Past the end of a wrapped line is before the space it wrapped at.
        let wrapped = !select && rows.iter().any(|next| next.start == row.end && next.start > row.start);
        Some(if wrapped { row.start + text[row.clone()].grapheme_indices(true).next_back().map_or(0, |(at, _)| at) } else { row.end })
    }

    /// A press in the writing lines. Two pick a word, three a paragraph. Shift selects up to here.
    fn press_text(&mut self, x: u16, y: u16, shift: bool) {
        let Some(at) = self.spot(x, y, shift) else { return };
        let Some(compose) = &mut self.compose else { return };
        let again = self.tapped.filter(|(spot, when, _)| *spot == (x, y) && when.elapsed() < DOUBLE).map_or(0, |(_, _, times)| times % 3);
        self.tapped = Some(((x, y), Instant::now(), again + 1));
        self.selecting = again == 0;
        match again {
            0 => compose.text.put(at, shift),
            1 => compose.text.select(compose.text.word(at)),
            _ => compose.text.select(compose.text.paragraph(at)),
        }
    }

    /// The pointer moved. While a press in the writing lines is held, that selects. Returns whether it did.
    pub fn drag(&mut self, x: u16, y: u16) -> bool {
        if !self.selecting || self.sheet.area.is_empty() {
            return false;
        }
        if let Some(at) = self.spot(x, y, true)
            && let Some(compose) = &mut self.compose
            && compose.text.at() != at
        {
            compose.text.put(at, true);
            return true;
        }
        false
    }

    pub fn release(&mut self) {
        self.selecting = false;
    }

    /// Opening a chat is the start of a message, unless an old draft is there: a second enter would send that.
    fn start_writing(&mut self) {
        let draft = self.open.as_ref().is_some_and(|room| self.drafts.contains_key(room));
        let live = self.open.as_ref().is_some_and(|room| self.links.iter().any(|link| link.live && link.net.owns(room)) || room.starts_with("!demo/"));
        if self.ready && live && !draft && self.stuck().is_none() && self.compose.is_none() && self.found.is_none() {
            self.write(None);
        }
    }

    /// Whether a message was started and nothing is in it yet.
    fn blank(&self) -> bool {
        self.compose.as_ref().is_some_and(|compose| compose.text.is_empty() && compose.file.is_none() && compose.path.is_none() && compose.reply.is_none() && compose.edit.is_none() && !compose.fresh)
    }

    /// For a person, not a script: reads the choices that change how keys work.
    pub fn greet(&mut self) -> Result<()> {
        self.ready = self.setting("ready")?.as_deref() != Some("no");
        Ok(())
    }

    fn fold(&mut self) -> Result<()> {
        self.folded = !self.folded;
        self.store.set("folded", if self.folded { "yes" } else { "no" })?;
        if self.folded && self.open.is_some() {
            self.pane = Pane::Thread;
        }
        self.status = if self.folded { "chat list folded" } else { "chat list open" }.to_string();
        self.seen()
    }

    fn send_written(&mut self) -> Result<()> {
        let Some(compose) = self.compose.take() else { return Ok(()) };
        if compose.edit.is_some() {
            return self.send_edit(compose);
        }
        if compose.fresh {
            return self.send_fresh(compose);
        }
        let mut message = json!({"text": compose.text.as_str()});
        if let Some(item) = self.items.iter().find(|item| Some(&item.event_id) == compose.reply.as_ref()) {
            message["reply"] = target(item);
        }
        if let Some(file) = compose.file {
            message["file"] = file.body;
        }
        self.up = 0;
        // Ready for the next one. If this fails, its words come back here.
        self.write(None);
        self.send(&compose.room, message, compose.text.into())
    }

    /// Sends the first message of a chat. A failure puts the composer back with the same choice.
    fn send_fresh(&mut self, compose: Compose) -> Result<()> {
        let room = compose.room.clone();
        let words = compose.text.to_string();
        let mut message = json!({"text": words, "new": true});
        if let Some(secret) = compose.secret {
            message["secret"] = json!(secret);
        }
        self.sent += 1;
        message["n"] = json!(self.sent);
        message["chat"] = json!(&room);
        message["timer"] = json!(self.store.timer(&room)?);
        self.up = 0;
        if self.links.iter().any(|link| link.live && link.net.owns(&room)) && self.ask(&room, Ask::Send(message)) {
            self.hold(self.sent, &room, words.clone(), None, (None, None));
            self.begun = Some((self.sent, compose));
            self.sending.insert(self.sent, (room, words, None));
            self.status = "sending".to_string();
        } else {
            self.compose = Some(compose);
            self.status = "Not sent: offline".to_string();
        }
        Ok(())
    }

    /// Sends new words for a message of yours. A failure puts the composer back, not a new draft.
    fn send_edit(&mut self, compose: Compose) -> Result<()> {
        let Some(id) = compose.edit.clone() else { return Ok(()) };
        let room = compose.room.clone();
        let words = compose.text.to_string();
        let Some(item) = self.items.iter().find(|item| item.event_id == id && item.mine && item.kind == Kind::Text) else {
            self.status = "you can only edit your own messages".to_string();
            return Ok(());
        };
        let mut message = json!({"edit": target(item), "text": words});
        self.sent += 1;
        message["n"] = json!(self.sent);
        message["chat"] = json!(&room);
        message["timer"] = json!(self.store.timer(&room)?);
        self.up = 0;
        if room.starts_with("!demo/") {
            self.store.import_bridge(&json!({"events": [crate::demo::echo(&message, now_ms())]}))?;
            self.status = "sent, in the demo only".to_string();
            return self.reload();
        }
        if self.links.iter().any(|link| link.live && link.net.owns(&room)) && self.ask(&room, Ask::Send(message)) {
            self.hold(self.sent, &room, words.clone(), Some(id.clone()), (None, None));
            self.sending.insert(self.sent, (room, words, Some(id)));
            self.status = "sending".to_string();
        } else {
            self.compose = Some(compose);
            self.status = "Not sent: offline".to_string();
        }
        Ok(())
    }

    /// Remembers a message the log does not have yet. `about` is the message it answers and what is attached.
    /// With no words and no file, it is a reaction or a delete.
    fn hold(&mut self, n: u64, room: &str, words: String, edit: Option<String>, about: (Option<String>, Option<String>)) {
        let (reply, file) = about;
        if words.trim().is_empty() && file.is_none() {
            return;
        }
        let tip = self.store.chat(room).ok().and_then(|items| items.into_iter().rev().find(|item| item.mine).map(|item| item.event_id));
        self.pending.push(Pending { n, state: Icon::Sending, reply, file, room: room.to_string(), words, edit, tip });
    }

    /// Drops a pending line once the log shows those words.
    fn settle(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        self.pending = pending.into_iter().filter(|pending| !self.landed(pending)).collect();
    }

    fn landed(&self, pending: &Pending) -> bool {
        // A file has no words to know it by. The bridge says when it went.
        if pending.state == Icon::Failed || pending.file.is_some() {
            return false;
        }
        let Ok(items) = self.store.chat(&pending.room) else { return false };
        if let Some(id) = &pending.edit {
            return items.iter().any(|item| &item.event_id == id && item.blurb() == pending.words);
        }
        items.iter().rev().find(|item| item.mine).is_some_and(|item| pending.tip.as_deref() != Some(item.event_id.as_str()) && item.blurb() == pending.words)
    }

    /// Hands one confirmed message to the bridge. `words` come back as a draft if it fails.
    fn send(&mut self, room: &str, mut message: Value, words: String) -> Result<()> {
        self.sent += 1;
        message["n"] = json!(self.sent);
        message["chat"] = json!(room);
        message["timer"] = json!(self.store.timer(room)?);
        if room.starts_with("!demo/") {
            self.store.import_bridge(&json!({"events": [crate::demo::echo(&message, now_ms())]}))?;
            self.status = "sent, in the demo only".to_string();
            return self.reload();
        }
        let file = &message["file"];
        let name = if file["voice"] == true { Some("voice message") } else if file["image"] == true { Some("photo") } else { file["name"].as_str() };
        let about = (message["reply"]["id"].as_str().map(str::to_string), name.map(str::to_string));
        if self.links.iter().any(|link| link.live && link.net.owns(room)) && self.ask(room, Ask::Send(message)) {
            self.hold(self.sent, room, words.clone(), None, about);
            self.sending.insert(self.sent, (room.to_string(), words, None));
            self.status = "sending".to_string();
        } else {
            give_back(&mut self.drafts, &mut self.compose, room.to_string(), words);
            self.status = "Not sent: offline".to_string();
        }
        Ok(())
    }

    /// A test recording. The microphone is not opened.
    #[cfg(test)]
    fn supply_voice(&mut self, bytes: Vec<u8>, seconds: u32) {
        self.supplied = Some((bytes, seconds));
    }

    fn begin_voice(&mut self) -> Result<()> {
        if let Some((bytes, seconds)) = self.supplied.take() {
            return self.voice_ready(bytes, seconds);
        }
        match voice::Recording::start() {
            Ok(recording) => {
                self.recording = Some(recording);
                self.status = "recording. v ends, esc drops it".to_string();
            }
            Err(err) => self.status = err.to_string(),
        }
        Ok(())
    }

    fn record_key(&mut self, key: Key) -> Result<()> {
        match key {
            Key::Esc => {
                self.recording = None;
                self.status = "dropped".to_string();
            }
            Key::Char('v') | Key::Enter => {
                let Some(recording) = self.recording.take() else { return Ok(()) };
                match recording.stop() {
                    Ok((bytes, seconds)) => self.voice_ready(bytes, seconds)?,
                    Err(err) => self.status = err.to_string(),
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn voice_ready(&mut self, bytes: Vec<u8>, seconds: u32) -> Result<()> {
        let Some(room) = self.open.clone() else { return Ok(()) };
        match files::voice(&bytes, seconds) {
            Ok(file) => {
                self.compose = Some(Compose {
                    room,
                    text: Editor::default(),
                    reply: None,
                    edit: None,
                    fresh: false,
                    secret: None,
                    file: Some(file),
                    path: None,
                });
                self.pane = Pane::Thread;
            }
            Err(err) => self.status = err.to_string(),
        }
        Ok(())
    }

    fn pin_key(&mut self, key: Key) -> Result<()> {
        if self.history_pin.is_none() {
            return Ok(());
        }
        match key {
            Key::Esc => {
                self.history_pin = None;
                self.pin_later = true;
                self.store.set("history-pin", "later")?;
                self.status = "Encrypted chats stay empty.".to_string();
            }
            Key::Char(c) if c.is_ascii_digit() => {
                if self.history_pin.as_ref().is_some_and(|text| text.len() < 6) {
                    self.history_pin.as_mut().unwrap().push(c);
                }
                self.show_pin();
            }
            Key::Backspace => {
                self.history_pin.as_mut().unwrap().pop();
                self.show_pin();
            }
            Key::Enter if self.history_pin.as_ref().is_some_and(|text| text.len() == 6) => {
                let pin = self.history_pin.take().unwrap_or_default();
                self.status = "Opening encrypted history. One try.".to_string();
                let link = &self.links[Net::Messenger as usize];
                let sent = link.live && link.asks.as_ref().is_some_and(|asks| asks.send(Ask::Pin(pin)).is_ok());
                if !sent {
                    self.status = "Messenger is not live".to_string();
                }
            }
            Key::Enter => self.status = "The PIN is six digits.".to_string(),
            _ => {}
        }
        Ok(())
    }

    fn show_pin(&mut self) {
        let marks = "·".repeat(self.history_pin.as_ref().map_or(0, String::len));
        self.status = format!("PIN {marks}   enter opens history, esc skips");
    }

    fn begin_key(&mut self, key: Key) -> Result<()> {
        if key == Key::Esc {
            self.beginning = None;
            return Ok(());
        }
        match self.beginning.take() {
            Some(Beginning::Pick) => {
                if let Some(Net::Telegram) = if let Key::Char(c) = key { Net::numbered(c) } else { None } {
                    self.status = "Start new Telegram chats on your phone for now".to_string();
                } else if let Some(net) = if let Key::Char(c) = key { Net::numbered(c) } else { None }
                    && self.links[net as usize].live
                {
                    self.beginning = Some(Beginning::Who { net, text: String::new() });
                    return Ok(());
                }
                self.beginning = Some(Beginning::Pick);
            }
            Some(Beginning::Who { net, mut text }) => {
                match key {
                    Key::Char('m') if net == Net::WhatsApp && text.is_empty() => {
                        let room = META_AI.to_string();
                        if self.chats.iter().any(|chat| chat.room_id == room) {
                            self.beginning = None;
                            self.show(room)?;
                            self.pane = Pane::Thread;
                            return Ok(());
                        }
                        return self.open_fresh(room, None);
                    }
                    Key::Char(c) if c.is_ascii_digit() || (c == '+' && net == Net::WhatsApp && text.is_empty()) => {
                        if text.len() < 20 {
                            text.push(c);
                        }
                    }
                    Key::Backspace => {
                        text.pop();
                    }
                    Key::Enter => {
                        if let Some(room) = room_of(net, &text) {
                            if self.chats.iter().any(|chat| chat.room_id == room) {
                                self.show(room)?;
                                self.pane = Pane::Thread;
                                return Ok(());
                            }
                            if net == Net::Messenger {
                                self.beginning = Some(Beginning::Way { who: room });
                                return Ok(());
                            }
                            return self.open_fresh(room, None);
                        }
                        self.status = "type the number, at least 8 digits".to_string();
                    }
                    _ => {}
                }
                self.beginning = Some(Beginning::Who { net, text });
            }
            Some(Beginning::Way { who }) => match key {
                Key::Char('y' | 'Y') => return self.open_fresh(who, Some(true)),
                Key::Char('n' | 'N') => return self.open_fresh(who, Some(false)),
                _ => self.beginning = Some(Beginning::Way { who }),
            },
            None => {}
        }
        Ok(())
    }

    fn open_people(&mut self) -> Result<()> {
        self.rest();
        let list = self.store.people()?;
        let at = self.open.as_ref().and_then(|room| list.iter().position(|person| &person.room_id == room)).unwrap_or(0);
        self.people = Some(People {
            all: list.clone(),
            list,
            filter: String::new(),
            typing: false,
            note: None,
            joining: None,
            shared: None,
            spots: Vec::new(),
            at,
            top: 0,
            card: false,
            wide: true,
            rows: Vec::new(),
        });
        Ok(())
    }

    fn people_key(&mut self, key: Key) -> Result<()> {
        let Some(people) = self.people.as_mut() else { return Ok(()) };
        let last = people.list.len().saturating_sub(1);
        if people.typing {
            match key {
                Key::Char(c) => people.filter.push(c),
                Key::Backspace => drop(people.filter.pop()),
                Key::Esc => {
                    people.filter.clear();
                    people.typing = false;
                }
                Key::Enter | Key::Down => people.typing = false,
                _ => return Ok(()),
            }
            people.refilter();
            return Ok(());
        }
        if let Some(main) = people.joining.clone() {
            match key {
                Key::Enter => {
                    people.joining = None;
                    let Some(chosen) = people.list.get(people.at).map(|person| person.room_id.clone()) else { return Ok(()) };
                    if chosen == main {
                        self.status = "pick someone else to join".to_string();
                        people.joining = Some(main);
                        return Ok(());
                    }
                    return self.join_people(&chosen, &main);
                }
                Key::Esc => {
                    people.joining = None;
                    self.status = String::new();
                    return Ok(());
                }
                _ => {}
            }
        }
        match key {
            Key::Char('/') => {
                people.typing = true;
                people.card = false;
            }
            Key::Char('m') => {
                let Some(person) = people.list.get(people.at) else { return Ok(()) };
                people.joining = Some(person.room_id.clone());
                people.card = false;
                self.status = format!("who else is {}? pick them and press enter", one_line(&person.name));
            }
            Key::Char('n') => {
                let Some(person) = people.list.get(people.at) else { return Ok(()) };
                people.note = Some(person.note.clone());
                if !people.wide {
                    people.card = true;
                }
            }
            Key::Esc if !people.filter.is_empty() && !people.card => {
                people.filter.clear();
                people.refilter();
            }
            Key::Up | Key::Char('k') => people.at = people.at.saturating_sub(1),
            Key::Down | Key::Char('j') => people.at = (people.at + 1).min(last),
            Key::Enter if !people.wide && !people.card && !people.list.is_empty() => people.card = true,
            Key::Enter | Key::Char('o') => return self.open_person(),
            Key::Char('c') => {
                let Some(person) = people.list.get(people.at) else { return Ok(()) };
                let phone = person.everyone().map(|one| one.phone.as_str()).find(|phone| !phone.is_empty());
                if let Some(phone) = phone {
                    files::copy(phone)?;
                    self.status = "copied the number".to_string();
                } else {
                    self.status = "WhatsApp did not give a number for this person".to_string();
                }
            }
            Key::Esc if people.card && !people.wide => people.card = false,
            Key::Esc | Key::Char('P') => {
                self.people = None;
                self.rest();
            }
            _ => {}
        }
        Ok(())
    }

    /// Puts `room` on `main`'s card and keeps that card chosen.
    fn join_people(&mut self, room: &str, main: &str) -> Result<()> {
        self.store.join(room, main)?;
        let Some(people) = self.people.as_mut() else { return Ok(()) };
        people.all = self.store.people()?;
        people.refilter();
        let card = people.list.iter().position(|person| person.everyone().any(|one| one.room_id == main));
        people.at = card.unwrap_or(people.at);
        people.shared = None;
        self.status = "joined. one card now".to_string();
        Ok(())
    }

    /// Keys while a note is being written. Enter keeps it, alt enter starts a new line, esc drops the change.
    fn note_key(&mut self, key: Key, mods: Mods) -> Result<()> {
        let Some(people) = self.people.as_mut() else { return Ok(()) };
        let Some(text) = people.note.as_mut() else { return Ok(()) };
        let mut add = |more: &str| {
            let room = crate::store::MOST_NOTE.saturating_sub(text.chars().count());
            text.extend(more.chars().filter(|c| *c == '\n' || !c.is_control()).take(room));
        };
        match key {
            Key::Char('v') if mods.logo => add(&files::pasted()?.replace("\r\n", "\n")),
            _ if mods.ctrl || mods.logo => {}
            Key::Enter if mods.alt => add("\n"),
            Key::Enter => {
                let text = people.note.take().unwrap_or_default();
                let Some(room) = people.list.get(people.at).map(|person| person.room_id.clone()) else { return Ok(()) };
                self.store.set_note(&room, &text)?;
                people.all = self.store.people()?;
                people.refilter();
                self.status = if text.trim().is_empty() { "note removed" } else { "note saved, only on this Mac" }.to_string();
            }
            Key::Esc => people.note = None,
            Key::Backspace => drop(text.pop()),
            Key::Space => add(" "),
            Key::Char(c) => add(&c.to_string()),
            _ => {}
        }
        Ok(())
    }

    fn people_click(&mut self, x: u16, y: u16) -> Result<()> {
        if let Some(key) = self.buttons.iter().find(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|(spot, _)| spot.key) {
            return self.key(key, Mods::default()).map(drop);
        }
        let Some(people) = self.people.as_mut() else { return Ok(()) };
        if let Some(target) = people.spots.iter().find(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|(_, target)| target.clone()) {
            match target {
                Target::Chat(room) => {
                    self.people = None;
                    self.show(room)?;
                    self.pane = Pane::Thread;
                }
                Target::Link(link) => {
                    links::open(&link)?;
                    self.status = "opened in your browser".to_string();
                }
                Target::Join(room) => {
                    let Some(main) = people.list.get(people.at).map(|person| person.room_id.clone()) else { return Ok(()) };
                    return self.join_people(&room, &main);
                }
                Target::Separate(room) => {
                    self.store.separate(&room)?;
                    people.all = self.store.people()?;
                    people.refilter();
                    self.status = "separated. they have their own card again".to_string();
                }
            }
            return Ok(());
        }
        if people.wide && x >= LIST_W {
            return Ok(());
        }
        if let Some(&(_, index)) = people.rows.iter().find(|(top, _)| (*top..top + 2).contains(&y)) {
            if index == people.at {
                return self.people_key(Key::Enter);
            }
            people.at = index;
        }
        Ok(())
    }

    fn open_person(&mut self) -> Result<()> {
        let Some(person) = self.people.as_ref().and_then(|people| people.list.get(people.at)).cloned() else { return Ok(()) };
        self.people = None;
        if self.chats.iter().any(|chat| chat.room_id == person.room_id) {
            self.show(person.room_id)?;
            self.pane = Pane::Thread;
            return Ok(());
        }
        self.open_fresh(person.room_id, None)
    }

    /// Asks for the pictures of the people on screen, once each, when the last look is a week old.
    fn ask_faces(&mut self) {
        let Some(people) = self.people.as_ref().filter(|_| self.links[Net::WhatsApp as usize].live) else { return };
        let week_ago = now_ms() / 1000 - 7 * 24 * 60 * 60;
        let shown = people.rows.iter().map(|&(_, index)| index).chain(Some(people.at));
        let mut wanted: Vec<(String, String)> = shown
            .filter_map(|index| people.list.get(index))
            .flat_map(Person::everyone)
            .filter(|person| Net::WhatsApp.owns(&person.room_id) && (person.checked < week_ago || person.levels.len() == 256))
            .filter(|person| self.faced.get(&person.room_id).is_none_or(|asked| asked.elapsed() >= FACE_AGAIN))
            // A face kept at 16 by 16 is fetched again at the size kept now.
            .map(|person| (person.room_id.clone(), if person.levels.len() == 256 { String::new() } else { person.picture.clone() }))
            .collect();
        wanted.sort();
        wanted.dedup();
        for (room, picture) in wanted {
            if self.ask(&room, Ask::Face(json!({"id": room, "picture": picture}))) {
                self.faced.insert(room, Instant::now());
            }
        }
    }

    fn draw_people(&mut self, buf: &mut Buffer, area: Rect) {
        let look = self.theme();
        let Some(mut people) = self.people.take() else { return };
        people.wide = area.width >= TWO_PANES;
        let (list, card) = if people.wide {
            for y in area.top()..area.bottom() {
                put(buf, LIST_W, y, "│", 1, Style::new().fg(look.rule));
            }
            (Rect { width: LIST_W, ..area }, Rect { x: LIST_W + 1, width: area.width - LIST_W - 1, ..area })
        } else if people.card {
            (Rect::ZERO, area)
        } else {
            (area, Rect::ZERO)
        };
        people.rows.clear();
        people.spots.clear();
        if !list.is_empty() {
            let back = "< chats";
            put(buf, list.x, list.y, back, back.len(), Style::new().fg(look.dim));
            self.buttons.push((Choice { x: list.x, y: list.y, w: back.len() as u16, key: Key::Esc }, None));
            let title = " people ";
            let title_x = list.x + back.len() as u16 + 1;
            put(buf, title_x, list.y, title, title.len(), Style::new().fg(look.on_accent).bg(look.accent).add_modifier(Modifier::BOLD));
            let after = title_x + title.len() as u16 + 1;
            let room = usize::from(list.right().saturating_sub(after));
            if people.typing || !people.filter.is_empty() {
                let shown = format!("/{}{}", one_line(&people.filter), if people.typing { "_" } else { "" });
                put(buf, after, list.y, &cut(&shown, room), room, Style::new().fg(look.accent));
            } else {
                let count = people.list.len().to_string();
                put(buf, after, list.y, &count, room, Style::new().fg(look.dim));
                let find = "/ find";
                if usize::from(after) + count.len() + 2 + find.len() <= usize::from(list.right()) {
                    let find_x = list.right() - find.len() as u16 - 1;
                    put(buf, find_x, list.y, find, find.len(), Style::new().fg(look.dim));
                    self.buttons.push((Choice { x: find_x, y: list.y, w: find.len() as u16, key: Key::Char('/') }, None));
                }
            }
            let rows = Rect { y: list.y + 2, height: list.height.saturating_sub(2), ..list };
            if people.list.is_empty() && !people.all.is_empty() {
                put(buf, rows.x + 1, rows.y, "no one matches", usize::from(rows.width) - 1, Style::new().fg(look.dim));
            } else if people.list.is_empty() {
                for (y, line) in (rows.y..rows.bottom()).zip(["no people yet", "", "they come from your", "WhatsApp contacts"]) {
                    put(buf, rows.x + 1, y, line, usize::from(rows.width) - 1, Style::new().fg(look.dim));
                }
            }
            let fits = usize::from(rows.height / 2).max(1);
            people.top = people.top.clamp((people.at + 1).saturating_sub(fits), people.at);
            for (slot, (index, person)) in people.list.iter().enumerate().skip(people.top).take(fits).enumerate() {
                let y = rows.y + slot as u16 * 2;
                let chosen = index == people.at;
                if chosen {
                    buf.set_style(Rect { y, height: 2.min(rows.bottom() - y), ..rows }, Style::new().bg(look.lift));
                    for y in y..(y + 2).min(rows.bottom()) {
                        put(buf, rows.x, y, "▌", 1, Style::new().fg(look.accent));
                    }
                }
                let face = if self.covered() { "" } else { person.face() };
                people::draw(buf, (rows.x + 2, y), (4, 2.min(rows.bottom() - y)), look, &person.room_id, face);
                self.place_face(&person.room_id, face, (rows.x + 2, y), (4, 2), rows);
                let room = usize::from(rows.width.saturating_sub(8));
                let style = if chosen { Style::new().fg(look.text).add_modifier(Modifier::BOLD) } else { Style::new().fg(look.text) };
                put(buf, rows.x + 7, y, &cut(&one_line(&person.name), room), room, style);
                if y + 1 < rows.bottom() {
                    let detail = person.everyone().map(|one| if one.phone.is_empty() { one.handle.as_str() } else { one.phone.as_str() }).find(|detail| !detail.is_empty()).unwrap_or("");
                    let under = if self.covered() { hidden(detail.width()) } else { detail.to_string() };
                    put(buf, rows.x + 7, y + 1, &under, room, Style::new().fg(look.dim));
                }
                people.rows.push((y, index));
            }
        }
        if let Some(person) = people.list.get(people.at).filter(|_| card.width >= 24 && card.height >= 10) {
            if people.shared.as_ref().is_none_or(|(room, _)| room != &person.room_id) {
                let shared = self.store.shared(&person.room_id, 4).unwrap_or_default();
                people.shared = Some((person.room_id.clone(), shared));
            }
            let below = self.draw_card(buf, card, person, people.wide);
            let below = self.draw_note(buf, card, below, person, people.note.as_deref());
            // Someone with the same name on another network may be the same person.
            let name = person.name.to_lowercase();
            let maybe: Vec<&Person> = people
                .all
                .iter()
                .filter(|other| other.name.to_lowercase() == name && !person.everyone().any(|one| one.room_id == other.room_id))
                .filter(|other| other.everyone().all(|one| !person.everyone().any(|mine| Net::ALL.into_iter().any(|net| net.owns(&one.room_id) && net.owns(&mine.room_id)))))
                .collect();
            let (below, mut spots) = self.draw_also(buf, card, below, person, &maybe);
            if let Some((_, shared)) = &people.shared {
                spots.extend(self.draw_shared(buf, card, below, shared));
            }
            people.spots = spots;
        }
        self.people = Some(people);
    }

    /// In the window and the panel, a photo is painted as an image over its cells, as sharp as it was kept.
    fn place_face(&mut self, room_id: &str, levels: &str, (x, y): (u16, u16), (cols, rows): (u16, u16), clip: Rect) {
        if !VISUAL.get() || !crate::store::is_face(levels) {
            return;
        }
        let id = format!("face:{room_id}");
        let look = self.theme();
        let stamp = format!("{}:{levels}", look.name);
        if self.face_images.get(&id).is_none_or(|(made, _)| *made != stamp) {
            let Some(image) = people::image(look, room_id, levels) else { return };
            self.face_images.insert(id.clone(), (stamp, image));
        }
        self.placed.push(Placed { event_id: id, x, top: i32::from(y), cols, rows, clip, play: false });
    }

    /// The person's other networks, each with a way to separate them, and people who may be them.
    fn draw_also(&mut self, buf: &mut Buffer, area: Rect, y: u16, person: &Person, maybe: &[&Person]) -> (u16, Vec<(Choice, Target)>) {
        let look = self.theme();
        let (x, room) = (area.x + 2, usize::from(area.width.saturating_sub(4)));
        let mut spots = Vec::new();
        let mut at = y;
        let net_of = |id: &str| Net::ALL.into_iter().find(|net| net.owns(id)).map_or("", Net::name);
        let mut row = |buf: &mut Buffer, one: &Person, action: &str, target: Target, at: &mut u16| {
            if *at >= area.bottom() {
                return;
            }
            let detail = if one.handle.is_empty() { one.name.clone() } else { format!("{}  {}", one.name, one.handle) };
            let text = format!("{:<11}{}", net_of(&one.room_id), one_line(&detail));
            let width = room.saturating_sub(action.len() + 2);
            let shown = cut(&text, width);
            put(buf, x, *at, &shown, width, Style::new().fg(look.text));
            spots.push((Choice { x, y: *at, w: shown.width() as u16, key: Key::Enter }, Target::Chat(one.room_id.clone())));
            let action_x = x + width as u16 + 2;
            put(buf, action_x, *at, action, action.len(), Style::new().fg(look.dim));
            spots.push((Choice { x: action_x, y: *at, w: action.len() as u16, key: Key::Enter }, target));
            *at += 1;
        };
        if !person.also.is_empty() && at < area.bottom() {
            put(buf, x, at, "also", room, Style::new().fg(look.dim));
            at += 1;
            for one in &person.also {
                row(buf, one, "separate", Target::Separate(one.room_id.clone()), &mut at);
            }
            at += 1;
        }
        if !maybe.is_empty() && at < area.bottom() {
            put(buf, x, at, "maybe also them", room, Style::new().fg(look.dim));
            at += 1;
            for one in maybe.iter().take(3) {
                row(buf, one, "join", Target::Join(one.room_id.clone()), &mut at);
            }
            at += 1;
        }
        (at, spots)
    }

    /// Your note about the person on the card, or the place to start one. Returns the first free row below.
    fn draw_note(&mut self, buf: &mut Buffer, area: Rect, y: u16, person: &Person, writing: Option<&str>) -> u16 {
        let look = self.theme();
        let (x, room) = (area.x + 2, usize::from(area.width.saturating_sub(4)));
        if y >= area.bottom() || room < 8 {
            return y;
        }
        let mut at = y;
        let text = match writing {
            Some(text) => {
                put(buf, x, at, "note   enter save   esc cancel", room, Style::new().fg(look.accent));
                format!("{text}_")
            }
            None if person.note.is_empty() => {
                let add = "n add a note";
                put(buf, x, at, add, room, Style::new().fg(look.dim));
                self.buttons.push((Choice { x, y: at, w: add.len() as u16, key: Key::Char('n') }, None));
                return at + 2;
            }
            None => {
                put(buf, x, at, "note", room, Style::new().fg(look.dim));
                let edit = "n edit";
                put(buf, x + 6, at, edit, room.saturating_sub(6), Style::new().fg(look.dim));
                self.buttons.push((Choice { x: x + 6, y: at, w: edit.len() as u16, key: Key::Char('n') }, None));
                if self.covered() { hidden(person.note.width()) } else { person.note.clone() }
            }
        };
        at += 1;
        // A long note shows its end while it is written, and its start once it is kept.
        let lines: Vec<String> = text.split('\n').flat_map(|line| if line.is_empty() { vec![String::new()] } else { wrap(line, room) }).collect();
        let fits = usize::from(area.bottom().saturating_sub(at)).min(8);
        let skip = if writing.is_some() { lines.len().saturating_sub(fits) } else { 0 };
        for line in lines.iter().skip(skip).take(fits) {
            put(buf, x, at, line, room, Style::new().fg(look.text));
            at += 1;
        }
        at + 1
    }

    /// What you share with the person on the card: groups, media, and links, from row `y` down.
    fn draw_shared(&mut self, buf: &mut Buffer, area: Rect, y: u16, shared: &Shared) -> Vec<(Choice, Target)> {
        let look = self.theme();
        let (x, room) = (area.x + 2, usize::from(area.width.saturating_sub(4)));
        let mut spots = Vec::new();
        let mut at = y;
        let mut line = |text: &str, style: Style, target: Option<Target>, at: &mut u16| {
            if *at >= area.bottom() {
                return;
            }
            let shown = cut(text, room);
            put(buf, x, *at, &shown, room, style);
            if let Some(target) = target {
                spots.push((Choice { x, y: *at, w: shown.width() as u16, key: Key::Enter }, target));
            }
            *at += 1;
        };
        let head = Style::new().fg(look.dim);
        if !shared.groups.is_empty() {
            line("groups together", head, None, &mut at);
            for (room_id, name) in &shared.groups {
                line(&one_line(name), Style::new().fg(look.text), Some(Target::Chat(room_id.clone())), &mut at);
            }
            at += 1;
        }
        let counts: Vec<String> = [(shared.photos, "photo"), (shared.videos, "video"), (shared.files, "file")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
            .collect();
        if !counts.is_empty() {
            line("shared in your chat", head, None, &mut at);
            line(&counts.join("   "), Style::new().fg(look.text), None, &mut at);
            at += 1;
        }
        if !shared.links.is_empty() {
            line("links", head, None, &mut at);
            for link in &shared.links {
                let shown = if self.covered() { hidden(link.width()) } else { link.clone() };
                line(&shown, Style::new().fg(look.accent), Some(Target::Link(link.clone())), &mut at);
            }
        }
        spots
    }

    /// One person: their picture, name, number, and what you can do. Returns the first free row below.
    fn draw_card(&mut self, buf: &mut Buffer, area: Rect, person: &Person, wide: bool) -> u16 {
        let look = self.theme();
        let (x, y) = (area.x + 2, area.y + 2);
        let beside = area.width >= 40;
        let side = if area.width >= 60 { 24 } else if beside { 16 } else { 8 };
        let face = if self.covered() { "" } else { person.face() };
        people::draw(buf, (x, y), (side, side / 2), look, &person.room_id, face);
        self.place_face(&person.room_id, face, (x, y), (side, side / 2), area);
        let (left, room) = if beside { (x + side + 3, usize::from(area.right().saturating_sub(x + side + 4))) } else { (x, usize::from(area.width - 4)) };
        let top = if beside { y } else { y + side / 2 + 1 };
        put(buf, left, top, &cut(&one_line(&person.name), room), room, Style::new().fg(people::color(look, &person.room_id)).add_modifier(Modifier::BOLD));
        let nets: Vec<&str> = Net::ALL.into_iter().filter(|net| person.everyone().any(|one| net.owns(&one.room_id))).map(Net::name).collect();
        let label = match nets.as_slice() {
            [] => String::new(),
            [one] => format!("on {one}"),
            [rest @ .., last] => format!("on {} and {last}", rest.join(", ")),
        };
        put(buf, left, top + 1, &label, room, Style::new().fg(look.dim));
        let mut at = top + 3;
        if !person.about.is_empty() {
            let about = if self.covered() { hidden(person.about.width()) } else { person.about.clone() };
            put(buf, left, at, &cut(&about, room), room, Style::new().fg(look.text).add_modifier(Modifier::ITALIC));
            at += 2;
        }
        let phone = person.everyone().map(|one| one.phone.as_str()).find(|phone| !phone.is_empty()).unwrap_or("");
        if !phone.is_empty() {
            let phone = if self.covered() { hidden(phone.width()) } else { phone.to_string() };
            put(buf, left, at, &phone, room, Style::new().fg(look.text));
            let copy_x = left + phone.width() as u16 + 2;
            if usize::from(copy_x - left) + 6 <= room {
                put(buf, copy_x, at, "c copy", 6, Style::new().fg(look.dim));
                self.buttons.push((Choice { x: copy_x, y: at, w: 6, key: Key::Char('c') }, None));
            }
            at += 2;
        }
        let open = if self.chats.iter().any(|chat| chat.room_id == person.room_id) { "enter open chat" } else { "enter start a chat" };
        let open_y = if beside { at.max(y + side / 2 + 1) } else { at };
        if open_y >= area.bottom() {
            return area.bottom();
        }
        put(buf, left, open_y, open, room, Style::new().fg(look.accent));
        self.buttons.push((Choice { x: left, y: open_y, w: open.len() as u16, key: Key::Char('o') }, None));
        if !wide && open_y + 1 < area.bottom() {
            let back = "esc list";
            put(buf, left, open_y + 1, back, room, Style::new().fg(look.dim));
            self.buttons.push((Choice { x: left, y: open_y + 1, w: back.len() as u16, key: Key::Esc }, None));
            return open_y + 3;
        }
        open_y + 2
    }

    fn open_fresh(&mut self, room: String, secret: Option<bool>) -> Result<()> {
        self.beginning = None;
        self.show(room.clone())?;
        self.pane = Pane::Thread;
        let text = self.drafts.remove(&room).unwrap_or_default();
        self.compose = Some(Compose {
            room,
            text: text.into(),
            reply: None,
            edit: None,
            fresh: true,
            secret,
            file: None,
            path: None,
        });
        Ok(())
    }

    fn unpick(&mut self) {
        self.picked = None;
        self.doing = Doing::Nothing;
    }

    fn picked_item(&self) -> Option<&Item> {
        self.items.iter().find(|item| Some(&item.event_id) == self.picked.as_ref())
    }

    /// Keys while a message is picked.
    fn pick_key(&mut self, key: Key) -> Result<()> {
        let Some(at) = self.items.iter().position(|item| Some(&item.event_id) == self.picked.as_ref()) else {
            self.unpick();
            return Ok(());
        };
        let item = &self.items[at];
        match (std::mem::replace(&mut self.doing, Doing::Nothing), key) {
            (Doing::React, Key::Char(c @ '0'..='6')) => {
                let emoji = c.to_digit(10).and_then(|n| (n as usize).checked_sub(1)).map_or("", |n| EMOJI[n]);
                let message = json!({"react": target(item), "emoji": emoji});
                let room = item.room_id.clone();
                self.unpick();
                return self.send(&room, message, String::new());
            }
            (Doing::Delete, Key::Char('y' | 'Y')) => {
                let message = json!({"delete": target(item)});
                let room = item.room_id.clone();
                self.unpick();
                return self.send(&room, message, String::new());
            }
            (Doing::React | Doing::Delete, _) => {}
            (_, Key::Up | Key::Char('k')) => self.pick(at.saturating_sub(1)),
            (_, Key::Down | Key::Char('j')) => self.pick((at + 1).min(self.items.len() - 1)),
            (_, Key::Enter | Key::Char('r')) => {
                let id = item.event_id.clone();
                self.write(Some(id));
            }
            (_, Key::Char('e')) => self.doing = Doing::React,
            (_, Key::Char('x')) if item.mine => self.doing = Doing::Delete,
            (_, Key::Char('x')) => self.status = "you can only unsend your own messages".to_string(),
            (_, Key::Char('i')) if item.mine && item.kind == Kind::Text => {
                let (room, id, text) = (item.room_id.clone(), item.event_id.clone(), item.text.clone().unwrap_or_default());
                self.unpick();
                self.compose = Some(Compose { room, text: text.into(), reply: None, edit: Some(id), fresh: false, secret: None, file: None, path: None });
            }
            (_, Key::Char('i')) => self.status = "you can only edit your own messages".to_string(),
            (_, Key::Char('y')) => {
                self.status = files::copy(&item.blurb()).map_or_else(|err| err.to_string(), |()| "copied".to_string());
                self.unpick();
            }
            (_, Key::Char('o')) if self.enlarges(item) => {
                let id = item.event_id.clone();
                self.unpick();
                self.open_media(&id);
            }
            (_, Key::Char('o')) if item.open == OpenGate::OnRequest && played(item.kind).is_some() => {
                let id = item.event_id.clone();
                let video = played(item.kind) == Some(true);
                self.download(id, Arrival::Play { video }, "Playing needs a live connection");
                self.unpick();
            }
            (_, Key::Char('o')) if item.open == OpenGate::OnRequest && item.kind != Kind::Location => {
                let (id, name) = (item.event_id.clone(), file_name(item));
                self.download(id, Arrival::Save(name), "Downloading needs a live connection");
                self.unpick();
            }
            (_, Key::Char('o' | 'c')) => {
                let all = links::find(item.text.as_deref().or(item.caption.as_deref()).unwrap_or(""));
                match (all.first(), key) {
                    (None, Key::Char('o')) => self.status = "there is nothing to open in this message".to_string(),
                    (None, _) => self.status = "there is no link in this message".to_string(),
                    (Some(first), Key::Char('o')) => {
                        let first = first.clone();
                        self.open_link(&first);
                        if all.len() > 1 {
                            self.status += &format!(". {} more links, click one to open it", all.len() - 1);
                        }
                    }
                    _ => {
                        let what = if all.len() > 1 { "links" } else { "link" };
                        self.status = files::copy(&all.join("\n")).map_or_else(|err| err.to_string(), |()| format!("copied the {what}"));
                    }
                }
                self.unpick();
            }
            (_, Key::Esc | Key::Char('s' | 'q')) => self.unpick(),
            _ => {}
        }
        Ok(())
    }

    /// Opens a link in the browser, and says which site.
    fn open_link(&mut self, link: &str) {
        self.status = match links::open(link) {
            Ok(()) => format!("opened {}", links::host(link).unwrap_or("the link")),
            Err(err) => err.to_string(),
        };
    }

    /// Whether `o` shows this in still.
    fn enlarges(&self, item: &Item) -> bool {
        let gif = matches!(item.kind, Kind::Gif | Kind::Sticker) && matches!(self.media.get(&item.event_id), Some(Ok(_)));
        !item.places.is_empty() || (item.open == OpenGate::OnRequest && (matches!(item.kind, Kind::Photo | Kind::Video) || gif || is_pdf(item) || self.waits(item)))
    }

    /// Picks a message and scrolls until it shows.
    fn pick(&mut self, at: usize) {
        let Some(item) = self.items.get(at) else { return };
        self.picked = Some(item.event_id.clone());
        let is = |row: &Row| matches!(row, Row::Text { item, .. } | Row::Picture { item, .. } if *item == at);
        let (Some(first), Some(last)) = (self.rows.iter().position(is), self.rows.iter().rposition(is)) else { return };
        let high = usize::from(self.thread_area.height);
        let end = self.rows.len().saturating_sub(self.up);
        if last >= end {
            self.up = self.rows.len() - 1 - last;
        } else if first < end.saturating_sub(high) {
            self.up = self.rows.len().saturating_sub(first + high);
        }
    }

    /// The question or hint under the thread.
    fn prompt(&self) -> Option<String> {
        if let Some(compose) = &self.compose {
            if compose.fresh {
                let how = match compose.secret {
                    Some(true) => "Encrypted. This stays encrypted. ",
                    Some(false) => "Plain. Meta can read it. This stays plain. ",
                    None => "",
                };
                return Some(format!("{how}First message. enter sends, esc drops it"));
            }
            if compose.file.as_ref().is_some_and(|file| file.body["voice"] == true) {
                return Some("Voice note. enter sends, esc drops it".to_string());
            }
            if compose.edit.is_some() {
                return Some("Editing your message. enter sends, esc keeps the old one".to_string());
            }
            if compose.path.is_some() {
                return Some("Drop or type a file path. enter attaches, esc goes back".to_string());
            }
            if let Some(file) = &compose.file {
                return Some(format!("With {}", one_line(&file.label)));
            }
            let item = self.items.iter().find(|item| Some(&item.event_id) == compose.reply.as_ref())?;
            let who = if item.mine { "yourself".to_string() } else { one_line(&item.speaker()) };
            if self.covered() {
                return Some(format!("Reply to {who}"));
            }
            return Some(format!("Reply to {who}: {}", one_line(&words(item))));
        }
        self.picked_item()?;
        if self.doing == Doing::Delete {
            return Some("Unsend this for everyone? y unsends, esc keeps it".to_string());
        }
        None
    }

    /// The actions on a picked message, or the six reactions. They wrap to the panel's width.
    fn pad(&self) -> Vec<Piece> {
        if self.picked.is_none() || self.compose.is_some() || self.doing == Doing::Delete {
            return Vec::new();
        }
        if self.doing == Doing::React {
            return EMOJI
                .iter()
                .enumerate()
                .map(|(n, emoji)| Piece { label: format!("{} {emoji}", n + 1), key: Key::Char((b'1' + n as u8) as char) })
                .chain([Piece { label: "0 none".to_string(), key: Key::Char('0') }])
                .collect();
        }
        [
            ("r reply", Key::Char('r')),
            ("e react", Key::Char('e')),
            ("y copy", Key::Char('y')),
            ("c copy link", Key::Char('c')),
            ("o open", Key::Char('o')),
            ("x unsend", Key::Char('x')),
            ("i edit", Key::Char('i')),
            ("esc done", Key::Esc),
        ]
        .into_iter()
        .map(|(label, key)| Piece { label: label.to_string(), key })
        .collect()
    }

    /// Esc in the menu bar. True when nothing is in front of the chat list, so the panel can close.
    pub fn menu_esc(&mut self) -> Result<bool> {
        let covered = self.help
            || self.linking.is_some()
            || self.settings.is_some()
            || self.history_pin.is_some()
            || self.beginning.is_some()
            || self.people.is_some()
            || self.recording.is_some()
            || self.speaker.playing()
            || self.video.is_some()
            || self.viewing.is_some()
            || self.compose.is_some()
            || self.typing
            || self.picked.is_some()
            || self.pane == Pane::Thread;
        if covered {
            self.key(Key::Esc, Mods::default())?;
            Ok(false)
        } else {
            Ok(true)
        }
    }

    /// "< chats", and where a click lands.
    fn mark_back(&mut self, buf: &mut Buffer, x: u16, y: u16) -> u16 {
        let look = self.theme();
        let label = "< chats";
        let w = label.len() as u16;
        put(buf, x, y, label, label.len(), Style::new().fg(look.on_accent).bg(look.accent));
        self.back = Some(Choice { x, y, w, key: Key::Esc });
        w + 1
    }

    /// Returns true when the app should close.
    pub fn key(&mut self, key: Key, mods: Mods) -> Result<bool> {
        if !mods.ctrl && !mods.logo && self.help {
            self.turn_help(key != Key::Esc);
            return Ok(false);
        }
        self.help = false;
        let quitting = std::mem::take(&mut self.quitting);
        match key {
            Key::Char('c') if mods.ctrl => return Ok(true),
            Key::Char('q' | 'w') if mods.logo => {
                self.quitting = quitting;
                return Ok(self.may_quit());
            }
            Key::Char(',') if mods.logo => self.open_settings(),
            _ if self.linking.is_some() => self.link_key(key, mods)?,
            _ if self.history_pin.is_some() => self.pin_key(key)?,
            _ if self.beginning.is_some() => self.begin_key(key)?,
            _ if self.settings.is_some() && (mods.ctrl || mods.logo || mods.alt) => {}
            _ if self.settings.is_some() => self.settings_key(key)?,
            _ if self.people.as_ref().is_some_and(|people| people.note.is_some()) => self.note_key(key, mods)?,
            _ if self.people.is_some() && (mods.ctrl || mods.logo || mods.alt) => {}
            _ if self.people.is_some() => self.people_key(key)?,
            _ if self.recording.is_some() => self.record_key(key)?,
            Key::Esc if (self.speaker.playing() || self.video.is_some()) && self.compose.is_none() && self.viewing.is_none() => {
                self.video = None;
                self.speaker.stop();
                self.status = "stopped".to_string();
            }
            _ if self.viewing.is_some() => self.photo_key(key)?,
            Key::Char('v') if mods.logo => self.paste(&files::pasted()?),
            Key::Char(_) | Key::Enter if self.compose.is_some() && mods.alt && !mods.ctrl && !mods.logo => self.write_key(key, mods)?,
            Key::Up | Key::Down if mods.alt => {
                let writing = self.compose.is_some();
                self.step(if key == Key::Up { -1 } else { 1 })?;
                if writing {
                    self.start_writing();
                }
            }
            _ if (mods.ctrl || mods.logo || mods.alt) && self.compose.is_some() => drop(self.edit_key(key, mods)?),
            _ if mods.ctrl || mods.logo || mods.alt => {}
            _ if self.compose.is_some() => self.write_key(key, mods)?,
            _ if self.typing => self.type_key(key)?,
            _ if self.picked.is_some() => self.pick_key(key)?,
            Key::Char('u') => self.unsee()?,
            Key::Char('q') => {
                self.quitting = quitting;
                return Ok(self.may_quit());
            }
            Key::Char('r') if self.pane == Pane::Thread && self.stuck().is_some() => self.take_back(None),
            Key::Char('r') if self.can_reconnect() => self.connect(),
            Key::Char('w') => {
                self.rest();
                self.linking = Some(Linking::Pick);
            }
            Key::Char('v') if !mods.logo && self.pane == Pane::Thread && self.compose.is_none() && self.picked.is_none() => self.begin_voice()?,
            Key::Char('b') if self.pane == Pane::List && self.links.iter().any(|link| link.live) => {
                self.rest();
                self.beginning = Some(Beginning::Pick);
            }
            Key::Char('b') if self.pane == Pane::List => self.status = "a new chat needs a live account".to_string(),
            Key::Char('?') => (self.help, self.help_page) = (true, (0, 0)),
            Key::Char(',') => self.open_settings(),
            Key::Char('P') => self.open_people()?,
            // These change what is kept or heard, so one stray key only shows them.
            Key::Char('e') => self.open_settings_at(Setting::Seen),
            Key::Char('n') => self.open_settings_at(Setting::Nudge),
            Key::Char('m') => {
                if let Some(room) = self.open.clone() {
                    self.flip(Setting::Mute, &room)?;
                    self.status = if self.muted.contains(&room) { "muted here" } else { "not muted" }.to_string();
                }
            }
            Key::Char('.') => self.open_chat_options(),
            Key::Char('\\') => self.fold()?,
            Key::Char('t') => self.change(Setting::Theme, 0)?,
            Key::Char('d') => self.change(Setting::List, 0)?,
            Key::Char('p') => self.change(Setting::Photos, 0)?,
            Key::Char('x') => self.blink()?,
            Key::Char('/') => {
                self.end_search();
                self.typing = true;
                self.pane = Pane::List;
            }
            Key::Enter | Key::Char('i') if self.pane == Pane::Thread => self.write(None),
            Key::Char('a') if self.pane == Pane::Thread => {
                self.write(None);
                self.write_key(Key::Tab, Mods::default())?;
            }
            Key::Char('s') if self.pane == Pane::Thread => {
                if let Some(&(_, at)) = self.lines.last() {
                    self.pick(at);
                }
            }
            Key::Char('o') if self.pane == Pane::Thread => {
                // The newest on the screen. A picture can be there without any words.
                let seen = |at: usize| self.lines.iter().any(|(_, line)| *line == at) || self.shown.contains(&self.items[at].event_id);
                let newest = (0..self.items.len()).rev().find(|at| self.enlarges(&self.items[*at]) && seen(*at));
                if let Some(id) = newest.map(|at| self.items[at].event_id.clone()) {
                    self.open_media(&id);
                }
            }
            Key::Tab if self.pane == Pane::Thread => self.pane = Pane::List,
            Key::Left | Key::Char('h') => self.pane = Pane::List,
            Key::Right | Key::Enter | Key::Tab | Key::Char('l') if self.open.is_some() => {
                self.pane = Pane::Thread;
                if key == Key::Enter {
                    self.start_writing();
                }
                self.seen()?;
            }
            Key::Esc if self.pane == Pane::Thread => self.pane = Pane::List,
            Key::Esc => self.end_search(),
            _ if self.pane == Pane::List => {
                let page = i64::from(self.list_area.height / self.tall).max(1);
                match key {
                    Key::Up | Key::Char('k') => self.step(-1)?,
                    Key::Down | Key::Char('j') => self.step(1)?,
                    Key::PageUp => self.step(-page)?,
                    Key::PageDown | Key::Space => self.step(page)?,
                    Key::Home => self.step(i64::MIN / 2)?,
                    Key::End => self.step(i64::MAX / 2)?,
                    _ => {}
                }
            }
            _ => {
                let page = i64::from(self.thread_area.height).max(2) - 1;
                match key {
                    Key::Up | Key::Char('k') => self.scroll(1)?,
                    Key::Down | Key::Char('j') => self.scroll(-1)?,
                    Key::PageUp => self.scroll(page)?,
                    Key::PageDown | Key::Space => self.scroll(-page)?,
                    Key::Home => self.scroll(i64::MAX / 2)?,
                    Key::End => self.scroll(i64::MIN / 2)?,
                    _ => {}
                }
            }
        }
        Ok(false)
    }

    fn type_key(&mut self, key: Key) -> Result<()> {
        match key {
            Key::Char(c) => self.filter.push(c),
            Key::Space => self.filter.push(' '),
            Key::Backspace => drop(self.filter.pop()),
            Key::Up => return self.step(-1),
            Key::Down => return self.step(1),
            Key::Enter => {
                if std::mem::take(&mut self.look_up) {
                    self.search()?;
                }
                self.typing = false;
                if self.found.is_some() {
                    // The results stay, so esc goes back to them.
                    self.pane = Pane::Thread;
                } else if !self.matches().is_empty() {
                    self.end_search();
                    self.pane = Pane::Thread;
                }
                return self.seen();
            }
            Key::Esc => {
                self.end_search();
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.look_up = true;
        self.hits.clear();
        match self.matches().first() {
            Some(&index) => self.choose(Entry::Chat(index)),
            None => {
                self.found = None;
                Ok(())
            }
        }
    }

    pub fn wheel(&mut self, up: bool, x: u16, y: u16) -> Result<()> {
        match self.wide {
            Some(Wide::Map { .. }) => drop(self.wide_key(Key::Char(if up { '+' } else { '-' }))),
            Some(Wide::Pages { .. }) => drop(self.wide_key(if up { Key::Up } else { Key::Down })),
            None => {}
        }
        if self.viewing.is_some() || self.linking.is_some() || self.beginning.is_some() {
            return Ok(());
        }
        if self.settings.as_ref().is_some_and(|settings| !settings.sure) {
            return self.settings_key(if up { Key::Up } else { Key::Down });
        }
        if self.settings.is_some() {
            return Ok(());
        }
        if self.people.is_some() {
            return self.people_key(if up { Key::Up } else { Key::Down });
        }
        if self.list_area.contains((x, y).into()) {
            self.step(if up { -1 } else { 1 })
        } else {
            self.scroll(if up { WHEEL } else { -WHEEL })
        }
    }

    pub fn click(&mut self, x: u16, y: u16) -> Result<()> {
        self.click_with(x, y, false)
    }

    pub fn click_with(&mut self, x: u16, y: u16, shift: bool) -> Result<()> {
        self.selecting = false;
        self.pointer = Some((x, y));
        if self.help {
            self.turn_help(true);
            return Ok(());
        }
        if self.linking.is_some() || self.beginning.is_some() {
            let key = self.buttons.iter().find(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|(spot, _)| spot.key);
            return key.map_or(Ok(()), |key| self.key(key, Mods::default()).map(drop));
        }
        if self.settings.is_some() {
            return self.settings_click(x, y);
        }
        if self.people.is_some() {
            return self.people_click(x, y);
        }
        // Two rows tall, so it is easy to hit.
        if self.eye.is_some_and(|(eye, top)| x >= eye && y <= top + 1) {
            return self.blink();
        }
        if y == 0 && self.sizer.is_some_and(|at| x >= at) {
            self.resize = true;
            return Ok(());
        }
        if let Some(net) = self.accounts.iter().find(|spot| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|spot| spot.net) {
            // With nothing to show, the click is for linking it.
            if self.only != Some(net) && self.account(net) == "not linked" && !self.chats.iter().any(|chat| net.owns(&chat.room_id)) {
                self.rest();
                self.linking = Some(Linking::Warn(net));
                return Ok(());
            }
            self.only = if self.only == Some(net) { None } else { Some(net) };
            self.list_top = 0;
            return Ok(());
        }
        if let Some(back) = self.back {
            if y == back.y && (back.x..back.x + back.w).contains(&x) {
                self.close_photo();
                self.stop_writing();
                self.unpick();
                self.typing = false;
                self.pane = Pane::List;
                return Ok(());
            }
        }
        if self.viewing.is_some() {
            let key = self.buttons.iter().find(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|(spot, _)| spot.key);
            if let Some(key) = key {
                return self.photo_key(key);
            }
            if self.wide_click(x, y) {
                return Ok(());
            }
            self.close_photo();
            return self.seen();
        }
        if let Some(key) = self.choices.iter().find(|choice| y == choice.y && (choice.x..choice.x + choice.w).contains(&x)).map(|choice| choice.key) {
            self.typing = false;
            self.pane = Pane::Thread;
            return self.pick_key(key);
        }
        if let Some((key, n)) = self.buttons.iter().find(|(spot, _)| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)).map(|(spot, n)| (spot.key, *n)) {
            return self.press(key, n);
        }
        if self.sheet.area.contains((x, y).into()) {
            self.typing = false;
            self.pane = Pane::Thread;
            self.press_text(x, y, shift);
            return Ok(());
        }
        if self.writer.as_ref().is_some_and(|spot| y == spot.y && (spot.x..spot.x + spot.w).contains(&x)) {
            return self.press(Key::Enter, None);
        }
        if self.list_area.contains((x, y).into()) {
            let index = self.list_top + usize::from((y - self.list_area.y) / self.tall);
            if let Some(&entry) = self.entries().get(index) {
                self.typing = false;
                self.pane = Pane::Thread;
                self.choose(entry)?;
                self.start_writing();
            }
        } else if self.thread_area.contains((x, y).into()) && self.open.is_some() {
            self.typing = false;
            self.pane = Pane::Thread;
            self.seen()?;
            let hit = |placed: &&Placed| {
                (placed.x..placed.x + placed.cols).contains(&x) && (placed.top..placed.top + i32::from(placed.rows)).contains(&y.into())
            };
            let link = self.spans.iter().find(|(left, top, w, _)| *top == y && (*left..*left + *w).contains(&x)).map(|span| span.3.clone());
            if let Some(id) = self.placed.iter().find(hit).map(|placed| placed.event_id.clone())
                && self.open_media(&id)
            {
                // It is open, or playing.
            } else if let Some(link) = link {
                self.open_link(&link);
            } else if self.compose.is_none() || self.blank() {
                self.compose = None;
                self.unpick();
                if let Some(&(_, at)) = self.lines.iter().find(|(line, _)| *line == y) {
                    self.pick(at);
                }
            }
        } else if y == 0 && self.thread_area.x <= 1 {
            // With one pane, the title is the way back.
            self.stop_writing();
            self.unpick();
            self.pane = Pane::List;
        }
        Ok(())
    }

    fn shows(&self, room: &str) -> bool {
        self.only.is_none_or(|net| net.owns(room))
    }

    fn matches(&self) -> Vec<usize> {
        // Looking inside one chat lists no chats.
        if self.within.is_some() {
            return Vec::new();
        }
        let wanted = self.filter.to_lowercase();
        (0..self.chats.len())
            .filter(|&index| !wanted.is_empty() || self.shows_archived || !self.archived.contains(&self.chats[index].room_id))
            .filter(|&index| self.shows(&self.chats[index].room_id) && self.chats[index].name.to_lowercase().contains(&wanted))
            .collect()
    }

    fn entries(&self) -> Vec<Entry> {
        let hits = (0..self.hits.len()).filter(|&index| self.shows(&self.hits[index].room_id)).map(Entry::Hit);
        self.matches().into_iter().map(Entry::Chat).chain(hits).collect()
    }

    fn is_current(&self, entry: Entry) -> bool {
        match (entry, &self.found) {
            (Entry::Hit(index), Some(found)) => self.hits[index].event_id == *found,
            // A found message whose results are gone belongs to its chat.
            (Entry::Chat(index), found) => {
                Some(&self.chats[index].room_id) == self.open.as_ref()
                    && found.as_ref().is_none_or(|found| self.hits.iter().all(|hit| hit.event_id != *found))
            }
            _ => false,
        }
    }

    fn step(&mut self, by: i64) -> Result<()> {
        let entries = self.entries();
        let Some(last) = entries.len().checked_sub(1) else { return Ok(()) };
        let now = entries.iter().position(|&entry| self.is_current(entry));
        self.slid = Some((Slide::List, by < 0, Instant::now()));
        let next = now.map_or(0, |now| (now as i64).saturating_add(by).clamp(0, last as i64) as usize);
        self.choose(entries[next])
    }

    fn scroll(&mut self, up: i64) -> Result<()> {
        let high = usize::from(self.thread_area.height);
        if up > 0
            && self.up + high >= self.rows.len()
            && let Some(room) = self.open.clone()
            && self.store.events_in(&room)? > self.depth
        {
            // Older lines go above, so the distance to the newest stays.
            let place = self.up;
            self.depth += CHAT_WINDOW;
            self.load(&room)?;
            self.up = place;
        }
        let most = self.rows.len().saturating_sub(high);
        self.up = (self.up as i64).saturating_add(up).clamp(0, most as i64) as usize;
        self.slid = Some((Slide::Thread, up > 0, Instant::now()));
        self.seen()
    }

    /// A bar at `x` that shows where `fits` lines from `top` are in `total`. Its arrow points the way it moved, while there is more that way.
    fn draw_slide(&self, buf: &mut Buffer, what: Slide, (x, area): (u16, Rect), (top, fits, total): (usize, usize, usize)) {
        let Some((_, up, _)) = self.slid.filter(|(slid, _, when)| *slid == what && when.elapsed() < SLID) else { return };
        let high = usize::from(area.height);
        if total <= fits || high < 4 {
            return;
        }
        let long = (high * fits / total).clamp(2, high - 1);
        let (most, room) = (total - fits, high - long);
        // Only the very first and last lines touch an end.
        let at = match top.min(most) {
            0 => 0,
            top if top == most => room,
            top => (room * top / most).clamp(usize::from(room > 1), room.saturating_sub(1)),
        };
        let more = if up { top > 0 } else { top < most };
        for line in at..at + long {
            let tip = more && line == if up { at } else { at + long - 1 };
            // Solid and gray, because the edge of your own messages is right beside it.
            let mark = if !tip { " " } else if up { "▲" } else { "▼" };
            put(buf, x, area.y + line as u16, mark, 1, Style::new().fg(self.theme().ink).bg(self.theme().dim));
        }
    }

    fn lay_out(&mut self, width: u16) -> Result<()> {
        self.laid_out = width;
        let look = self.theme();
        // Room to tell the two sides apart, when there is any.
        let share = if width >= 50 { width * 4 / 5 } else { width };
        let text_w = usize::from(share).saturating_sub(4).clamp(8, TEXT_MAX);
        let by_id: HashMap<&str, usize> = self.items.iter().enumerate().map(|(n, item)| (item.event_id.as_str(), n)).collect();
        let mut rows = Vec::new();
        let mut day = String::new();
        let mut before: Option<&Item> = None;
        for (index, item) in self.items.iter().enumerate() {
            let [date, time, weekday, number, month] = self.store.local_time(item.ts)?;
            if date != day {
                rows.push(Row::Gap);
                rows.push(Row::Day(if date == self.today { "today".to_string() } else { day_name(&date, &weekday, &number, &month) }));
                day = date;
                before = None;
            }
            if self.new_from.as_ref() == Some(&item.event_id) {
                rows.extend([Row::Gap, Row::New]);
                before = None;
            }
            let found = self.found.as_ref() == Some(&item.event_id);
            if found {
                self.found_row = rows.len();
            }
            let mine = item.mine;
            let bar = if mine { look.accent } else { look.tones[preview::seed_of(&item.sender) as usize % look.tones.len()] };
            if before.is_none_or(|last| last.sender != item.sender || item.ts - last.ts > GROUP_MS) {
                rows.push(Row::Gap);
                let name = if mine { "you".to_string() } else { one_line(&item.speaker()) };
                rows.push(Row::Heading { mine, tone: bar, name, time });
            }
            before = Some(item);
            let mut lines = Vec::new();
            if let Some(quoted) = item.reply_to.as_deref().and_then(|id| by_id.get(id)).map(|&n| &self.items[n]) {
                let who = if quoted.mine { "you".to_string() } else { quoted.speaker() };
                let text = cut(&one_line(&format!("> {who}: {}", words(quoted))), text_w.min(50));
                lines.push((None, text, Style::new().fg(look.dim)));
            }
            let size = self.room_for(item, text_w as u32);
            let above = lines.len();
            let body = match item.kind {
                Kind::Photo | Kind::Gif | Kind::Sticker if size.is_some() => item.caption.clone().unwrap_or_default(),
                Kind::Video if size.is_some() => {
                    let long = item.duration_ms.map_or(String::new(), |ms| format!(" {}:{:02}", ms / 60_000, ms / 1000 % 60));
                    let sound = if self.comes(item) { ", click for sound" } else { "" };
                    format!("video{long}{sound}\n{}", item.caption.as_deref().unwrap_or(""))
                }
                Kind::Location if size.is_some() => item.blurb(),
                Kind::File if size.is_some() => [item.filename.as_deref(), item.caption.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n"),
                Kind::Text if !item.places.is_empty() => format!("{}\n[map, o opens it]", item.blurb()),
                _ => signed(item).1,
            };
            // The picture stands before the first line, and the rest line up with it.
            let mut icon = if size.is_none() { signed(item).0 } else { None };
            let text_w = if icon.is_some() { text_w - 3 } else { text_w };
            let pad = if icon.is_some() { "   " } else { "" };
            let color = if found {
                look.accent
            } else if matches!(item.kind, Kind::Text | Kind::Location) || item.caption.is_some() { look.text } else { look.dim };
            for line in body.lines() {
                lines.extend(wrap(&one_line(line), text_w).into_iter().map(|text| (icon.take(), format!("{pad}{text}"), Style::new().fg(color))));
            }
            if !item.reactions.is_empty() {
                let marks: Vec<_> =
                    item.reactions.iter().map(|(key, n)| if *n > 1 { format!("{key} {n}") } else { key.clone() }).collect();
                lines.push((None, cut(&one_line(&marks.join("  ")), text_w), Style::new().fg(look.accent)));
            }
            let widest = lines.iter().map(|(_, text, _)| text.width() as u16).max().unwrap_or(0);
            let block = widest.max(size.map_or(0, |(cols, _)| cols));
            let mut text = lines.into_iter().map(|(icon, text, style)| Row::Text { item: index, mine, block, bar, icon, text, style });
            rows.extend(text.by_ref().take(above));
            if let Some((cols, high)) = size {
                rows.extend((0..high).map(|part| Row::Picture { mine, block, bar, item: index, part, cols, rows: high }));
            }
            rows.extend(text);
        }
        self.rows = rows;
        Ok(())
    }

    /// The cells a picture takes. Without a preview it is a guess until the download says.
    fn room_for(&self, item: &Item, most: u32) -> Option<(u16, u16)> {
        let small = if item.kind == Kind::Sticker { 16 } else { PIC_COLS };
        if item.kind == Kind::Location {
            // A map that was opened takes the place of the small one, and has another shape.
            let (w, h) = match self.media.get(&item.event_id) {
                Some(Ok(reel)) => reel.at(Duration::ZERO).dimensions(),
                _ => item.thumb.as_deref().and_then(dimensions).or((!item.places.is_empty()).then_some((3, 2)))?,
            };
            return Some(picture_cells(w, h, most.min(small)));
        }
        if let Some((w, h)) = item.thumb.as_deref().and_then(dimensions) {
            return Some(picture_cells(w, h, most.min(small)));
        }
        if item.open != OpenGate::OnRequest {
            return None;
        }
        match (item.kind, self.media.get(&item.event_id)) {
            (Kind::Photo | Kind::Gif | Kind::Sticker | Kind::Video, Some(Ok(reel))) => {
                let (w, h) = reel.at(Duration::ZERO).dimensions();
                Some(picture_cells(w, h, most.min(small)))
            }
            // A video without a preview can still be clicked.
            (kind, Some(Err(_))) if kind != Kind::Video => None,
            (Kind::Photo | Kind::Gif | Kind::Video, _) => Some(picture_cells(4, 3, most.min(small))),
            (Kind::Sticker, _) => Some(picture_cells(1, 1, most.min(small))),
            _ => None,
        }
    }

    pub fn draw(&mut self, buf: &mut Buffer) -> Result<()> {
        self.settle();
        self.shown.clear();
        self.moving = false;
        let look = self.theme();
        let area = buf.area;
        self.placed.clear();
        self.choices.clear();
        self.buttons.clear();
        self.writer = None;
        self.sheet.area = Rect::ZERO;
        self.back = None;
        self.eye = None;
        self.sizer = None;
        self.accounts.clear();
        buf.set_style(area, Style::new().fg(look.text).bg(look.ink));
        if area.width < 20 || area.height < 5 {
            return Ok(());
        }
        let body = Rect { height: area.height - 1, ..area };
        if self.viewing.is_some() {
            self.draw_photo(buf, body)?;
            self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
            return Ok(());
        }
        if let Some(linking) = &self.linking {
            let states = Net::ALL.map(|net| self.account(net));
            let choices = draw_link(buf, body, look, linking, states);
            self.buttons.extend(choices.into_iter().map(|choice| (choice, None)));
            self.buttons.push((Choice { x: area.right().saturating_sub(11), y: area.bottom() - 1, w: 11, key: Key::Esc }, None));
            self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
            return Ok(());
        }
        if let Some(beginning) = self.beginning.clone() {
            let choices = draw_begin(buf, body, look, &beginning, &self.links);
            self.buttons.extend(choices.into_iter().map(|choice| (choice, None)));
            self.buttons.push((Choice { x: area.right().saturating_sub(11), y: area.bottom() - 1, w: 11, key: Key::Esc }, None));
            self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
            return Ok(());
        }
        if self.settings.is_some() {
            self.draw_settings(buf, body)?;
            self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
            return Ok(());
        }
        if self.people.is_some() {
            self.draw_people(buf, body);
            self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
            return Ok(());
        }
        let beside = area.width >= TWO_PANES && !(self.folded && self.pane == Pane::Thread && !self.typing && self.open.is_some());
        let (list, thread) = if beside {
            let thread = Rect { x: LIST_W + 1, width: area.width - LIST_W - 1, ..body };
            for y in body.top()..body.bottom() {
                put(buf, LIST_W, y, "│", 1, Style::new().fg(look.rule));
            }
            (Rect { width: LIST_W, ..body }, thread)
        } else if self.pane == Pane::List {
            (body, Rect::ZERO)
        } else {
            (Rect::ZERO, body)
        };
        // Nothing is written or picked where it cannot be seen.
        if thread.height < WRITE_H && self.blank() {
            self.compose = None;
        }
        if thread.height < WRITE_H && (self.compose.is_some() || self.picked.is_some()) {
            self.stop_writing();
            self.unpick();
            self.status = "Make this window bigger to write".to_string();
        }
        self.draw_list(buf, list)?;
        self.draw_thread(buf, thread)?;
        let eye = match (self.covered(), VISUAL.get()) {
            (false, true) => EYE_OPEN,
            (true, true) => EYE_SHUT,
            (false, false) => "(o)",
            (true, false) => "(/)",
        };
        let x = area.right() - EYE_W;
        put(buf, x, area.y, &" ".repeat(EYE_W.into()), EYE_W.into(), Style::new().bg(look.ink));
        put(buf, area.right() - 1 - eye.width() as u16, area.y, eye, 3, Style::new().fg(if self.covered() { look.accent } else { look.dim }));
        self.eye = Some((x, area.y));
        if self.shelf {
            let x = x - SIZER_W;
            put(buf, x, area.y, if self.panel { " [+]" } else { " [-]" }, SIZER_W.into(), Style::new().fg(look.dim).bg(look.ink));
            self.sizer = Some(x);
        }
        self.draw_status(buf, Rect { y: area.bottom() - 1, height: 1, ..area });
        if self.help {
            self.draw_help(buf);
        }
        Ok(())
    }

    /// `wa ●  ig ○  fb ○` on the blank line under the title. The chosen one is filled.
    fn draw_accounts(&mut self, buf: &mut Buffer, area: Rect) {
        let look = self.theme();
        let mut x = area.x + 1;
        let y = area.y + 1;
        for net in Net::ALL {
            let live = self.links[net as usize].live;
            let label = format!("{} {}", net.mark(), if live { "●" } else { "○" });
            let w = label.width() as u16;
            if x + w > area.right() {
                break;
            }
            let style = if self.only == Some(net) {
                Style::new().fg(look.on_accent).bg(look.accent)
            } else if live {
                Style::new().fg(look.accent)
            } else {
                Style::new().fg(look.dim)
            };
            put(buf, x, y, &label, usize::from(w), style);
            self.accounts.push(AccountSpot { x, y, w, net });
            x += w + 2;
        }
        // Clear of the eye's corner, which is two rows tall.
        let fits = |x: u16, w: u16| x + w + EYE_W <= area.right() || (area.right() == LIST_W && x + w <= LIST_W);
        if fits(x, 11) {
            self.button(buf, x, y, (Icon::Settings, "settings", Key::Char(',')));
        }
    }

    /// Words still in this chat, ahead of the last saved message. A send already handed over is not a draft.
    fn unsent(&self, room: &str) -> Option<String> {
        let raw = if let Some(compose) = self.compose.as_ref().filter(|compose| compose.room == room && compose.edit.is_none() && !compose.fresh) {
            compose.path.as_deref().unwrap_or(compose.text.as_str())
        } else {
            self.drafts.get(room)?.as_str()
        };
        let words = one_line(raw);
        (!words.trim().is_empty()).then_some(words)
    }

    /// The list line for a chat: a waiting send, then a draft, then the last message. A mark says it is yours.
    fn preview(&self, chat: &Summary) -> (Option<Icon>, String, bool) {
        let waiting = || self.pending.iter().filter(|pending| pending.room == chat.room_id);
        if let Some(pending) = waiting().find(|pending| pending.stuck()).or(waiting().next_back()) {
            return (Some(pending.state), pending.text(), pending.stuck());
        }
        if let Some(words) = self.unsent(&chat.room_id) {
            return (VISUAL.get().then_some(Icon::Draft), format!("draft: {words}"), true);
        }
        let Some(item) = &chat.last else { return (None, String::new(), false) };
        let (icon, said) = signed(item);
        if !item.mine {
            return (icon, said, false);
        }
        match self.fate(chat.reach) {
            Some((mark, _)) => (Some(mark), said, false),
            None => (None, format!("you: {said}"), false),
        }
    }

    /// A quiet word that can be clicked, with its picture in the window.
    fn button(&mut self, buf: &mut Buffer, x: u16, y: u16, (icon, word, key): (Icon, &str, Key)) {
        let style = Style::new().fg(self.theme().dim);
        let lead = if VISUAL.get() { 3 } else { 0 };
        if lead > 0 {
            icon.draw(buf, x, y, style);
        }
        put(buf, x + lead, y, word, word.len(), style);
        self.buttons.push((Choice { x, y, w: lead + word.len() as u16, key }, None));
    }

    fn draw_list(&mut self, buf: &mut Buffer, area: Rect) -> Result<()> {
        let look = self.theme();
        self.list_area = Rect::ZERO;
        if area.is_empty() {
            return Ok(());
        }
        let width = usize::from(area.width);
        let (title, style) = if self.typing || !self.filter.is_empty() {
            (format!(" /{}{}", one_line(&self.filter), if self.typing { "_" } else { "" }), Style::new().fg(look.accent))
        } else {
            (" still ".to_string(), Style::new().fg(look.on_accent).bg(look.accent).add_modifier(Modifier::BOLD))
        };
        put(buf, area.x, area.y, &title, width, style);
        if !self.typing && self.filter.is_empty() {
            let x = area.x + title.width() as u16 + 1;
            self.button(buf, x, area.y, (Icon::Find, "find", Key::Char('/')));
            // The address book sits beside find, where even the narrowest list has room.
            let lead = if VISUAL.get() { 3 } else { 0 };
            let people = x + lead + 4 + 2;
            // Beside the fold button, which then shrinks to its arrows.
            let fold = if area.right() == LIST_W && buf.area.width >= TWO_PANES { 3 } else { 0 };
            if people + lead + 6 + fold <= area.right() {
                self.button(buf, people, area.y, (Icon::People, "people", Key::Char('P')));
            }
        }
        if area.right() == LIST_W && buf.area.width >= TWO_PANES && title.width() < 16 && !self.typing && self.filter.is_empty() {
            let word = if self.folded { ">>" } else { "<<" };
            put(buf, LIST_W - 3, area.y, word, 2, Style::new().fg(look.dim));
            self.buttons.push((Choice { x: LIST_W - 3, y: area.y, w: 2, key: Key::Char('\\') }, None));
        }
        self.draw_accounts(buf, area);
        // Level with the first line under the thread's rule.
        self.list_area = Rect { y: area.y + 2, height: area.height - 2, ..area };
        let entries = self.entries();
        if entries.is_empty() && !self.look_up {
            let lines: &[&str] = if self.chats.is_empty() {
                if self.live() { &["no chats yet"] } else { &["no chats yet", "", "w links an account"] }
            } else {
                &["nothing found"]
            };
            for (y, text) in (self.list_area.y..self.list_area.bottom()).zip(lines) {
                put(buf, area.x + 1, y, text, width - 1, Style::new().fg(look.dim));
            }
        }
        let fits = usize::from((self.list_area.height + self.tall - 2) / self.tall).max(1);
        let current = entries.iter().position(|&entry| self.is_current(entry)).unwrap_or(0);
        self.list_top = self.list_top.clamp((current + 1).saturating_sub(fits), current).min(entries.len().saturating_sub(fits));
        self.draw_slide(buf, Slide::List, (area.right() - 1, self.list_area), (self.list_top, fits, entries.len()));
        // When the list holds one network, its mark says nothing.
        let one_net = self.only.is_some() || Net::ALL.into_iter().filter(|net| self.chats.iter().any(|chat| net.owns(&chat.room_id))).count() <= 1;
        for (slot, &entry) in entries.iter().skip(self.list_top).take(fits).enumerate() {
            let y = self.list_area.y + slot as u16 * self.tall;
            let chosen = self.is_current(entry);
            let muted = matches!(entry, Entry::Chat(index) if self.muted.contains(&self.chats[index].room_id));
            let (name, ts, unread, icon, said, draft) = match entry {
                Entry::Chat(index) => {
                    let chat = &self.chats[index];
                    let (icon, said, draft) = self.preview(chat);
                    (chat.name.clone(), chat.last.as_ref().map(|item| item.ts), chat.unread, icon, said, draft)
                }
                Entry::Hit(index) => {
                    let hit = &self.hits[index];
                    let name = self.chats.iter().find(|chat| chat.room_id == hit.room_id).map_or("", |chat| &chat.name);
                    (format!("> {name}"), Some(hit.ts), 0, None, around(&hit.text, self.filter.trim()), false)
                }
            };
            if chosen {
                buf.set_style(Rect { y, height: 2.min(self.list_area.bottom() - y), ..area }, Style::new().bg(look.lift));
                let edge = if self.pane == Pane::List { look.accent } else { look.rule };
                for y in y..(y + 2).min(self.list_area.bottom()) {
                    put(buf, area.x, y, "▌", 1, Style::new().fg(edge));
                }
            }
            let when = match ts {
                Some(ts) => {
                    let [date, time, weekday, number, month] = self.store.local_time(ts)?;
                    if date == self.today {
                        time
                    } else {
                        let day = day_name(&date, &weekday, &number, &month);
                        let this_year = format!(" {}", self.today.get(..4).unwrap_or(""));
                        day[4..].trim_end_matches(&this_year).to_string()
                    }
                }
                None => String::new(),
            };
            let net = match entry {
                Entry::Chat(index) => Net::ALL.into_iter().find(|net| net.owns(&self.chats[index].room_id)),
                Entry::Hit(index) => Net::ALL.into_iter().find(|net| net.owns(&self.hits[index].room_id)),
            };
            let when_x = area.right() - when.width() as u16 - 1;
            put(buf, when_x, y, &when, when.width(), Style::new().fg(look.dim));
            let mut style = Style::new().fg(if unread > 0 && !muted { look.accent } else { look.text });
            if chosen || (unread > 0 && !muted) {
                style = style.add_modifier(Modifier::BOLD);
            }
            let name_x = if one_net { area.x + 2 } else { area.x + 5 };
            if !one_net {
                put(buf, area.x + 2, y, net.map_or("  ", Net::mark), 2, Style::new().fg(look.dim));
            }
            let room = usize::from(when_x.saturating_sub(name_x));
            let pin = matches!(entry, Entry::Chat(index) if self.pinned.contains(&self.chats[index].room_id)) && VISUAL.get() && room > 12;
            let bell = muted && VISUAL.get() && room > 8;
            let name = cut(&one_line(&name), room - if bell { 4 } else { 0 } - if pin { 3 } else { 0 });
            put(buf, name_x, y, &name, room, style);
            if pin {
                Icon::Pinned.draw(buf, name_x + name.width() as u16 + 1 + if bell { 3 } else { 0 }, y, Style::new().fg(look.dim));
            }
            if bell {
                Icon::Muted.draw(buf, name_x + name.width() as u16 + 1, y, Style::new().fg(look.dim));
            }
            if y + 1 >= self.list_area.bottom() {
                continue;
            }
            let badge = if unread > 0 { format!(" {} ", unread.min(999)) } else { String::new() };
            put(buf, area.right() - badge.len() as u16 - 1, y + 1, &badge, badge.len(), if muted { Style::new().fg(look.ink).bg(look.dim) } else { Style::new().fg(look.on_accent).bg(look.accent) });
            let room = usize::from(area.right().saturating_sub(name_x + badge.len() as u16 + 1));
            let under = |(px, py): (u16, u16)| area.contains((px, py).into()) && (y..y + self.tall).contains(&py);
            if self.covered() && !self.pointer.is_some_and(under) {
                let long = one_line(&said).width().min(room);
                put(buf, name_x, y + 1, &hidden(long), room, Style::new().fg(look.rule));
                continue;
            }
            let preview = if draft { Style::new().fg(look.accent) } else { Style::new().fg(look.dim) };
            let lead = if icon.is_some() { 3 } else { 0 };
            if let Some(icon) = icon {
                let style = if icon == Icon::Seen { Style::new().fg(look.accent) } else { preview };
                icon.draw(buf, name_x, y + 1, style);
            }
            let room = room.saturating_sub(usize::from(lead));
            put(buf, name_x + lead, y + 1, &cut(&one_line(&said), room), room, preview);
        }
        Ok(())
    }

    fn draw_thread(&mut self, buf: &mut Buffer, area: Rect) -> Result<()> {
        let look = self.theme();
        self.thread_area = Rect::ZERO;
        if area.is_empty() {
            return Ok(());
        }
        let mut inner = Rect { x: area.x + 1, y: area.y + 2, width: area.width - 2, height: area.height - 3 };
        if self.open.is_some() && area.height >= WRITE_H {
            let used = self.draw_writing(buf, Rect { y: inner.y, height: area.height - 2, ..inner });
            inner.height = area.height - 2 - used;
        }
        // The line above the writing, where the way back to the newest message goes.
        let rule = (self.open.is_some() && area.height >= WRITE_H).then(|| inner.bottom());
        self.lines.clear();
        self.spans.clear();
        put(buf, area.x, area.y + 1, &"─".repeat(area.width.into()), area.width.into(), Style::new().fg(look.rule));
        let mut waiting: Vec<(u64, Icon, String)> =
            self.pending.iter().filter(|pending| self.open.as_ref() == Some(&pending.room)).map(|pending| (pending.n, pending.state, pending.text())).collect();
        // The newest ones, when there are too many for a small panel.
        waiting.drain(..waiting.len().saturating_sub(usize::from(inner.height / 2)));
        if self.up > 0 {
            waiting.clear();
        }
        let mut footer = if inner.height > 4 { self.footer() } else { None };
        // Hidden words hide who read them too. A message that did not go still says so.
        if self.covered() {
            footer = footer.filter(|(icon, _)| !matches!(icon, Icon::Sent | Icon::Delivered | Icon::Seen));
        }
        let extra = waiting.len() as u16 + u16::from(footer.is_some());
        inner.height = inner.height.saturating_sub(extra);
        self.thread_area = inner;
        if self.open.is_none() {
            draw_brand(buf, area, look);
        }
        let name = match self.chats.iter().find(|chat| Some(&chat.room_id) == self.open.as_ref()) {
            Some(chat) => chat.name.clone(),
            // A chat with no message yet. WhatsApp ids say who it is.
            None => self.open.as_deref().filter(|room| room.starts_with("!wa/")).map_or(String::new(), crate::store::unnamed),
        };
        let mut x = inner.x;
        if area.x == 0 {
            x += self.mark_back(buf, inner.x, area.y);
        }
        let title = Style::new().fg(look.accent).add_modifier(Modifier::BOLD);
        // Two people can have one name, so say which network this goes to.
        if let Some(net) = Net::ALL.into_iter().find(|net| self.open.as_ref().is_some_and(|room| net.owns(room))) {
            put(buf, x, area.y, net.mark(), 2, Style::new().fg(look.dim));
            x += 3;
        }
        let mut room = usize::from(inner.right().saturating_sub(x + self.corner()));
        let options = self.open.is_some() && room > 16;
        if options {
            room -= 9;
        }
        let name = cut(&one_line(&name), room);
        put(buf, x, area.y, &name, room, title);
        if options {
            let x = x + name.width() as u16 + 2;
            put(buf, x, area.y, "options", 7, Style::new().fg(look.dim));
            self.buttons.push((Choice { x, y: area.y, w: 7, key: Key::Char('.') }, None));
        }
        if self.laid_out != inner.width {
            self.lay_out(inner.width)?;
        }
        let shades = self.shades();
        let high = usize::from(inner.height);
        if std::mem::take(&mut self.jump) {
            self.up = self.rows.len().saturating_sub(self.found_row + high / 2);
        }
        self.up = self.up.min(self.rows.len().saturating_sub(high));
        let end = self.rows.len() - self.up;
        let start = end.saturating_sub(high);
        if let Some(slid) = self.slid.filter(|(what, ..)| *what == Slide::Thread) {
            // Messages not loaded yet count too, so the bar does not jump when they are.
            let events = self.open.as_ref().filter(|_| slid.2.elapsed() < SLID).map_or(Ok(0), |room| self.store.events_in(room))?;
            let older = if events > self.depth { self.rows.len() * (events - self.depth) as usize / self.depth.max(1) as usize } else { 0 };
            self.draw_slide(buf, Slide::Thread, (inner.right(), inner), (older + start, high, older + self.rows.len()));
        }
        if let Some(y) = rule.filter(|_| self.up > 0) {
            let unread = self.chats.iter().find(|chat| Some(&chat.room_id) == self.open.as_ref()).map_or(0, |chat| chat.unread);
            let word = if unread > 0 { format!(" ▼ {} new ", unread.min(999)) } else { " ▼ newest ".to_string() };
            let w = word.width() as u16;
            let x = inner.right().saturating_sub(w + 1);
            let style = if unread > 0 { Style::new().fg(look.on_accent).bg(look.accent) } else { Style::new().fg(look.accent).bg(look.ink) };
            // With nothing new below, it goes when the bar goes.
            if unread > 0 || self.slid.is_some_and(|(what, _, when)| what == Slide::Thread && when.elapsed() < SLID) {
                put(buf, x, y, &word, w.into(), style);
                self.buttons.push((Choice { x, y, w, key: Key::End }, None));
            }
        }
        // A short chat sits at the bottom, next to where new messages land.
        let first_y = inner.bottom() - (end - start) as u16;
        let covered = self.covered();
        let on = self.pointer.filter(|&(x, y)| inner.contains((x, y).into()) && y >= first_y);
        let under = on.and_then(|(_, y)| match self.rows[start..end].get(usize::from(y - first_y)) {
            Some(Row::Text { item, .. } | Row::Picture { item, .. }) => Some(*item),
            _ => None,
        });
        // One message at a time can be read: the one under the pointer, the picked one, or the playing one.
        let hides = |at: usize, id: &String| {
            covered && under != Some(at) && self.picked.as_ref() != Some(id) && self.video.as_ref().is_none_or(|(playing, _)| playing != id)
        };
        let hide: HashSet<usize> = self.rows[start..end]
            .iter()
            .filter_map(|row| match row {
                Row::Text { item, .. } | Row::Picture { item, .. } => Some(*item),
                _ => None,
            })
            .filter(|&at| hides(at, &self.items[at].event_id))
            .collect();
        for (line, row) in self.rows[start..end].iter().enumerate() {
            let y = first_y + line as u16;
            let width = usize::from(inner.width);
            match row {
                Row::Gap => {}
                Row::Day(day) => {
                    put(buf, inner.x, y, &"─".repeat(width), width, Style::new().fg(look.rule));
                    put(buf, inner.x + 2, y, &format!(" {day} "), width.saturating_sub(2), Style::new().fg(look.dim));
                }
                Row::New => {
                    put(buf, inner.x, y, &"─".repeat(width), width, Style::new().fg(look.accent));
                    put(buf, inner.x + 2, y, " new ", width.saturating_sub(2), Style::new().fg(look.on_accent).bg(look.accent));
                }
                Row::Heading { mine, tone, name, time } => {
                    let name = cut(name, width.saturating_sub(10));
                    let long = name.width() as u16;
                    let x = if *mine { inner.right().saturating_sub(long + 7) } else { inner.x };
                    put(buf, x, y, &name, width, Style::new().fg(*tone).add_modifier(Modifier::BOLD));
                    put(buf, x + long + 2, y, time, 5, Style::new().fg(look.dim));
                }
                Row::Text { item, mine, block, bar, icon, text, style } => {
                    let x = side(buf, inner, y, *mine, *block, *bar, look);
                    self.lines.push((y, *item));
                    if self.picked.as_ref() == Some(&self.items[*item].event_id) {
                        buf.set_style(Rect { y, height: 1, ..inner }, Style::new().bg(look.lift));
                        put(buf, inner.x, y, "█", 1, Style::new().fg(look.accent));
                    }
                    let room = usize::from(inner.right().saturating_sub(x));
                    if hide.contains(item) {
                        put(buf, x, y, &hidden(text.width()), room, Style::new().fg(look.rule));
                    } else {
                        put(buf, x, y, text, room, *style);
                        if let Some(icon) = icon {
                            icon.draw(buf, x, y, *style);
                        }
                        mark_links(buf, &mut self.spans, &self.items[*item], (x, y, room), text, look.accent);
                    }
                }
                Row::Picture { mine, block, bar, item, part, cols, rows } => {
                    let left = side(buf, inner, y, *mine, *block, *bar, look);
                    self.lines.push((y, *item));
                    if self.picked.as_ref() == Some(&self.items[*item].event_id) {
                        put(buf, inner.x, y, "█", 1, Style::new().fg(look.accent));
                    }
                    let hide = hide.contains(item);
                    let item = &self.items[*item];
                    if self.shown.last() != Some(&item.event_id) {
                        self.shown.push(item.event_id.clone());
                    }
                    if hide {
                        put(buf, left, y, &hidden(usize::from(*cols)), usize::from(*cols), Style::new().fg(look.rule));
                        continue;
                    }
                    let decode = || item.thumb.as_deref().and_then(|bytes| preview::decode_thumbnail(bytes).ok());
                    self.pictures.entry(item.event_id.clone()).or_insert_with(decode);
                    self.moving |= matches!(self.media.get(&item.event_id), Some(Ok(reel)) if reel.moves());
                    let play = self.waits(item);
                    let Some(image) = self.inline(&item.event_id) else {
                        // An empty frame that says what belongs in it.
                        put(buf, left, y, &" ".repeat(usize::from(*cols)), usize::from(*cols), Style::new().bg(look.lift));
                        if *part == rows / 2 {
                            let label = if play { "▶".to_string() } else if item.kind == Kind::Location { "map, click to load".to_string() } else { item.kind.label().to_ascii_lowercase() };
                            let x = left + cols.saturating_sub(label.width() as u16) / 2;
                            put(buf, x, y, &label, usize::from(*cols), Style::new().fg(look.dim).bg(look.lift));
                        }
                        if (play || matches!(item.kind, Kind::Photo | Kind::Location)) && (*part == 0 || line == 0) {
                            let top = i32::from(y) - i32::from(*part);
                            self.placed.push(Placed { event_id: item.event_id.clone(), x: left, top, cols: *cols, rows: *rows, clip: inner, play });
                        }
                        continue;
                    };
                    let pixel = |x: u16, half: u32| {
                        let (w, h) = (u32::from(*cols), u32::from(*rows) * 2);
                        let half = u32::from(*part) * 2 + half;
                        let color = average(image, u32::from(x), half, w, h);
                        Color::from(if shades.is_empty() { color } else { theme::tint(shades, color) })
                    };
                    for x in 0..*cols {
                        put(buf, left + x, y, "▀", 1, Style::new().fg(pixel(x, 0)).bg(pixel(x, 1)));
                    }
                    if play && *part == rows / 2 {
                        put(buf, left + cols.saturating_sub(3) / 2, y, " ▶ ", usize::from(*cols), Style::new().fg(look.on_accent).bg(look.accent));
                    }
                    if *part == 0 || line == 0 {
                        self.placed.push(Placed {
                            event_id: item.event_id.clone(),
                            x: left,
                            top: i32::from(y) - i32::from(*part),
                            cols: *cols,
                            rows: *rows,
                            clip: inner,
                            play,
                        });
                    }
                }
            }
        }
        {
            for (i, (n, state, words)) in waiting.iter().enumerate() {
                let y = inner.bottom() + i as u16;
                let mut text = words.clone();
                if covered && self.pointer.is_none_or(|(_, at)| at != y) {
                    text = hidden(text.width());
                }
                let block = (text.width() as u16).min(inner.width.saturating_sub(6));
                let x = side(buf, inner, y, true, block, look.dim, look);
                let room = usize::from(inner.right().saturating_sub(x));
                put(buf, x, y, &cut(&text, room), room, Style::new().fg(look.dim));
                if *state != Icon::Sending {
                    state.draw(buf, x - 4, y, Style::new().fg(look.accent));
                    self.buttons.push((Choice { x: inner.x, y, w: inner.width, key: Key::Char('r') }, Some(*n)));
                }
            }
        }
        if let Some((icon, word)) = footer {
            let y = inner.bottom() + waiting.len() as u16;
            let word = cut(&word, usize::from(inner.width.saturating_sub(3)));
            let x = inner.right() - word.width() as u16;
            let calm = matches!(icon, Icon::Sending | Icon::Sent | Icon::Delivered);
            let style = Style::new().fg(if calm { look.dim } else { look.accent });
            icon.draw(buf, x - 3, y, style);
            put(buf, x, y, &word, word.width(), style);
            if let Some(at) = self.stuck().filter(|_| matches!(icon, Icon::Failed | Icon::Unsure)) {
                self.buttons.push((Choice { x: inner.x, y, w: inner.width, key: Key::Char('r') }, Some(self.pending[at].n)));
            }
        }
        Ok(())
    }

    /// The line to write on, at the bottom of `area`. Returns how many lines it took.
    fn draw_writing(&mut self, buf: &mut Buffer, area: Rect) -> u16 {
        let look = self.theme();
        let width = usize::from(area.width);
        // The text of each line, and whether the cursor is on one of its letters.
        let mut marks = Vec::new();
        let lines: Vec<String> = match &self.compose {
            Some(compose) => {
                // One cell is left for the cursor after the last letter.
                self.sheet.width = width.saturating_sub(3).max(1);
                let rows = edit::rows(&compose.text, self.sheet.width);
                let cursor = edit::row_of(&rows, compose.text.at());
                // It scrolls only when the cursor would leave, so a click does not move the text.
                let top = self.sheet.top.clamp((cursor + 1).saturating_sub(SHEET_H), cursor).min(rows.len().saturating_sub(SHEET_H));
                self.sheet.top = top;
                let end = |n: usize, row: &std::ops::Range<usize>| n == cursor && row.end == compose.text.at() && compose.text.selection().is_none();
                let shown = rows.iter().enumerate().skip(top).take(SHEET_H);
                let lines = shown.map(|(n, row)| {
                    let mut line = compose.text[row.clone()].to_string();
                    if end(n, row) {
                        // Spaces that hang over the edge must not push it out of sight.
                        while line.width() > self.sheet.width && line.ends_with(' ') {
                            line.pop();
                        }
                        line.push(CURSOR);
                    }
                    marks.push((row.clone(), n == cursor && !end(n, row)));
                    line
                });
                lines.collect()
            }
            None => {
                let shown = |draft: &String| if self.covered() { hidden(draft.width()) } else { one_line(draft) };
                let draft = self.drafts.get(self.open.as_deref().unwrap_or("")).map(shown);
                vec![cut(&draft.unwrap_or_else(|| "write a message".to_string()), width.saturating_sub(2))]
            }
        };
        let pieces = self.pad();
        let packed = pack(&pieces, width);
        let prompt_lines = if pieces.is_empty() { self.prompt().map(|text| wrap(&text, width)).unwrap_or_default() } else { Vec::new() };
        let used = (1 + lines.len() as u16 + prompt_lines.len() as u16 + packed.len() as u16).min(area.height);
        let mut y = area.bottom() - used;
        put(buf, area.x, y, &"─".repeat(width), width, Style::new().fg(look.rule));
        let asking = self.doing == Doing::Delete;
        let style = if asking { Style::new().fg(look.on_accent).bg(look.accent) } else { Style::new().fg(look.accent) };
        for line in &prompt_lines {
            y += 1;
            put(buf, area.x, y, line, width, style);
        }
        let chip = Style::new().fg(look.accent).bg(look.lift);
        for row in &packed {
            y += 1;
            let mut x = area.x;
            for piece in row {
                let w = piece.label.width() as u16;
                put(buf, x, y, &piece.label, usize::from(w), chip);
                self.choices.push(Choice { x, y, w, key: piece.key });
                x += w + 2;
            }
        }
        let color = if self.compose.is_some() { look.text } else { look.dim };
        if self.compose.is_some() {
            self.sheet.area = Rect { x: area.x + 2, y: y + 1, width: area.width.saturating_sub(2), height: lines.len() as u16 }.intersection(area);
        }
        for (n, line) in lines.iter().enumerate() {
            y += 1;
            put(buf, area.x, y, ">", 1, Style::new().fg(if self.compose.is_some() { look.accent } else { look.rule }));
            put(buf, area.x + 2, y, line, width - 2, Style::new().fg(color));
            let (Some(compose), Some((row, on))) = (&self.compose, marks.get(n)) else { continue };
            let chosen = compose.text.selection();
            for (piece, from, wide) in cells(line) {
                let at = row.start + piece.start;
                let picked = chosen.as_ref().is_some_and(|chosen| chosen.contains(&at));
                if picked || (*on && chosen.is_none() && at == compose.text.at()) {
                    let spot = Rect { x: area.x + 2 + from as u16, y, width: wide as u16, height: 1 };
                    buf.set_style(spot.intersection(area), Style::new().fg(look.on_accent).bg(look.accent));
                }
            }
        }
        if self.compose.is_none() && pieces.is_empty() {
            // After "attach" in the list, so that one wins.
            self.writer = Some(Choice { x: area.x, y, w: area.width, key: Key::Enter });
        }
        if (self.compose.is_none() || self.blank()) && pieces.is_empty() && self.unsent(self.open.as_deref().unwrap_or("")).is_none() && width > 30 {
            let w = if VISUAL.get() { 9 } else { 6 };
            self.button(buf, area.right() - w - 1, y, (Icon::Attach, "attach", Key::Char('a')));
        }
        used
    }

    fn draw_photo(&mut self, buf: &mut Buffer, area: Rect) -> Result<()> {
        let look = self.theme();
        let mut x = 1u16;
        if area.width < TWO_PANES {
            x += self.mark_back(buf, 1, area.y);
        }
        let Some(item) = self.items.iter().find(|item| Some(&item.event_id) == self.viewing.as_ref()) else { return Ok(()) };
        let photos = self.photos();
        let place = photos.iter().position(|id| *id == item.event_id).map_or(0, |n| n + 1);
        let who = if item.mine { "you".to_string() } else { item.speaker() };
        let [_, time, ..] = self.store.local_time(item.ts)?;
        let wide = usize::from(area.right().saturating_sub(x));
        let count = match &self.wide {
            Some(Wide::Pages { page, pages, .. }) if *pages > 0 => format!("page {page} of {pages}"),
            None if place > 0 => format!("{place} of {}", photos.len()),
            _ => String::new(),
        };
        let title = format!("{}  {time}  {count}", one_line(&who));
        put(buf, x, area.y, &cut(&title, wide), wide, Style::new().fg(look.accent).add_modifier(Modifier::BOLD));
        let under = match &self.full {
            None if matches!(self.wide, Some(Wide::Map { .. })) => "Asking Apple for the map".to_string(),
            None if self.wide.is_some() => "Opening the PDF".to_string(),
            None if item.kind != Kind::Photo => one_line(item.caption.as_deref().unwrap_or("")),
            None => "Loading full size".to_string(),
            Some(Ok(_)) if self.wide.is_some() => one_line(&item.blurb()),
            Some(Err(why)) => why.clone(),
            Some(Ok(_)) => one_line(item.caption.as_deref().unwrap_or("")),
        };
        let mut caption = usize::from(area.width).saturating_sub(2);
        let mut right = area.right();
        for (word, key) in self.wide_choices().into_iter().rev() {
            let w = word.len() as u16;
            right = right.saturating_sub(w + 1);
            put(buf, right, area.bottom() - 1, word, word.len(), Style::new().fg(look.on_accent).bg(look.accent));
            self.buttons.push((Choice { x: right, y: area.bottom() - 1, w, key }, None));
            caption = usize::from(right).saturating_sub(2);
        }
        put(buf, 1, area.bottom() - 1, &cut(&under, caption), caption, Style::new().fg(look.text));
        self.moving = matches!(self.media.get(&item.event_id), Some(Ok(reel)) if reel.moves()) && self.full.is_none();
        let room = Rect { y: area.y + 1, height: area.height - 2, ..area };
        let Some(image) = self.viewed() else { return Ok(()) };
        // The whole photo, as large as it fits. A cell is twice as tall as it is wide.
        let (w, h) = (image.width(), image.height());
        let rows = (u32::from(room.width) * h / w / 2).clamp(1, room.height.into());
        let cols = (rows * 2 * w / h).clamp(1, room.width.into());
        let (left, top) = (room.x + (room.width - cols as u16) / 2, room.y + (room.height - rows as u16) / 2);
        for (x, y) in (0..rows).flat_map(|y| (0..cols).map(move |x| (x, y))) {
            let pixel = |half| Color::from(average(image, x, y * 2 + half, cols, rows * 2));
            put(buf, left + x as u16, top + y as u16, "▀", 1, Style::new().fg(pixel(0)).bg(pixel(1)));
        }
        let placed = Placed { event_id: item.event_id.clone(), x: left, top: top.into(), cols: cols as u16, rows: rows as u16, clip: room, play: false };
        self.placed.push(placed);
        Ok(())
    }

    /// Shows the keys that did not fit, or closes help.
    fn turn_help(&mut self, more: bool) {
        self.help_page.0 = self.help_page.1;
        self.help = more && self.help_page.0 > 0;
    }

    fn draw_help(&mut self, buf: &mut Buffer) {
        let look = self.theme();
        let lines = [
            ("arrows", "move or scroll".to_string()),
            ("enter", "open the chat".to_string()),
            ("enter", "write, then send".to_string()),
            ("i", "edit your message".to_string()),
            ("alt enter", "new line while writing".to_string()),
            ("shift arrows", "select. or drag over the text".to_string()),
            ("alt arrows", "a word at a time".to_string()),
            ("cmd a c x v", "select all, copy, cut, paste".to_string()),
            ("cmd z", "undo. with shift, redo".to_string()),
            ("a", "attach a file".to_string()),
            ("s or click", "reply, react, or more".to_string()),
            ("P", "people, your address book".to_string()),
            ("click a link", "open it. c in s copies it".to_string()),
            ("o", "open or play".to_string()),
            ("v", "record a voice note".to_string()),
            ("esc", "back to the chats".to_string()),
            ("x", "hide or show messages".to_string()),
            (",", "settings".to_string()),
            ("/", "find a chat or a message".to_string()),
            ("end", "newest message".to_string()),
            ("alt up/down", "previous or next chat".to_string()),
            ("t", "next theme".to_string()),
            ("u", "mark this chat unseen".to_string()),
            ("m", "mute this chat".to_string()),
            (".", "chat options".to_string()),
            ("\\", "fold the chat list".to_string()),
            ("w", "link an account".to_string()),
            ("b", "begin a chat".to_string()),
            ("r", "retry, or reconnect".to_string()),
            ("q", "quit".to_string()),
        ];
        // Only the menu-bar app can do these.
        let mut lines = lines.to_vec();
        if self.shelf {
            let end = lines.len() - 1;
            let place = [
                ("cmd enter", if self.panel { "open the window" } else { "back to the panel" }),
                ("drag", "top line, or cmd drag"),
                ("cmd 1 to 9", "move, like a number pad"),
                ("cmd 0", "reset size and position"),
                ("cmd t", "keep on top"),
                ("cmd + -", "text size"),
            ];
            lines.splice(end..end, place.map(|(key, what)| (key, what.to_string())));
        }
        let (w, h) = (52.min(buf.area.width), (lines.len() as u16 + 4).min(buf.area.height));
        let area = Rect::new((buf.area.width - w) / 2, (buf.area.height - h) / 2, w, h);
        // A picture behind the box would be painted over it in the window.
        self.placed.clear();
        for y in area.top()..area.bottom() {
            put(buf, area.x, y, &" ".repeat(w.into()), w.into(), Style::new().fg(look.text).bg(look.lift));
        }
        let title = format!("{:<width$}", "  keys", width = usize::from(w));
        put(buf, area.x, area.y, &title, w.into(), Style::new().fg(look.on_accent).bg(look.accent));
        let gap = u16::from(area.height > lines.len() as u16 + 2);
        let room = usize::from(area.height - 1 - gap);
        let from = self.help_page.0;
        // The last line says there is more, unless the rest fits.
        let fits = if lines.len() - from > room { room - 1 } else { room };
        self.help_page.1 = if from + fits < lines.len() { from + fits } else { 0 };
        for (y, (key, what)) in (area.y + 1 + gap..area.bottom()).zip(lines.iter().skip(from).take(fits)) {
            put(buf, area.x + 2, y, key, 12, Style::new().fg(look.accent).add_modifier(Modifier::BOLD));
            put(buf, area.x + 15, y, what, usize::from(w.saturating_sub(16)), Style::new().fg(look.text));
        }
        if self.help_page.1 > 0 {
            put(buf, area.x + 2, area.bottom() - 1, "any key for more, esc closes", usize::from(w.saturating_sub(3)), Style::new().fg(look.dim));
        }
    }

    /// The keys for this moment. The short set is what fits on the menu panel.
    fn hint(&self, short: bool) -> &'static str {
        let editing = self.compose.as_ref().is_some_and(|compose| compose.edit.is_some());
        let asking = self.linking.is_some() || self.beginning.is_some() || self.history_pin.is_some();
        match (&self.wide, short) {
            (Some(Wide::Map { .. }), false) => return "arrows move   + - zoom   o Maps   esc close ",
            (Some(Wide::Pages { .. }), false) => return "left/right pages   s save   esc close ",
            (Some(Wide::Map { .. }), true) => return "+ -  o  esc ",
            _ => {}
        }
        match (self.viewing.is_some(), asking, editing, self.compose.is_some(), self.typing, self.pane, short) {
            (true, _, _, _, _, _, true) => "< >  s  esc ",
            (true, _, _, _, _, _, false) => "left/right more   s save   esc close ",
            (_, true, _, _, _, _, _) => "esc cancel ",
            _ if self.settings.is_some() => if short { "enter  esc " } else { "arrows move   enter change   esc done " },
            _ if self.people.as_ref().is_some_and(|people| people.note.is_some()) => if short { "enter  esc " } else { "enter save   alt enter new line   esc cancel " },
            _ if self.people.as_ref().is_some_and(|people| people.joining.is_some()) => if short { "enter  esc " } else { "enter join   esc cancel " },
            _ if self.people.as_ref().is_some_and(|people| people.typing) => if short { "enter  esc " } else { "type a name or number   enter done   esc clear " },
            _ if self.people.is_some() => if short { "enter  /  n  m  c  esc " } else { "enter open chat   / find   n note   m join   c copy   esc chats " },
            (_, _, true, _, _, _, true) => "enter  esc ",
            (_, _, true, _, _, _, false) => "enter send   esc stop ",
            (_, _, _, true, _, _, true) => "enter  esc ",
            (_, _, _, true, _, _, false) => "enter send   tab attach   alt enter new line   esc stop ",
            (_, _, _, _, true, _, true) => "enter  esc ",
            (_, _, _, _, true, _, false) => "type a name or words   enter open   esc cancel ",
            (_, _, _, _, _, Pane::List, true) => "enter  /  b  ? ",
            (_, _, _, _, _, Pane::List, false) => "enter open   / find   b new   u unseen   , settings   ? help ",
            (_, _, _, _, _, Pane::Thread, true) => "enter  s  esc ",
            (_, _, _, _, _, Pane::Thread, false) => "enter write   s pick   o open   . options   esc chats   ? help ",
        }
    }

    fn status_line(&self) -> String {
        format!(" {} {} ", if self.live() { "●" } else { "○" }, self.status)
    }

    fn draw_status(&self, buf: &mut Buffer, area: Rect) {
        let look = self.theme();
        let width = usize::from(area.width);
        buf.set_style(area, Style::new().fg(if self.live() { look.on_accent } else { look.ink }).bg(if self.live() { look.accent } else { look.dim }));
        let long = self.hint(false);
        let keys = if status_fits(self.status_line().width(), long, width) { long } else { self.hint(true) };
        let status = self.status_line();
        put(buf, area.x, area.y, &cut(&status, width), width, Style::new());
        if status_fits(status.width(), keys, width) {
            put(buf, area.right() - keys.width() as u16, area.y, keys, keys.width(), Style::new());
        }
    }

    pub fn picture(&self, event_id: &str) -> Option<&RgbImage> {
        if self.viewing.is_some() { self.viewed() } else { self.inline(event_id) }
    }
}

fn status_fits(status: usize, keys: &str, width: usize) -> bool {
    status + keys.width() + 2 <= width
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64)
}

/// `Mon 7 Dec 2026`. The chat list drops the weekday.
fn day_name(date: &str, weekday: &str, number: &str, month: &str) -> String {
    let pick = |names: &'static str, index: usize| names.get(index * 3..index * 3 + 3).unwrap_or("   ");
    let weekday = pick("SunMonTueWedThuFriSat", weekday.parse().unwrap_or(0));
    let month = pick("JanFebMarAprMayJunJulAugSepOctNovDec", month.parse::<usize>().unwrap_or(1).saturating_sub(1));
    format!("{weekday} {} {month} {}", number.trim_start_matches('0'), date.get(..4).unwrap_or(""))
}

/// Puts unsent words back where they were written, unless something newer is there.
/// Puts a failed send back. An edit returns to the composer. Anything else returns to the draft.
fn put_back(drafts: &mut HashMap<String, String>, compose: &mut Option<Compose>, room: String, text: String, edit: Option<String>) {
    if let Some(id) = edit {
        if compose.is_none() && !text.is_empty() {
            *compose = Some(Compose { room, text: text.into(), reply: None, edit: Some(id), fresh: false, secret: None, file: None, path: None });
        }
        return;
    }
    give_back(drafts, compose, room, text);
}

fn give_back(drafts: &mut HashMap<String, String>, compose: &mut Option<Compose>, room: String, text: String) {
    match compose {
        Some(compose) if compose.room == room => {
            if compose.text.is_empty() && compose.path.is_none() {
                compose.text = text.into();
            }
        }
        _ if text.is_empty() => {}
        _ => drop(drafts.entry(room).or_insert(text)),
    }
}

fn erase(text: &mut Editor, step: Step) -> bool {
    text.erase(step);
    true
}

fn attach(compose: &mut Compose, path: &std::path::Path, status: &mut String) {
    match files::attach(path) {
        Ok(file) => compose.file = Some(file),
        Err(err) => *status = one_line(&format!("not attached: {err}")),
    }
}

/// How the bridge finds the message someone is answering.
fn target(item: &Item) -> Value {
    json!({"id": item.event_id, "sender": item.sender, "mine": item.mine, "text": item.blurb()})
}

/// What to call an attachment on disk.
fn file_name(item: &Item) -> String {
    let end = match item.kind {
        Kind::Voice | Kind::Audio => "ogg",
        Kind::Video | Kind::Gif => "mp4",
        Kind::Sticker => "webp",
        _ => return item.filename.clone().unwrap_or_else(|| "file".to_string()),
    };
    format!("still-{}.{end}", item.ts)
}

/// Colors the links in one line of a message, and remembers where they are for a click.
fn mark_links(buf: &mut Buffer, spans: &mut Vec<(u16, u16, u16, String)>, item: &Item, (x, y, room): (u16, u16, usize), text: &str, color: Color) {
    let all = links::find(item.text.as_deref().or(item.caption.as_deref()).unwrap_or(""));
    if all.is_empty() {
        return;
    }
    for (at, piece) in text.split_inclusive(' ').scan(0, |used, piece| {
        let start = *used;
        *used += piece.width();
        Some((start, piece))
    }) {
        let word = piece.trim_end();
        let Some(link) = links::under(&all, word, at == 0) else { continue };
        let shown = if link.contains(word) { word } else { links::trim(word) };
        let w = shown.width().min(room.saturating_sub(at)) as u16;
        if w > 0 {
            let (left, link) = (x + at as u16, link.clone());
            buf.set_style(Rect::new(left, y, w, 1), Style::new().fg(color).add_modifier(Modifier::UNDERLINED));
            spans.push((left, y, w, link));
        }
    }
}

/// Linking inside the app. The warning comes before anything is started.
fn played(kind: Kind) -> Option<bool> {
    match kind {
        Kind::Voice | Kind::Audio => Some(false),
        Kind::Video | Kind::Gif => Some(true),
        _ => None,
    }
}

/// The number WhatsApp gives Meta AI. The bridge files its chat under it.
const META_AI: &str = "!wa/13135550002@s.whatsapp.net";

fn room_of(net: Net, text: &str) -> Option<String> {
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if !(8..=20).contains(&digits.len()) {
        return None;
    }
    Some(match net {
        Net::WhatsApp => format!("!wa/{digits}@s.whatsapp.net"),
        Net::Instagram => format!("!ig/{digits}"),
        Net::Messenger => format!("!fb/{digits}"),
        // Telegram chats are started on the phone for now.
        Net::Telegram => return None,
    })
}

fn draw_begin(buf: &mut Buffer, area: Rect, look: &Theme, beginning: &Beginning, links: &[Link]) -> Vec<Choice> {
    let lines = match beginning {
        Beginning::Pick => {
            let mut lines = vec!["New chat".to_string(), String::new()];
            for (n, link) in links.iter().enumerate() {
                let state = if link.live { "live" } else { "offline" };
                lines.push(format!("{}  {:<10} {state}", n + 1, link.net.name()));
            }
            lines.extend([String::new(), "press a number for a live account     esc goes back".to_string()]);
            lines
        }
        Beginning::Who { net, text } => {
            let ask = match net {
                Net::WhatsApp => "Phone number, with the country code",
                Net::Instagram => "Instagram id",
                Net::Messenger => "Facebook id",
                Net::Telegram => "Telegram id",
            };
            let mut lines = vec![format!("New {} chat", net.name()), String::new(), ask.to_string(), text.clone(), String::new(), "enter continues     esc goes back".to_string()];
            if *net == Net::WhatsApp {
                lines.push("m opens Meta AI".to_string());
            }
            lines
        }
        Beginning::Way { .. } => vec![
            "New Messenger chat".to_string(),
            String::new(),
            "y encrypts it. n leaves it plain.".to_string(),
            "This cannot be changed later.".to_string(),
            "An encrypted chat is never sent as plain text.".to_string(),
            String::new(),
            "esc goes back".to_string(),
        ],
    };
    settings::draw_page(buf, area, look, &lines, false)
}

fn draw_link(buf: &mut Buffer, area: Rect, look: &Theme, linking: &Linking, states: [&str; Net::COUNT]) -> Vec<Choice> {
    let lines = match linking {
        Linking::Pick => {
            let mut lines = vec!["Accounts".to_string(), String::new()];
            for (net, state) in Net::ALL.into_iter().zip(states) {
                lines.push(format!("{}  {:<10} {state:<10}", net as usize + 1, net.name()));
            }
            lines.extend([String::new(), "press a number to link     esc goes back".to_string()]);
            lines
        }
        Linking::Warn(net) => {
            let name = net.name();
            let how = match net {
                Net::WhatsApp => ["still becomes a linked device on your account.", "enter shows the code     esc goes back"],
                Net::Instagram => ["You sign in on Instagram's own page, in a window that opens.", "enter opens the sign-in page     esc goes back"],
                Net::Messenger => ["You sign in on Facebook's own page, in a window that opens.", "enter opens the sign-in page     esc goes back"],
                Net::Telegram => ["You need an API key of your own from my.telegram.org, then you scan a code.", "enter continues     esc goes back"],
            };
            let risk = if *net == Net::Telegram {
                "Telegram allows apps like still, but it can limit an account that looks automated.".to_string()
            } else {
                format!("{name} does not allow unofficial apps, and it can lock or ban an account that uses one.")
            };
            let mut lines = vec![format!("Link {name}"), String::new(), how[0].to_string(), risk, String::new()];
            if *net == Net::Messenger {
                lines.extend(login::ENCRYPTED.map(str::to_string));
                lines.push(String::new());
            }
            lines.push(how[1].to_string());
            lines
        }
        Linking::Wait(net) => vec![format!("Waiting for {}", net.name())],
        Linking::Browser(net, open) => {
            let name = if *net == Net::Messenger { "Facebook" } else { net.name() };
            let mut lines = vec![format!("Sign in to {name}"), String::new()];
            if *open {
                lines.push("A window with the real sign-in page is open.".to_string());
                lines.push("Sign in there. It closes by itself when you are done.".to_string());
                lines.push("still does not read your password.".to_string());
            } else {
                lines.push("The window closed before you were signed in.".to_string());
            }
            lines.push(String::new());
            if !open {
                lines.push("enter opens it again".to_string());
            }
            lines.extend(["c  copy the login from a browser instead".to_string(), "esc goes back".to_string()]);
            lines
        }
        Linking::Login(net, wrong) => {
            let name = if *net == Net::Messenger { "Facebook" } else { net.name() };
            let mut lines = vec![format!("Copy your {name} login"), String::new()];
            lines.extend(login::steps(*net));
            lines.extend([
                "A clipboard history app may keep what you copied. Clear it there.".to_string(),
                String::new(),
                wrong.clone(),
                String::new(),
                "enter reads the clipboard     esc goes back".to_string(),
            ]);
            lines
        }
        Linking::Typed { asks: Typing::Keys, text, wrong, .. } => {
            let mut lines = vec![
                "Your Telegram API key".to_string(),
                String::new(),
                "1  Open my.telegram.org and log in with your phone number.".to_string(),
                "2  Open API development tools and create an app. Any name works.".to_string(),
                "3  Type the api_id, a space, then the api_hash. cmd v pastes.".to_string(),
                String::new(),
                format!("> {text}_"),
            ];
            if *wrong {
                lines.push("That is not an api_id and a 32-letter api_hash.".to_string());
            }
            lines.extend([
                String::new(),
                "The key stays in the encrypted Telegram file on this Mac.".to_string(),
                "enter continues     esc goes back".to_string(),
            ]);
            lines
        }
        Linking::Typed { asks: Typing::Password, text, wrong, .. } => {
            let mut lines = vec![
                "Telegram password".to_string(),
                String::new(),
                "Your account has two-step verification. Type its password.".to_string(),
                String::new(),
                format!("> {}_", "•".repeat(text.chars().count())),
            ];
            if *wrong {
                lines.push("That password was wrong, or empty. Try again.".to_string());
            }
            lines.extend([
                String::new(),
                "It goes only to Telegram, and is not saved.".to_string(),
                "enter continues     esc goes back".to_string(),
            ]);
            lines
        }
        Linking::Code(net, code) => {
            let (wide, high) = (code.first().map_or(0, |line| line.chars().count()) as u16, code.len() as u16);
            if area.height >= high + 2 && area.width >= wide {
                let (x, y) = (area.x + (area.width - wide) / 2, area.y + (area.height - high) / 2 + 1);
                let how = if *net == Net::Telegram {
                    "Telegram on your phone, Settings, Devices, Link Desktop Device"
                } else {
                    "WhatsApp on your phone, Settings, Linked devices, Link a device"
                };
                let room = usize::from(area.width);
                put(buf, area.x + area.width.saturating_sub(how.len() as u16) / 2, y - 1, how, room, Style::new().fg(look.text));
                for (y, line) in (y..).zip(code) {
                    put(buf, x, y, line, room, Style::new().fg(Color::Rgb(0, 0, 0)).bg(Color::Rgb(255, 255, 255)));
                }
                return Vec::new();
            }
            vec!["Make this window bigger".to_string(), "to fit the code".to_string()]
        }
    };
    settings::draw_page(buf, area, look, &lines, matches!(linking, Linking::Login(..)))
}

/// The name, where a chat would be.
fn draw_brand(buf: &mut Buffer, area: Rect, look: &Theme) {
    let (wide, high) = (brand::WORD[0].len() as u16, brand::WORD.len() as u16 / 2);
    if area.width < wide + 4 || area.height < high + 8 {
        return;
    }
    let (left, top) = (area.x + (area.width - wide) / 2, area.y + (area.height - high) / 2 - 1);
    brand::pixels(&brand::WORD, |x, y, light| {
        let color = if light { look.accent } else { look.text };
        let cell = &mut buf[(left + x as u16, top + y as u16 / 2)];
        if y % 2 == 0 {
            cell.set_symbol("▀").set_fg(color);
        } else if cell.symbol() == "▀" {
            cell.set_bg(color);
        } else {
            cell.set_symbol("▄").set_fg(color);
        }
    });
    let line = brand::LINE;
    put(buf, area.x + (area.width - line.len() as u16) / 2, top + high + 1, line, line.len(), Style::new().fg(look.dim));
}

/// Draws the edge of a message and returns where its words start. Yours sits on the right, on a panel.
fn side(buf: &mut Buffer, inner: Rect, y: u16, mine: bool, block: u16, bar: Color, look: &Theme) -> u16 {
    if !mine {
        put(buf, inner.x, y, "▌", 1, Style::new().fg(bar));
        return inner.x + 2;
    }
    let x = inner.right().saturating_sub(block + 3).max(inner.x);
    buf.set_style(Rect::new(x, y, inner.right() - x, 1), Style::new().bg(look.lift));
    put(buf, inner.right() - 1, y, "▐", 1, Style::new().fg(bar));
    x + 1
}

/// What the message says, with its kind in front when it is not text.
fn words(item: &Item) -> String {
    let blurb = item.blurb();
    let kind = item.kind.label().to_ascii_lowercase();
    if matches!(item.kind, Kind::Text | Kind::Notice) {
        blurb
    } else if blurb.starts_with(&kind) {
        format!("[{blurb}]")
    } else {
        format!("[{kind}] {blurb}")
    }
}

/// The same with a small picture in place of the brackets, where pictures can be drawn.
fn signed(item: &Item) -> (Option<Icon>, String) {
    let icon = match item.kind {
        Kind::Photo | Kind::Gallery => Icon::Photo,
        Kind::Video => Icon::Video,
        Kind::Voice => Icon::Voice,
        Kind::Audio => Icon::Audio,
        Kind::File => Icon::File,
        Kind::Location => Icon::Place,
        Kind::Poll => Icon::Poll,
        _ => return (None, words(item)),
    };
    if !VISUAL.get() {
        return (None, words(item));
    }
    let (blurb, kind) = (item.blurb(), item.kind.label().to_ascii_lowercase());
    (Some(icon), if blurb.starts_with(&kind) { blurb } else { format!("{kind}: {blurb}") })
}

/// What stands in for words someone nearby should not read.
fn hidden(width: usize) -> String {
    "░".repeat(width)
}

/// The part of a long message where the words are.
fn around(text: &str, words: &str) -> String {
    let lower = text.to_lowercase();
    let before = lower.find(&words.to_lowercase()).map_or(0, |at| lower[..at].chars().count());
    if before < 18 { text.to_string() } else { format!("…{}", text.chars().skip(before - 14).collect::<String>()) }
}

/// A stranger's text, safe to put in cells.
fn one_line(text: &str) -> String {
    printable(&text.replace(['\n', '\t'], " "))
}

fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, width: usize, style: Style) {
    if buf.area.contains((x, y).into()) {
        if VISUAL.get() {
            buf.set_stringn(x, y, visual(text), width, style);
        } else {
            buf.set_stringn(x, y, text, width, style);
        }
    }
}

thread_local! {
    /// Set while the pixel window draws. A terminal orders right-to-left text itself.
    pub static VISUAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Text in the order it is seen, left to right, with Arabic letters joined.
fn visual(text: &str) -> std::borrow::Cow<'_, str> {
    // Hebrew, Arabic, and the other right-to-left scripts start here.
    if text.chars().all(|c| c < '\u{590}') {
        return text.into();
    }
    let info = unicode_bidi::BidiInfo::new(text, None);
    if !info.has_rtl() {
        return text.into();
    }
    let text = ar_reshaper::ArabicReshaper::default().reshape(text);
    let info = unicode_bidi::BidiInfo::new(&text, None);
    let mut out = String::new();
    for paragraph in &info.paragraphs {
        let (levels, runs) = info.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            if levels[run.start].is_ltr() {
                out.push_str(&text[run]);
                continue;
            }
            for piece in text[run].graphemes(true).rev() {
                let mirrored = match piece {
                    "(" => ")",
                    ")" => "(",
                    "[" => "]",
                    "]" => "[",
                    "<" => ">",
                    ">" => "<",
                    "«" => "»",
                    "»" => "«",
                    same => same,
                };
                out.push_str(mirrored);
            }
        }
    }
    out.into()
}

/// Each letter of a line, with the cell it is drawn in and how many it takes. Right-to-left
/// words are found as they are seen. Joined Arabic letters can be a cell off.
fn cells(text: &str) -> Vec<(std::ops::Range<usize>, usize, usize)> {
    let mut pieces: Vec<_> = text.grapheme_indices(true).map(|(at, piece)| at..at + piece.len()).collect();
    if VISUAL.get() && text.chars().any(|c| c >= '\u{590}') {
        let info = unicode_bidi::BidiInfo::new(text, None);
        if info.has_rtl() {
            let mut seen = Vec::new();
            for paragraph in &info.paragraphs {
                let (levels, runs) = info.visual_runs(paragraph, paragraph.range.clone());
                for run in runs {
                    let within = pieces.iter().filter(|piece| run.contains(&piece.start)).cloned();
                    if levels[run.start].is_ltr() { seen.extend(within) } else { seen.extend(within.rev()) }
                }
            }
            pieces = seen;
        }
    }
    let mut x = 0;
    let place = |piece: std::ops::Range<usize>| {
        let wide = text[piece.clone()].width();
        x += wide;
        (piece, x - wide, wide)
    };
    pieces.into_iter().map(place).collect()
}

fn cut(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for piece in text.graphemes(true) {
        used += piece.width();
        if used >= width {
            break;
        }
        out.push_str(piece);
    }
    out.push('…');
    out
}

/// Fits the words across as few rows as the width allows, with two spaces between them.
fn pack(pieces: &[Piece], width: usize) -> Vec<Vec<Piece>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut used = 0usize;
    for piece in pieces {
        let wide = piece.label.width().max(1);
        if !row.is_empty() && used + 2 + wide > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        used += wide + usize::from(!row.is_empty()) * 2;
        row.push(Piece { label: piece.label.clone(), key: piece.key });
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split_inclusive(' ') {
        let wide = word.trim_end().width();
        if used > 0 && used + wide > width {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
            used = 0;
        }
        for piece in word.graphemes(true) {
            let wide = piece.width();
            if used + wide > width {
                if piece == " " {
                    continue;
                }
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push_str(piece);
            used += wide;
        }
    }
    lines.push(line.trim_end().to_string());
    lines
}

/// Only the header is read, so a long chat lays out without decoding its pictures.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    (size.0 > 0 && size.1 > 0 && size.0 <= 4096 && size.1 <= 4096).then_some(size)
}

/// The largest box that keeps the shape. A cell is twice as tall as it is wide.
fn picture_cells(w: u32, h: u32, max_cols: u32) -> (u16, u16) {
    let max_cols = PIC_COLS.min(max_cols);
    let rows = (max_cols * h / w / 2).clamp(1, PIC_ROWS);
    let cols = (rows * 2 * w / h).clamp(1, max_cols);
    (cols as u16, rows as u16)
}

/// A new private file, named after the time. An existing file is never replaced.
fn save_new(folder: &std::path::Path, bytes: &[u8]) -> Result<String> {
    let kind = image::guess_format(bytes)?.extensions_str()[0];
    let name = format!("still-{}.{kind}", now_ms());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(folder.join(&name))?, bytes)?;
    Ok(name)
}

/// The mean color of the part of the picture behind one half cell.
pub fn average(image: &RgbImage, x: u32, y: u32, w: u32, h: u32) -> [u8; 3] {
    let span = |at: u32, of: u32, size: u32| {
        let from = (at * size / of).min(size - 1);
        from..((at + 1) * size / of).clamp(from + 1, size)
    };
    let mut sum = [0u32; 3];
    let mut count = 0;
    for py in span(y, h, image.height()) {
        for px in span(x, w, image.width()) {
            for (total, part) in sum.iter_mut().zip(image.get_pixel(px, py).0) {
                *total += u32::from(part);
            }
            count += 1;
        }
    }
    sum.map(|total| (total / count) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, glyphs};

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        app.draw(&mut buf).unwrap();
        let rows = buf.content.chunks(width.into());
        rows.map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n").collect()
    }

    fn press(app: &mut App, keys: &[Key]) {
        for &key in keys {
            assert!(!app.key(key, Mods::default()).unwrap());
        }
    }

    fn say(app: &mut App, room: &str, id: &str, body: &str) {
        let event = json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": "@x", "still.name": "me",
            "origin_server_ts": now_ms() + 1000, "content": {"msgtype": "m.text", "body": body}});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
    }

    #[test]
    fn app_opens_at_the_newest_message_and_keeps_your_place() {
        let mut app = App::new(demo::store(3, 60).unwrap()).unwrap();
        screen(&mut app, 100, 30);
        say(&mut app, "!demo/0", "$a", "the newest words");
        let text = screen(&mut app, 100, 30);
        assert!(text.matches("the newest words").count() == 2, "{text}");
        // A contact who calls themselves "me" is not shown as you.
        assert!(!text.contains("you: the newest words"), "{text}");
        press(&mut app, &[Key::Enter, Key::PageUp]);
        let scrolled = screen(&mut app, 100, 30);
        assert!(!scrolled.contains("lines below") && !scrolled.contains("End jumps"), "{scrolled}");
        let thread = |app: &mut App| screen(app, 100, 30).lines().skip(1).map(|line| line.chars().skip(34).collect::<String>()).collect::<Vec<_>>();
        let before = thread(&mut app);
        say(&mut app, "!demo/0", "$b", "arrived while reading");
        assert_eq!(thread(&mut app)[..26], before[..26]);
        press(&mut app, &[Key::End]);
        assert!(thread(&mut app).concat().contains("arrived while reading"));
    }

    #[test]
    fn app_marks_read_only_what_was_in_front_of_you() {
        let mut app = App::new(demo::store(3, 10).unwrap()).unwrap();
        let unread = |app: &App| app.chats.iter().find(|chat| chat.room_id == "!demo/0").unwrap().unread;
        say(&mut app, "!demo/0", "$a", "one");
        assert_eq!(unread(&app), 1, "a preview from the list is not reading");
        press(&mut app, &[Key::Enter]);
        assert_eq!(unread(&app), 0);
        app.look(false).unwrap();
        say(&mut app, "!demo/0", "$b", "two");
        assert_eq!(unread(&app), 1, "another window was in front");
        app.look(true).unwrap();
        app.reload().unwrap();
        assert_eq!(unread(&app), 0);
    }

    #[test]
    fn app_finds_a_chat_and_fits_any_size() {
        let mut app = App::new(demo::store(20, 30).unwrap()).unwrap();
        press(&mut app, &[Key::Char('/'), Key::Char('D'), Key::Char('a'), Key::Char('d'), Key::Enter]);
        let opened = screen(&mut app, 60, 20);
        assert!(opened.starts_with(" < chats") && opened.lines().next().is_some_and(|line| line.contains("Dad")), "{opened}");
        app.click(3, 0).unwrap();
        assert!(screen(&mut app, 60, 20).starts_with(" still "));
        for pane in [Key::Enter, Key::Esc] {
            press(&mut app, &[pane]);
            for (width, height) in (1..130).step_by(3).flat_map(|w| (1..40).step_by(3).map(move |h| (w, h))) {
                screen(&mut app, width, height);
                press(&mut app, &[Key::PageUp]);
            }
        }
        let mut none = App::new(Store::in_memory().unwrap()).unwrap();
        press(&mut none, &[Key::Down, Key::Enter, Key::End]);
        assert!(screen(&mut none, 80, 20).contains("no chats yet"));
    }

    #[test]
    fn photo_requests_are_one_line_and_come_back_decoded() {
        let mut store = Store::in_memory().unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(3, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png.into_inner());
        let script = format!(
            r#"read k; read a; [ "$a" = 'photo $wa/1/A' ] || exit 1; echo '{{"type":"photo","id":"$wa/1/A","data":"{data}"}}'
            echo '{{"type":"photo","id":"$wa/1/B","error":"gone"}}'"#
        );
        let (ask, asks) = mpsc::channel();
        for id in ["$wa/1/X\nack 1", "$wa/1/A"] {
            ask.send(Ask::Photo(id.to_string())).unwrap();
        }
        let mut got = Vec::new();
        let mut bridge = std::process::Command::new("/bin/sh");
        bridge.args(["-c", &script]);
        let end = whatsapp::converse(Net::WhatsApp, bridge, "k", None, &mut store, Some(asks), &mut |note| {
            if let Note::Photo(id, photo) = note {
                got.push((id, photo.map(|photo| photo.image.dimensions())));
            }
        });
        assert!(end.unwrap_err().to_string().contains("stopped"), "a dead bridge is noticed while asks are open");
        assert_eq!(got[0].1, Err("This photo cannot be opened".to_string()));
        assert_eq!(got[1..], [("$wa/1/A".to_string(), Ok((3, 2))), ("$wa/1/B".to_string(), Err("gone".to_string()))]);
        drop(ask);
    }

    #[test]
    fn photo_opens_steps_and_leaves_when_deleted() {
        let mut app = App::new(demo::store(2, 40).unwrap()).unwrap();
        screen(&mut app, 120, 42);
        press(&mut app, &[Key::Enter, Key::Char('o')]);
        assert!(screen(&mut app, 120, 42).contains("4 of 4"));
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/photo.png")).unwrap();
        }
        press(&mut app, &[Key::Left]);
        assert!(screen(&mut app, 120, 42).contains("3 of 4"));
        for (width, height) in (20..130).step_by(36).flat_map(|w| (5..40).step_by(11).map(move |h| (w, h))) {
            screen(&mut app, width, height);
        }
        let id = app.viewing.clone().unwrap();
        let gone = json!({"type": "m.room.redaction", "event_id": "$gone", "room_id": "!demo/0", "sender": "@demo/0",
            "redacts": id, "still.admin": true});
        app.store.import_bridge(&json!({"events": [gone]})).unwrap();
        app.reload().unwrap();
        assert!(app.viewing.is_none() && app.full.is_none());
        // With no bridge, the preview is shown with a reason.
        app.open_photo("$wa/x".to_string());
        assert!(matches!(&app.full, Some(Err(why)) if why.contains("live")));
        let dir = crate::private::scratch("save");
        let mut png = std::io::Cursor::new(Vec::new());
        RgbImage::new(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let name = save_new(&dir, png.get_ref()).unwrap();
        assert!(name.ends_with(".png") && dir.join(name).exists());
        assert!(save_new(&dir, b"#!/bin/sh").is_err(), "only pictures are saved");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_place_shows_its_map_and_asks_nobody_until_it_is_opened() {
        let mut app = App::new(demo::store(1, 40).unwrap()).unwrap();
        press(&mut app, &[Key::Enter]);
        app.show("!demo/0".to_string()).unwrap();
        let id = "$demo/0/33";
        let text = screen(&mut app, 120, 130);
        assert!(text.contains("East ridge car park") && app.shown.iter().any(|shown| shown == id), "{text}");
        app.tick().unwrap();
        assert!(!app.drawing && !app.media.contains_key(id) && !app.fetching.contains(id), "the small map came with the message");
        let path = std::env::var("STILL_PICTURES").ok();
        let shot = |app: &mut App, name: &str, (w, h): (u16, u16)| {
            if let Some(path) = &path {
                glyphs::snapshot(app, w, h).unwrap().save(format!("{path}/{name}.png")).unwrap();
            }
        };
        shot(&mut app, "place", (120, 130));
        screen(&mut app, 120, 130);
        let placed = app.placed.iter().find(|placed| placed.event_id == id).map(|placed| (placed.x + 1, placed.top as u16 + 1)).unwrap();
        app.click(placed.0, placed.1).unwrap();
        assert!(screen(&mut app, 120, 42).contains("Asking Apple"));
        app.tick().unwrap();
        assert!(matches!(&app.full, Some(Ok(map)) if map.image.width() == 900) && app.media.contains_key(id));
        let text = screen(&mut app, 120, 42);
        assert!(text.contains("o Maps") && text.contains("East ridge"), "{text}");
        shot(&mut app, "map", (120, 42));
        shot(&mut app, "map-panel", (crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS));
        for (w, h) in (1..130).step_by(9).flat_map(|w| (1..40).step_by(3).map(move |h| (w, h))) {
            screen(&mut app, w, h);
        }
        screen(&mut app, 120, 42);
        // Every way to look around keeps it open, and an old picture never replaces a newer one.
        let turn = app.turn;
        press(&mut app, &[Key::Char('+'), Key::Left, Key::Up]);
        app.wheel(false, 60, 20).unwrap();
        app.click(60, 20).unwrap();
        assert!(app.viewing.is_some() && app.turn == turn + 5 && app.drawing);
        while app.drawing {
            app.tick().unwrap();
        }
        let esc = screen(&mut app, 120, 42).lines().nth(40).unwrap().find(" esc ").unwrap();
        app.click(esc as u16 + 1, 40).unwrap();
        assert!(app.viewing.is_none() && app.wide.is_none());
        assert!(app.room_for(app.items.iter().find(|item| item.event_id == id).unwrap(), 80).is_some_and(|(cols, rows)| cols > rows * 2), "the chat keeps the bigger map");
    }

    #[test]
    fn a_pdf_waits_for_its_file_and_an_old_one_is_dropped() {
        let (mut app, asks, note) = linked();
        let event = json!({"type": "m.room.message", "event_id": "$wa/1/PDF", "room_id": app.open, "sender": "@wa/1", "origin_server_ts": now_ms() + 9000,
            "content": {"msgtype": "m.file", "body": "plan.pdf", "filename": "plan.pdf", "info": {"mimetype": "application/pdf"}}});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
        while asks.try_recv().is_ok() {}
        assert!(app.open_media("$wa/1/PDF") && matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/PDF"));
        assert!(screen(&mut app, 100, 30).contains("Opening the PDF"));
        note.send(Note::File("$wa/1/PDF".to_string(), Err("gone".to_string()))).unwrap();
        app.tick().unwrap();
        assert!(screen(&mut app, 100, 30).contains("gone"));
        press(&mut app, &[Key::Esc]);
        app.open_media("$wa/1/PDF");
        press(&mut app, &[Key::Esc]);
        note.send(Note::File("$wa/1/PDF".to_string(), Ok(b"%PDF".to_vec()))).unwrap();
        app.tick().unwrap();
        assert!(app.viewing.is_none() && !app.drawing, "a closed PDF is not drawn");
    }

    #[test]
    fn signing_in_can_be_tried_again_or_done_by_hand() {
        let (mut app, _asks, _note) = linked();
        for open in [true, false] {
            app.linking = Some(Linking::Browser(Net::Messenger, open));
            let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
            assert!(text.contains("Sign in to Facebook") && text.contains("esc goes back") && text.contains("enter opens it again") != open, "{text}");
            if let Ok(path) = std::env::var("STILL_PICTURES") {
                let panel = glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap();
                panel.save(format!("{path}/signin-{open}.png")).unwrap();
            }
        }
        press(&mut app, &[Key::Char('c')]);
        assert!(matches!(app.linking, Some(Linking::Login(Net::Messenger, _))));
        // A Mac that cannot open the window goes straight to the steps.
        app.linking = Some(Linking::Wait(Net::Instagram));
        app.hear(Net::Instagram, Note::Login(None));
        assert!(matches!(app.linking, Some(Linking::Login(Net::Instagram, _))));
        app.linking = None;
        app.hear(Net::Instagram, Note::Login(None));
        assert!(app.linking.is_none(), "no window opens for someone who left");
    }

    #[test]
    fn a_link_opens_with_a_click_and_copies_alone() {
        let (mut app, _asks, _note) = linked();
        let link = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG";
        let event = json!({"type": "m.room.message", "event_id": "$wa/1/L", "room_id": app.open, "sender": "@wa/1", "origin_server_ts": now_ms() + 9000,
            "content": {"msgtype": "m.text", "body": format!("this one {link}. so good")}});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
        app.pane = Pane::Thread;
        screen(&mut app, 60, 30);
        let pieces: Vec<_> = app.spans.iter().filter(|span| span.3 == link).cloned().collect();
        assert!(pieces.len() >= 2, "a long link is wrapped, and each piece can be clicked: {:?}", app.spans);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 60, 30).unwrap().save(format!("{path}/link.png")).unwrap();
        }
        let (x, y) = (pieces[1].0, pieces[1].1);
        app.click(x, y).unwrap();
        assert_eq!(app.status, "opened youtube.com");
        assert!(app.picked.is_none(), "a click on a link does not pick the message");
        app.status.clear();
        let words = app.spans.iter().map(|span| span.1).max().unwrap() + 1;
        app.click(x + 20, words).unwrap();
        assert!(app.picked.is_some() && app.status.is_empty(), "a click beside it picks the message");
        press(&mut app, &[Key::Char('c')]);
        assert_eq!(files::pasted().unwrap(), link);
        app.pick(app.items.iter().position(|item| item.event_id == "$wa/1/L").unwrap());
        press(&mut app, &[Key::Char('o')]);
        assert_eq!(app.status, "opened youtube.com");
        app.pick(0);
        press(&mut app, &[Key::Char('c')]);
        assert_eq!(app.status, "there is no link in this message");
    }

    #[test]
    fn search_finds_a_message_and_goes_there() {
        let mut app = App::new(demo::store(3, 200).unwrap()).unwrap();
        let event = |id: &str, sender: &str, ts: i64, content: serde_json::Value| {
            json!({"type": "m.room.message", "event_id": id, "room_id": "!demo/2", "sender": sender, "origin_server_ts": ts, "content": content})
        };
        let edit = |id: &str, sender: &str, body: &str| {
            let new = json!({"msgtype": "m.text", "body": body});
            let to = json!({"rel_type": "m.replace", "event_id": "$old"});
            event(id, sender, 2000, json!({"msgtype": "m.text", "body": "edit", "m.new_content": new, "m.relates_to": to}))
        };
        let old = event("$old", "@x", 1000, json!({"msgtype": "m.text", "body": "the Wifi code is SWORDFISH"}));
        app.store.import_bridge(&json!({"events": [old, edit("$e", "@x", "the Wifi code is ПАРОЛЬ"), edit("$f", "@y", "forged")]})).unwrap();
        app.reload().unwrap();
        for (words, count) in [("swordfish", 0), ("forged", 0), ("пароль", 1)] {
            assert_eq!(app.store.search(words, None, 50).unwrap().len(), count, "{words}");
        }
        screen(&mut app, 120, 42);
        press(&mut app, &[Key::Char('/')]);
        press(&mut app, &"пароль".chars().map(Key::Char).collect::<Vec<_>>());
        app.tick().unwrap();
        let text = screen(&mut app, 120, 42);
        assert!(text.contains("> Dad") && text.matches("ПАРОЛЬ").count() == 2, "{text}");
        press(&mut app, &[Key::Enter, Key::Esc]);
        assert!(screen(&mut app, 120, 42).contains("> Dad"), "esc goes back to the results");
        press(&mut app, &[Key::Esc]);
        assert!(!screen(&mut app, 120, 42).contains("> Dad"));
        press(&mut app, &[Key::Enter, Key::End]);
        assert!(!screen(&mut app, 120, 42).contains("ПАРОЛЬ"));
    }

    #[test]
    fn search_and_scrolling_reach_past_the_first_load() {
        let mut app = App::new(demo::store(1, 6000).unwrap()).unwrap();
        screen(&mut app, 100, 30);
        assert!(app.items.len() < 6000);
        press(&mut app, &[Key::Enter, Key::Home]);
        press(&mut app, &[Key::Up]);
        assert_eq!(app.items.len(), 6000);
        press(&mut app, &[Key::Home]);
        assert_eq!(app.up + usize::from(app.thread_area.height), app.rows.len());
        press(&mut app, &[Key::Char('/')]);
        press(&mut app, &"snacks".chars().map(Key::Char).collect::<Vec<_>>());
        app.tick().unwrap();
        press(&mut app, &[Key::Down, Key::Down]);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/search.png")).unwrap();
        }
        assert_eq!(screen(&mut app, 120, 42).matches("> Maya").count(), 13);
    }

    #[test]
    fn right_to_left_text_is_ordered_for_the_window() {
        assert_eq!(visual("plain, ça 美"), "plain, ça 美");
        assert_eq!(visual("שלום (אבא) 42"), "42 (אבא) םולש");
        assert_eq!(visual("say שלום now"), "say םולש now");
        // Joined forms of seen, lam-alef, and meem, last letter first.
        assert_eq!(visual("سلام"), "\u{fee1}\u{fefc}\u{feb3}");
        let mut none = App::new(Store::in_memory().unwrap()).unwrap();
        assert!(screen(&mut none, 120, 42).contains(brand::LINE));
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut none, 120, 42).unwrap().save(format!("{path}/empty.png")).unwrap();
        }
    }

    #[test]
    fn looks_help_and_new_line() {
        let mut app = App::new(demo::store(4, 40).unwrap()).unwrap();
        screen(&mut app, 120, 42);
        press(&mut app, &[Key::Down]);
        assert!(!screen(&mut app, 120, 42).contains("─ new ─"));
        say(&mut app, "!demo/1", "$n", "fresh");
        app.store.mark_seen("!demo/1").unwrap();
        say(&mut app, "!demo/1", "$m", "fresher");
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 120, 42).contains("─ new ─"));
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/new.png")).unwrap();
        }
        press(&mut app, &[Key::Char('t'), Key::Char('t'), Key::Char('d'), Key::Char('?')]);
        let text = screen(&mut app, 120, 42);
        assert!(text.contains("next theme") && text.contains("settings"), "{text}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/help.png")).unwrap();
        }
        press(&mut app, &[Key::Char('q')]);
        assert!(!screen(&mut app, 120, 42).contains("next theme"), "any key closes help");
        assert_eq!(App::new(app.store).unwrap().theme().name, "pocket", "the choice is kept");
    }

    fn letters(app: &mut App, text: &str) {
        press(app, &text.chars().map(|c| if c == ' ' { Key::Space } else { Key::Char(c) }).collect::<Vec<_>>());
    }

    #[test]
    fn one_network_list_drops_its_mark() {
        let (mut app, _asks, _notes) = linked();
        app.pane = Pane::List;
        let shown = screen(&mut app, 60, 12);
        assert!(shown.contains("▌ Ann") && !shown.contains("wa Ann"), "only WhatsApp has chats: {shown}");
        let room = "!ig/7";
        let event = json!({"type": "m.room.message", "event_id": "$ig/7/A", "room_id": room, "sender": "@ig/7", "origin_server_ts": now_ms(), "content": {"msgtype": "m.text", "body": "hi"}});
        app.store.import_bridge(&json!({"events": [event], "rooms": {room: "Bo"}, "me": "@ig/9"})).unwrap();
        app.reload().unwrap();
        let shown = screen(&mut app, 60, 12);
        assert!(shown.contains("wa Ann") && shown.contains("ig Bo"), "two networks show their marks: {shown}");
        app.only = Some(Net::WhatsApp);
        let shown = screen(&mut app, 60, 12);
        assert!(shown.contains("▌ Ann") && !shown.contains("wa Ann"), "{shown}");
    }

    #[test]
    fn the_address_book_lists_people_and_opens_their_chat() {
        let (mut app, _asks, _notes) = linked();
        let people = json!([
            {"id": "!wa/61400000002@s.whatsapp.net", "name": "Bo Chen", "phone": "+61400000002", "saved": true},
            {"id": "!wa/61400000003@s.whatsapp.net", "name": "Cy", "phone": "+61400000003", "saved": false},
            {"id": "!wa/1@s.whatsapp.net", "name": "Ann", "phone": "not a number", "saved": true},
            {"id": "!wa/99@lid", "name": "Di", "saved": true},
        ]);
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "people": people})).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        let shown = screen(&mut app, 90, 30);
        assert!(shown.contains("people  3"), "a stranger who never wrote stays out: {shown}");
        assert!(!shown.contains("Cy") && !shown.contains("not a number"), "{shown}");
        assert!(shown.contains("Ann") && shown.contains("Bo Chen") && shown.contains("Di"), "{shown}");
        // Ann's chat was open, so the book opens on her. She has no number to copy.
        app.key(Key::Char('c'), Mods::default()).unwrap();
        assert!(app.status.contains("did not give a number"), "{}", app.status);
        app.key(Key::Down, Mods::default()).unwrap();
        let shown = screen(&mut app, 90, 30);
        assert!(shown.contains("+61400000002") && shown.contains("on WhatsApp") && shown.contains("enter start a chat"), "{shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 90, 30).unwrap().save(format!("{path}/people.png")).unwrap();
        }
        app.key(Key::Char('c'), Mods::default()).unwrap();
        assert_eq!(files::pasted().unwrap(), "+61400000002");
        // A click on the open line starts the chat.
        let (x, y) = app.buttons.iter().find(|(spot, _)| spot.key == Key::Char('o')).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(x, y).unwrap();
        assert!(app.people.is_none());
        assert_eq!(app.open.as_deref(), Some("!wa/61400000002@s.whatsapp.net"));
        // Deleting the chat deletes the person too.
        app.store.erase("!wa/61400000002@s.whatsapp.net", false).unwrap();
        assert!(app.store.people().unwrap().iter().all(|person| person.name != "Bo Chen"));
    }

    #[test]
    fn faces_are_asked_once_and_drawn_with_the_about_line() {
        let (mut app, asks, _notes) = linked();
        let people = json!([{"id": "!wa/61400000002@s.whatsapp.net", "name": "Bo", "phone": "+61400000002", "saved": true}]);
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "people": people})).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        screen(&mut app, 90, 30);
        app.tick().unwrap();
        app.tick().unwrap();
        let faces = || asks.try_iter().filter_map(|ask| if let Ask::Face(face) = ask { Some(face) } else { None }).collect::<Vec<_>>();
        let asked = faces();
        assert_eq!(asked.len(), 2, "Ann and Bo, once each: {asked:?}");
        assert!(asked.contains(&json!({"id": "!wa/1@s.whatsapp.net", "picture": ""})), "{asked:?}");
        // Ann's photo: dark on the left, light on the right.
        let levels: String = (0..2304).map(|i| if i % 48 < 24 { '0' } else { 'f' }).collect();
        let faces_in = json!([
            {"id": "!wa/1@s.whatsapp.net", "about": "out for lunch", "picture": "123", "levels": levels},
            {"id": "!wa/61400000002@s.whatsapp.net", "about": "", "picture": "9", "levels": "not a picture"},
            {"id": "!ig/5", "about": "not WhatsApp", "picture": "", "levels": ""},
        ]);
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": faces_in})).unwrap();
        app.reload().unwrap();
        let book = app.store.people().unwrap();
        let ann = book.iter().find(|person| person.name == "Ann").unwrap();
        assert_eq!((ann.about.as_str(), ann.picture.as_str(), ann.levels.len()), ("out for lunch", "123", 2304));
        assert!(ann.checked > 0);
        let bo = book.iter().find(|person| person.name == "Bo").unwrap();
        assert!(bo.levels.is_empty() && bo.checked == 0, "a bad picture is not kept");
        let shown = screen(&mut app, 90, 30);
        assert!(shown.contains("out for lunch"), "{shown}");
        // In the window the photo is an image over its cells, split down the middle like the levels.
        let picture = glyphs::snapshot(&mut app, 90, 30).unwrap();
        let card = app.placed.iter().find(|placed| placed.event_id == "face:!wa/1@s.whatsapp.net" && placed.cols > 4).unwrap();
        let (left, top) = (u32::from(card.x) * 8, card.top as u32 * 16);
        let width = u32::from(card.cols) * 8;
        let (dark, light) = (picture.get_pixel(left + 4, top + 40).0, picture.get_pixel(left + width - 4, top + 40).0);
        assert!(dark.iter().map(|&c| u32::from(c)).sum::<u32>() < light.iter().map(|&c| u32::from(c)).sum::<u32>(), "{dark:?} {light:?}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 90, 30).unwrap().save(format!("{path}/people-faces.png")).unwrap();
            app.look = 3;
            glyphs::snapshot(&mut app, 90, 30).unwrap().save(format!("{path}/people-faces-paper.png")).unwrap();
            app.look = 0;
        }
        // Looked up just now, so not again.
        app.tick().unwrap();
        assert!(faces().is_empty());
        // The same picture id only says it was checked. A new one with no levels changes nothing.
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": [{"id": "!wa/1@s.whatsapp.net", "about": "back", "picture": "123"}]})).unwrap();
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": [{"id": "!wa/1@s.whatsapp.net", "about": "back", "picture": "124"}]})).unwrap();
        let ann = app.store.people().unwrap().into_iter().find(|person| person.name == "Ann").unwrap();
        assert_eq!((ann.about.as_str(), ann.picture.as_str(), ann.levels.len()), ("back", "123", 2304));
        // A picture hidden from you keeps its id, so next week costs no download, and draws the pattern.
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": [{"id": "!wa/61400000002@s.whatsapp.net", "about": "", "picture": "77", "levels": ""}]})).unwrap();
        let bo = app.store.people().unwrap().into_iter().find(|person| person.name == "Bo").unwrap();
        assert!(bo.picture == "77" && bo.levels.is_empty() && bo.checked > 0, "{bo:?}");
                // An answer with no about line keeps the one there.
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": [{"id": "!wa/1@s.whatsapp.net", "picture": "123"}]})).unwrap();
        let ann = app.store.people().unwrap().into_iter().find(|person| person.name == "Ann").unwrap();
        assert_eq!(ann.about, "back");
                // A removed picture is gone.
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "faces": [{"id": "!wa/1@s.whatsapp.net", "about": "back", "picture": "", "levels": ""}]})).unwrap();
        assert!(app.store.people().unwrap().iter().all(|person| person.levels.is_empty()));
        // Deleting the chat deletes the face.
        app.store.erase("!wa/1@s.whatsapp.net", false).unwrap();
        app.store.import_bridge(&json!({"events": [], "rooms": {"!wa/1@s.whatsapp.net": "Ann"}})).unwrap();
        assert!(app.store.people().unwrap().iter().all(|person| person.about.is_empty()));
    }

    #[test]
    fn the_address_book_has_a_button_in_every_layout() {
        for (width, height) in [(100, 30), (40, 20), (32, 16)] {
            let (mut app, _asks, _notes) = linked();
            app.key(Key::Esc, Mods::default()).unwrap();
            screen(&mut app, width, height);
            let spot = app.buttons.iter().find(|(spot, _)| spot.key == Key::Char('P')).map(|(spot, _)| (spot.x, spot.y));
            let (x, y) = spot.unwrap_or_else(|| panic!("no people button at {width} by {height}"));
            app.click(x, y).unwrap();
            assert!(app.people.is_some(), "{width} by {height}");
        }
    }

    #[test]
    fn the_address_book_closes_with_esc_and_finds_people() {
        let (mut app, _asks, _notes) = linked();
        let people = json!([
            {"id": "!wa/61400000002@s.whatsapp.net", "name": "Bo Chen", "phone": "+61400000002", "saved": true},
            {"id": "!wa/61400000003@s.whatsapp.net", "name": "Cy", "phone": "+61400000003", "saved": true},
        ]);
        app.store.import_bridge(&json!({"events": [], "rooms": {}, "people": people})).unwrap();
        app.key(Key::Esc, Mods::default()).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        // In the panel and the window, esc closes the book instead of the panel.
        assert!(!app.menu_esc().unwrap());
        assert!(app.people.is_none());
        app.key(Key::Char('P'), Mods::default()).unwrap();
        press(&mut app, &[Key::Char('/'), Key::Char('c'), Key::Char('h')]);
        let shown = screen(&mut app, 90, 30);
        assert!(shown.contains("/ch_") && shown.contains("Bo Chen") && !shown.contains("Cy"), "{shown}");
        // A number matches by its digits.
        press(&mut app, &[Key::Esc, Key::Char('/')]);
        for c in "0400 0000 03".chars() {
            app.key(Key::Char(c), Mods::default()).unwrap();
        }
        let shown = screen(&mut app, 90, 30);
        assert!(shown.contains("Cy") && !shown.contains("Bo Chen"), "{shown}");
        press(&mut app, &[Key::Char('z'), Key::Char('z')]);
        assert!(screen(&mut app, 90, 30).contains("no one matches"));
        // Esc clears the words, then a second esc leaves. A click on "< chats" does too.
        press(&mut app, &[Key::Esc]);
        assert!(app.people.as_ref().is_some_and(|people| people.filter.is_empty() && people.list.len() == 3));
        screen(&mut app, 90, 30);
        let back = app.buttons.iter().find(|(spot, _)| spot.key == Key::Esc).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(back.0, back.1).unwrap();
        assert!(app.people.is_none());
    }

    #[test]
    fn the_card_shows_groups_media_and_links_you_share() {
        let (mut app, _asks, _notes) = linked();
        let event = |id: &str, room: &str, sender: &str, content: Value| {
            json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": sender, "origin_server_ts": now_ms(), "content": content})
        };
        let events = json!([
            event("$wa/1/L", "!wa/1@s.whatsapp.net", "@wa/1@s.whatsapp.net", json!({"msgtype": "m.text", "body": "look https://example.com/trail"})),
            event("$wa/77/G", "!wa/77@g.us", "@wa/1@s.whatsapp.net", json!({"msgtype": "m.text", "body": "count me in"})),
        ]);
        app.store.import_bridge(&json!({"events": events, "rooms": {"!wa/77@g.us": "Climbing"}})).unwrap();
        app.reload().unwrap();
        app.key(Key::Esc, Mods::default()).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("groups together") && shown.contains("Climbing"), "{shown}");
        assert!(shown.contains("1 file") && shown.contains("https://example.com/trail"), "{shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 40).unwrap().save(format!("{path}/person-shared.png")).unwrap();
        }
        let group = app.people.as_ref().unwrap().spots.iter().find(|(_, target)| matches!(target, Target::Chat(_))).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(group.0, group.1).unwrap();
        assert_eq!(app.open.as_deref(), Some("!wa/77@g.us"));
        assert!(app.people.is_none());
    }

    #[test]
    fn a_note_is_written_kept_found_and_removed() {
        let (mut app, _asks, _notes) = linked();
        app.key(Key::Esc, Mods::default()).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        assert!(screen(&mut app, 100, 40).contains("n add a note"));
        app.key(Key::Char('n'), Mods::default()).unwrap();
        for c in "met at".chars() {
            app.key(if c == ' ' { Key::Space } else { Key::Char(c) }, Mods::default()).unwrap();
        }
        app.key(Key::Enter, Mods { alt: true, ..Mods::default() }).unwrap();
        files::copy("the climbing gym").unwrap();
        app.key(Key::Char('v'), Mods { logo: true, ..Mods::default() }).unwrap();
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("enter save") && shown.contains("the climbing gym_"), "{shown}");
        // Esc while writing drops the change, and the panel stays open.
        assert!(!app.menu_esc().unwrap());
        assert!(app.people.is_some() && app.store.people().unwrap()[0].note.is_empty());
        press(&mut app, &[Key::Char('n'), Key::Char('h'), Key::Char('i'), Key::Enter]);
        assert_eq!(app.store.people().unwrap()[0].note, "hi");
        assert!(app.status.contains("only on this Mac"), "{}", app.status);
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("n edit") && shown.contains("hi"), "{shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 40).unwrap().save(format!("{path}/person-note.png")).unwrap();
        }
        // The note is found by search.
        press(&mut app, &[Key::Char('/'), Key::Char('h'), Key::Char('i'), Key::Enter]);
        assert_eq!(app.people.as_ref().unwrap().list.len(), 1);
        // An emptied note is removed.
        press(&mut app, &[Key::Char('n'), Key::Backspace, Key::Backspace, Key::Enter]);
        assert!(app.store.people().unwrap()[0].note.is_empty());
        assert_eq!(app.status, "note removed");
        // Deleting the chat deletes the note.
        app.store.set_note("!wa/1@s.whatsapp.net", "x").unwrap();
        app.store.erase("!wa/1@s.whatsapp.net", false).unwrap();
        app.store.import_bridge(&json!({"events": [], "rooms": {"!wa/1@s.whatsapp.net": "Ann"}})).unwrap();
        assert!(app.store.people().unwrap()[0].note.is_empty());
    }

    #[test]
    fn one_person_on_several_networks_shares_one_card() {
        let (mut app, _asks, _notes) = linked();
        let people = json!([
            {"id": "!ig/5", "name": "Ann", "handle": "@ann.lee", "saved": false},
            {"id": "!fb/7", "name": "Annie", "saved": false},
        ]);
        app.store.import_bridge(&json!({"events": [], "rooms": {"!ig/5": "Ann", "!fb/7": "Annie"}, "people": people})).unwrap();
        app.reload().unwrap();
        app.key(Key::Esc, Mods::default()).unwrap();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("people  3") && shown.contains("@ann.lee"), "{shown}");
        // WhatsApp's Ann and Instagram's Ann have the same name, so the card asks.
        assert!(shown.contains("maybe also them") && shown.contains("Instagram"), "{shown}");
        let join = app.people.as_ref().unwrap().spots.iter().find(|(_, target)| *target == Target::Join("!ig/5".to_string())).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(join.0, join.1).unwrap();
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("people  2") && shown.contains("on WhatsApp and Instagram") && shown.contains("also"), "{shown}");
        // Search finds the card by the joined username.
        press(&mut app, &[Key::Char('/')]);
        for c in "ann.lee".chars() {
            app.key(Key::Char(c), Mods::default()).unwrap();
        }
        press(&mut app, &[Key::Enter]);
        assert_eq!(app.people.as_ref().unwrap().list.len(), 1);
        press(&mut app, &[Key::Esc]);
        // Annie is joined by hand: m on Ann, then pick Annie.
        let ann = app.people.as_ref().unwrap().list.iter().position(|person| person.room_id == "!wa/1@s.whatsapp.net").unwrap();
        app.people.as_mut().unwrap().at = ann;
        app.key(Key::Char('m'), Mods::default()).unwrap();
        assert!(app.status.contains("who else is Ann"), "{}", app.status);
        let annie = app.people.as_ref().unwrap().list.iter().position(|person| person.room_id == "!fb/7").unwrap();
        app.people.as_mut().unwrap().at = annie;
        app.key(Key::Enter, Mods::default()).unwrap();
        let shown = screen(&mut app, 100, 40);
        assert!(shown.contains("people  1") && shown.contains("on WhatsApp, Instagram and Messenger"), "{shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 40).unwrap().save(format!("{path}/person-joined.png")).unwrap();
        }
        // Separate takes Annie off again.
        let separate = app.people.as_ref().unwrap().spots.iter().find(|(_, target)| *target == Target::Separate("!fb/7".to_string())).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(separate.0, separate.1).unwrap();
        assert!(screen(&mut app, 100, 40).contains("people  2"));
    }

    #[test]
    fn a_narrow_address_book_shows_the_card_on_its_own() {
        let (mut app, _asks, _notes) = linked();
        app.key(Key::Char('P'), Mods::default()).unwrap();
        let shown = screen(&mut app, 40, 20);
        assert!(shown.contains("Ann") && !shown.contains("on WhatsApp"), "{shown}");
        app.key(Key::Enter, Mods::default()).unwrap();
        let shown = screen(&mut app, 40, 20);
        assert!(shown.contains("on WhatsApp") && shown.contains("enter open chat"), "{shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 40, 20).unwrap().save(format!("{path}/person.png")).unwrap();
        }
        app.key(Key::Esc, Mods::default()).unwrap();
        app.key(Key::Esc, Mods::default()).unwrap();
        assert!(app.people.is_none());
        app.key(Key::Char('P'), Mods::default()).unwrap();
        app.key(Key::Enter, Mods::default()).unwrap();
        app.key(Key::Enter, Mods::default()).unwrap();
        assert!(app.people.is_none() && app.pane == Pane::Thread && app.open.as_deref() == Some("!wa/1@s.whatsapp.net"));
    }

    /// An app with one WhatsApp chat and a pretend live bridge.
    fn linked() -> (App, mpsc::Receiver<Ask>, mpsc::Sender<Note>) {
        let mut app = App::new(Store::in_memory().unwrap()).unwrap();
        let room = "!wa/1@s.whatsapp.net";
        let event = |id: &str, sender: &str, content: Value| {
            json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": sender, "origin_server_ts": now_ms(), "content": content})
        };
        let theirs = event("$wa/1/A", "@wa/1", json!({"msgtype": "m.text", "body": "lunch?"}));
        let file = event("$wa/1/B", "@wa/1", json!({"msgtype": "m.file", "body": "menu.pdf", "filename": "menu.pdf"}));
        app.store.import_bridge(&json!({"events": [theirs, file], "rooms": {room: "Ann"}, "me": "@wa/9"})).unwrap();
        app.reload().unwrap();
        app.show(room.to_string()).unwrap();
        let (ask, asks) = mpsc::channel();
        let (note, notes) = mpsc::channel();
        app.links[0] = Link { net: Net::WhatsApp, notes: Some(notes), asks: Some(ask), live: true, unlinked: false };
        screen(&mut app, 100, 30);
        (app, asks, note)
    }

    #[test]
    fn telegram_links_with_its_own_key_a_code_and_the_password() {
        assert_eq!(telegram_keys("12345 0123456789ABCDEF0123456789abcdef"), Some(json!({"api_id": 12345, "api_hash": "0123456789abcdef0123456789abcdef"})));
        for bad in ["", "12345", "0 0123456789abcdef0123456789abcdef", "x 0123456789abcdef0123456789abcdef", "1 0123", "1 0123456789abcdef0123456789abcdef extra"] {
            assert!(telegram_keys(bad).is_none(), "{bad}");
        }
        let (mut app, _wa, _note) = linked();
        let (ask, asks) = mpsc::channel();
        let (_tell, notes) = mpsc::channel();
        app.links[Net::Telegram as usize] = Link { net: Net::Telegram, notes: Some(notes), asks: Some(ask), live: false, unlinked: true };
        app.linking = Some(Linking::Warn(Net::Telegram));
        let shown = screen(&mut app, 100, 30);
        assert!(shown.contains("my.telegram.org") && shown.contains("Telegram allows apps like still"), "{shown}");
        app.linking = Some(Linking::Wait(Net::Telegram));
        app.hear(Net::Telegram, Note::Login(None));
        assert!(app.signing.is_none(), "Telegram opens no sign-in window");
        letters(&mut app, "12 nothex");
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 100, 30).contains("That is not an api_id"));
        assert!(asks.try_recv().is_err());
        app.linking = Some(Linking::Typed { net: Net::Telegram, asks: Typing::Keys, text: String::new(), wrong: false });
        letters(&mut app, "12345 0123456789abcdef0123456789abcdef");
        press(&mut app, &[Key::Enter]);
        assert!(matches!(asks.try_recv(), Ok(Ask::Login(keys)) if keys["api_id"] == 12345));
        assert!(matches!(app.linking, Some(Linking::Wait(Net::Telegram))));
        app.hear(Net::Telegram, Note::Code(vec!["█▀█".to_string(); 3]));
        assert!(screen(&mut app, 100, 30).contains("Telegram on your phone, Settings, Devices"));
        app.hear(Net::Telegram, Note::Password(false));
        letters(&mut app, "pw");
        let shown = screen(&mut app, 100, 30);
        assert!(shown.contains("> ••_") && !shown.contains("pw"), "the password is never shown: {shown}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/telegram-password.png")).unwrap();
        }
        press(&mut app, &[Key::Enter]);
        assert!(matches!(asks.try_recv(), Ok(Ask::Login(login)) if login["password"] == "pw"));
        app.hear(Net::Telegram, Note::Password(true));
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 100, 30).contains("That password was wrong"), "an empty password is not sent");
        assert!(asks.try_recv().is_err());
        press(&mut app, &[Key::Esc]);
        assert!(app.linking.is_none() && matches!(asks.try_recv(), Ok(Ask::Stop)), "esc stops the bridge");
        // New Telegram chats start on the phone.
        app.linking = None;
        app.beginning = Some(Beginning::Pick);
        press(&mut app, &[Key::Char('4')]);
        assert!(app.status.contains("Telegram chats on your phone"), "{}", app.status);
    }

    #[test]
    fn sending_takes_one_enter_and_goes_to_the_open_chat() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Enter, Key::Enter]);
        press(&mut app, &[Key::Enter; 30]);
        assert!(asks.try_recv().is_err(), "a held Enter sends nothing");
        letters(&mut app, "hi q");
        app.paste("one\r\ntwo\u{1b}[2J");
        press(&mut app, &[Key::Enter; 30]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!((sent["chat"].as_str(), sent["text"].as_str()), (Some("!wa/1@s.whatsapp.net"), Some("hi qone\ntwo[2J")));
        // A failure stays in the chat, and nothing is tried again by itself.
        note.send(Note::Sent(sent["n"].as_u64().unwrap(), Some("Not confirmed".to_string()), None)).unwrap();
        app.tick().unwrap();
        assert!(app.pending[0].stuck() && app.compose.as_ref().unwrap().text.is_empty());
        assert!(asks.try_recv().is_err() && app.status == "Not confirmed");
        press(&mut app, &[Key::Esc, Key::Char('r')]);
        assert!(app.pending.is_empty() && app.status.contains("check your phone"), "{}", app.status);
        assert_eq!(app.compose.as_ref().unwrap().text, "hi qone\ntwo[2J");
        assert!(asks.try_recv().is_err(), "taking it back does not send it");
        // Too small to see the words means too small to send them.
        screen(&mut app, 100, 9);
        assert!(app.compose.is_none() && app.drafts.len() == 1);
        app.links[0].live = false;
        press(&mut app, &[Key::Enter, Key::Enter]);
        assert!(asks.try_recv().is_err() && app.status.contains("offline"));
        assert!(app.compose.as_ref().unwrap().text.starts_with("hi"));
    }

    #[test]
    fn a_sent_message_shows_before_the_bridge_echoes() {
        let (mut app, asks, _note) = linked();
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "hello");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(_)) = asks.try_recv() else { panic!("not sent") };
        let waiting = screen(&mut app, 100, 30);
        assert!(waiting.contains(".. hello") && waiting.contains(".. sending") && app.pending.len() == 1, "{waiting}");
        assert!(app.store.chat("!wa/1@s.whatsapp.net").unwrap().iter().all(|item| item.blurb() != "hello"));
        let echo = json!({"type": "m.room.message", "event_id": "$wa/1/C", "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/9",
            "origin_server_ts": now_ms(), "content": {"msgtype": "m.text", "body": "hello"}});
        app.store.import_bridge(&json!({"events": [echo]})).unwrap();
        app.reload().unwrap();
        let landed = screen(&mut app, 100, 30);
        assert!(app.pending.is_empty() && landed.contains("hello"), "{landed}");
    }

    #[test]
    fn a_narrow_panel_keeps_the_key_hint() {
        let mut app = App::new(demo::store(4, 12).unwrap()).unwrap();
        let list = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(list.lines().last().is_some_and(|line| line.contains("enter") && line.contains('?')), "{list}");
        assert!(screen(&mut app, 120, 42).lines().last().is_some_and(|line| line.contains(", settings")), "a wide window keeps the full hint");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/panel.png")).unwrap();
        }
        press(&mut app, &[Key::Char('?')]);
        let first = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        press(&mut app, &[Key::Space]);
        let help = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(first.contains("hide or show messages") && help.contains("quit") && help.contains("begin a chat"), "{first}{help}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/panel-help.png")).unwrap();
        }
        press(&mut app, &[Key::Char('q'), Key::Enter]);
        let thread = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(thread.lines().last().is_some_and(|line| line.contains("enter") && line.contains("esc")), "{thread}");
    }

    #[test]
    fn a_draft_stays_on_the_chat_row() {
        let mut app = App::new(demo::store(4, 12).unwrap()).unwrap();
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "rope");
        let writing = screen(&mut app, 120, 42);
        assert!(writing.contains("draft: rope") && app.pending.is_empty(), "{writing}");
        press(&mut app, &[Key::Esc, Key::Esc]);
        let list = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(list.contains("draft: rope"), "{list}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/draft.png")).unwrap();
        }
        press(&mut app, &[Key::Enter, Key::Enter]);
        assert!(app.compose.as_ref().is_some_and(|compose| compose.text == "rope"));
    }

    #[test]
    fn an_enter_sends_and_u_marks_the_chat_unseen() {
        let mut app = App::new(demo::store(2, 4).unwrap()).unwrap();
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "hello");
        press(&mut app, &[Key::Enter, Key::Esc]);
        let sent = screen(&mut app, 80, 24);
        assert!(sent.contains("hello") && !sent.contains("y sends"), "{sent}");
        say(&mut app, "!demo/0", "$a", "one");
        let unread = |app: &App| app.chats.iter().find(|chat| chat.room_id == "!demo/0").unwrap().unread;
        assert_eq!(unread(&app), 0, "an open thread marks the new line seen");
        press(&mut app, &[Key::Char('u')]);
        assert_eq!(app.pane, Pane::List);
        assert_eq!(unread(&app), 1, "{}", app.status);
        let list = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(list.contains(" 1 "), "{list}");
        press(&mut app, &[Key::Enter]);
        assert_eq!(unread(&app), 0, "opening the chat is what clears it");
    }

    #[test]
    fn an_account_mark_filters_the_list() {
        let (mut app, _, _) = linked();
        let room = "!ig/77";
        let event = json!({"type": "m.room.message", "event_id": "$ig/77/m", "room_id": room, "sender": "@ig/5",
            "origin_server_ts": now_ms(), "content": {"msgtype": "m.text", "body": "picnic"}});
        app.store.import_bridge(&json!({"events": [event], "rooms": {room: "Bea"}, "me": "@ig/9"})).unwrap();
        app.reload().unwrap();
        let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(text.contains("wa ●") && text.contains("ig ○") && text.contains("fb ○"), "{text}");
        assert!(text.contains("Ann") && text.contains("Bea") && text.contains("ig "), "{text}");
        let ig = app.accounts.iter().find(|spot| spot.net == Net::Instagram).unwrap();
        let (x, y) = (ig.x, ig.y);
        app.click(x, y).unwrap();
        let only = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(only.contains("Bea") && only.contains("picnic") && !only.contains("Ann"), "{only}");
        app.click(x, y).unwrap();
        let all = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(all.contains("Ann") && all.contains("Bea"), "{all}");
    }

    #[test]
    fn a_narrow_panel_steps_back_to_the_chats() {
        let (mut app, _, _) = linked();
        press(&mut app, &[Key::Enter, Key::Enter]);
        assert!(app.compose.is_some());
        assert!(!app.menu_esc().unwrap(), "writing stays in the panel");
        assert!(app.compose.is_none() && app.pane == Pane::Thread);
        assert!(!screen(&mut app, 100, 30).contains("< chats"), "a wide window keeps the list beside the chat");
        let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(text.contains("< chats"), "{text}");
        let back = app.back.expect("back");
        app.click(back.x + 1, back.y).unwrap();
        assert_eq!(app.pane, Pane::List);
        assert!(app.menu_esc().unwrap(), "the list is the last step, so the panel closes");
    }

    #[test]
    fn a_narrow_panel_shows_each_reaction_and_a_click_sends_it() {
        let (mut app, asks, _note) = linked();
        press(&mut app, &[Key::Enter, Key::Char('s'), Key::Up]);
        let actions = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(actions.contains("e react") && actions.contains("x unsend") && actions.contains("esc done"), "{actions}");
        press(&mut app, &[Key::Char('e')]);
        let choices = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(choices.contains('👍') && choices.contains('🙏') && choices.contains("0 none"), "{choices}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/react.png")).unwrap();
        }
        let heart = app.choices.iter().find(|choice| choice.key == Key::Char('2')).copied().expect("the heart is on screen");
        app.click(heart.x, heart.y).unwrap();
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("no reaction") };
        assert_eq!(&sent["emoji"], &json!("❤️"));
    }

    #[test]
    fn sending_replies_reacts_and_deletes_only_your_own() {
        let (mut app, asks, _note) = linked();
        press(&mut app, &[Key::Enter, Key::Char('s'), Key::Up, Key::Char('x')]);
        assert!(app.doing == Doing::Nothing && app.status.contains("only unsend your own"));
        press(&mut app, &[Key::Char('e'), Key::Char('1')]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("no reaction") };
        assert_eq!((&sent["react"]["id"], &sent["emoji"]), (&json!("$wa/1/A"), &json!("👍")));
        press(&mut app, &[Key::Char('s'), Key::Up, Key::Char('r')]);
        letters(&mut app, "yes");
        press(&mut app, &[Key::Enter, Key::Esc]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("no reply") };
        assert_eq!((&sent["reply"]["id"], &sent["reply"]["text"]), (&json!("$wa/1/A"), &json!("lunch?")));
        press(&mut app, &[Key::Char('s'), Key::Char('o')]);
        assert!(matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/B"));

        // The demo plays the whole round trip.
        let mut app = App::new(demo::store(2, 5).unwrap()).unwrap();
        screen(&mut app, 120, 42);
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "zebra");
        press(&mut app, &[Key::Enter, Key::Esc]);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/send.png")).unwrap();
        }
        assert!(screen(&mut app, 120, 42).contains("✓  zebra"));
        press(&mut app, &[Key::Char('s'), Key::Char('x'), Key::Enter, Key::Char('x')]);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/pick.png")).unwrap();
        }
        press(&mut app, &[Key::Char('y')]);
        assert!(!screen(&mut app, 120, 42).contains("zebra"));
    }

    #[test]
    fn an_edit_replaces_your_own_words() {
        let (mut app, asks, note) = linked();
        let room = "!wa/1@s.whatsapp.net";
        let mine = json!({"type": "m.room.message", "event_id": "$wa/1/M", "room_id": room, "sender": "@wa/9", "origin_server_ts": now_ms(), "content": {"msgtype": "m.text", "body": "hello"}});
        app.store.import_bridge(&json!({"events": [mine], "me": "@wa/9"})).unwrap();
        app.reload().unwrap();
        app.show(room.to_string()).unwrap();
        screen(&mut app, 100, 30);
        press(&mut app, &[Key::Enter, Key::Char('s'), Key::Char('i')]);
        assert_eq!(app.compose.as_ref().map(|compose| compose.text.as_str()), Some("hello"));
        press(&mut app, &[Key::Esc]);
        assert!(app.compose.is_none() && app.drafts.is_empty(), "leaving an edit does not start a draft");
        press(&mut app, &[Key::Char('s'), Key::Up, Key::Char('i')]);
        assert!(app.status.contains("only edit your own"), "{}", app.status);
        press(&mut app, &[Key::Down, Key::Char('i')]);
        press(&mut app, &[Key::Backspace; 5]);
        letters(&mut app, "later");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not edited") };
        assert_eq!((sent["edit"]["id"].as_str(), sent["text"].as_str(), sent["edit"]["mine"].as_bool()), (Some("$wa/1/M"), Some("later"), Some(true)));
        assert!(sent.get("reply").is_none() && sent.get("file").is_none());
        note.send(Note::Sent(sent["n"].as_u64().unwrap(), Some("Not confirmed".to_string()), None)).unwrap();
        app.tick().unwrap();
        assert_eq!(app.compose.as_ref().map(|compose| compose.text.as_str()), Some("later"));
        assert!(app.drafts.is_empty());
    }

    #[test]
    fn a_new_chat_survives_other_messages_and_a_failure() {
        let (mut app, asks, note) = linked();
        let room = "!wa/15551212000@s.whatsapp.net";
        press(&mut app, &[Key::Char('b'), Key::Char('1')]);
        letters(&mut app, "15551212000");
        press(&mut app, &[Key::Enter]);
        letters(&mut app, "hel");
        app.reload().unwrap();
        letters(&mut app, "lo");
        press(&mut app, &[Key::Enter]);
        app.reload().unwrap();
        assert!(app.open.as_deref() == Some(room) && app.pending.len() == 1);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!(sent["text"], "hello", "another chat's message took the words");
        note.send(Note::Sent(sent["n"].as_u64().unwrap(), Some("Not sent".to_string()), None)).unwrap();
        app.tick().unwrap();
        assert!(app.compose.as_ref().is_some_and(|compose| compose.fresh && compose.text == "hello"));
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!(sent["new"], true, "the second try still starts the chat");
        drop(note);
        app.tick().unwrap();
        assert!(app.pending.is_empty() && app.compose.is_some(), "an ended connection leaves no line");
    }

    #[test]
    fn a_meta_ai_answer_grows_on_screen() {
        let (mut app, _asks, _note) = linked();
        app.pane = Pane::Thread;
        let mut hear = |id: &str, newness: i64, body: &str| {
            let event = json!({"type": "m.room.message", "event_id": id, "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/1",
                "origin_server_ts": now_ms() + 1000, "still.newness": newness, "content": {"msgtype": "m.text", "body": body}});
            app.store.import_bridge(&json!({"events": [event]})).unwrap();
            app.reload().unwrap();
            screen(&mut app, 60, 30)
        };
        hear("$wa/1/Q", 0, "The");
        assert!(hear("$wa/1/R", 0, "thanks").contains("thanks"));
        let grown = hear("$wa/1/Q", 5, &format!("The sky {}zenith", "is blue and ".repeat(12)));
        assert!(grown.contains("zenith") && grown.contains("thanks"), "{grown}");
    }

    #[test]
    fn meta_ai_opens_with_one_key() {
        let (mut app, asks, _note) = linked();
        press(&mut app, &[Key::Char('b'), Key::Char('1')]);
        assert!(screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).contains("m opens Meta AI"));
        press(&mut app, &[Key::Char('m')]);
        assert!(screen(&mut app, 100, 30).contains("Meta AI"));
        letters(&mut app, "hi");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!((sent["chat"].as_str(), sent["new"].as_bool()), (Some(META_AI), Some(true)));
    }

    #[test]
    fn a_link_command_waits_for_the_pin() {
        let mut bridge = std::process::Command::new("/bin/sh");
        bridge.args(["-c", r#"read k; echo '{"type":"linked"}'; echo '{"type":"pin"}'; echo '{"type":"history","done":true}'
            echo '{"type":"batch","n":1,"events":[]}'; read ack; read pin; [ "$ack $pin" = "ack 1 pin 123456" ] && echo '{"type":"history","backup":true,"text":"open"}'; sleep 30"#]);
        let (ask, asks) = mpsc::channel();
        let mut heard = false;
        whatsapp::converse(Net::Messenger, bridge, "k", Some(Duration::from_millis(50)), &mut Store::in_memory().unwrap(), Some(asks), &mut |note| match note {
            Note::Pin => {
                let ask = ask.clone();
                // Longer than the silence that ends a finished link.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(6));
                    ask.send(Ask::Pin("123456".to_string()))
                });
            }
            Note::Text(text) => heard |= text == "open",
            _ => {}
        })
        .unwrap();
        assert!(heard, "the command ended before the PIN was used");
    }

    #[test]
    fn a_message_that_did_not_go_stays_until_it_is_taken_back() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Enter]);
        for (text, why) in [("one", "Not sent: offline"), ("two", "Not confirmed. Check your phone")] {
            if app.compose.is_none() {
                press(&mut app, &[Key::Enter]);
            }
            letters(&mut app, text);
            press(&mut app, &[Key::Enter]);
            let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
            note.send(Note::Sent(sent["n"].as_u64().unwrap(), Some(why.to_string()), None)).unwrap();
            app.tick().unwrap();
        }
        press(&mut app, &[Key::Esc]);
        let both = screen(&mut app, 100, 30);
        assert!(both.contains("!   one") && both.contains("?   two") && both.contains("not sent. r to retry"), "{both}");
        // A click takes the message under it, not the first one.
        let line = both.lines().position(|line| line.contains("?   two")).unwrap();
        app.click(90, line as u16).unwrap();
        assert!(app.compose.as_ref().unwrap().text == "two" && app.pending.len() == 1 && app.pending[0].words == "one");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(_)) = asks.try_recv() else { panic!("not sent again") };
        press(&mut app, &[Key::Esc]);
        // Losing the connection does not lose them.
        drop(note);
        app.tick().unwrap();
        letters(&mut app, "r");
        assert_eq!(app.compose.as_ref().unwrap().text, "one");
        // Words already being written are not replaced.
        app.take_back(None);
        assert!(app.compose.as_ref().unwrap().text == "one" && app.pending.len() == 1);
        press(&mut app, &[Key::Backspace; 3]);
        let spot = (0..30).find(|&y| screen(&mut app, 100, 30).lines().nth(y).unwrap().contains("not confirmed")).unwrap();
        app.click(90, spot as u16).unwrap();
        assert!(app.compose.as_ref().unwrap().text == "two" && app.pending.is_empty() && asks.try_recv().is_err());
    }

    #[test]
    fn receipts_show_how_far_a_message_got() {
        let (mut app, _asks, _note) = linked();
        let direct = "!wa/1@s.whatsapp.net";
        let group = "!wa/5@g.us";
        let say = |app: &mut App, room: &str, id: &str, sender: &str, ts: i64| {
            let event = json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": sender, "origin_server_ts": ts,
                "content": {"msgtype": "m.text", "body": "mine"}});
            app.store.import_bridge(&json!({"events": [event]})).unwrap();
            app.reload().unwrap();
        };
        let hear = |app: &mut App, receipt: Value| {
            app.store.import_bridge(&json!({"receipts": [receipt]})).unwrap();
            app.reload().unwrap();
            screen(app, 100, 30)
        };
        let ts = now_ms() + 5000;
        say(&mut app, direct, "$wa/1/M", "@wa/9", ts);
        assert!(screen(&mut app, 100, 30).contains("✓  sent"));
        let receipt = |id: &str, seen: bool| json!({"room": direct, "person": "@wa/1", "seen": seen, "at": now_ms(), "ids": [id], "direct": true});
        assert!(hear(&mut app, receipt("$wa/1/A", true)).contains("✓  sent"), "a receipt for a message of theirs");
        assert!(hear(&mut app, receipt("$wa/1/M", false)).contains("✓✓ delivered"));
        let seen = hear(&mut app, receipt("$wa/1/M", true));
        assert!(seen.contains("✓✓ seen ") && seen.contains(':'), "{seen}");
        assert!(hear(&mut app, receipt("$wa/1/M", false)).contains("✓✓ seen"), "a late receipt takes nothing back");
        press(&mut app, &[Key::Esc, Key::Char('e'), Key::Enter, Key::Char('y'), Key::Esc]);
        assert!(screen(&mut app, 100, 30).contains("✓✓ delivered"), "e hides who has seen it");
        hear(&mut app, receipt("$wa/1/M", true));
        press(&mut app, &[Key::Char('e'), Key::Enter, Key::Esc]);
        assert!(screen(&mut app, 100, 30).contains("✓✓ delivered"), "what came while it was off was not kept");
        assert!(hear(&mut app, receipt("$wa/1/M", true)).contains("✓✓ seen"));
        app.hides[0] = true;
        assert!(!screen(&mut app, 100, 30).contains("✓✓"), "hidden words hide who read them");
        app.hides[0] = false;
        say(&mut app, direct, "$wa/1/T", "@wa/1", ts + 1);
        assert!(!screen(&mut app, 100, 30).contains("✓✓ seen"), "an answer says enough");

        say(&mut app, group, "$g", "@wa/9", ts);
        app.store.import_bridge(&json!({"others": {group: 2}})).unwrap();
        app.show(group.to_string()).unwrap();
        let by = |who: &str| json!({"room": group, "person": who, "seen": true, "at": 1, "upto": ts + 9, "direct": false});
        assert!(hear(&mut app, by("@wa/2@lid")).contains("✓  seen by 1 of 2"));
        // The same person under a phone number is still one person.
        app.store.import_bridge(&json!({"aliases": {"wa/2@lid": "wa/2"}})).unwrap();
        assert!(hear(&mut app, by("@wa/2")).contains("seen by 1 of 2"));
        assert!(hear(&mut app, by("@wa/3")).contains("✓✓ seen"));
        // Someone left, so what is known starts over.
        app.store.import_bridge(&json!({"others": {group: 1}})).unwrap();
        app.reload().unwrap();
        assert!(screen(&mut app, 100, 30).contains("✓  sent"));
        // When it was seen goes with the message.
        let gone = json!({"type": "m.room.redaction", "event_id": "$r", "room_id": direct, "sender": "@wa/9", "redacts": "$wa/1/M"});
        assert!(app.store.readers(direct).unwrap().reach(ts).unwrap().at > 0);
        app.store.import_bridge(&json!({"events": [gone]})).unwrap();
        app.store.forget_expired().unwrap();
        assert_eq!(app.store.readers(direct).unwrap().reach(ts).unwrap().at, 0);
        // Older than still's first day of listening.
        say(&mut app, "!wa/8@g.us", "$old", "@wa/9", 1000);
        assert!(screen(&mut app, 100, 30).contains("you: mine"));
    }

    #[test]
    fn marks_and_pictures_are_drawn_in_the_window() {
        let (mut app, asks, note) = linked();
        let group = "!wa/5@g.us";
        let content = [
            json!({"msgtype": "m.file", "body": "menu.pdf", "filename": "menu.pdf"}),
            json!({"msgtype": "m.audio", "body": "voice message", "org.matrix.msc3245.voice": {}, "info": {"duration": 14000}}),
            json!({"msgtype": "m.text", "body": "see you at 7"}),
        ];
        let rooms = [("!wa/2", "Dad", "@wa/2"), ("!wa/3", "Book club", "@wa/3"), (group, "Climbing", "@wa/9")];
        for (n, ((room, name, sender), content)) in rooms.into_iter().zip(content).enumerate() {
            let event = json!({"type": "m.room.message", "event_id": format!("$p{n}"), "room_id": room, "sender": sender, "origin_server_ts": now_ms() + 5000, "content": content});
            app.store.import_bridge(&json!({"events": [event], "rooms": {room: name}, "others": {group: 1}})).unwrap();
        }
        app.store.import_bridge(&json!({"receipts": [{"room": group, "person": "@wa/2", "seen": true, "at": 1, "ids": ["$p2"], "direct": false}]})).unwrap();
        app.muted.insert("!wa/3".to_string());
        app.reload().unwrap();
        press(&mut app, &[Key::Enter]);
        for why in ["Not sent: offline", "Not confirmed"] {
            if app.compose.is_none() {
                press(&mut app, &[Key::Enter]);
            }
            letters(&mut app, "on my way");
            press(&mut app, &[Key::Enter]);
            let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
            note.send(Note::Sent(sent["n"].as_u64().unwrap(), Some(why.to_string()), None)).unwrap();
            app.tick().unwrap();
        }
        press(&mut app, &[Key::Esc]);
        for look in 0..THEMES.len() {
            app.look = look;
            app.laid_out = 0;
            let window = glyphs::snapshot(&mut app, 92, 22).unwrap();
            if let Ok(path) = std::env::var("STILL_PICTURES") {
                window.save(format!("{path}/marks-{look}.png")).unwrap();
            }
        }
        screen(&mut app, 92, 22);
        app.pane = Pane::List;
        app.click(86, 20).unwrap();
        assert!(app.compose.as_ref().is_some_and(|compose| compose.path.is_some()), "attach works from the list too");
        press(&mut app, &[Key::Esc, Key::Esc]);
        app.panel = true;
        app.hides[1] = false;
        app.laid_out = 0;
        let panel = glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap();
        app.show(group.to_string()).unwrap();
        let seen = glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap();
        assert_ne!(panel, seen);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            panel.save(format!("{path}/marks-panel.png")).unwrap();
            seen.save(format!("{path}/marks-seen.png")).unwrap();
        }
    }

    #[test]
    fn two_quick_sends_leave_no_line() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Enter]);
        for (id, text) in [("$wa/1/C", "a"), ("$wa/1/D", "b")] {
            if app.compose.is_none() {
                press(&mut app, &[Key::Enter]);
            }
            letters(&mut app, text);
            press(&mut app, &[Key::Enter]);
            let echo = json!({"type": "m.room.message", "event_id": id, "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/9",
                "origin_server_ts": now_ms(), "content": {"msgtype": "m.text", "body": text}});
            app.store.import_bridge(&json!({"events": [echo]})).unwrap();
        }
        assert_eq!(app.pending.len(), 2);
        while let Ok(Ask::Send(sent)) = asks.try_recv() {
            note.send(Note::Sent(sent["n"].as_u64().unwrap(), None, None)).unwrap();
        }
        app.tick().unwrap();
        assert!(app.pending.is_empty() && app.sending.is_empty());
    }

    #[test]
    fn a_new_chat_keeps_one_choice() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Char('b'), Key::Char('1')]);
        letters(&mut app, "15551212000");
        press(&mut app, &[Key::Enter]);
        letters(&mut app, "hi");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!(sent["chat"], "!wa/15551212000@s.whatsapp.net");
        assert_eq!(sent["new"], true);
        assert!(sent.get("secret").is_none());
        note.send(Note::Sent(sent["n"].as_u64().unwrap(), None, Some("!wa/999@lid".to_string()))).unwrap();
        app.tick().unwrap();
        assert_eq!(app.open.as_deref(), Some("!wa/999@lid"));
        press(&mut app, &[Key::Tab]);
        let (ask, fb) = mpsc::channel();
        let (keep, notes) = mpsc::channel();
        app.links[2] = Link { net: Net::Messenger, notes: Some(notes), asks: Some(ask), live: true, unlinked: false };
        let _keep = keep;
        press(&mut app, &[Key::Char('b'), Key::Char('3')]);
        letters(&mut app, "12345678901");
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 80, 24).contains("encrypts"), "{}", screen(&mut app, 80, 24));
        press(&mut app, &[Key::Char('y')]);
        letters(&mut app, "hi");
        press(&mut app, &[Key::Enter]);
        let Ok(Ask::Send(sent)) = fb.try_recv() else { panic!("messenger was not sent") };
        assert_eq!(sent["chat"], "!fb/12345678901");
        assert_eq!(sent["new"], true);
        assert_eq!(sent["secret"], true);
    }

    fn media(app: &mut App, id: &str, content: Value) {
        let event = json!({"type": "m.room.message", "event_id": id, "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/1", "origin_server_ts": now_ms() + 1000, "content": content});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
    }

    #[test]
    fn a_chat_loads_the_media_on_screen_by_itself() {
        let (mut app, asks, note) = linked();
        app.loads = Loads::Pictures;
        media(&mut app, "$wa/1/G", json!({"msgtype": "m.video", "body": "gif", "filename": "gif", "fi.mau.gif": true}));
        media(&mut app, "$wa/1/F", json!({"msgtype": "m.video", "body": "video", "filename": "video", "info": {"duration": 65000}}));
        media(&mut app, "$wa/1/O", json!({"msgtype": "m.image", "body": "once", "filename": "photo", "com.beeper.view_limited": {"type": "once"}}));
        media(&mut app, "$wa/1/L", json!({"msgtype": "m.image", "body": "huge", "filename": "photo", "info": {"size": 20_000_000}}));
        assert!(screen(&mut app, 100, 60).contains("video 1:05"));
        app.look(false).unwrap();
        app.tick().unwrap();
        assert!(asks.try_recv().is_err(), "nothing is fetched while still is out of sight");
        app.look(true).unwrap();
        app.tick().unwrap();
        assert!(matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/G"));
        app.tick().unwrap();
        assert!(asks.try_recv().is_err(), "not a video, not view-once, not a huge file, and nothing twice");
        // A full queue is not a failure.
        note.send(Note::File("$wa/1/G".to_string(), Err("Too many downloads at once. Try again".to_string()))).unwrap();
        app.tick().unwrap();
        assert!(matches!(asks.try_recv(), Ok(Ask::File(_))));
        note.send(Note::File("$wa/1/G".to_string(), Ok(preview::sample_gif().unwrap()))).unwrap();
        let began = Instant::now();
        while app.media.is_empty() && began.elapsed() < Duration::from_secs(10) {
            app.tick().unwrap();
        }
        screen(&mut app, 100, 60);
        assert!(app.moving && app.pace() == BEAT && app.placed.iter().any(|placed| placed.event_id == "$wa/1/G"));
        // A click plays a video where it is, and Esc stops it.
        app.speaker.hold();
        let spot = app.placed.iter().find(|placed| placed.event_id == "$wa/1/F").map(|placed| (placed.x + 1, placed.top as u16 + 1)).unwrap();
        app.click(spot.0, spot.1).unwrap();
        assert!(matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/F"));
        note.send(Note::File("$wa/1/F".to_string(), Ok(b"film".to_vec()))).unwrap();
        app.tick().unwrap();
        assert!(app.speaker.playing() && app.viewing.is_none());
        press(&mut app, &[Key::Esc]);
        assert!(!app.speaker.playing());
        // A deleted gif leaves memory.
        let gone = json!({"type": "m.room.redaction", "event_id": "$gone", "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/1", "redacts": "$wa/1/G"});
        app.store.import_bridge(&json!({"events": [gone]})).unwrap();
        app.reload().unwrap();
        assert!(app.media.is_empty());
    }

    #[test]
    fn media_loads_by_itself_only_as_far_as_chosen() {
        let (mut app, asks, _note) = linked();
        let video = |info: Value| json!({"msgtype": "m.video", "body": "video", "filename": "video", "info": info});
        let mut jpeg = std::io::Cursor::new(Vec::new());
        demo::hill(96).write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        media(&mut app, "$wa/1/F", video(json!({"duration": 65000, "size": 20_000_000})));
        media(&mut app, "$wa/1/L", video(json!({"size": 90_000_000})));
        let mut once = video(json!({}));
        once["com.beeper.view_limited"] = json!({"type": "once"});
        once["still.thumbnail"] = json!(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, jpeg.into_inner()));
        media(&mut app, "$wa/1/O", once);
        media(&mut app, "$wa/1/G", json!({"msgtype": "m.video", "body": "gif", "filename": "gif", "fi.mau.gif": true}));
        media(&mut app, "$wa/1/P", json!({"msgtype": "m.image", "body": "photo", "filename": "photo"}));
        app.look(true).unwrap();
        let asked = |app: &mut App| {
            screen(app, 100, 120);
            app.tick().unwrap();
            app.fetching.clear();
            let mut ids: Vec<String> = asks.try_iter().filter_map(|ask| if let Ask::File(id) = ask { Some(id) } else { None }).collect();
            ids.sort();
            ids
        };
        assert_eq!(asked(&mut app), ["$wa/1/F", "$wa/1/G", "$wa/1/P"], "photos and videos load at first");
        app.loads = Loads::Pictures;
        assert_eq!(asked(&mut app), ["$wa/1/G", "$wa/1/P"], "photos only, when chosen");
        app.change(Setting::Media, 1).unwrap();
        assert!(screen(&mut app, 100, 120).contains("video 1:05, click for sound"));
        assert_eq!(asked(&mut app), ["$wa/1/F", "$wa/1/G", "$wa/1/P"], "not view-once, and not a huge one");
        // A preview that fails leaves the video where it can be clicked.
        app.settle_media("$wa/1/F".to_string(), Err("no".to_string()));
        screen(&mut app, 100, 120);
        assert!(app.placed.iter().any(|placed| placed.event_id == "$wa/1/F" && placed.play));
        app.settle_media("$wa/1/F".to_string(), Ok(demo::reel(Kind::Video).unwrap()));
        screen(&mut app, 100, 120);
        assert!(app.moving && app.placed.iter().any(|placed| placed.event_id == "$wa/1/F" && !placed.play));
        app.change(Setting::Media, 1).unwrap();
        assert_eq!(app.setting("media").unwrap().as_deref(), Some("on click"));
        assert!(asked(&mut app).is_empty());
        let spot = app.placed.iter().find(|placed| placed.event_id == "$wa/1/G" && placed.play).map(|placed| (placed.x + 1, placed.top as u16 + 1)).unwrap();
        app.click(spot.0, spot.1).unwrap();
        assert_eq!(asked(&mut app), ["$wa/1/G"], "only the one that was clicked");
        app.fetching.insert("$wa/1/F".to_string());
        app.open_media("$wa/1/F");
        assert!(asks.try_recv().is_err() && app.saving.is_some(), "already on its way");
        app.fetching.clear();
        assert!(app.placed.iter().any(|placed| placed.event_id == "$wa/1/P"), "an empty photo can be clicked");
    }

    #[test]
    fn words_are_selected_with_keys_and_the_pointer() {
        let mut app = App::new(demo::store(3, 20).unwrap()).unwrap();
        let (cmd, alt, shift) = (Mods { logo: true, ..Mods::default() }, Mods { alt: true, ..Mods::default() }, Mods { shift: true, ..Mods::default() });
        let text = |app: &App| app.compose.as_ref().unwrap().text.to_string();
        let chosen = |app: &App| app.compose.as_ref().unwrap().text.selected().unwrap_or("").to_string();
        press(&mut app, &[Key::Enter, Key::Enter]);
        app.paste("see you on friday");
        app.key(Key::Char('a'), cmd).unwrap();
        assert_eq!(chosen(&app), "see you on friday");
        files::copy("").unwrap();
        app.key(Key::Char('v'), cmd).unwrap();
        press(&mut app, &[Key::Char('\u{202e}')]);
        assert_eq!(chosen(&app), "see you on friday", "a copied picture deletes nothing");
        app.key(Key::Char('c'), cmd).unwrap();
        press(&mut app, &[Key::Char('N'), Key::Char('o')]);
        assert_eq!(text(&app), "No");
        app.key(Key::Char('z'), cmd).unwrap();
        assert_eq!(text(&app), "see you on friday");
        app.key(Key::Char('z'), Mods { shift: true, ..cmd }).unwrap();
        app.key(Key::Char('v'), cmd).unwrap();
        assert_eq!(text(&app), "Nosee you on friday");
        app.key(Key::Backspace, cmd).unwrap();
        app.paste("see you on friday");
        app.key(Key::Left, Mods { shift: true, ..alt }).unwrap();
        assert_eq!(chosen(&app), "friday");
        app.key(Key::Char('x'), cmd).unwrap();
        assert_eq!((text(&app).as_str(), files::pasted().unwrap().as_str()), ("see you on ", "friday"));
        app.key(Key::Backspace, alt).unwrap();
        app.key(Key::Left, shift).unwrap();
        assert_eq!((text(&app).as_str(), chosen(&app).as_str()), ("see you ", " "));
        // The pointer.
        for wide in [100, 40] {
            screen(&mut app, wide, 30);
            let Rect { x, y, .. } = app.sheet.area;
            app.click(x, y).unwrap();
            assert!(app.drag(x + 3, y));
            app.release();
            assert!(!app.drag(x + 6, y));
            assert_eq!(chosen(&app), "see");
            let mut buf = Buffer::empty(Rect::new(0, 0, wide, 30));
            app.draw(&mut buf).unwrap();
            let lit = (x..x + 8).filter(|x| buf[(*x, y)].bg == app.theme().accent).count();
            assert_eq!(lit, 3);
            app.click_with(x + 7, y, true).unwrap();
            assert_eq!(chosen(&app), "see you");
            for (times, words) in [(1, ""), (2, "you"), (3, "see you ")] {
                app.click(x + 5, y).unwrap();
                assert_eq!(chosen(&app), words, "{times}");
            }
            app.tapped = None;
        }
        // Any text, at any size, under a pointer anywhere.
        app.key(Key::Char('a'), cmd).unwrap();
        app.paste("שלום abc مرحبا\n\n明日は👨‍👩‍👧 e\u{301} a-very-long-word-that-cannot-fit-on-one-line-of-a-small-panel      \nlast\nlast\nlast");
        for visual in [true, false] {
            VISUAL.set(visual);
            for (wide, high) in [(20, 12), (20, 14), (40, 20)] {
                screen(&mut app, wide, high);
                for (x, y) in (0..wide + 2).flat_map(|x| (0..high + 2).map(move |y| (x, y))) {
                    app.selecting = true;
                    app.drag(x, y);
                    screen(&mut app, wide, high);
                }
            }
        }
        VISUAL.set(false);
        // On one line, up still scrolls the chat.
        if app.compose.is_none() {
            app.write(None);
        }
        app.key(Key::Char('a'), cmd).unwrap();
        press(&mut app, &[Key::Char('b')]);
        screen(&mut app, 100, 20);
        press(&mut app, &[Key::Up]);
        assert!(app.up > 0);
    }

    #[test]
    fn a_sent_message_is_edited_with_the_same_keys() {
        let mut app = App::new(demo::store(3, 20).unwrap()).unwrap();
        press(&mut app, &[Key::Enter, Key::Enter]);
        app.paste("first words");
        press(&mut app, &[Key::Enter, Key::Esc]);
        screen(&mut app, 100, 30);
        press(&mut app, &[Key::Char('s'), Key::Char('i')]);
        assert!(app.compose.as_ref().is_some_and(|compose| compose.edit.is_some() && compose.text == "first words"));
        app.key(Key::Char('a'), Mods { logo: true, ..Mods::default() }).unwrap();
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/selected.png")).unwrap();
        }
        app.paste("second");
        press(&mut app, &[Key::Enter]);
        let shown = screen(&mut app, 100, 30);
        assert!(shown.contains("second") && !shown.contains("first words"), "{shown}");
    }

    #[test]
    fn right_to_left_letters_are_found_where_they_are_seen() {
        VISUAL.set(true);
        assert_eq!(cells("אב").iter().map(|(piece, x, _)| (piece.start, *x)).collect::<Vec<_>>(), [(2, 0), (0, 1)]);
        VISUAL.set(false);
        assert_eq!(cells("a明b").iter().map(|(_, x, wide)| (*x, *wide)).collect::<Vec<_>>(), [(0, 1), (1, 2), (3, 1)]);
    }

    #[test]
    fn whatsapp_hears_what_was_read_only_when_told_to() {
        let (mut app, asks, note) = linked();
        let room = "!wa/1@s.whatsapp.net";
        let arrive = |app: &mut App, id: &str, sender: &str| {
            let event = json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": sender, "origin_server_ts": now_ms() + 5000 + id.len() as i64, "content": {"msgtype": "m.text", "body": "hi"}});
            app.store.import_bridge(&json!({"events": [event]})).unwrap();
            app.reload().unwrap();
            app.tick().unwrap();
        };
        let reads = || asks.try_iter().filter_map(|ask| if let Ask::Read(read) = ask { Some(read) } else { None }).collect::<Vec<_>>();
        press(&mut app, &[Key::Enter]);
        arrive(&mut app, "$wa/1/C", "@wa/1");
        assert!(reads().is_empty(), "off until someone turns it on");
        app.open_settings_at(Setting::Tell);
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 100, 30).contains("blue ticks"));
        press(&mut app, &[Key::Esc]);
        assert!(!app.tells);
        press(&mut app, &[Key::Enter, Key::Char('y'), Key::Esc]);
        assert!(app.tells && app.setting("tell-read").unwrap().as_deref() == Some("yes"));
        app.tick().unwrap();
        assert!(reads().is_empty(), "nothing read before that is told");
        app.links[0].live = false;
        arrive(&mut app, "$wa/1/DD", "@wa/1");
        assert!(reads().is_empty());
        app.links[0].live = true;
        app.tick().unwrap();
        assert_eq!(reads(), [json!({"n": 1, "chat": room, "messages": [{"id": "$wa/1/DD", "sender": "@wa/1"}]})], "it waits for the connection");
        note.send(Note::Read(1, false)).unwrap();
        app.tick().unwrap();
        assert!(reads().is_empty(), "not again at once");
        app.untold[0].asked = Instant::now().checked_sub(TOLD);
        app.tick().unwrap();
        assert_eq!(reads().len(), 1, "a failure is tried again");
        note.send(Note::Read(1, true)).unwrap();
        app.tick().unwrap();
        assert!(app.untold.is_empty());
        app.look(false).unwrap();
        arrive(&mut app, "$wa/1/EEE", "@wa/1");
        assert!(reads().is_empty(), "nobody was looking");
        // Read on the phone instead.
        assert_eq!(app.unread(), 1);
        let phone = |app: &mut App, receipt: Value| {
            app.store.import_bridge(&json!({"receipts": [receipt]})).unwrap();
            app.reload().unwrap();
            app.unread()
        };
        assert_eq!(phone(&mut app, json!({"room": room, "mine": true, "ids": ["$wa/1/C", "$gone"], "person": "", "direct": false})), 1, "an older one moves nothing back");
        assert_eq!(phone(&mut app, json!({"room": room, "mine": true, "ids": ["$wa/1/EEE"], "person": "", "direct": false})), 0);
        arrive(&mut app, "$wa/1/FFFF", "@wa/1");
        assert_eq!(phone(&mut app, json!({"room": room, "mine": true, "upto": now_ms()})), 1);
        assert_eq!(phone(&mut app, json!({"room": room, "mine": true, "upto": now_ms() + 60_000})), 0, "marked as read in the phone's chat list");
        app.look(true).unwrap();
        app.tick().unwrap();
        assert!(reads().is_empty(), "the phone already knows");
        app.change(Setting::Tell, 0).unwrap();
        arrive(&mut app, "$wa/1/GGGGG", "@wa/1");
        assert!(!app.tells && reads().is_empty());
    }

    #[test]
    fn old_pictures_go_when_the_answer_or_look_changes() {
        let (mut app, _asks, _note) = linked();
        press(&mut app, &[Key::Enter]);
        let id = "$wa/1/P".to_string();
        let piece = |app: &mut App, newness: i64| {
            let event = json!({"type": "m.room.message", "event_id": "$wa/1/P", "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/1",
                "origin_server_ts": now_ms(), "still.newness": newness, "content": {"msgtype": "m.image", "body": "photo", "filename": "photo"}});
            app.store.import_bridge(&json!({"events": [event]})).unwrap();
            app.reload().unwrap();
        };
        let reel = |ground| {
            let mut reel = Reel::still(RgbImage::new(2, 2));
            reel.ground = ground;
            Ok(reel)
        };
        piece(&mut app, 1);
        app.settle_media(id.clone(), reel(None));
        app.reload().unwrap();
        assert!(app.media.contains_key(&id), "an unchanged message keeps its picture");
        app.fetching.insert(id.clone());
        piece(&mut app, 2);
        assert!(!app.media.contains_key(&id));
        app.settle_media(id.clone(), reel(None));
        assert!(!app.media.contains_key(&id), "bytes of the old piece are dropped");
        app.settle_media(id.clone(), reel(None));
        press(&mut app, &[Key::Char('t')]);
        assert!(app.media.contains_key(&id), "a solid picture fits every theme");
        let before = app.ground();
        app.settle_media(id.clone(), reel(Some(before)));
        press(&mut app, &[Key::Char('t')]);
        assert_ne!(before, app.ground());
        assert!(!app.media.contains_key(&id));
        app.settle_media(id.clone(), reel(Some(before)));
        assert!(!app.media.contains_key(&id), "a late decode for the old theme is dropped");
    }

    #[test]
    fn a_video_waits_for_its_sound_and_gives_way_to_a_note() {
        let (mut app, _asks, note) = linked();
        press(&mut app, &[Key::Enter]);
        app.speaker.hold();
        let id = app.items[0].event_id.clone();
        // A real gif opened with o loops in the chat.
        app.roll(id.clone(), &preview::sample_gif().unwrap());
        assert!(!app.speaker.playing() && app.fetching.contains(&id));
        // A video ffmpeg cannot read.
        let Ok(film) = Film::start(b"\0\0\0\x18ftypmp42") else { return };
        app.video = Some((id, film));
        app.speaker.play(b"sound").unwrap();
        app.status = PLAYING.to_string();
        let began = Instant::now();
        while app.status == PLAYING && began.elapsed() < Duration::from_secs(10) {
            app.tick().unwrap();
        }
        assert!(app.status.contains("cannot show"), "{}", app.status);
        assert!(app.video.is_some() && app.speaker.playing(), "the sound goes on");
        app.saving = Some(("$wa/1/V".to_string(), Arrival::Play { video: false }));
        note.send(Note::File("$wa/1/V".to_string(), Ok(b"OggS".to_vec()))).unwrap();
        app.tick().unwrap();
        assert!(app.video.is_none() && app.speaker.playing());
        assert_eq!(app.speaker.last(), Some(&b"OggS"[..]));
    }

    #[test]
    fn a_playing_video_fills_the_screen_and_goes_back() {
        let path = crate::private::scratch("film").join("a.mp4");
        let made = std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=1280x720:rate=20:duration=20"]).arg(&path).status();
        if !made.is_ok_and(|made| made.success()) {
            return;
        }
        let (mut app, asks, _note) = linked();
        let event = json!({"type": "m.room.message", "event_id": "$wa/1/V", "room_id": app.open, "sender": "@wa/1", "origin_server_ts": now_ms() + 9000,
            "content": {"msgtype": "m.video", "body": "clip", "info": {"mimetype": "video/mp4", "w": 1280, "h": 720}}});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
        app.speaker.hold();
        app.video = Some(("$wa/1/V".to_string(), Film::start(&std::fs::read(&path).unwrap()).unwrap()));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        let frame = |app: &mut App, old: Option<RgbImage>| {
            let began = Instant::now();
            while app.viewed().is_none() || app.viewed() == old.as_ref() {
                assert!(began.elapsed() < Duration::from_secs(10), "no new frame");
                app.tick().unwrap();
            }
            app.viewed().cloned()
        };
        assert!(app.open_media("$wa/1/V") && app.viewing.is_some());
        let first = frame(&mut app, None);
        assert_eq!(first.as_ref().unwrap().dimensions(), (960, 540));
        frame(&mut app, first);
        screen(&mut app, 120, 42);
        assert!(app.placed[0].cols > 100);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 120, 42).unwrap().save(format!("{path}/film.png")).unwrap();
        }
        while asks.try_recv().is_ok() {}
        press(&mut app, &[Key::Char('s')]);
        assert!(matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/V") && matches!(app.saving, Some((_, Arrival::Save(_)))));
        app.saving = None;
        app.loads = Loads::Videos;
        let at = app.items.iter().position(|item| item.event_id == "$wa/1/V").unwrap();
        assert!(app.comes(&app.items[at]));
        app.items[at].by_click = true;
        assert!(!app.comes(&app.items[at]), "a shared reel waits for a click");
        press(&mut app, &[Key::Esc]);
        assert!(app.viewing.is_none() && app.video.is_some(), "it goes on in the chat");
        press(&mut app, &[Key::Esc]);
        assert!(app.video.is_none());
    }

    #[test]
    fn an_answer_with_places_keeps_its_words_and_opens_a_map() {
        let (mut app, _asks, _note) = linked();
        let event = json!({"type": "m.room.message", "event_id": "$demo/x", "room_id": app.open, "sender": "@wa/1", "origin_server_ts": now_ms() + 9000,
            "content": {"msgtype": "m.text", "body": "Two *cafes*:\n- Blue\n- Red", "still.places": ["geo:51.5,-0.07", "geo:51.6,-0.08"]}});
        app.store.import_bridge(&json!({"events": [event]})).unwrap();
        app.reload().unwrap();
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("Blue") && text.contains("[map, o opens it]"), "{text}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/answer.png")).unwrap();
        }
        app.pane = Pane::Thread;
        press(&mut app, &[Key::Char('o')]);
        assert!(matches!(&app.wide, Some(Wide::Map { spots, .. }) if spots.len() == 2));
    }

    #[test]
    fn the_panel_hides_words_until_the_pointer_is_on_them() {
        let (cols, rows) = (crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        let mut app = App::new(demo::store(8, 40).unwrap()).unwrap();
        say(&mut app, "!demo/0", "$a", "first secret");
        say(&mut app, "!demo/0", "$b", "second secret");
        assert!(screen(&mut app, cols, rows).contains("second secret"), "a window shows it");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            screen(&mut app, 120, 60);
            app.tick().unwrap();
            glyphs::snapshot(&mut app, 120, 60).unwrap().save(format!("{path}/media.png")).unwrap();
        }
        app.in_panel(true);
        let save = |app: &mut App, name: &str| {
            if let Ok(path) = std::env::var("STILL_PICTURES") {
                glyphs::snapshot(app, cols, rows).unwrap().save(format!("{path}/{name}.png")).unwrap();
            }
        };
        let list = screen(&mut app, cols, rows);
        assert!(list.contains("Maya") && !list.contains("secret"), "{list}");
        save(&mut app, "private-list");
        app.hover(Some((8, 3)));
        assert!(screen(&mut app, cols, rows).contains("second secret"));
        press(&mut app, &[Key::Enter]);
        app.hover(None);
        let thread = screen(&mut app, cols, rows);
        assert!(thread.contains("░░░") && !thread.contains("secret") && app.placed.is_empty(), "{thread}");
        let at = |app: &App, id: &str| app.lines.iter().find(|(_, item)| app.items[*item].event_id == id).unwrap().0;
        let y = at(&app, "$a");
        assert!(app.hover(Some((4, y))));
        let one = screen(&mut app, cols, rows);
        assert!(one.contains("first secret") && !one.contains("second secret"), "{one}");
        save(&mut app, "private-thread");
        app.hover(None);
        press(&mut app, &[Key::Char('s')]);
        assert!(screen(&mut app, cols, rows).contains("second secret"), "the keyboard can read too");
        app.tuck();
        app.in_panel(true);
        let again = screen(&mut app, cols, rows);
        assert!(again.starts_with(" still ") && !again.contains("secret"), "it opens on the list: {again}");
        assert!(again.lines().next().unwrap().ends_with("[+] (/) "), "{again}");
        assert!(app.grip(12, 0) && !app.grip(12, 1) && !app.grip(cols - 7, 0) && !app.grip(cols - 3, 0), "the top line moves the panel, its buttons do not");
        app.click(cols - 7, 0).unwrap();
        assert!(app.wants_resize() && !app.wants_resize());
        app.click(cols - 3, 0).unwrap();
        let open = screen(&mut app, cols, rows);
        assert!(open.lines().next().unwrap().ends_with("(o) ") && open.contains("second secret"), "{open}");
        save(&mut app, "eye-open");
        app.in_panel(false);
        press(&mut app, &[Key::Char('x')]);
        assert!(!screen(&mut app, 120, 42).contains("secret"), "the window has its own eye");
        assert_eq!(App::new(app.store).unwrap().hides, [true, false], "the choices are kept");
    }

    #[test]
    fn a_voice_note_is_sent_and_played() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Enter]);
        app.supply_voice(b"OggSdata".to_vec(), 4);
        press(&mut app, &[Key::Char('v'), Key::Enter]);
        let Ok(Ask::Send(sent)) = asks.try_recv() else { panic!("not sent") };
        assert_eq!(sent["file"]["voice"], true);
        assert_eq!(sent["file"]["seconds"], 4);
        assert_eq!(sent["text"], "");
        press(&mut app, &[Key::Esc]);
        let room = "!wa/1@s.whatsapp.net";
        let voice = json!({"type": "m.room.message", "event_id": "$wa/1/V", "room_id": room, "sender": "@wa/1", "origin_server_ts": now_ms(), "content": {
            "msgtype": "m.audio", "body": "Voice message", "url": "mxc://local/voice", "org.matrix.msc3245.voice": {}, "info": {"duration": 4000}
        }});
        app.store.import_bridge(&json!({"events": [voice]})).unwrap();
        app.reload().unwrap();
        app.speaker.hold();
        screen(&mut app, 100, 30);
        press(&mut app, &[Key::Char('s'), Key::Char('o')]);
        assert!(matches!(asks.try_recv(), Ok(Ask::File(id)) if id == "$wa/1/V"));
        note.send(Note::File("$wa/1/V".to_string(), Ok(b"OggS-play".to_vec()))).unwrap();
        app.tick().unwrap();
        assert_eq!(app.speaker.last(), Some(&b"OggS-play"[..]));
        assert!(app.status.contains("playing"));
        press(&mut app, &[Key::Esc]);
        assert!(!app.speaker.playing());
    }

    #[test]
    fn linking_shows_the_warning_first_and_esc_stops_it() {
        let mut app = App::new(Store::in_memory().unwrap()).unwrap();
        app.links[0].unlinked = true;
        assert!(screen(&mut app, 100, 40).contains("w links an account"));
        press(&mut app, &[Key::Char('w'), Key::Char('1')]);
        assert!(screen(&mut app, 100, 40).contains("can lock or ban an account") && app.links[0].notes.is_none());
        let (ask, asks) = mpsc::channel();
        app.links[0].asks = Some(ask);
        // About as long as a real one.
        app.linking = Some(Linking::Code(Net::WhatsApp, whatsapp::qr(&"x".repeat(240)).unwrap()));
        assert!(screen(&mut app, 100, 40).contains('█') && screen(&mut app, 60, 20).contains("bigger"));
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 40).unwrap().save(format!("{path}/link.png")).unwrap();
        }
        press(&mut app, &[Key::Esc]);
        assert!(app.linking.is_none());
        // The bridge ends on the spot, though it would have run for a minute.
        let mut bridge = std::process::Command::new("/bin/sleep");
        bridge.arg("60");
        let start = Instant::now();
        whatsapp::converse(Net::WhatsApp, bridge, "k", None, &mut Store::in_memory().unwrap(), Some(asks), &mut |_| {}).unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn nudges_only_when_away_and_never_for_a_muted_chat() {
        let mut app = App::new(demo::store(2, 5).unwrap()).unwrap();
        say(&mut app, "!demo/0", "$a", "here");
        assert!(!app.nudged());
        app.look(false).unwrap();
        say(&mut app, "!demo/0", "$b", "away");
        assert!(app.nudged() && !app.nudged());
        let before = app.unread();
        app.show("!demo/0".to_string()).unwrap();
        press(&mut app, &[Key::Char('m')]);
        assert!(app.unread() < before);
        say(&mut app, "!demo/0", "$c", "muted");
        assert!(!app.nudged());
        assert!(App::new(app.store).unwrap().muted.contains("!demo/0"), "the choice is kept");
    }

    #[test]
    fn two_networks_stay_apart() {
        let (mut app, whatsapp, _note) = linked();
        let room = "!ig/77";
        let event = |id: &str, body: &str| {
            json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": "@ig/5", "origin_server_ts": now_ms(),
                "content": {"msgtype": "m.text", "body": body}})
        };
        app.store.import_bridge(&json!({"events": [event("$ig/77/m", "one"), event("$ig/77/m+1", "two")], "rooms": {room: "Ann"}, "me": "@ig/9"})).unwrap();
        app.store.mark_all_seen("!wa/").unwrap();
        app.reload().unwrap();
        assert_eq!(app.unread(), 2, "marking one network read leaves the other");
        app.show(room.to_string()).unwrap();
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "hi");
        let text = screen(&mut app, 100, 30);
        assert!(text.lines().next().unwrap().contains("ig Ann"), "{text}");
        press(&mut app, &[Key::Enter]);
        assert!(whatsapp.try_recv().is_err() && app.status.contains("offline"), "nothing for Instagram goes to WhatsApp");
        let (ask, instagram) = mpsc::channel();
        let (note, notes) = mpsc::channel();
        app.links[1] = Link { net: Net::Instagram, notes: Some(notes), asks: Some(ask), live: true, unlinked: false };
        press(&mut app, &[Key::Enter]);
        assert!(matches!(instagram.try_recv(), Ok(Ask::Send(sent)) if sent["chat"] == room && sent["text"] == "hi"));
        // One network ending leaves the other alone.
        drop(note);
        app.tick().unwrap();
        assert!(app.links[0].live && !app.links[1].live && app.sending.is_empty());
        assert!(app.pending[0].state == Icon::Unsure, "it may have arrived");
        app.take_back(None);
        assert_eq!(app.compose.as_ref().unwrap().text, "hi", "the words come back");
        // Deleting a message takes all its photos.
        let gone = json!({"type": "m.room.redaction", "event_id": "$x", "room_id": room, "sender": "@ig/9", "redacts": "$ig/77/m",
            "still.admin": true, "still.parts": true});
        app.store.import_bridge(&json!({"events": [gone]})).unwrap();
        assert_eq!(app.store.events_in(room).unwrap(), 0);

        app.stop_writing();
        press(&mut app, &[Key::Char('w')]);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/accounts.png")).unwrap();
        }
        assert!(screen(&mut app, 100, 30).contains("2  Instagram"));
        app.linking = Some(Linking::Login(Net::Instagram, "The clipboard has no Instagram login. Try step 4 again".to_string()));
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/login.png")).unwrap();
        }
        assert!(screen(&mut app, 100, 30).contains("Copy as cURL"));
        app.linking = Some(Linking::Pick);
        press(&mut app, &[Key::Char('3')]);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/messenger.png")).unwrap();
        }
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("Link Messenger") && text.contains("Contacts may be told") && app.links[2].notes.is_none(), "{text}");
        screen(&mut app, 30, 6);
    }

    #[test]
    fn an_encrypted_history_pin_is_sent_once_and_not_kept() {
        let mut app = App::new(Store::in_memory().unwrap()).unwrap();
        let (ask, asks) = mpsc::channel();
        let (note, notes) = mpsc::channel();
        app.links[2] = Link { net: Net::Messenger, notes: Some(notes), asks: Some(ask), live: true, unlinked: false };
        note.send(Note::Pin).unwrap();
        app.tick().unwrap();
        letters(&mut app, "12345");
        press(&mut app, &[Key::Enter]);
        assert!(asks.try_recv().is_err(), "five digits were sent");
        assert!(app.status.contains("six digits"), "{}", app.status);
        press(&mut app, &[Key::Char('6'), Key::Enter]);
        let Ok(Ask::Pin(pin)) = asks.try_recv() else { panic!("the pin was not sent") };
        assert_eq!(pin, "123456");
        assert!(app.history_pin.is_none());
        let text = screen(&mut app, 80, 24);
        assert!(!text.contains("123456"), "{text}");
        app.hear(Net::Messenger, Note::Pin);
        press(&mut app, &[Key::Esc]);
        assert!(app.pin_later && app.history_pin.is_none());
        app.hear(Net::Messenger, Note::Pin);
        assert!(app.history_pin.is_none(), "esc did not stick");
        let _ = note;
    }

    #[test]
    fn app_shows_no_control_characters() {
        let mut app = App::new(demo::store(1, 1).unwrap()).unwrap();
        say(&mut app, "!demo/0", "$a", demo::HOSTILE);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("evil"));
        assert!(!text.chars().any(|c| (c.is_control() && c != '\n') || c == '\u{202e}'), "{text:?}");
    }

    #[test]
    fn app_wraps_without_losing_text() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("明日は何時", 5), ["明日", "は何", "時"]);
        assert_eq!(wrap("", 5), [""]);
    }

    #[test]
    fn app_paint_cost_does_not_grow_with_the_chat() {
        let time = |messages| {
            let mut app = App::new(demo::store(1, messages).unwrap()).unwrap();
            glyphs::snapshot(&mut app, 120, 42).unwrap();
            (0..8).map(|_| { let start = Instant::now(); glyphs::snapshot(&mut app, 120, 42).unwrap(); start.elapsed() }).min().unwrap()
        };
        let (short, long) = (time(60), time(5000));
        assert!(long < short * 3, "{short:?} for 60 messages, {long:?} for 5000");
    }

    #[test]
    fn settings_change_stay_and_ask_before_erasing() {
        let (mut app, _asks, _note) = linked();
        app.shelf = true;
        app.panel = true;
        app.status = "check your phone first. enter sends it again".to_string();
        press(&mut app, &[Key::Char(',')]);
        let (cols, rows) = (crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        let text = screen(&mut app, cols, rows);
        assert!(text.contains("settings") && text.contains("theme") && !text.contains("check your phone"), "{text}");
        assert!(!text.contains("lunch") && !text.contains("Ann"), "nothing private is on it");
        let was = app.theme().name;
        press(&mut app, &[Key::Right, Key::Left]);
        assert_eq!(app.theme().name, was, "left undoes right");
        // Every row can be reached in the small panel.
        let mut all = String::new();
        for _ in 0..24 {
            press(&mut app, &[Key::Down]);
            all += &screen(&mut app, cols, rows);
        }
        for name in ["hide words in panel", "keep who has seen", "type right away", "unread count", "Messenger", "Telegram", "keep on top", "update still"] {
            assert!(all.contains(name), "{name}");
        }
        // Erasing waits for y. Anything else keeps it.
        press(&mut app, &[Key::Esc, Key::Char('e'), Key::Enter]);
        assert!(screen(&mut app, cols, rows).contains("y erase"));
        press(&mut app, &[Key::Enter]);
        assert!(app.shows_seen && app.settings.is_some());
        press(&mut app, &[Key::Enter]);
        let text = screen(&mut app, cols, rows);
        let y = text.lines().position(|line| line.contains("y erase")).unwrap();
        app.click(3, y as u16).unwrap();
        assert!(!app.shows_seen, "the word can be clicked");
        // A click changes the row under it.
        let text = screen(&mut app, cols, rows);
        let y = text.lines().position(|line| line.contains("type right away")).unwrap();
        app.click(5, y as u16).unwrap();
        assert!(app.ready);
        press(&mut app, &[Key::Char('x'), Key::Esc]);
        assert!(app.settings.is_none());
        let again = App::new(app.store).unwrap();
        assert!(!again.shows_seen && again.setting("ready").unwrap().as_deref() == Some("yes"), "choices are kept");
    }

    #[test]
    fn settings_hold_messages_unread_and_quitting_warns() {
        let (mut app, _asks, _note) = linked();
        app.pane = Pane::Thread;
        app.look(true).unwrap();
        press(&mut app, &[Key::Char(',')]);
        say(&mut app, "!wa/1@s.whatsapp.net", "$wa/1/Z", "psst");
        app.tick().unwrap();
        assert!(app.unread() > 0, "behind the settings is not read");
        app.counts = false;
        assert_eq!(app.badge(), 0);
        press(&mut app, &[Key::Esc]);
        assert_eq!(app.unread(), 0);
        // The bottom line goes back to the connection by itself, but not from a lost one.
        app.status = "sent".to_string();
        app.said = ("sent".to_string(), Instant::now().checked_sub(SAID * 2).unwrap());
        app.lost[1] = true;
        app.tick().unwrap();
        assert_eq!(app.status, "sent");
        app.lost[1] = false;
        app.said.1 = Instant::now().checked_sub(SAID * 2).unwrap();
        app.tick().unwrap();
        assert_eq!(app.status, "live");
        app.drafts.insert("!wa/1@s.whatsapp.net".to_string(), "half a thought".to_string());
        press(&mut app, &[Key::Char('q'), Key::Down, Key::Char('q')]);
        assert!(app.status.contains("Quit again"));
        assert!(app.key(Key::Char('q'), Mods::default()).unwrap());
        // In the panel, a word on the top line is a button, not a handle.
        app.panel = true;
        app.pane = Pane::List;
        screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(!app.grip(9, 0) && app.grip(2, 0));
    }

    #[test]
    fn every_network_has_its_own_warning() {
        let (app, _asks, _note) = linked();
        for net in Net::ALL {
            assert!(app.warning(Setting::Erase(net)).contains(net.name()), "{}", net.name());
            assert_eq!(app.warning(Setting::Account(net)).contains("Meta"), net.copies_login(), "{}", net.name());
        }
    }

    #[test]
    fn settings_unlink_stops_the_connection_first() {
        let (mut app, asks, note) = linked();
        press(&mut app, &[Key::Char(',')]);
        app.settings.as_mut().unwrap().at = Setting::Account(Net::WhatsApp);
        press(&mut app, &[Key::Enter]);
        assert!(screen(&mut app, 40, 20).contains("y unlink") && asks.try_recv().is_err());
        press(&mut app, &[Key::Char('y')]);
        assert!(matches!(asks.try_recv(), Ok(Ask::Stop)) && app.leaving == Some((Net::WhatsApp, false)));
        assert_eq!(app.account(Net::WhatsApp), "unlinking");
        // The second connection is the one that logs out. Nothing real is started here.
        app.leaving = Some((Net::WhatsApp, true));
        note.send(Note::Unlinked).unwrap();
        drop(note);
        app.tick().unwrap();
        app.tick().unwrap();
        assert!(app.leaving.is_none() && app.status.contains("WhatsApp unlinked"), "{}", app.status);
        // Every network says so, or a copied login would stay on disk.
        let mut bridge = std::process::Command::new("/bin/sh");
        bridge.args(["-c", r#"read k; echo '{"type":"unlinked"}'; sleep 30"#]);
        let mut heard = false;
        whatsapp::converse(Net::Instagram, bridge, "k", None, &mut Store::in_memory().unwrap(), None, &mut |note| heard |= matches!(note, Note::Unlinked)).unwrap();
        assert!(heard);
    }

    #[test]
    fn settings_pages_are_never_cut_off() {
        let (mut app, _asks, _note) = linked();
        app.linking = Some(Linking::Warn(Net::Messenger));
        let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for line in login::ENCRYPTED.iter().chain(&["Messenger does not allow unofficial apps, and it can lock or ban an account that uses one.", "enter opens the sign-in page", "esc goes back"]) {
            assert!(words.contains(line), "{line}: {text}");
        }
        let y = text.lines().position(|line| line.contains("esc goes back")).unwrap();
        app.click(20, y as u16).unwrap();
        assert!(app.linking.is_none(), "the words can be clicked");
        app.shelf = true;
        for at in [Setting::Theme, Setting::Seen, Setting::Account(Net::WhatsApp), Setting::Update] {
            for sure in [false, true] {
                for (w, h) in (1..70).step_by(3).flat_map(|w| (1..40).map(move |h| (w, h))) {
                    app.settings = None;
                    app.open_settings_at(at);
                    app.settings.as_mut().unwrap().sure = sure;
                    screen(&mut app, w, h);
                }
            }
        }
    }

    #[test]
    fn settings_pictures() {
        let Ok(path) = std::env::var("STILL_PICTURES") else { return };
        let (mut app, _asks, _note) = linked();
        let (cols, rows) = (crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        (app.shelf, app.panel, app.hides) = (true, true, [false; 2]);
        app.pane = Pane::List;
        let shot = |app: &mut App, name: &str, (w, h): (u16, u16)| glyphs::snapshot(app, w, h).unwrap().save(format!("{path}/settings-{name}.png")).unwrap();
        shot(&mut app, "list", (cols, rows));
        press(&mut app, &[Key::Char(',')]);
        shot(&mut app, "top", (cols, rows));
        press(&mut app, &[Key::End]);
        shot(&mut app, "end", (cols, rows));
        app.settings.as_mut().unwrap().at = Setting::Account(Net::WhatsApp);
        press(&mut app, &[Key::Enter]);
        shot(&mut app, "ask", (cols, rows));
        press(&mut app, &[Key::Esc]);
        app.linking = Some(Linking::Warn(Net::Messenger));
        shot(&mut app, "warn", (cols, rows));
        app.linking = Some(Linking::Login(Net::Instagram, String::new()));
        shot(&mut app, "login", (cols, rows));
        app.linking = None;
        app.panel = false;
        app.wear("paper");
        shot(&mut app, "window", (100, 36));
        press(&mut app, &[Key::Esc]);
        shot(&mut app, "wide", (100, 36));
    }

    #[test]
    fn slide_bar_shows_the_way_and_goes_away() {
        let mut app = App::new(demo::store(40, 400).unwrap()).unwrap();
        press(&mut app, &[Key::Enter]);
        let last = |text: &str, mark: char| text.lines().any(|line| line.trim_end().ends_with(mark));
        let still = screen(&mut app, 100, 30);
        assert!(!last(&still, '▲') && !last(&still, '▼'), "nothing moved yet");
        app.wheel(true, 60, 10).unwrap();
        let up = screen(&mut app, 100, 30);
        assert!(last(&up, '▲') && up.contains("▼ newest"), "{up}");
        app.wheel(true, 60, 10).unwrap();
        app.wheel(false, 60, 10).unwrap();
        let down = screen(&mut app, 100, 30);
        assert!(last(&down, '▼') && !last(&down, '▲'), "{down}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, 100, 30).unwrap().save(format!("{path}/slide.png")).unwrap();
        }
        app.slid.as_mut().unwrap().2 = Instant::now().checked_sub(SLID).unwrap();
        assert!(app.tick().unwrap(), "it is drawn again without the bar");
        let gone = screen(&mut app, 100, 30);
        assert!(!last(&gone, '▼') && !gone.contains("▼ newest"));
        say(&mut app, "!demo/0", "$below", "psst");
        assert!(screen(&mut app, 100, 30).contains("▼ 1 new"), "what arrived below stays in sight");
        // Back to the newest, also in the middle of writing.
        press(&mut app, &[Key::Enter]);
        app.wheel(true, 60, 10).unwrap();
        screen(&mut app, 100, 30);
        let spot = app.buttons.iter().find(|(spot, _)| spot.key == Key::End).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(spot.0, spot.1).unwrap();
        let end = screen(&mut app, 100, 30);
        assert!(app.up == 0 && app.compose.is_some() && !end.contains("▼ newest") && !last(&end, '▼'), "no arrow at the end: {end}");
        // The list has one too.
        press(&mut app, &[Key::Esc, Key::Esc]);
        for _ in 0..12 {
            press(&mut app, &[Key::Down]);
        }
        let list = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(last(&list, '▼'), "{list}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/slide-list.png")).unwrap();
        }
    }

    #[test]
    fn talk_starts_with_the_chat_and_the_list_folds() {
        let (mut app, asks, _note) = linked();
        app.greet().unwrap();
        press(&mut app, &[Key::Enter]);
        assert!(app.blank(), "opening a chat starts a message");
        letters(&mut app, "yes");
        // A draft does not go by a held enter.
        press(&mut app, &[Key::Esc, Key::Esc, Key::Enter]);
        assert!(app.compose.is_none() && app.drafts.len() == 1);
        press(&mut app, &[Key::Enter, Key::Enter]);
        assert!(matches!(asks.try_recv(), Ok(Ask::Send(sent)) if sent["text"] == "yes"));
        press(&mut app, &[Key::Esc]);
        screen(&mut app, 100, 30);
        let line = app.writer.as_ref().map(|spot| (spot.x + 2, spot.y)).unwrap();
        app.click(line.0, line.1).unwrap();
        assert!(app.blank(), "the writing line can be clicked");
        // Folded, a wide window is all chat, and the list comes when it is asked for.
        press(&mut app, &[Key::Esc, Key::Char('\\')]);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("< chats") && !text.contains("find"), "{text}");
        press(&mut app, &[Key::Esc]);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains(">>") && text.contains("people") && text.contains("options"), "{text}");
        let spot = app.buttons.iter().find(|(spot, _)| spot.key == Key::Char('\\')).map(|(spot, _)| (spot.x, spot.y)).unwrap();
        app.click(spot.0, spot.1).unwrap();
        assert!(!app.folded);
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            press(&mut app, &[Key::Enter, Key::Esc, Key::Char('\\')]);
            glyphs::snapshot(&mut app, 100, 24).unwrap().save(format!("{path}/talk-fold.png")).unwrap();
        }
    }

    #[test]
    fn talk_options_belong_to_one_chat() {
        let (mut app, _asks, _note) = linked();
        let (ann, bob) = ("!wa/1@s.whatsapp.net", "!wa/2@s.whatsapp.net");
        say(&mut app, bob, "$wa/2/A", "ann said lunch");
        app.store.mark_seen(bob).unwrap();
        app.show(ann.to_string()).unwrap();
        app.pane = Pane::Thread;
        app.reload().unwrap();
        assert_eq!(app.chats[0].room_id, bob);
        press(&mut app, &[Key::Char('.'), Key::Enter]);
        assert!(app.chats[0].room_id == ann && app.pinned.contains(ann));
        let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        for name in ["Ann", "keep at the top", "mute", "archive", "mark unseen", "find in this chat", "delete this chat"] {
            assert!(text.contains(name), "{name}: {text}");
        }
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/talk-options.png")).unwrap();
        }
        // Archived is out of the list, still found by name, and back when someone writes.
        press(&mut app, &[Key::Down, Key::Down, Key::Enter, Key::Esc]);
        assert!(app.entries().len() == 1 && {
            app.filter = "ann".to_string();
            let found = app.matches().len();
            app.filter.clear();
            found == 1
        });
        app.pane = Pane::List;
        say(&mut app, ann, "$wa/1/N", "hello?");
        assert!(app.entries().len() == 2 && app.archived.is_empty());
        // Find looks in this chat only.
        app.pane = Pane::Thread;
        press(&mut app, &[Key::Char('.'), Key::End, Key::Up, Key::Enter]);
        letters(&mut app, "lunch");
        app.tick().unwrap();
        assert!(app.hits.len() == 1 && app.hits[0].room_id == ann);
        press(&mut app, &[Key::Esc]);
        // Deleting asks, and takes everything about this chat and nothing else.
        app.show(ann.to_string()).unwrap();
        app.drafts.insert(ann.to_string(), "x".to_string());
        press(&mut app, &[Key::Char('.'), Key::End, Key::Enter, Key::Enter]);
        assert_eq!(app.chats.len(), 2, "only y deletes");
        press(&mut app, &[Key::Enter, Key::Char('y')]);
        assert!(app.chats.len() == 1 && app.chats[0].room_id == bob && app.drafts.is_empty() && app.pinned.is_empty());
        assert!(app.store.settings().unwrap().iter().all(|(name, _)| !name.contains(ann)));
    }

    #[test]
    fn talk_saved_after_unlinking_can_be_deleted() {
        let (mut app, _asks, note) = linked();
        say(&mut app, "!ig/77", "$ig/77/m", "stays");
        press(&mut app, &[Key::Char(',')]);
        app.settings.as_mut().unwrap().at = Setting::Account(Net::WhatsApp);
        assert!(!screen(&mut app, 40, 40).lines().skip_while(|line| !line.contains("WhatsApp")).nth(1).unwrap().contains("saved messages"), "not while it is linked");
        app.leaving = Some((Net::WhatsApp, true));
        note.send(Note::Unlinked).unwrap();
        drop(note);
        app.tick().unwrap();
        app.tick().unwrap();
        assert!(app.settings.as_ref().unwrap().at == Setting::Erase(Net::WhatsApp));
        press(&mut app, &[Key::Char('y'); 5]);
        assert_eq!(app.chats.len(), 2, "a held y from the last question deletes nothing");
        press(&mut app, &[Key::Enter]);
        let text = screen(&mut app, 40, 40);
        assert!(text.contains("y delete") && text.contains("esc keep"), "{text}");
        press(&mut app, &[Key::Esc]);
        assert_eq!(app.chats.len(), 2, "keeping is the default");
        // Another question on screen stays the question.
        (app.settings.as_mut().unwrap().at, app.settings.as_mut().unwrap().sure) = (Setting::Update, true);
        app.offer_erase(Net::WhatsApp);
        assert!(app.settings.as_ref().unwrap().at == Setting::Update);
        (app.settings.as_mut().unwrap().at, app.settings.as_mut().unwrap().sure) = (Setting::Erase(Net::WhatsApp), false);
        press(&mut app, &[Key::Enter, Key::Char('y')]);
        assert!(app.chats.len() == 1 && app.chats[0].room_id == "!ig/77", "{}", app.status);
        assert_eq!(app.store.events_in("!wa/1@s.whatsapp.net").unwrap(), 0);
    }

    #[test]
    fn sizes_belong_to_the_panel_and_the_window_apart() {
        let (mut app, _asks, _note) = linked();
        app.shelf = true;
        app.panel = true;
        app.keep_setting("zoom", "1").unwrap();
        assert_eq!(app.zoom().unwrap(), 1, "the old one still counts");
        app.keep_setting("panel-zoom", "2").unwrap();
        assert_eq!(app.zoom().unwrap(), 2);
        assert_eq!(app.panel_size().unwrap(), "small");
        app.keep_setting("panel-place", "5 5 333 400").unwrap();
        assert_eq!(app.panel_size().unwrap(), "custom");
        app.keep_setting("panel-size", "tall").unwrap();
        press(&mut app, &[Key::Char(',')]);
        app.settings.as_mut().unwrap().at = Setting::PanelSize;
        let text = screen(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS);
        assert!(text.contains("panel size") && text.contains("tall") && text.contains("or drag an edge"), "{text}");
        if let Ok(path) = std::env::var("STILL_PICTURES") {
            glyphs::snapshot(&mut app, crate::shelf::PANEL_COLS, crate::shelf::PANEL_ROWS).unwrap().save(format!("{path}/sizes.png")).unwrap();
        }
        press(&mut app, &[Key::Left]);
        assert!(matches!(app.wish(), Some(Wish::Panel(-1))));
        app.panel = false;
        assert_eq!(app.zoom().unwrap(), 1);
        assert!(!screen(&mut app, 100, 40).contains("panel size"));
    }

    #[test]
    fn choices_follow_a_chat_to_its_new_id() {
        let (mut app, _asks, _note) = linked();
        for (old, new, batch) in [
            ("!fb/1", "!fb/2", json!({"moved": {"!fb/1": "!fb/2"}})),
            ("!wa/9@lid", "!wa/9@s.whatsapp.net", json!({"aliases": {"wa/9@lid": "wa/9@s.whatsapp.net"}})),
        ] {
            say(&mut app, old, &format!("${}/m", &old[1..]), "hi");
            for what in [Setting::Mute, Setting::Pinned, Setting::Archive] {
                app.flip(what, old).unwrap();
            }
            app.store.import_bridge(&batch).unwrap();
            app.reload().unwrap();
            for set in [&app.muted, &app.pinned, &app.archived] {
                assert!(set.contains(new) && !set.contains(old), "{new}");
            }
            assert!(app.store.settings().unwrap().iter().all(|(name, _)| !name.ends_with(old)));
        }
    }

    #[test]
    fn icon_menu_says_what_is_true() {
        let (mut app, _asks, _note) = linked();
        assert!(app.can_write());
        press(&mut app, &[Key::Enter, Key::Enter]);
        letters(&mut app, "half");
        press(&mut app, &[Key::Esc, Key::Char('.')]);
        // An unsent message asks first, even with a chat's options open.
        assert!(!app.may_update());
        assert!(screen(&mut app, 40, 20).contains("y update"));
        app.new_message();
        assert!(app.settings.is_none() && app.beginning.is_some() && app.drafts.len() == 1);
        app.beginning = None;
        for link in &mut app.links {
            (link.live, link.unlinked) = (false, true);
        }
        assert_eq!(app.menu_status(), ("Link an account".to_string(), true));
        assert!(app.fix_status() && app.settings.is_some());
        app.links[0].unlinked = false;
        assert_eq!(app.menu_status(), ("Connecting...".to_string(), false));
        app.links[0].live = true;
        assert_eq!(app.menu_status(), ("Connected".to_string(), false));
    }
}
