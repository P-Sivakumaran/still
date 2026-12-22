//! `still` prints a Matrix timeline, or shows it in the terminal.

use anyhow::{bail, Context, Result};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use still_chat::app::App;
use still_chat::bridge::{self, SendDecision};
use still_chat::media;
use still_chat::preview;
use still_chat::protocol::{detect_terminal, image_protocol};
use still_chat::store::Store;
use still_chat::theme::THEMES;
use still_chat::{brand, demo, glyphs, os, private, render, shelf, thumbs, ui, whatsapp, window, word};
use still_chat::Item;

pub fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("still: {err:#}");
            if in_app() {
                os::alert(&format!("{err:#}"));
            }
            ExitCode::from(1)
        }
    }
}

/// Whether this was started as an app rather than from a terminal.
fn in_app() -> bool {
    !io::stdout().is_terminal() && os::in_app()
}

fn run() -> Result<ExitCode> {
    // still started itself for these, see os/windows/jail.rs and helper.rs.
    #[cfg(target_os = "windows")]
    if env::args_os().nth(1).is_some_and(|flag| flag == "--jail") {
        // Only this copy is left to see it, and the one that reads has its own words for a bridge that stopped.
        let code = os::jail::serve(&env::args_os().skip(2).collect::<Vec<_>>())?;
        std::process::exit(code as i32);
    }
    if let [_, flag, what] = &env::args().collect::<Vec<_>>()[..]
        && flag == "--helper"
    {
        still_chat::helper::serve(what)?;
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "windows")]
    if env::args().nth(1).is_some_and(|flag| flag == "--remove-sandboxes") {
        os::jail::remove_all();
        return Ok(ExitCode::SUCCESS);
    }
    let args = Args::parse()?;
    if let Some(dir) = &args.brand {
        fs::create_dir_all(dir.join("still.iconset"))?;
        for (name, side) in brand::ICONSET {
            brand::app_icon_at(*side).save(dir.join("still.iconset").join(name))?;
        }
        brand::app_icon().save(dir.join("icon.png"))?;
        fs::write(dir.join("still.ico"), brand::ico()?)?;
        brand::sheet().save(dir.join("brand.png"))?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.help {
        println!("{}", help());
        return Ok(ExitCode::SUCCESS);
    }
    if args.update {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            still_chat::app_window::start_update()?;
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        bail!("update is for the Mac and Windows apps");
    }
    if let Some(path) = &args.emit_sample_gif {
        let bytes = preview::sample_gif()?;
        fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
        println!("sample gif");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some((state, event, since_open_ms)) = &args.presence {
        println!("{}", shelf::decide(state, event, *since_open_ms)?.as_str());
        return Ok(ExitCode::SUCCESS);
    }
    if let (Some(file), Some(hash)) = (&args.verify_hash, &args.verify_hash_value) {
        let bytes = fs::read(file).with_context(|| format!("read {}", file.display()))?;
        if media::ciphertext_matches(&bytes, hash) {
            println!("hash matches");
            return Ok(ExitCode::SUCCESS);
        }
        eprintln!("hash refused");
        return Ok(ExitCode::from(2));
    }
    if let Some(mxc) = &args.verify_mxc {
        let parsed = media::parse_mxc(mxc).context("not an mxc uri")?;
        let path = media::download_path(&parsed);
        if path.contains("access_token") {
            bail!("refusing a media path that carries an access token");
        }
        println!("{path}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(mxc) = &args.verify_thumb {
        let parsed = media::parse_mxc(mxc).context("not an mxc uri")?;
        let path = media::thumbnail_query(&parsed);
        if path.contains("access_token") || path.contains("animated") {
            bail!("refusing a thumbnail path that carries a token or asks for animation");
        }
        println!("{path}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(url) = &args.fetch {
        let token = args.token.as_deref().context("--fetch needs --token")?;
        let wait = match args.timeout_ms {
            Some(ms) => Duration::from_millis(ms).saturating_add(Duration::from_secs(1)),
            None => Duration::from_secs(5),
        };
        let roots = match &args.tls_root {
            Some(path) => Some(fs::read(path).with_context(|| format!("read {}", path.display()))?),
            None => None,
        };
        let bytes = media::http_get_with(url, token, wait, roots.as_deref())?;
        io::stdout().write_all(&bytes)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Some((net, mode)) = &args.account {
        let saved = whatsapp::run(*net, whatsapp::Mode::parse(mode)?)?;
        println!("{saved} new. See them with --chats.");
        return Ok(ExitCode::SUCCESS);
    }
    if args.chats {
        for chat in private::open_store()?.chats()? {
            println!("{}\t{} messages\t{}", chat.name, chat.messages, private::printable(&chat.room_id));
        }
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(wanted) = &args.chat {
        let store = private::open_store()?;
        let chats = store.chats()?;
        let lower = wanted.to_lowercase();
        let exact: Vec<_> = chats.iter().filter(|chat| chat.room_id == *wanted || chat.name.to_lowercase() == lower).collect();
        let found = if exact.is_empty() {
            chats.iter().filter(|chat| chat.name.to_lowercase().contains(&lower)).collect()
        } else {
            exact
        };
        let items = match found.as_slice() {
            [chat] => store.chat(&chat.room_id)?,
            [] => bail!("no chat matches {wanted}; see --chats"),
            many => bail!("{} chats match {wanted}; use the id from --chats", many.len()),
        };
        // No cache folder and no homeserver: these pictures come out of the encrypted store.
        return view(&args, &items, false, None, None);
    }
    let app_flags = 1 + usize::from(args.window) + usize::from(args.shelf) + 2 * usize::from(args.theme.is_some());
    if args.demo || env::args().len() == app_flags {
        // A Mac opens an app only once by itself.
        #[cfg(target_os = "windows")]
        if !args.demo && in_app() && os::already_open() {
            return Ok(ExitCode::SUCCESS);
        }
        let mut app = App::new(if args.demo { demo::store(if args.picture.is_some() { 8 } else { 100 }, 40)? } else { private::open_store()? })?;
        if let Some(name) = &args.theme
            && !app.wear(name)
        {
            bail!("no theme {name}; there is {}", THEMES.each_ref().map(|theme| theme.name).join(", "));
        }
        if let (true, Some(path)) = (args.demo, &args.picture) {
            glyphs::snapshot(&mut app, 120, 42)?.save(path)?;
            return Ok(ExitCode::SUCCESS);
        }
        app.greet()?;
        let bundled = in_app() && args.picture.is_none();
        if !args.window && !args.shelf && !bundled && !io::stdout().is_terminal() {
            bail!("open this in a terminal, or add --window");
        }
        if !args.demo {
            app.connect();
        }
        match shelf::face(args.window, args.shelf, bundled) {
            shelf::Face::Window => app_window(app)?,
            shelf::Face::Shelf => app_menu(app)?,
            shelf::Face::Terminal => ui::run_app(app)?,
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.homeserver.is_some() && args.token.is_none() {
        bail!("--homeserver needs --token");
    }
    // A session database is thrown away, so its thumbnails are not cached.
    let cache = args.db.as_deref().map(thumbs::cache_dir);
    let db = args.db.clone().unwrap_or_else(session_db);
    let mut store = Store::open(&db)?;
    if let Some(sync) = &args.sync {
        let text = fs::read_to_string(sync).with_context(|| format!("read {}", sync.display()))?;
        store.import_sync_json(&text)?;
    }
    if args.print_since {
        match store.next_batch()? {
            Some(token) => {
                println!("{token}");
                return Ok(ExitCode::SUCCESS);
            }
            None => {
                eprintln!("no sync token");
                return Ok(ExitCode::from(2));
            }
        }
    }
    if args.print_sync {
        let path = media::sync_path(store.next_batch()?.as_deref(), args.timeout_ms);
        if path.contains("access_token") {
            bail!("refusing a sync path that carries an access token");
        }
        println!("{path}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(fixture) = &args.fixture {
        let text = fs::read_to_string(fixture)
            .with_context(|| format!("read {}", fixture.display()))?;
        store.import_json(&text)?;
    } else if args.send.is_none() && args.sync.is_none() && store.len()? == 0 {
        bail!("pass --fixture or --sync, or point --db at a timeline that already has events");
    }
    let bridge_down = match &args.bridge_check {
        Some(program) => !bridge::process_up(program)?,
        None => false,
    };
    if let Some(kind) = &args.send {
        if bridge_down {
            eprintln!("send refused bridge-down");
            return Ok(ExitCode::from(2));
        }
        let features = store.room_features()?;
        match bridge::decide(features.as_deref(), kind, args.mime.as_deref()) {
            SendDecision::Allow => {
                println!("send allowed");
                return Ok(ExitCode::SUCCESS);
            }
            SendDecision::Refuse(reason) => {
                eprintln!("send refused {reason}");
                return Ok(ExitCode::from(2));
            }
        }
    }
    if store.len()? == 0 {
        bail!("pass --fixture or --sync, or point --db at a timeline that already has events");
    }
    let home = match args.homeserver.clone().zip(args.token.clone()) {
        Some((base, token)) => {
            let roots = match &args.tls_root {
                Some(path) => Some(fs::read(path).with_context(|| format!("read {}", path.display()))?),
                None => None,
            };
            Some(thumbs::Homeserver::new(base, token, roots)?)
        }
        None => None,
    };
    view(&args, &store.timeline()?, bridge_down, cache, home)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn app_window(app: App) -> Result<()> {
    still_chat::app_window::run(app)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn app_window(_: App) -> Result<()> {
    bail!("the pixel app needs macOS or Windows; run still without --window")
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn app_menu(app: App) -> Result<()> {
    still_chat::app_window::run_menu(app)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn app_menu(_: App) -> Result<()> {
    bail!("the menu bar shelf is built for macOS and Windows")
}

fn view(
    args: &Args,
    items: &[Item],
    bridge_down: bool,
    cache: Option<PathBuf>,
    home: Option<thumbs::Homeserver>,
) -> Result<ExitCode> {
    let protocol = image_protocol(&args.terminal);
    let gif_frames = match &args.gif {
        Some(path) => {
            let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
            preview::decode_gif(&bytes)?
        }
        None => Vec::new(),
    };
    let photo = match &args.photo {
        Some(path) => {
            let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
            Some(preview::decode_still(&bytes)?)
        }
        None => None,
    };
    let one_frame = args.window_frame.is_some() || args.panel_frame.is_some();
    let dump = !one_frame && !args.shelf && !args.window && (args.dump || !io::stdout().is_terminal());
    if dump {
        let transcript = bridge::with_bridge_gap(&render(items, protocol), bridge_down);
        let mut stdout = io::stdout().lock();
        stdout.write_all(transcript.as_bytes())?;
        if !transcript.ends_with('\n') {
            stdout.write_all(b"\n")?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    // --photo FILE wins over a fetched still for that row.
    let chosen = thumbs::first_photo(items, photo.as_ref());
    if one_frame {
        let stills = thumbs::load_all(items, chosen, cache.as_deref(), home.as_ref());
        if let Some(frame) = args.window_frame {
            let paint = window::paint_media(items, frame, &gif_frames, &stills);
            if let Some(path) = &args.window_ppm {
                window::write_ppm(path, &paint.image)?;
            }
            print!("{}", window::proof(&paint));
        } else if let Some(frame) = args.panel_frame {
            let view = window::panel(&window::paint_media(items, frame, &gif_frames, &stills).image);
            if let Some(path) = &args.panel_ppm {
                window::write_ppm(path, &view.image)?;
            }
            print!("{}", window::panel_proof(&view));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let (stills, feed) = thumbs::open(items, chosen, cache, home);
    if args.shelf {
        shelf::open(items, &gif_frames, stills, feed)?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.window {
        bail!("the fixture window is retired; open the chat with still --window, or paint one frame with --window-frame");
    }
    ui::show(items, protocol, bridge_down, gif_frames.first(), &stills, feed)?;
    Ok(ExitCode::SUCCESS)
}

struct Args {
    fixture: Option<PathBuf>,
    sync: Option<PathBuf>,
    db: Option<PathBuf>,
    dump: bool,
    terminal: String,
    help: bool,
    print_since: bool,
    print_sync: bool,
    timeout_ms: Option<u64>,
    tls_root: Option<PathBuf>,
    verify_hash: Option<PathBuf>,
    verify_hash_value: Option<String>,
    verify_mxc: Option<String>,
    verify_thumb: Option<String>,
    fetch: Option<String>,
    token: Option<String>,
    homeserver: Option<String>,
    send: Option<String>,
    mime: Option<String>,
    bridge_check: Option<PathBuf>,
    window: bool,
    window_frame: Option<u32>,
    window_ppm: Option<PathBuf>,
    panel_frame: Option<u32>,
    panel_ppm: Option<PathBuf>,
    shelf: bool,
    presence: Option<(String, String, u64)>,
    gif: Option<PathBuf>,
    photo: Option<PathBuf>,
    emit_sample_gif: Option<PathBuf>,
    account: Option<(whatsapp::Net, String)>,
    chats: bool,
    demo: bool,
    update: bool,
    brand: Option<PathBuf>,
    theme: Option<String>,
    picture: Option<PathBuf>,
    chat: Option<String>,
}

impl Args {
    fn parse() -> Result<Self> {
        let mut fixture = None;
        let mut sync = None;
        let mut db = None;
        let mut dump = false;
        let mut terminal = None;
        let mut help = false;
        let mut print_since = false;
        let mut print_sync = false;
        let mut timeout_ms = None;
        let mut tls_root = None;
        let mut verify_hash = None;
        let mut verify_hash_value = None;
        let mut verify_mxc = None;
        let mut verify_thumb = None;
        let mut fetch = None;
        let mut token = None;
        let mut homeserver = None;
        let mut send = None;
        let mut mime = None;
        let mut bridge_check = None;
        let mut window = false;
        let mut window_frame = None;
        let mut window_ppm = None;
        let mut panel_frame = None;
        let mut panel_ppm = None;
        let mut shelf_flag = false;
        let mut presence = None;
        let mut gif = None;
        let mut photo = None;
        let mut emit_sample_gif = None;
        let mut account = None;
        let mut chats = false;
        let mut demo = false;
        let mut update = false;
        let mut brand = None;
        let mut theme = None;
        let mut picture = None;
        let mut chat = None;
        let mut tokens = env::args().skip(1);
        while let Some(arg) = tokens.next() {
            match arg.as_str() {
                "--fixture" => fixture = Some(need(&mut tokens, "--fixture")?),
                "--sync" => sync = Some(need(&mut tokens, "--sync")?),
                "--db" => db = Some(need(&mut tokens, "--db")?),
                "--terminal" => terminal = Some(need_text(&mut tokens, "--terminal")?),
                "--verify-hash" => {
                    verify_hash = Some(need(&mut tokens, "--verify-hash")?);
                    verify_hash_value = Some(need_text(&mut tokens, "--verify-hash")?);
                }
                "--verify-mxc" => verify_mxc = Some(need_text(&mut tokens, "--verify-mxc")?),
                "--verify-thumb" => verify_thumb = Some(need_text(&mut tokens, "--verify-thumb")?),
                "--fetch" => fetch = Some(need_text(&mut tokens, "--fetch")?),
                "--token" => token = Some(need_text(&mut tokens, "--token")?),
                "--homeserver" => homeserver = Some(need_text(&mut tokens, "--homeserver")?),
                "--send" => send = Some(need_text(&mut tokens, "--send")?),
                "--mime" => mime = Some(need_text(&mut tokens, "--mime")?),
                "--bridge-check" => bridge_check = Some(need(&mut tokens, "--bridge-check")?),
                "--window" => window = true,
                "--window-frame" => {
                    let text = need_text(&mut tokens, "--window-frame")?;
                    window_frame = Some(text.parse::<u32>().with_context(|| format!("--window-frame {text}"))?);
                }
                "--window-ppm" => window_ppm = Some(need(&mut tokens, "--window-ppm")?),
                "--panel-frame" => {
                    let text = need_text(&mut tokens, "--panel-frame")?;
                    panel_frame = Some(text.parse::<u32>().with_context(|| format!("--panel-frame {text}"))?);
                }
                "--panel-ppm" => panel_ppm = Some(need(&mut tokens, "--panel-ppm")?),
                "--whatsapp" => account = Some((whatsapp::Net::WhatsApp, need_text(&mut tokens, "--whatsapp")?)),
                "--instagram" => account = Some((whatsapp::Net::Instagram, need_text(&mut tokens, "--instagram")?)),
                "--messenger" => account = Some((whatsapp::Net::Messenger, need_text(&mut tokens, "--messenger")?)),
                "--signal" => account = Some((whatsapp::Net::Signal, need_text(&mut tokens, "--signal")?)),
                "--simplex" => account = Some((whatsapp::Net::SimpleX, need_text(&mut tokens, "--simplex")?)),
                "--chats" => chats = true,
                "--demo" => demo = true,
                "update" | "--update" => update = true,
                "--brand" => brand = Some(need(&mut tokens, "--brand")?),
                "--theme" => theme = Some(need_text(&mut tokens, "--theme")?),
                "--picture" => picture = Some(need(&mut tokens, "--picture")?),
                "--chat" => chat = Some(need_text(&mut tokens, "--chat")?),
                "--shelf" => shelf_flag = true,
                "--photo" => photo = Some(need(&mut tokens, "--photo")?),
                "--gif" => gif = Some(need(&mut tokens, "--gif")?),
                "--emit-sample-gif" => emit_sample_gif = Some(need(&mut tokens, "--emit-sample-gif")?),
                "--presence" => {
                    let state = need_text(&mut tokens, "--presence")?;
                    let event = need_text(&mut tokens, "--presence")?;
                    let text = need_text(&mut tokens, "--presence")?;
                    let since_open_ms = text.parse::<u64>().with_context(|| format!("--presence {text}"))?;
                    presence = Some((state, event, since_open_ms));
                }
                "--print-since" => print_since = true,
                "--print-sync" => print_sync = true,
                "--timeout-ms" => {
                    let text = need_text(&mut tokens, "--timeout-ms")?;
                    timeout_ms = Some(text.parse::<u64>().with_context(|| format!("--timeout-ms {text}"))?);
                }
                "--tls-root" => tls_root = Some(need(&mut tokens, "--tls-root")?),
                "--dump" => dump = true,
                "--help" | "-h" => help = true,
                other => bail!("unknown argument {other}"),
            }
        }
        Ok(Self {
            fixture,
            sync,
            db,
            dump,
            terminal: terminal.unwrap_or_else(detect_terminal),
            help,
            print_since,
            print_sync,
            timeout_ms,
            tls_root,
            verify_hash,
            verify_hash_value,
            verify_mxc,
            verify_thumb,
            fetch,
            token,
            homeserver,
            send,
            mime,
            bridge_check,
            window,
            window_frame,
            window_ppm,
            panel_frame,
            panel_ppm,
            shelf: shelf_flag,
            presence,
            gif,
            photo,
            emit_sample_gif,
            account,
            chats,
            demo,
            update,
            brand,
            theme,
            picture,
            chat,
        })
    }
}

fn need(tokens: &mut impl Iterator<Item = String>, flag: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(need_text(tokens, flag)?))
}

fn need_text(tokens: &mut impl Iterator<Item = String>, flag: &str) -> Result<String> {
    tokens.next().with_context(|| format!("{flag} needs a value"))
}

fn session_db() -> PathBuf {
    let mut path = env::temp_dir();
    path.push(format!("still-session-{}.db", std::process::id()));
    path
}

fn help() -> &'static str {
    concat!(
        "still\n\
     \n\
     still             your chats, live and read-only\n\
     still --window    the same app in a pixel window\n\
     still --shelf     the same app in the ", word!(tray), "; a click shows the panel\n\
     still --theme paper   amber, phosphor, pocket, paper, dos, or teletext; t switches\n\
     still --demo      made-up chats, no account; --picture FILE.png saves one frame\n\
     still update      get the newest version, put it in place, and reopen it\n\
     \n\
     still --fixture room.json --dump --terminal ghostty\n\
     still --fixture room.json --db still.db\n\
     \n\
     --whatsapp link|sync|unlink   WhatsApp, saved encrypted on this ", word!(computer), "\n\
     --instagram link|sync|unlink  Instagram, the same way\n\
     --messenger link|sync|unlink  Messenger, the same way\n\
     --signal link|sync|unlink     Signal, a linked device. Older messages stay on your phone\n\
     --simplex link|sync|unlink    SimpleX, a profile of its own. link shows an invitation\n\
     --chats          list saved chats\n\
     --chat NAME      open one saved chat; add --window or --shelf for pixels\n\
     --fixture FILE   JSON array of events, or a /sync payload\n\
     --sync FILE      /sync JSON; stores next_batch for the next since=\n\
     --print-since    print the stored next_batch token\n\
     --print-sync     print /_matrix/client/v3/sync with since= when a token is stored\n\
     --timeout-ms N   add timeout=N to --print-sync, and hold --fetch open for N ms\n\
     --tls-root FILE  trust this PEM CA for https, instead of the public roots\n\
     --db FILE        SQLite timeline (created mode 0600)\n\
     --dump           print the transcript instead of opening the screen\n\
     --window         open the pixel window; q or esc closes it. A fixture no longer opens a live window\n\
     --window-frame N paint GIF frame N without opening a window\n\
     --window-ppm FILE  write that frame as a PPM next to --window-frame\n\
     --panel-frame N  paint the panel for GIF frame N\n\
     --panel-ppm FILE write that panel as a PPM next to --panel-frame\n\
     --shelf          an icon in the ", word!(tray), "\n\
     --gif FILE       decoded frames for the first GIF; the terminal stays on frame 0\n\
     --photo FILE     a downloaded thumbnail (PNG, JPEG, or GIF) for the first photo's still\n\
     --homeserver URL --token TOK   fetch photo thumbnails; https, or http on this machine\n\
     --emit-sample-gif FILE  write the built-in red-then-blue GIF\n\
     --presence STATE EVENT MS   tucked|panel|window and click|outside|escape|close\n\
     --terminal NAME  kitty, ghostty, wezterm, iterm2, foot, alacritty, tmux\n\
     --verify-hash FILE HASH   exit 0 when SHA-256 matches, 2 when it does not\n\
     --verify-mxc URI          print the authenticated v1 download path\n\
     --verify-thumb URI        print the still thumbnail query (no animation)\n\
     --fetch URL --token TOK   GET a URL; a 307 or 308 drops the bearer\n\
     --send KIND --mime TYPE  allow the send only when room features say partial or full\n\
     --bridge-check PROGRAM   exit 0 means the bridge is up; otherwise the transcript shows a gap\n\
     \n\
     Arrows or j/k move one row. Page Up and Page Down move a page.\n\
     Home and End jump. The wheel and a drag scroll one row. A click selects.\n\
     Esc closes the panel. q quits."
    )
}
