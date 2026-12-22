//! SQLite timeline. Event id is the identity. Position is only order.

use crate::parse::{self, Item};
use crate::private::printable;
use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::fs;
use std::collections::HashMap;
use std::path::Path;

/// The longest note kept about someone, in characters.
pub const MOST_NOTE: usize = 2000;

/// What you have in common with someone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shared {
    /// Groups they wrote in, newest first, by id and name.
    pub groups: Vec<(String, String)>,
    pub photos: i64,
    pub videos: i64,
    pub files: i64,
    /// Links from your chat with them, newest first.
    pub links: Vec<String>,
}

/// The side of a picture kept as lowercase hex digits of light: 48 by 48, or 16 by 16 from before.
pub fn face_side(levels: &str) -> Option<u32> {
    let side = match levels.len() {
        2304 => 48,
        256 => 16,
        _ => return None,
    };
    levels.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)).then_some(side)
}

/// Whether text is a picture.
pub fn is_face(levels: &str) -> bool {
    face_side(levels).is_some()
}

/// Someone in the address book.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    /// Their direct chat's id, which may not have any messages yet.
    pub room_id: String,
    pub name: String,
    /// `+` and digits, or empty when the network does not say.
    pub phone: String,
    /// What they wrote about themselves, on one line.
    pub about: String,
    /// The network's id for their picture, empty when there is none.
    pub picture: String,
    /// Their picture as 256 hex digits of light, 16 by 16, or empty.
    pub levels: String,
    /// When the picture was last looked up, in seconds, or 0.
    pub checked: i64,
    /// What you wrote about them. It never leaves this Mac.
    pub note: String,
    /// Their username, as `@name`, on networks that have one.
    pub handle: String,
    /// The same person on other networks, joined to this card by you.
    pub also: Vec<Person>,
}

impl Person {
    /// The photo to show: their own, or one from a card joined to theirs.
    pub fn face(&self) -> &str {
        std::iter::once(self).chain(&self.also).map(|person| person.levels.as_str()).find(|levels| is_face(levels)).unwrap_or("")
    }

    /// Everyone on this card: the person, then those joined to them.
    pub fn everyone(&self) -> impl Iterator<Item = &Person> {
        std::iter::once(self).chain(&self.also)
    }
}

pub struct Chat {
    pub room_id: String,
    pub name: String,
    pub messages: i64,
}

/// One line of the chat list.
#[derive(Clone, Debug)]
pub struct Summary {
    pub room_id: String,
    pub name: String,
    pub last: Option<Item>,
    pub unread: i64,
    /// How far the last message got, when it is yours.
    pub reach: Option<Reach>,
}

/// How far one message of yours got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    /// It reached everyone, and everyone saw it.
    pub delivered: bool,
    pub seen: bool,
    /// How many people saw it, and of how many, when that is known.
    pub seers: i64,
    pub others: Option<i64>,
    /// When the only other person saw it, or 0.
    pub at: i64,
}

/// How far each other person in a chat got. One row a person, however long the chat is.
#[derive(Default)]
pub struct Readers {
    others: Option<i64>,
    /// When still started to listen. Nothing is known about older messages.
    since: i64,
    /// The newest message of yours that reached them, the newest they saw, and when they saw that one.
    people: Vec<[i64; 3]>,
}

impl Readers {
    /// None when still was not listening yet and has heard nothing since.
    pub fn reach(&self, ts: i64) -> Option<Reach> {
        let count = |n: usize| self.people.iter().filter(|person| person[n] >= ts).count() as i64;
        let (reached, seers) = (count(0), count(1));
        if ts < self.since && reached == 0 {
            return None;
        }
        let everyone = |n: i64| self.others.is_some_and(|others| others > 0 && n >= others);
        let at = if self.others == Some(1) { self.people.iter().find(|person| person[1] == ts).map_or(0, |person| person[2]) } else { 0 };
        Some(Reach { delivered: everyone(reached), seen: everyone(seers), seers, others: self.others, at })
    }
}

/// A message that contains the words someone looked for.
#[derive(Clone, Debug)]
pub struct Hit {
    pub room_id: String,
    pub event_id: String,
    pub text: String,
    pub ts: i64,
}

/// A long chat opens on its newest events. Scrolling past the top loads as many again.
pub const CHAT_WINDOW: i64 = 5000;

