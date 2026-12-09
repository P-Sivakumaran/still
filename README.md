<p align="center"><img src="docs/images/social.png" alt="still: chat, holding still" width="640"></p>

still is a chat app for WhatsApp, Instagram, and Messenger, drawn in pixels. It runs in the Mac menu bar, in a window, or in a terminal.

It talks to each network directly from your Mac. There is no server of ours, no account to make, and no tracking. It can't show people that you're typing, and it sends no read receipts unless you turn them on for WhatsApp.

![One window in six themes](docs/images/themes.png)

> [!WARNING]
> still is unofficial. WhatsApp, Instagram, and Messenger don't allow third-party apps, and they can lock or ban an account that uses one. Don't link an account you can't afford to lose.

## What it does

- Text, replies, reactions, edits, unsend, files, and voice notes. Instagram takes text and photos only.
- Photos, GIFs, stickers, and video inside the chat, in full color or in the theme's palette. You choose what loads by itself. Click one to fill the screen. A video plays first, and a second click enlarges it.
- Maps for shared places, and PDFs you can page through.
- Posts and reels people share, with their picture. Instagram reels play when you click them.
- Polls, events, contacts, and invites as text. You answer those on your phone.
- Links you can click to open in your browser, or copy on their own.
- An address book of your WhatsApp contacts. Each has their profile photo as a small pixel picture in your look's colors, their about line, a number you can copy, and their chat one key away.
- Sent, delivered, and seen marks on your own messages.
- Search across every chat, or inside one.
- Pin, mute, archive, and drafts, which stay on your Mac.
- Messages stored encrypted, with the key in your Keychain.
- An eye button that covers every message until you point at it.

It doesn't do calls, stories, or typing indicators.

## Try it

You need macOS 13 or later, [Rust](https://rustup.rs), and [Go](https://go.dev/dl/). Video and voice also need `ffmpeg`.

```sh
git clone https://github.com/P-Sivakumaran/still.git
cd still
cargo run --release --manifest-path client/Cargo.toml -- --demo --window
```

That opens made-up chats and connects to nothing.

## Install

```sh
scripts/update-app.sh
```

This builds `Still.app`, puts it in `~/Applications`, and opens it in the menu bar. Press `w` to link an account. WhatsApp shows a code to scan. Instagram and Messenger open their own sign-in page in a window. To update, pull and run it again.

There are no ready-made downloads yet. The app is signed only for the Mac that built it.

## Keys

Everything can be clicked. These are the keys worth knowing:

| Key | What it does |
|---|---|
| `enter` | open a chat, then send |
| `esc` | go back |
| `shift` or `alt` with arrows | select, or move by word, while writing |
| `/` | find a chat or a message |
| `s` | pick a message to reply, react, copy, edit, or unsend. `c` copies its link |
| `.` | options for this chat |
| `\` | fold the chat list |
| `x` | hide or show messages |
| `,` | settings |
| `P` | people, your address book |
| `?` | every other key |

## Privacy

[SECURITY.md](SECURITY.md) lists what still stores, what it sends, what each network can see, and what it doesn't protect you from.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). The name and the pixel art have a short guide in [docs/BRAND.md](docs/BRAND.md).

## License

[AGPL-3.0-or-later](LICENSE).

still is built on [whatsmeow](https://github.com/tulir/whatsmeow), [mautrix-meta](https://github.com/mautrix/meta), [Ratatui](https://ratatui.rs), [SQLCipher](https://www.zetetic.net/sqlcipher/), and [GNU Unifont](https://unifoundry.com/unifont/). It isn't affiliated with Meta, WhatsApp, Instagram, or Messenger.
