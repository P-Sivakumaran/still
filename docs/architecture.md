# How still works

still is two kinds of program: one app, and one bridge per network.

```
           ┌──────────────── your Mac ─────────────────┐
           │                                           │
 WhatsApp ◄┼─► still-whatsapp  ─┐                      │
 Instagram◄┼─► still-instagram ─┼─ pipe ─► still ─► messages.db
 Messenger◄┼─► still-messenger ─┤   (JSON lines)      │  (SQLCipher)
 Signal   ◄┼─► still-signal    ─┤                      │
 SimpleX  ◄┼─► still-simplex   ─┘                      │
           │   each in a sandbox                       │
           └───────────────────────────────────────────┘
```

There is no server in the middle. Each bridge connects straight to its network from your Mac.

## The app

`client/` is the app, in Rust. It draws everything into character cells with [Ratatui](https://ratatui.rs).

- In a terminal, the terminal shows the cells.
- In the window and the menu-bar panel, `src/glyphs.rs` paints each cell as pixels from [GNU Unifont](https://unifoundry.com/unifont/).

So all three ways of opening still are the same screen, tested once. Tests can save any screen as a PNG.

## The bridges

`bridges/` has one Go program per network:

- WhatsApp is built on [whatsmeow](https://github.com/tulir/whatsmeow).
- Instagram and Messenger are built on [mautrix-meta](https://github.com/mautrix/meta).
- Signal is built on [mautrix-signal](https://github.com/mautrix/signal) and [libsignal](https://github.com/signalapp/libsignal). libsignal is built from source on this Mac. A prebuilt copy is not used.
- SimpleX has no library to build on, so `still-simplex` starts SimpleX's own program, [simplex-chat](https://github.com/simplex-chat/simplex-chat), and talks to it over a port on this Mac. It is built from source too, with `scripts/simplex-chat.patch`. The patch makes it take its database key and a password for that port on standard input.
- `scripts/nets.sh` lists the bridges that are built and shipped.
- `bridges/pipe` is the code they share.

Each bridge runs inside a macOS sandbox, `client/src/whatsapp.sb`. A bridge can read and write only its own folder, and connect out only on port 443. It can't start programs, listen for connections, or read your home folder. SimpleX has its own sandbox, `client/src/simplex.sb`, which also lets it start `simplex-chat` and listen on this Mac. The `scripts/verify-*-build.sh` checks, which GitHub runs on every push, fail if code for typing, presence, or read receipts gets in, except the one WhatsApp read receipt you have to turn on.

## The pipe

The app and a bridge talk over the bridge's standard input and output, one JSON object per line.

- The app sends one word and its details: `send`, `read`, `photo`, `file`, `face`, `login`, `pin`, `resend`, or `ack`. Any other word ends the bridge.
- The bridge sends events in numbered batches. It tells the network a message arrived only after the app has saved that batch and answered `ack`. If still crashes first, the messages come again.

## Where data lives

| What | Where | Protected by |
|---|---|---|
| Messages, chats, address book | `~/Library/Application Support/still/messages.db` | SQLCipher. The key is `still.messages` in your Keychain |
| Each network's login | `~/Library/Application Support/still/<network>/session.db` | Encrypted. The key is `still.<network>` in your Keychain |
| SimpleX's own files | `~/Library/Application Support/still/simplex/` | Encrypted by SimpleX's program. The key is in `session.db` |
| Media you view | memory, and temporary files for video, sound, and PDFs | not encrypted by still. Not kept, but a crash can leave a sound file behind |
| Files you save | Downloads | not encrypted by still |

[SECURITY.md](../SECURITY.md) has the full list of what is stored and sent.
