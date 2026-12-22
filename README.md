<p align="center"><img src="docs/images/social.png" alt="still" width="640"></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0--or--later-f0c448?style=flat-square&labelColor=100e0a" alt="License: AGPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/macOS-13%2B-f0c448?style=flat-square&labelColor=100e0a" alt="macOS 13 or later">
  <img src="https://img.shields.io/badge/Windows-11-f0c448?style=flat-square&labelColor=100e0a" alt="Windows 11">
  <img src="https://img.shields.io/badge/built_with-Rust_%26_Go-f0c448?style=flat-square&labelColor=100e0a" alt="Built with Rust and Go">
  <a href="docs/README.md"><img src="https://img.shields.io/badge/docs-read-f0c448?style=flat-square&labelColor=100e0a" alt="Documentation"></a>
</p>

<!--
  Support badges. Each is off. To turn one on, move it above this comment and put your own name in place of the capitals.
  Turn on the same links in .github/FUNDING.yml to show GitHub's Sponsor button.

  <a href="https://buymeacoffee.com/YOUR_BUYMEACOFFEE_NAME"><img src="https://img.shields.io/badge/Buy_Me_a_Coffee-support-f0c448?style=flat-square&logo=buymeacoffee&labelColor=100e0a" alt="Buy Me a Coffee"></a>
  <a href="https://ko-fi.com/YOUR_KOFI_NAME"><img src="https://img.shields.io/badge/Ko--fi-support-f0c448?style=flat-square&logo=kofi&labelColor=100e0a" alt="Ko-fi"></a>
  <a href="https://github.com/sponsors/YOUR_GITHUB_USERNAME"><img src="https://img.shields.io/badge/GitHub_Sponsors-support-f0c448?style=flat-square&logo=githubsponsors&labelColor=100e0a" alt="GitHub Sponsors"></a>
  <a href="https://liberapay.com/YOUR_LIBERAPAY_NAME"><img src="https://img.shields.io/badge/Liberapay-support-f0c448?style=flat-square&logo=liberapay&labelColor=100e0a" alt="Liberapay"></a>
-->

still puts WhatsApp, Instagram, Messenger, Signal, and SimpleX in one app for Mac and Windows, drawn in pixels. Use it from the menu bar or tray, a window, or a terminal.

![One window in six themes](docs/images/themes.png)

> [!WARNING]
> still is unofficial. WhatsApp, Instagram, Messenger, and Signal don't allow third-party apps, and they can lock or ban an account that uses one. SimpleX has no account to ban. Don't link an account you can't afford to lose.

## What it does

- Text, replies, reactions, edits, unsend, files, and voice notes. Instagram takes text and photos only. Signal and SimpleX take text only, and show what arrives while still is open. Older Signal history stays on your phone.
- Photos, GIFs, stickers, and video inside the chat, in full color or in the theme's palette. You choose what loads by itself. Click one to fill the screen. A video plays first, and a second click enlarges it.
- Maps for shared places, and PDFs you can page through.
- Posts and reels people share, with their picture. Instagram reels play when you click them.
- Polls, events, contacts, and invites as text. You answer those on your phone.
- Links you can click to open in your browser, or copy on their own.
- An address book of everyone you talk to on WhatsApp, Instagram, Messenger, Signal, and SimpleX. Join one person's accounts into one card. Each card has their profile photo as a small pixel picture, their about line, a number you can copy, your own private notes, the groups you share, and links from your chat.
- Sent, delivered, and seen marks on your own messages.
- Search across every chat, or inside one.
- Pin, mute, and archive, which stay on your computer. Drafts last until you quit.
- Messages stored encrypted, with the key in the Keychain or in Windows' Credential Manager.
- An eye button that covers every message until you point at it.

It doesn't do calls, stories, or typing indicators.

## Try it

You need [Rust](https://rustup.rs), on macOS 13 or later or on Windows 11. On Windows, run this in Git Bash, and install [Strawberry Perl](https://strawberryperl.com) first.

```sh
git clone https://github.com/P-Sivakumaran/still.git
cd still
cargo run --release --manifest-path client/Cargo.toml -- --demo --window
```

That opens made-up chats and connects to nothing.

## Install

**On a Mac,** in the folder you cloned:

```sh
scripts/update-app.sh
```

This builds `Still.app`, puts it in `~/Applications`, and opens it in the menu bar. It needs more than the demo does: [Go](https://go.dev/dl/), Homebrew, `openssl@3`, and about 8 GB of free space. There is no ready-made download for the Mac yet. The app is signed only for the Mac that built it.

**On Windows,** download `still-windows-x64.zip` from the [newest release](https://github.com/P-Sivakumaran/still/releases/latest), extract it, right-click `install.ps1`, and choose Run with PowerShell. still opens in the tray, next to the clock. It needs no administrator. It isn't signed yet, so Windows warns first.

On both, video and voice also need `ffmpeg`.

Press `w` to link an account. WhatsApp and Signal show a code to scan. Instagram and Messenger open their own sign-in page in a window. SimpleX shows an invitation for one person. "update still" in settings gets a newer version. [Getting started](docs/getting-started.md) has every step, including how to remove still.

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

[Using still](docs/using-still.md) covers every key and setting.

## Documentation

| Page | Read it to |
|---|---|
| [Getting started](docs/getting-started.md) | install, link an account, update, and remove still |
| [Using still](docs/using-still.md) | learn the menu bar or tray, the window, the terminal, keys, and settings |
| [Troubleshooting](docs/troubleshooting.md) | fix common problems |
| [How still works](docs/architecture.md) | understand the app, the bridges, and where data lives |

## Privacy

[SECURITY.md](SECURITY.md) lists what still stores, what it sends, what each network can see, and what it doesn't protect you from.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). The name and the pixel art have a short guide in [docs/BRAND.md](docs/BRAND.md).

## Support

still is free. It has no ads and no tracking, and there is no still account to make. If it's useful to you, a star on GitHub helps other people find it. Bug reports with clear steps help most of all.

<!-- Support links. Uncomment one when it exists, and the matching line in .github/FUNDING.yml.
- [Buy Me a Coffee](https://buymeacoffee.com/YOUR_BUYMEACOFFEE_NAME)
- [Ko-fi](https://ko-fi.com/YOUR_KOFI_NAME)
- [GitHub Sponsors](https://github.com/sponsors/YOUR_GITHUB_USERNAME)
- [Liberapay](https://liberapay.com/YOUR_LIBERAPAY_NAME)
-->

## License

[AGPL-3.0-or-later](LICENSE).

still is built on [whatsmeow](https://github.com/tulir/whatsmeow), [mautrix-meta](https://github.com/mautrix/meta), [mautrix-signal](https://github.com/mautrix/signal), [libsignal](https://github.com/signalapp/libsignal), [simplex-chat](https://github.com/simplex-chat/simplex-chat), [Ratatui](https://ratatui.rs), [SQLCipher](https://www.zetetic.net/sqlcipher/), and [GNU Unifont](https://unifoundry.com/unifont/). It isn't affiliated with Meta, WhatsApp, Instagram, Messenger, Signal, or SimpleX.