const BRIDGE_TABLES: &str = "CREATE TABLE IF NOT EXISTS rooms (room_id TEXT PRIMARY KEY, name TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS hidden_ids (id TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS me (sender TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS others (room_id TEXT PRIMARY KEY, n INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS receipts (room_id TEXT NOT NULL, person TEXT NOT NULL, reached INTEGER NOT NULL,
        seen INTEGER NOT NULL, seen_at INTEGER NOT NULL, PRIMARY KEY (room_id, person)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS people (room_id TEXT PRIMARY KEY, name TEXT NOT NULL, phone TEXT NOT NULL, saved INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS notes (room_id TEXT PRIMARY KEY, text TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS joins (room_id TEXT PRIMARY KEY, main TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS faces (room_id TEXT PRIMARY KEY, about TEXT NOT NULL, picture TEXT NOT NULL, levels TEXT NOT NULL, checked INTEGER NOT NULL);
    INSERT OR IGNORE INTO settings VALUES ('receipts-since', CAST(strftime('%s', 'now') AS INTEGER) * 1000);
    DELETE FROM faces WHERE levels = '' AND NOT EXISTS (SELECT 1 FROM settings WHERE name = 'faces-asked-directly');
    INSERT OR IGNORE INTO settings VALUES ('faces-asked-directly', 'yes');";

/// The tables the bridges write to, and columns added to them since.
fn bridge_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(BRIDGE_TABLES)?;
    let handle: i64 = conn.query_row("SELECT count(*) FROM pragma_table_info('people') WHERE name = 'handle'", [], |row| row.get(0))?;
    if handle == 0 {
        conn.execute_batch("ALTER TABLE people ADD COLUMN handle TEXT NOT NULL DEFAULT ''")?;
    }
    Ok(())
}

/// What a person chose about one chat. Each is kept as a setting that ends with the chat's id.
pub const CHOICES: [&str; 3] = ["mute:", "pin:", "archive:"];

/// A chat got a new id, and keeps what was chosen about it.
fn move_choices(tx: &rusqlite::Transaction, old: &str, new: &str) -> Result<()> {
    for kind in CHOICES {
        let (old, new) = (format!("{kind}{old}"), format!("{kind}{new}"));
        tx.prepare_cached("UPDATE OR IGNORE settings SET name = ?2 WHERE name = ?1")?.execute((&old, &new))?;
        tx.prepare_cached("DELETE FROM settings WHERE name = ?1 AND ?1 <> ?2")?.execute((&old, &new))?;
    }
    Ok(())
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, None)
    }

    /// The same timeline in an SQLCipher file. `key` is 32 bytes of hex.
    pub fn open_encrypted(path: &Path, key: &str) -> Result<Self> {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("a database key is 64 hex digits");
        }
        Self::open_with(path, Some(key))
    }

    fn open_with(path: &Path, key: Option<&str>) -> Result<Self> {
        let memory = path == Path::new(":memory:");
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create {}", parent.display()))?;
            }
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        if let Some(key) = key {
            restrict_file(path)?;
            conn.execute_batch(&format!("PRAGMA key = \"x'{key}'\";"))?;
            // Plain SQLite ignores the key without a word, so ask whether a cipher is there.
            let cipher: Option<String> = conn.query_row("PRAGMA cipher_version", [], |row| row.get(0)).optional()?;
            if cipher.is_none() {
                bail!("this build of still cannot encrypt, so it will not save real messages");
            }
            conn.execute_batch(
                "PRAGMA secure_delete = ON;
                 PRAGMA temp_store = MEMORY;
                 PRAGMA busy_timeout = 10000;
                 PRAGMA journal_mode = DELETE;",
            )
            .and_then(|()| bridge_tables(&conn))
            .context("the saved messages do not open with this key")?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                event_id TEXT PRIMARY KEY,
                room_id TEXT NOT NULL,
                position INTEGER NOT NULL,
                raw TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS events_room_pos ON events(room_id, position);
            CREATE TABLE IF NOT EXISTS sync_state (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                next_batch TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS room_features (
                room_id TEXT PRIMARY KEY,
                raw TEXT NOT NULL
            );",
        )?;
        if !memory {
            restrict_file(path)?;
        }
        let store = Self { conn };
        if key.is_some() {
            store.start_read_marks()?;
        }
        Ok(store)
    }

    /// The same tables with no file, for the demo and for tests.
    pub fn in_memory() -> Result<Self> {
        let store = Self::open_with(Path::new(":memory:"), None)?;
        bridge_tables(&store.conn)?;
        store.start_read_marks()?;
        Ok(store)
    }

    /// What was saved before read marks existed counts as read.
    fn start_read_marks(&self) -> Result<()> {
        let exists: bool =
            self.conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'seen')", [], |row| row.get(0))?;
        if !exists {
            self.conn.execute_batch(
                "BEGIN IMMEDIATE;
                 CREATE TABLE IF NOT EXISTS seen (room_id TEXT PRIMARY KEY, position INTEGER NOT NULL);
                 INSERT OR IGNORE INTO seen SELECT room_id, MAX(position) FROM events GROUP BY room_id;
                 COMMIT;",
            )?;
        }
        Ok(())
    }

    /// Changes when another connection, such as the live bridge, commits.
    pub fn version(&self) -> Result<i64> {
        Ok(self.conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
    }

    /// Puts the newest message from someone else back behind the read mark, so the chat shows one unseen.
    /// A chat with nothing from anyone else is left alone. The network is not told.
    pub fn mark_unseen(&self, room_id: &str) -> Result<bool> {
        let theirs = "json_extract(n.raw, '$.type') IN ('m.room.message', 'm.sticker')
             AND json_extract(n.raw, '$.content.\"m.new_content\"') IS NULL
             AND json_extract(n.raw, '$.sender') NOT IN (SELECT sender FROM me)";
        let found: bool = self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM events n WHERE n.room_id = ?1 AND {theirs})"),
            [room_id],
            |row| row.get(0),
        )?;
        if !found {
            return Ok(false);
        }
        self.conn.execute(
            &format!(
                "INSERT INTO seen (room_id, position)
                 VALUES (?1, COALESCE((
                     SELECT n.position FROM events n WHERE n.room_id = ?1 AND {theirs}
                     ORDER BY n.position DESC LIMIT 1 OFFSET 1
                 ), -1))
                 ON CONFLICT(room_id) DO UPDATE SET position = excluded.position"
            ),
            [room_id],
        )?;
        Ok(true)
    }

    pub fn mark_seen(&self, room_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO seen SELECT room_id, MAX(position) FROM events WHERE room_id = ?1 GROUP BY room_id
             ON CONFLICT(room_id) DO UPDATE SET position = excluded.position WHERE excluded.position > position",
            [room_id],
        )?;
        Ok(())
    }

    /// Linking again brings old history. Only what arrives live should look new.
    /// Marks every chat of one network as read. `prefix` is how its chat ids start.
    pub fn mark_all_seen(&self, prefix: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO seen SELECT room_id, MAX(position) FROM events WHERE substr(room_id, 1, length(?1)) = ?1 GROUP BY room_id",
            [prefix],
        )?;
        Ok(())
    }

    /// The chat list, newest first. Each chat reads its last message and its unread rows, not its history.
    pub fn summaries(&self) -> Result<Vec<Summary>> {
        let mut rooms = self.conn.prepare_cached(
            "SELECT e.room_id, COALESCE(r.name, ''), MAX(e.position),
                (SELECT COUNT(*) FROM events n WHERE n.room_id = e.room_id AND n.position > COALESCE(s.position, -1)
                 AND json_extract(n.raw, '$.type') IN ('m.room.message', 'm.sticker')
                 AND json_extract(n.raw, '$.content.\"m.new_content\"') IS NULL
                 AND json_extract(n.raw, '$.sender') NOT IN (SELECT sender FROM me))
             FROM events e LEFT JOIN rooms r ON r.room_id = e.room_id LEFT JOIN seen s ON s.room_id = e.room_id
             GROUP BY e.room_id ORDER BY MAX(e.position) DESC",
        )?;
        let mut last = self.conn.prepare_cached("SELECT raw FROM events WHERE room_id = ?1 ORDER BY position DESC, rowid DESC LIMIT 10")?;
        let mine = self.mine()?;
        let rows = rooms.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?, row.get(3)?)))?;
        rows.map(|row| {
            let (room_id, name, unread): (String, String, i64) = row?;
            let mut recent = Vec::new();
            for raw in last.query_map([&room_id], |row| row.get::<_, String>(0))? {
                recent.push(serde_json::from_str(&raw?)?);
            }
            recent.reverse();
            let mut last = parse::fold(&recent).pop();
            if let Some(item) = &mut last {
                item.mine = mine.contains(&item.sender);
            }
            let name = if name.is_empty() { unnamed(&room_id) } else { name };
            let reach = match &last {
                Some(item) if item.mine => self.readers(&room_id)?.reach(item.ts),
                _ => None,
            };
            Ok(Summary { room_id, name, last, unread, reach })
        })
        .collect()
    }

    /// How far the other people in a chat got.
    pub fn readers(&self, room_id: &str) -> Result<Readers> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT (SELECT n FROM others WHERE room_id = ?1), COALESCE((SELECT CAST(value AS INTEGER) FROM settings WHERE name = 'receipts-since'), 0)",
        )?;
        let (others, since) = stmt.query_row([room_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut stmt = self.conn.prepare_cached("SELECT reached, seen, seen_at FROM receipts WHERE room_id = ?1")?;
        let people = stmt.query_map([room_id], |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]))?.collect::<rusqlite::Result<_>>()?;
        Ok(Readers { others, since, people })
    }

    /// Turns keeping who saw your messages on or off. Off also forgets what was kept.
    pub fn keep_seen(&self, keep: bool) -> Result<()> {
        self.set("seen-marks", if keep { "yes" } else { "no" })?;
        if !keep {
            self.conn.execute("UPDATE receipts SET seen = 0, seen_at = 0", [])?;
        }
        Ok(())
    }

    /// Deletes one chat, or with `whole` every chat whose id starts with `id`, and all that is kept about it.
    pub fn erase(&self, id: &str, whole: bool) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let hit = |column: &str| if whole { format!("substr({column}, 1, length(?1)) = ?1") } else { format!("{column} = ?1") };
        for table in ["events", "rooms", "seen", "others", "receipts", "room_features", "people", "faces", "notes", "joins"] {
            tx.execute(&format!("DELETE FROM {table} WHERE {}", hit("room_id")), [id])?;
        }
        // Those joined to a deleted card stand on their own again.
        tx.execute(&format!("DELETE FROM joins WHERE {}", hit("main")), [id])?;
        for name in CHOICES {
            tx.execute(&format!("DELETE FROM settings WHERE substr(name, 1, {0}) = '{name}' AND {1}", name.len(), hit(&format!("substr(name, {})", name.len() + 1))), [id])?;
        }
        if whole {
            // Ids of people are the same, without the `!`.
            let id = id.trim_start_matches('!');
            tx.execute("DELETE FROM me WHERE substr(sender, 2, length(?1)) = ?1", [id])?;
            tx.execute("DELETE FROM hidden_ids WHERE substr(id, 1, length(?1)) = ?1", [id])?;
        }
        Ok(tx.commit()?)
    }

    pub fn settings(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT name, value FROM settings")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>().context("read settings")
    }

    pub fn set(&self, name: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO settings (name, value) VALUES (?1, ?2)", (name, value))?;
        Ok(())
    }

    fn mine(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached("SELECT sender FROM me")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>().context("read own ids")
    }

    /// Messages that contain `words` in any letter case, newest first. An edited message is searched by its new text.
    /// shortcut: every message is read. An encrypted full-text index is worth it past a few hundred thousand.
    pub fn search(&self, words: &str, room: Option<&str>, most: usize) -> Result<Vec<Hit>> {
        let words = words.to_lowercase();
        let mut stmt = self.conn.prepare_cached(
            "SELECT room_id, event_id, position, json_extract(raw, '$.sender'), json_extract(raw, '$.content.body'),
                json_extract(raw, '$.content.\"m.new_content\".body'), json_extract(raw, '$.content.\"m.relates_to\".event_id')
             FROM events WHERE json_extract(raw, '$.type') = 'm.room.message' AND (?1 IS NULL OR room_id = ?1) ORDER BY position DESC, rowid DESC",
        )?;
        let mut rows = stmt.query([room])?;
        let mut edits: HashMap<(String, String), String> = HashMap::new();
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            let sender: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
            if let Some(text) = row.get::<_, Option<String>>(5)? {
                // Newest first, so the first edit seen is the last one made. Only the author's counts.
                edits.entry((row.get::<_, Option<String>>(6)?.unwrap_or_default(), sender)).or_insert(text);
                continue;
            }
            let key = (row.get::<_, String>(1)?, sender);
            let text = match edits.remove(&key) {
                Some(text) => text,
                None => row.get::<_, Option<String>>(4)?.unwrap_or_default(),
            };
            if text.to_lowercase().contains(&words) {
                hits.push(Hit { room_id: row.get(0)?, event_id: key.0, text, ts: row.get(2)? });
                if hits.len() == most {
                    break;
                }
            }
        }
        Ok(hits)
    }

    /// Keeps what you wrote about someone, or forgets it when it is empty.
    pub fn set_note(&self, room_id: &str, text: &str) -> Result<()> {
        let text: String = text.trim().chars().take(MOST_NOTE).collect();
        if text.is_empty() {
            self.conn.execute("DELETE FROM notes WHERE room_id = ?1", [room_id])?;
        } else {
            self.conn.execute("INSERT INTO notes (room_id, text) VALUES (?1, ?2) ON CONFLICT(room_id) DO UPDATE SET text = excluded.text", (room_id, text))?;
        }
        Ok(())
    }

    /// The groups someone writes in, and the media and links in your chat with them.
    pub fn shared(&self, room_id: &str, most: usize) -> Result<Shared> {
        let sender = crate::people::sender_of(room_id);
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.room_id, coalesce(r.name, e.room_id) FROM events e LEFT JOIN rooms r USING (room_id)
             WHERE e.room_id LIKE '%@g.us' AND json_extract(e.raw, '$.sender') = ?1
             GROUP BY e.room_id ORDER BY max(e.position) DESC LIMIT ?2",
        )?;
        let groups = stmt.query_map((&sender, most as i64), |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let count = |kind: &str| -> Result<i64> {
            Ok(self.conn.query_row(
                "SELECT count(*) FROM events WHERE room_id = ?1 AND json_extract(raw, '$.type') = 'm.room.message' AND json_extract(raw, '$.content.msgtype') = ?2",
                (room_id, kind),
                |row| row.get(0),
            )?)
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT json_extract(raw, '$.content.body') FROM events
             WHERE room_id = ?1 AND json_extract(raw, '$.type') = 'm.room.message' AND instr(raw, 'http') ORDER BY position DESC, rowid DESC",
        )?;
        let mut links: Vec<String> = Vec::new();
        let mut rows = stmt.query([room_id])?;
        while let Some(row) = rows.next()? {
            for link in crate::links::find(&row.get::<_, Option<String>>(0)?.unwrap_or_default()) {
                if links.len() < most && !links.contains(&link) {
                    links.push(link);
                }
            }
            if links.len() == most {
                break;
            }
        }
        Ok(Shared { groups, photos: count("m.image")?, videos: count("m.video")?, files: count("m.file")?, links })
    }

    /// How many events a chat has, counting edits and reactions.
    pub fn events_in(&self, room_id: &str) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM events WHERE room_id = ?1", [room_id], |row| row.get(0))?)
    }

    /// How many of the newest events have to be read to reach this one.
    pub fn depth(&self, room_id: &str, event_id: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM events WHERE room_id = ?1 AND position >= (SELECT position FROM events WHERE event_id = ?2)",
            [room_id, event_id],
            |row| row.get(0),
        )?)
    }

    /// How long a new message in this chat should last, in seconds. It follows the newest message.
    pub fn timer(&self, room_id: &str) -> Result<i64> {
        let last = self.conn.query_row(
            "SELECT (json_extract(raw, '$.\"still.expires_ts\"') - json_extract(raw, '$.origin_server_ts')) / 1000 FROM events
             WHERE room_id = ?1 AND json_extract(raw, '$.type') IN ('m.room.message', 'm.sticker')
             AND json_extract(raw, '$.content.\"m.new_content\"') IS NULL ORDER BY position DESC, rowid DESC LIMIT 1",
            [room_id],
            |row| row.get::<_, Option<i64>>(0),
        );
        Ok(last.optional()?.flatten().unwrap_or(0).max(0))
    }

    /// Local time as `[date, time, weekday 0-6, day, month]`. SQLite already knows the time zone.
    pub fn local_time(&self, ts_ms: i64) -> Result<[String; 5]> {
        let mut stmt = self.conn.prepare_cached("SELECT strftime('%Y-%m-%d|%H:%M|%w|%d|%m', ?1 / 1000, 'unixepoch', 'localtime')")?;
        let text: Option<String> = stmt.query_row([ts_ms], |row| row.get(0))?;
        let mut parts = text.unwrap_or_default();
        if parts.is_empty() {
            parts = "||0|1|1".to_string();
        }
        let mut parts = parts.split('|').map(str::to_string);
        Ok(std::array::from_fn(|_| parts.next().unwrap_or_default()))
    }

    /// One bridge batch, all or nothing. A deleted message is removed from the file, not hidden.
    pub fn import_bridge(&mut self, batch: &Value) -> Result<usize> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (room_id, name) in batch["rooms"].as_object().into_iter().flatten() {
            if let Some(name) = name.as_str().map(printable).filter(|name| !name.is_empty()) {
                tx.execute(
                    "INSERT INTO rooms (room_id, name) VALUES (?1, ?2) ON CONFLICT(room_id) DO UPDATE SET name = excluded.name",
                    (room_id, name),
                )?;
            }
        }
        // A person is kept under the id of their chat with you, so deleting the chat deletes them.
        for person in batch["people"].as_array().into_iter().flatten() {
            let text = |key: &str| person[key].as_str().map(printable).unwrap_or_default();
            let (room_id, name) = (text("id"), text("name"));
            if !room_id.starts_with('!') || name.is_empty() {
                continue;
            }
            let phone = Some(text("phone")).filter(|phone| phone.starts_with('+') && phone[1..].bytes().all(|b| b.is_ascii_digit())).unwrap_or_default();
            let handle = Some(text("handle")).filter(|handle| handle.starts_with('@') && handle.len() <= 64 && !handle.contains(' ')).unwrap_or_default();
            tx.execute(
                "INSERT INTO people (room_id, name, phone, saved, handle) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(room_id) DO UPDATE SET name = excluded.name, phone = excluded.phone, saved = excluded.saved, handle = excluded.handle",
                (room_id, name, phone, person["saved"] == true, handle),
            )?;
        }
        // A face is an about line and a small picture. Without levels, the picture kept is still right.
        for face in batch["faces"].as_array().into_iter().flatten() {
            let room_id = face["id"].as_str().unwrap_or_default();
            if !room_id.starts_with("!wa/") {
                continue;
            }
            tx.execute("INSERT OR IGNORE INTO faces (room_id, about, picture, levels, checked) VALUES (?1, '', '', '', 0)", [room_id])?;
            if let Some(about) = face["about"].as_str() {
                let about: String = printable(about).chars().take(140).collect();
                tx.execute("UPDATE faces SET about = ?2 WHERE room_id = ?1", (room_id, about))?;
            }
            let Some(picture) = face["picture"].as_str().filter(|id| id.len() <= 40 && id.bytes().all(|b| b.is_ascii_alphanumeric())) else { continue };
            match face["levels"].as_str() {
                // A picture id with no levels is a picture hidden from you: the pattern shows, and the id is remembered.
                Some(levels) if levels.is_empty() || (is_face(levels) && !picture.is_empty()) => tx.execute(
                    "UPDATE faces SET picture = ?2, levels = ?3, checked = CAST(strftime('%s', 'now') AS INTEGER) WHERE room_id = ?1",
                    (room_id, picture, levels),
                )?,
                Some(_) => 0,
                None => tx.execute("UPDATE faces SET checked = CAST(strftime('%s', 'now') AS INTEGER) WHERE room_id = ?1 AND picture = ?2", (room_id, picture))?,
            };
        }
        if let Some(me) = batch["me"].as_str().filter(|me| !me.is_empty()) {
            tx.execute("INSERT OR IGNORE INTO me (sender) VALUES (?1)", [me])?;
        }
        // A person saved under a hidden id is renamed once the bridge learns their number.
        for (hidden, phone) in batch["aliases"].as_object().into_iter().flatten() {
            let phone = phone.as_str().context("bridge alias")?;
            // A bot has a second address, not a hidden one. Its rows can be under either.
            if tx.execute("DELETE FROM hidden_ids WHERE id = ?1", [hidden])? > 0 || hidden.ends_with("@bot") {
                tx.execute(
                    "UPDATE OR REPLACE events SET event_id = replace(event_id, ?1, ?2), room_id = replace(room_id, ?1, ?2),
                     raw = replace(raw, ?1, ?2) WHERE instr(raw, ?1)",
                    (hidden, phone),
                )?;
                tx.execute("UPDATE OR IGNORE rooms SET room_id = replace(room_id, ?1, ?2) WHERE instr(room_id, ?1)", (hidden, phone))?;
            }
            move_choices(&tx, &format!("!{hidden}"), &format!("!{phone}"))?;
            tx.execute("UPDATE OR REPLACE people SET room_id = '!' || ?2 WHERE room_id = '!' || ?1", (hidden, phone))?;
            tx.execute("UPDATE OR REPLACE faces SET room_id = '!' || ?2 WHERE room_id = '!' || ?1", (hidden, phone))?;
            tx.execute("UPDATE OR REPLACE notes SET room_id = '!' || ?2 WHERE room_id = '!' || ?1", (hidden, phone))?;
            tx.execute("UPDATE OR REPLACE joins SET room_id = '!' || ?2 WHERE room_id = '!' || ?1", (hidden, phone))?;
            tx.execute("UPDATE joins SET main = '!' || ?2 WHERE main = '!' || ?1", (hidden, phone))?;
            // Or one person would count twice.
            tx.execute(
                "UPDATE OR REPLACE receipts SET room_id = replace(room_id, ?1, ?2), person = replace(person, ?1, ?2)
                 WHERE person = '@' || ?1 OR room_id = '!' || ?1",
                (hidden, phone),
            )?;
        }
        // A Messenger chat gets a new id when it becomes encrypted.
        for (old, new) in batch["moved"].as_object().into_iter().flatten() {
            let new = new.as_str().filter(|new| new.starts_with("!fb/") && old.starts_with("!fb/")).context("moved chat")?;
            tx.execute("UPDATE events SET room_id = ?2, raw = json_set(raw, '$.room_id', ?2) WHERE room_id = ?1", (old, new))?;
            move_choices(&tx, old, new)?;
            for table in ["rooms", "seen", "others", "receipts"] {
                tx.execute(&format!("UPDATE OR IGNORE {table} SET room_id = ?2 WHERE room_id = ?1"), (old, new))?;
                tx.execute(&format!("DELETE FROM {table} WHERE room_id = ?1"), [old])?;
            }
        }
        let mut saved = 0;
        for event in batch["events"].as_array().into_iter().flatten() {
            let text = |key: &str| event[key].as_str().with_context(|| format!("bridge event without {key}"));
            let (event_id, room_id, sender) = (text("event_id")?, text("room_id")?, text("sender")?);
            for id in [room_id.trim_start_matches('!'), sender.trim_start_matches('@')] {
                if id.ends_with("@lid") {
                    tx.execute("INSERT OR IGNORE INTO hidden_ids (id) VALUES (?1)", [id])?;
                }
            }
            if event["type"] == "m.room.redaction" {
                let admin = event["still.admin"] == true;
                if admin && event["still.parts"] == true {
                    // The other photos sent in the same message.
                    tx.execute(
                        "DELETE FROM events WHERE room_id = ?1 AND substr(event_id, 1, length(?2) + 1) = ?2 || '+'",
                        (room_id, text("redacts")?),
                    )?;
                }
                let removed = tx.execute(
                    "DELETE FROM events WHERE event_id = ?1 AND room_id = ?2 AND (?3 OR json_extract(raw, '$.sender') = ?4)",
                    (text("redacts")?, room_id, admin, sender),
                )?;
                if removed > 0 {
                    // Edits hold the old words too.
                    tx.execute(
                        "DELETE FROM events WHERE room_id = ?1 AND json_extract(raw, '$.content.\"m.relates_to\".event_id') = ?2",
                        (room_id, text("redacts")?),
                    )?;
                }
                continue;
            }
            if event["type"] == "m.reaction" {
                tx.execute("DELETE FROM events WHERE event_id = ?1", [event_id])?;
                if event["content"]["m.relates_to"]["key"].as_str().unwrap_or("").is_empty() {
                    continue;
                }
            }
            // A bot sends its answer many times over, longer each time. The newest takes the first one's place in the chat.
            let newness = event["still.newness"].as_i64().unwrap_or(0);
            if newness >= 0 {
                tx.execute(
                    "UPDATE events SET raw = json_set(?4, '$.origin_server_ts', position,
                         '$.\"still.expires_ts\"', coalesce(json_extract(raw, '$.\"still.expires_ts\"'), json_extract(?4, '$.\"still.expires_ts\"')))
                     WHERE event_id = ?1 AND room_id = ?2 AND json_extract(raw, '$.sender') = ?3
                     AND (coalesce(json_extract(raw, '$.\"still.newness\"'), 0) < ?5 OR (?5 > 0 AND json_extract(raw, '$.\"still.newness\"') = ?5))",
                    (event_id, room_id, sender, event.to_string(), newness),
                )?;
            }
            // The network's timestamp is the order. A repeated id is ignored, so a redelivery cannot move the message. rowid breaks a tie.
            let position = event["origin_server_ts"].as_i64().unwrap_or(0);
            let new = tx.execute(
                "INSERT OR IGNORE INTO events (event_id, room_id, position, raw) VALUES (?1, ?2, ?3, ?4)",
                (event_id, room_id, position, event.to_string()),
            )?;
            saved += new;
            // Messages from a backup are not unread. One that came live first keeps its mark.
            if new > 0 && batch["old"] == true {
                tx.execute(
                    "INSERT INTO seen VALUES (?1, ?2) ON CONFLICT(room_id) DO UPDATE SET position = excluded.position WHERE excluded.position > position",
                    (room_id, position),
                )?;
            }
        }
        for (room_id, n) in batch["others"].as_object().into_iter().flatten() {
            let Some(n) = n.as_i64().filter(|n| *n > 0) else { continue };
            // Someone left, and their receipts would count for those who stayed.
            tx.execute("DELETE FROM receipts WHERE room_id = ?1 AND EXISTS (SELECT 1 FROM others WHERE room_id = ?1 AND n > ?2)", (room_id, n))?;
            tx.execute("INSERT OR REPLACE INTO others VALUES (?1, ?2)", (room_id, n))?;
        }
        // With `e` off, who saw what is not kept at all.
        let keeps: bool = tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM settings WHERE name = 'seen-marks' AND value = 'no')", [], |row| row.get(0))?;
        for receipt in batch["receipts"].as_array().into_iter().flatten() {
            let text = |key: &str| receipt[key].as_str().with_context(|| format!("receipt without {key}"));
            if receipt["mine"] == true {
                // You read this on your phone. It only ever moves forward.
                let ids = receipt["ids"].to_string();
                tx.execute(
                    "INSERT INTO seen SELECT room_id, MAX(position) FROM events WHERE room_id = ?1
                     AND iif(json_type(?2) = 'array', event_id IN (SELECT value FROM json_each(?2)), position <= ?3) GROUP BY room_id
                     ON CONFLICT(room_id) DO UPDATE SET position = excluded.position WHERE excluded.position > position",
                    (text("room")?, ids, receipt["upto"].as_i64().unwrap_or(0)),
                )?;
                continue;
            }
            let (room_id, person) = (text("room")?, text("person")?);
            if receipt["direct"] == true {
                tx.execute("INSERT OR REPLACE INTO others VALUES (?1, 1)", [room_id])?;
            }
            // The newest message of yours that it covers. One of theirs, or one that is gone, changes nothing.
            let mut upto: Option<i64> = None;
            if let Some(ids) = receipt["ids"].as_array() {
                let mut find = tx.prepare_cached(
                    "SELECT position FROM events WHERE event_id = ?1 AND room_id = ?2 AND json_extract(raw, '$.sender') IN (SELECT sender FROM me)",
                )?;
                for id in ids.iter().filter_map(Value::as_str) {
                    upto = upto.max(find.query_row([id, room_id], |row| row.get(0)).optional()?);
                }
            } else {
                upto = tx
                    .prepare_cached(
                        "SELECT position FROM events WHERE room_id = ?1 AND position <= ?2 AND json_extract(raw, '$.type') IN ('m.room.message', 'm.sticker')
                         AND json_extract(raw, '$.sender') IN (SELECT sender FROM me) ORDER BY position DESC LIMIT 1",
                    )?
                    .query_row((room_id, receipt["upto"].as_i64().unwrap_or(0)), |row| row.get(0))
                    .optional()?;
            }
            let Some(upto) = upto else { continue };
            let (seen, at) = if keeps && receipt["seen"] == true { (upto, receipt["at"].as_i64().unwrap_or(0)) } else { (0, 0) };
            tx.execute(
                "INSERT INTO receipts VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(room_id, person) DO UPDATE SET
                 reached = MAX(reached, excluded.reached), seen_at = iif(excluded.seen > seen, excluded.seen_at, seen_at), seen = MAX(seen, excluded.seen)",
                (room_id, person, upto, seen, at),
            )?;
        }
        tx.commit()?;
        Ok(saved)
    }

    /// Disappearing messages whose time is up, and edits that quoted them.
    pub fn forget_expired(&self) -> Result<usize> {
        let expired = self.conn.execute(
            "DELETE FROM events WHERE json_extract(raw, '$.\"still.expires_ts\"') < CAST(strftime('%s', 'now') AS INTEGER) * 1000",
            [],
        )?;
        self.conn.execute(
            "DELETE FROM events WHERE json_extract(raw, '$.content.\"m.relates_to\".rel_type') = 'm.replace'
             AND json_extract(raw, '$.content.\"m.relates_to\".event_id') NOT IN (SELECT event_id FROM events)",
            [],
        )?;
        // When someone saw a message goes with that message, and the rest with the chat's last one.
        self.conn.execute("DELETE FROM receipts WHERE NOT EXISTS (SELECT 1 FROM events WHERE events.room_id = receipts.room_id)", [])?;
        self.conn.execute(
            "UPDATE receipts SET seen_at = 0 WHERE seen_at > 0
             AND NOT EXISTS (SELECT 1 FROM events WHERE events.room_id = receipts.room_id AND events.position = receipts.seen)",
            [],
        )?;
        Ok(expired)
    }

    /// Chats with the newest first.
    /// The next message after `event_id` in its chat: the chat, its id, its time, and whether you sent it.
    /// The phone sends history up to a message it is told about, so this is how to ask for one again.
    pub fn after(&self, event_id: &str) -> Result<Option<(String, String, i64, bool)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT n.room_id, n.event_id, n.position, json_extract(n.raw, '$.sender') IN (SELECT sender FROM me)
                 FROM events e JOIN events n ON n.room_id = e.room_id AND n.position > e.position
                 WHERE e.event_id = ?1 ORDER BY n.position LIMIT 1",
                [event_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?)
    }

    /// Everyone you saved in a network's contacts, and everyone you have a direct chat with.
    pub fn people(&self) -> Result<Vec<Person>> {
        let mut stmt = self.conn.prepare(
            "SELECT room_id, name, phone, coalesce(about, ''), coalesce(picture, ''), coalesce(levels, ''), coalesce(checked, 0), coalesce(notes.text, ''),
                    handle, coalesce(joins.main, '')
             FROM (SELECT room_id, name, phone, handle FROM people WHERE saved OR room_id IN (SELECT room_id FROM rooms)
                   UNION ALL
                   SELECT room_id, name, '', '' FROM rooms WHERE room_id NOT IN (SELECT room_id FROM people) AND (room_id LIKE '!wa/%@s.whatsapp.net' OR room_id LIKE '!wa/%@lid'))
             LEFT JOIN faces USING (room_id) LEFT JOIN notes USING (room_id) LEFT JOIN joins USING (room_id)",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(9)?, Person {
                    room_id: row.get(0)?,
                    name: row.get(1)?,
                    phone: row.get(2)?,
                    about: row.get(3)?,
                    picture: row.get(4)?,
                    levels: row.get(5)?,
                    checked: row.get(6)?,
                    note: row.get(7)?,
                    handle: row.get(8)?,
                    also: Vec::new(),
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // A card you joined to another goes inside it. Should the other be gone, it stands alone.
        let (joined, alone): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(main, _)| !main.is_empty());
        let mut people: Vec<Person> = alone.into_iter().map(|(_, person)| person).collect();
        for (main, person) in joined {
            match people.iter_mut().find(|card| card.room_id == main) {
                Some(card) => card.also.push(person),
                None => people.push(person),
            }
        }
        people.sort_by_cached_key(|person| (person.name.to_lowercase(), person.room_id.clone()));
        Ok(people)
    }

    /// Puts someone on another person's card, with everyone already on theirs.
    pub fn join(&self, room_id: &str, main: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let main: String = tx.query_row("SELECT main FROM joins WHERE room_id = ?1", [main], |row| row.get(0)).optional()?.unwrap_or_else(|| main.to_string());
        if main == room_id {
            return Ok(());
        }
        tx.execute("INSERT OR REPLACE INTO joins (room_id, main) VALUES (?1, ?2)", (room_id, &main))?;
        tx.execute("UPDATE joins SET main = ?2 WHERE main = ?1", (room_id, &main))?;
        Ok(tx.commit()?)
    }

    /// Takes someone off the card they were joined to.
    pub fn separate(&self, room_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM joins WHERE room_id = ?1", [room_id])?;
        Ok(())
    }

    pub fn chats(&self) -> Result<Vec<Chat>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.room_id, COALESCE(r.name, ''), COUNT(*) FROM events e LEFT JOIN rooms r ON r.room_id = e.room_id
             GROUP BY e.room_id ORDER BY MAX(e.position) DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            let (room_id, name): (String, String) = (row.get(0)?, row.get(1)?);
            let name = if name.is_empty() { unnamed(&room_id) } else { name };
            Ok(Chat { room_id, name, messages: row.get(2)? })
        })?;
        rows.collect::<rusqlite::Result<_>>().context("read chats")
    }

    pub fn chat(&self, room_id: &str) -> Result<Vec<Item>> {
        self.chat_to(room_id, CHAT_WINDOW)
    }

    /// The newest `depth` events of a chat, folded into messages.
    pub fn chat_to(&self, room_id: &str, depth: i64) -> Result<Vec<Item>> {
        let mut stmt = self.conn.prepare(
            "SELECT raw FROM (SELECT raw, position, rowid AS n FROM events WHERE room_id = ?1
             ORDER BY position DESC, rowid DESC LIMIT ?2) ORDER BY position ASC, n ASC",
        )?;
        let rows = stmt.query_map((room_id, depth), |row| row.get::<_, String>(0))?;
        let events: Vec<Value> = rows.map(|raw| Ok(serde_json::from_str(&raw?)?)).collect::<Result<_>>()?;
        let mut items = parse::fold(&events);
        let mine = self.mine()?;
        for item in &mut items {
            item.mine = mine.contains(&item.sender);
        }
        // Saved before the contact list arrived, so only the number was known.
        let mut lookup = self.conn.prepare("SELECT name FROM rooms WHERE room_id = ?1")?;
        for item in items.iter_mut().filter(|item| item.name.as_deref().is_some_and(|name| name.starts_with('+'))) {
            let person = format!("!{}", item.sender.trim_start_matches('@'));
            if let Some(name) = lookup.query_row([person], |row| row.get(0)).optional()? {
                item.name = Some(name);
            }
        }
        Ok(items)
    }

    pub fn import_json(&mut self, text: &str) -> Result<usize> {
        let value: Value = serde_json::from_str(text).context("fixture is not json")?;
        self.import_value(&value)
    }

    pub fn import_value(&mut self, value: &Value) -> Result<usize> {
        let events = parse::flatten_events(value);
        let tx = self.conn.transaction()?;
        let mut inserted = 0;
        for event in events {
            let Some(event_id) = event.get("event_id").and_then(Value::as_str) else {
                continue;
            };
            if event_id.is_empty() {
                continue;
            }
            let room_id = event.get("room_id").and_then(Value::as_str).unwrap_or("!unknown");
            let position: i64 = tx
                .query_row("SELECT COALESCE(MAX(position), -1) + 1 FROM events", [], |row| row.get(0))?;
            let raw = serde_json::to_string(&event)?;
            let changed = tx.execute(
                "INSERT OR IGNORE INTO events (event_id, room_id, position, raw) VALUES (?1, ?2, ?3, ?4)",
                (event_id, room_id, position, raw),
            )?;
            inserted += changed;
            if changed > 0 && event.get("type").and_then(Value::as_str) == Some("com.beeper.room_features") {
                if let Some(content) = event.get("content") {
                    let features = serde_json::to_string(content)?;
                    tx.execute(
                        "INSERT INTO room_features (room_id, raw) VALUES (?1, ?2)
                         ON CONFLICT(room_id) DO UPDATE SET raw = excluded.raw",
                        (room_id, features),
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    pub fn timeline(&self) -> Result<Vec<Item>> {
        let mut stmt = self.conn.prepare("SELECT raw FROM events ORDER BY position ASC, event_id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut events = Vec::new();
        for raw in rows {
            let raw = raw?;
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                events.push(value);
            }
        }
        Ok(parse::fold(&events))
    }

    pub fn import_sync_json(&mut self, text: &str) -> Result<Option<String>> {
        let value: Value = serde_json::from_str(text).context("sync payload is not json")?;
        self.import_value(&value)?;
        let token = value.get("next_batch").and_then(Value::as_str).map(str::to_string);
        if let Some(token) = &token {
            self.conn.execute(
                "INSERT INTO sync_state (id, next_batch) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET next_batch = excluded.next_batch",
                (token,),
            )?;
        }
        Ok(token)
    }

    pub fn next_batch(&self) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT next_batch FROM sync_state WHERE id = 1", [], |row| row.get(0))
            .optional()
            .context("read next_batch")
    }

    pub fn room_features(&self) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT raw FROM room_features ORDER BY room_id LIMIT 1", [], |row| row.get(0))
            .optional()
            .context("read room features")
    }

    pub fn len(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
            .optional()
            .map(|count| count.unwrap_or(0))
            .context("count events")
    }
}

/// A chat with no known name: a phone number, or what kind of chat it is.
pub(crate) fn unnamed(room_id: &str) -> String {
    match room_id.trim_start_matches("!wa/").split_once('@') {
        Some(("13135550002", "s.whatsapp.net")) => "Meta AI".to_string(),
        Some((number, "s.whatsapp.net")) => printable(&format!("+{number}")),
        Some((_, "g.us")) => "unnamed group".to_string(),
        Some((_, "lid")) => "hidden number".to_string(),
        _ => printable(&parse::room_title(room_id)),
    }
}

/// Only the person may open it. On Windows the folder it is in says so already.
#[cfg_attr(not(unix), allow(unused_variables))]
fn restrict_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restrict {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_rows_are_deleted_and_other_chats_stay() {
        let mut store = Store::in_memory().unwrap();
        store
            .import_bridge(&serde_json::json!({
                "me": "@tg/9",
                "rooms": {"!tg/u1": "Ada", "!wa/1@s.whatsapp.net": "Bea"},
                "people": [{"id": "!tg/u1", "name": "Ada", "phone": "+15551212", "handle": "@ada", "saved": true}],
                "events": [
                    {"type": "m.room.message", "event_id": "$tg/u1/1", "room_id": "!tg/u1", "sender": "@tg/1",
                     "origin_server_ts": 5, "content": {"msgtype": "m.text", "body": "secret words"}},
                    {"type": "m.room.message", "event_id": "$wa/1", "room_id": "!wa/1@s.whatsapp.net", "sender": "@wa/1",
                     "origin_server_ts": 6, "content": {"msgtype": "m.text", "body": "keep this"}}
                ]
            }))
            .unwrap();
        store.set("mute:!tg/u1", "yes").unwrap();
        store.set("pin:!wa/1@s.whatsapp.net", "yes").unwrap();
        store.conn.execute("INSERT INTO notes (room_id, text) VALUES ('!tg/u1', 'private note')", []).unwrap();
        store.conn.execute("INSERT INTO joins (room_id, main) VALUES ('!wa/1@s.whatsapp.net', '!tg/u1')", []).unwrap();
        store.conn.execute("INSERT INTO receipts VALUES ('!tg/u1', '@tg/1', 5, 0, 0)", []).unwrap();
        store.conn.execute("INSERT INTO room_features (room_id, raw) VALUES ('!tg/u1', '{}')", []).unwrap();
        store.conn.execute("INSERT INTO hidden_ids (id) VALUES ('tg/u1'), ('wa/9@lid')", []).unwrap();
        store.conn.execute("INSERT OR IGNORE INTO me (sender) VALUES ('@wa/9')", []).unwrap();
        store.erase("!tg/", true).unwrap();
        let left: i64 = store
            .conn
            .query_row(
                "SELECT
                    (SELECT count(*) FROM events WHERE room_id LIKE '!tg/%' OR event_id LIKE '$tg/%' OR instr(raw, 'secret words'))
                  + (SELECT count(*) FROM rooms WHERE room_id LIKE '!tg/%')
                  + (SELECT count(*) FROM people WHERE room_id LIKE '!tg/%' OR phone = '+15551212' OR handle = '@ada')
                  + (SELECT count(*) FROM notes WHERE room_id LIKE '!tg/%' OR text = 'private note')
                  + (SELECT count(*) FROM joins WHERE room_id LIKE '!tg/%' OR main LIKE '!tg/%')
                  + (SELECT count(*) FROM receipts WHERE room_id LIKE '!tg/%' OR person LIKE '@tg/%')
                  + (SELECT count(*) FROM room_features WHERE room_id LIKE '!tg/%')
                  + (SELECT count(*) FROM me WHERE sender LIKE '@tg/%')
                  + (SELECT count(*) FROM hidden_ids WHERE id LIKE 'tg/%')
                  + (SELECT count(*) FROM settings WHERE name LIKE 'mute:!tg/%' OR name LIKE 'pin:!tg/%' OR name LIKE 'archive:!tg/%')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
        assert_eq!(store.chat("!wa/1@s.whatsapp.net").unwrap()[0].blurb(), "keep this");
        assert_eq!(store.settings().unwrap().iter().find(|(name, _)| name == "pin:!wa/1@s.whatsapp.net").map(|(_, value)| value.as_str()), Some("yes"));
        let mine: Vec<String> = store.conn.prepare("SELECT sender FROM me").unwrap().query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(mine, ["@wa/9"]);
        let hidden: i64 = store.conn.query_row("SELECT count(*) FROM hidden_ids WHERE id = 'wa/9@lid'", [], |row| row.get(0)).unwrap();
        assert_eq!(hidden, 1);
    }

    #[test]
    fn people_you_join_share_one_card_until_separated() {
        let mut store = Store::in_memory().unwrap();
        let people = serde_json::json!([
            {"id": "!wa/1@s.whatsapp.net", "name": "Ann", "phone": "+1", "saved": true},
            {"id": "!ig/5", "name": "Ann Lee", "handle": "@ann.lee", "saved": false},
            {"id": "!fb/7", "name": "Ann L", "handle": "no at sign", "saved": false},
        ]);
        let rooms = serde_json::json!({"!ig/5": "Ann Lee", "!fb/7": "Ann L"});
        store.import_bridge(&serde_json::json!({"events": [], "rooms": rooms, "people": people})).unwrap();
        let book = store.people().unwrap();
        assert_eq!(book.len(), 3);
        assert_eq!(book.iter().find(|person| person.room_id == "!ig/5").unwrap().handle, "@ann.lee");
        assert_eq!(book.iter().find(|person| person.room_id == "!fb/7").unwrap().handle, "");
        store.join("!ig/5", "!wa/1@s.whatsapp.net").unwrap();
        // Joining onto someone already joined goes to their card.
        store.join("!fb/7", "!ig/5").unwrap();
        let book = store.people().unwrap();
        assert_eq!(book.len(), 1);
        let rooms: Vec<&str> = book[0].everyone().map(|person| person.room_id.as_str()).collect();
        assert_eq!(rooms, ["!wa/1@s.whatsapp.net", "!ig/5", "!fb/7"]);
        // Joining a card onto one of its own changes nothing.
        store.join("!wa/1@s.whatsapp.net", "!fb/7").unwrap();
        let book = store.people().unwrap();
        assert_eq!((book.len(), book[0].room_id.as_str(), book[0].also.len()), (1, "!wa/1@s.whatsapp.net", 2));
        store.separate("!ig/5").unwrap();
        assert_eq!(store.people().unwrap().len(), 2);
        // Deleting the main chat leaves the others on their own.
        store.erase("!wa/1@s.whatsapp.net", false).unwrap();
        assert!(store.people().unwrap().iter().all(|person| person.also.is_empty()));
    }

    #[test]
    fn what_you_share_with_someone_comes_from_their_messages() {
        let mut store = Store::in_memory().unwrap();
        let ann = "!wa/1@s.whatsapp.net";
        let message = |id: &str, room: &str, sender: &str, ts: i64, content: Value| {
            serde_json::json!({"type": "m.room.message", "event_id": id, "room_id": room, "sender": sender, "origin_server_ts": ts, "content": content})
        };
        let text = |body: &str| serde_json::json!({"msgtype": "m.text", "body": body});
        let events = serde_json::json!([
            message("$1", ann, "@wa/1@s.whatsapp.net", 1, serde_json::json!({"msgtype": "m.image", "body": "pic"})),
            message("$2", ann, "@wa/9", 2, serde_json::json!({"msgtype": "m.file", "body": "menu.pdf"})),
            message("$3", ann, "@wa/1@s.whatsapp.net", 3, text("see https://example.com/a and https://example.com/b")),
            message("$4", ann, "@wa/9", 4, text("again https://example.com/a")),
            message("$5", "!wa/77@g.us", "@wa/1@s.whatsapp.net", 5, text("hi all")),
            message("$6", "!wa/88@g.us", "@wa/1@s.whatsapp.net", 6, text("me too")),
            message("$7", "!wa/99@g.us", "@wa/2@s.whatsapp.net", 7, text("not ann")),
        ]);
        store.import_bridge(&serde_json::json!({"events": events, "rooms": {"!wa/77@g.us": "Book club"}})).unwrap();
        let shared = store.shared(ann, 5).unwrap();
        assert_eq!(shared.groups, vec![("!wa/88@g.us".to_string(), "!wa/88@g.us".to_string()), ("!wa/77@g.us".to_string(), "Book club".to_string())]);
        assert_eq!((shared.photos, shared.videos, shared.files), (1, 0, 1));
        assert_eq!(shared.links, vec!["https://example.com/a".to_string(), "https://example.com/b".to_string()]);
        assert_eq!(store.shared(ann, 1).unwrap().groups.len(), 1);
    }
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let mut path = std::env::temp_dir();
        path.push(format!("still-{name}-{}-{nanos}.db", std::process::id()));
        path
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn real_messages_are_encrypted_and_deletes_are_real() {
        let dir = crate::private::scratch("sealed");
        let path = dir.join("m.db");
        let key = "ab".repeat(32);
        let mut store = Store::open_encrypted(&path, &key).unwrap();
        let text = |id: &str, sender: &str, body: &str| {
            serde_json::json!({"event_id": id, "room_id": "!wa/1", "sender": sender, "type": "m.room.message",
                "origin_server_ts": 5, "still.name": "Ann\u{1b}[2J", "content": {"msgtype": "m.text", "body": body}})
        };
        let mut old = text("$old", "@a", "gone");
        old["still.expires_ts"] = 1.into();
        let image = |id: &str, once: bool| {
            let mut event = text(id, "@a", "pic");
            event["content"] = serde_json::json!({"msgtype": "m.image", "body": "pic", "still.thumbnail": "AAAA"});
            if once {
                event["content"]["com.beeper.view_limited"] = serde_json::json!({"type": "once"});
            }
            event
        };
        let batch = serde_json::json!({"rooms": {"!wa/1": "Ann"}, "events":
            [text("$1", "@a", "plain words"), text("$2", "@a", "second"), old, image("$3", false), image("$4", true)]});
        assert_eq!(store.import_bridge(&batch).unwrap(), 5);
        assert_eq!(store.import_bridge(&batch).unwrap(), 0);
        assert_eq!(store.forget_expired().unwrap(), 1);
        let redact = |sender: &str| {
            serde_json::json!({"events": [{"event_id": "$r", "room_id": "!wa/1", "sender": sender,
                "type": "m.room.redaction", "redacts": "$1", "still.admin": false}]})
        };
        store.import_bridge(&redact("@stranger")).unwrap();
        assert_eq!(store.chat("!wa/1").unwrap().len(), 4, "a stranger deleted someone else's message");
        store.import_bridge(&redact("@a")).unwrap();
        let mut edit = text("$e", "@stranger", "x");
        edit["content"] = serde_json::json!({"m.new_content": {"msgtype": "m.text", "body": "forged"},
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$2"}});
        store.import_bridge(&serde_json::json!({"events": [edit]})).unwrap();
        let items = store.chat("!wa/1").unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!((items[0].blurb(), items[0].speaker()), ("second".to_string(), "Ann[2J".to_string()));
        assert!(items[1].thumb.is_some() && items[2].thumb.is_none(), "view-once must not keep a picture");
        drop(store);
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.starts_with(b"SQLite format") && !raw.windows(6).any(|w| w == b"second"));
        assert!(Store::open_encrypted(&path, &"cd".repeat(32)).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn a_delete_finds_a_message_saved_under_a_hidden_id() {
        let dir = crate::private::scratch("alias");
        let mut store = Store::open_encrypted(&dir.join("m.db"), &"ab".repeat(32)).unwrap();
        let text = |chat: &str, id: &str| {
            serde_json::json!({"event_id": format!("$wa/{chat}/{id}"), "room_id": format!("!wa/{chat}"), "sender": format!("@wa/{chat}"),
                "type": "m.room.message", "origin_server_ts": 5, "content": {"msgtype": "m.text", "body": id}})
        };
        store.import_bridge(&serde_json::json!({"events": [text("9@lid", "A"), text("9@lid", "B"), text("19@lid", "C")]})).unwrap();
        let phone = "1@s.whatsapp.net";
        store
            .import_bridge(&serde_json::json!({"aliases": {"wa/9@lid": format!("wa/{phone}")}, "events": [{"event_id": "$r",
                "room_id": format!("!wa/{phone}"), "sender": format!("@wa/{phone}"), "type": "m.room.redaction",
                "redacts": format!("$wa/{phone}/A"), "still.admin": false}]}))
            .unwrap();
        let left = store.chat(&format!("!wa/{phone}")).unwrap();
        assert_eq!(store.chats().unwrap().iter().filter(|chat| chat.name == "+1").count(), 1);
        assert_eq!(left.iter().map(Item::blurb).collect::<Vec<_>>(), ["B"]);
        assert_eq!(store.chats().unwrap().len(), 2, "another person's id was touched");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_meta_ai_answer_grows_in_place() {
        let mut store = Store::in_memory().unwrap();
        let piece = |sender: &str, ts: i64, newness: i64, body: &str| {
            serde_json::json!({"events": [{"event_id": "$wa/b/A", "room_id": "!wa/b", "sender": sender, "type": "m.room.message",
                "origin_server_ts": ts, "still.newness": newness, "content": {"msgtype": "m.text", "body": body}}]})
        };
        let mut hear = |sender, ts, newness, body| {
            store.import_bridge(&piece(sender, ts, newness, body)).unwrap();
            let items = store.chat("!wa/b").unwrap();
            assert_eq!((items.len(), items[0].ts, store.summaries().unwrap()[0].unread), (1, 5, 1));
            items[0].blurb()
        };
        assert_eq!(hear("@ai", 5, -1, "no key"), "no key");
        assert_eq!(hear("@ai", 6, 0, "The"), "The");
        assert_eq!(hear("@ai", 7, 0, "again"), "The", "a redelivery changed it");
        assert_eq!(hear("@ai", 8, 20, "The sky"), "The sky");
        assert_eq!(hear("@ai", 8, 20, "The sky is"), "The sky is");
        assert_eq!(hear("@ai", 9, 10, "The s"), "The sky is", "an older piece won");
        assert_eq!(hear("@ai", 9, -1, "no key"), "The sky is");
        assert_eq!(hear("@eve", 9, 99, "forged"), "The sky is");
        store.import_bridge(&serde_json::json!({"aliases": {"wa/8@bot": "wa/1@s.whatsapp.net"}})).unwrap();
        let old = serde_json::json!({"events": [{"event_id": "$wa/8@bot/B", "room_id": "!wa/8@bot", "sender": "@wa/8@bot",
            "type": "m.room.message", "origin_server_ts": 1, "content": {"msgtype": "m.text", "body": "old"}}]});
        store.import_bridge(&old).unwrap();
        store.import_bridge(&serde_json::json!({"aliases": {"wa/8@bot": "wa/1@s.whatsapp.net"}})).unwrap();
        assert_eq!(store.chat("!wa/1@s.whatsapp.net").unwrap()[0].blurb(), "old");
    }

    #[test]
    fn a_broken_batch_writes_nothing() {
        let mut store = Store::in_memory().unwrap();
        let good = serde_json::json!({"event_id": "$1", "room_id": "!wa/1", "sender": "@wa/1", "type": "m.room.message",
            "origin_server_ts": 1, "content": {"msgtype": "m.text", "body": "kept"}});
        store.import_bridge(&serde_json::json!({"events": [good], "rooms": {"!wa/1": "Ann"}})).unwrap();
        let broken = serde_json::json!({"events": [
            {"event_id": "$2", "room_id": "!wa/1", "sender": "@wa/2", "type": "m.room.message", "origin_server_ts": 2,
                "content": {"msgtype": "m.text", "body": "nope"}},
            {"room_id": "!wa/1", "sender": "@wa/2", "type": "m.room.message"}
        ], "rooms": {"!wa/1": "Renamed"}});
        assert!(store.import_bridge(&broken).is_err());
        let items = store.chat("!wa/1").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].blurb(), "kept");
        assert_eq!(store.chats().unwrap()[0].name, "Ann");
        let again = serde_json::json!({"event_id": "$1", "room_id": "!wa/1", "sender": "@wa/1", "type": "m.room.message",
            "origin_server_ts": 999, "content": {"msgtype": "m.text", "body": "moved"}});
        assert_eq!(store.import_bridge(&serde_json::json!({"events": [again]})).unwrap(), 0);
        assert_eq!(store.chat("!wa/1").unwrap()[0].blurb(), "kept");
    }

    #[test]
    fn database_file_is_private_and_import_is_idempotent() {
        let path = scratch("mode");
        let fixture = include_str!("../fixtures/room.json");
        let mut store = Store::open(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "database mode was {mode:o}");
        }
        let first = store.import_json(fixture).unwrap();
        assert!(first > 0);
        let transcript = crate::render(&store.timeline().unwrap(), "kitty");
        assert!(transcript.contains("caption=sunset, later"));
        assert!(!transcript.contains("sunset on the roof"));
        assert!(!transcript.contains("secret plan"));
        let again = store.import_json(fixture).unwrap();
        assert_eq!(again, 0);
        let shown = store.timeline().unwrap().len();
        let stored = store.len().unwrap() as usize;
        assert!(stored > shown, "edits, reactions, and the redaction stay in the table");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_backup_is_not_unread() {
        let mut store = Store::in_memory().unwrap();
        let event = |id: &str, at: i64| {
            serde_json::json!({"type": "m.room.message", "event_id": id, "room_id": "!fb/7", "sender": "@fb/7", "origin_server_ts": at,
                "content": {"msgtype": "m.text", "body": "hi"}})
        };
        store.import_bridge(&serde_json::json!({"events": [event("$fb/e/7/7/3", 3)]})).unwrap();
        store.import_bridge(&serde_json::json!({"old": true, "events": [event("$fb/e/7/7/1", 1), event("$fb/e/7/7/2", 2), event("$fb/e/7/7/3", 3)]})).unwrap();
        assert_eq!(store.summaries().unwrap()[0].unread, 1, "only the live message is unread");
    }

    #[test]
    fn a_moved_chat_keeps_its_messages() {
        let mut store = Store::in_memory().unwrap();
        let event = serde_json::json!({"type": "m.room.message", "event_id": "$fb/m/1", "room_id": "!fb/900", "sender": "@fb/7", "origin_server_ts": 5,
            "content": {"msgtype": "m.text", "body": "hi"}});
        store.import_bridge(&serde_json::json!({"events": [event], "rooms": {"!fb/900": "Ann"}})).unwrap();
        store.import_bridge(&serde_json::json!({"events": [], "moved": {"!fb/900": "!fb/7"}})).unwrap();
        let chats = store.chats().unwrap();
        assert!(chats.len() == 1 && chats[0].room_id == "!fb/7" && chats[0].name == "Ann");
        assert!(store.import_bridge(&serde_json::json!({"moved": {"!wa/1": "!fb/7"}})).is_err(), "only Messenger chats move");
    }
}
