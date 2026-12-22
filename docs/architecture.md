# How still works

still is two kinds of program: one app, and one bridge per network.

```
           ┌────────────── your computer ──────────────┐
           │                                           │
 WhatsApp ◄┼─► still-whatsapp  ─┐                      │
 Instagram◄┼─► still-instagram ─┼─ pipe ─► still ─► messages.db
 Messenger◄┼─► still-messenger ─┤   (JSON lines)      │  (SQLCipher)
 Signal   ◄┼─► still-signal    ─┤                      │
 SimpleX  ◄┼─► still-simplex   ─┘                      │
           │   each in a sandbox                       │
           └───────────────────────────────────────────┘
```

There is no server in the middle. Each bridge connects straight to its network from your computer.

## The app

`client/` is the app, in Rust. It draws everything into character cells with [Ratatui](https://ratatui.rs).

- In a terminal, the terminal shows the cells.
- In the window and the panel, `src/glyphs.rs` paints each cell as pixels from [GNU Unifont](https://unifoundry.com/unifont/).

So all three ways of opening still are the same screen, tested once. Tests can save any screen as a PNG.

What only the system can do is in `src/os/`: keys, the sandbox, the clipboard, opening links, and emoji. `mac.rs` and `windows.rs` have the same functions in them. A test fails if a system's own programs are named anywhere else.

## The bridges

`bridges/` has one Go program per network:

- WhatsApp is built on [whatsmeow](https://github.com/tulir/whatsmeow).
- Instagram and Messenger are built on [mautrix-meta](https://github.com/mautrix/meta).
- Signal is built on [mautrix-signal](https://github.com/mautrix/signal) and [libsignal](https://github.com/signalapp/libsignal). libsignal is built from source. A prebuilt copy is not used.
- SimpleX has no library to build on, so `still-simplex` starts SimpleX's own program, [simplex-chat](https://github.com/simplex-chat/simplex-chat), and talks to it over a port on this computer. It is built from source too, with `scripts/simplex-chat.patch`. The patch makes it take its database key and a password for that port on standard input.
- `scripts/nets.sh` lists the bridges that are built and shipped.
- `bridges/pipe` is the code they share.

On a Mac, each bridge runs inside a sandbox, `client/src/os/mac/bridge.sb`. A bridge can read and write only its own folder, and connect out only on port 443. It can't start programs, listen for connections, or read your home folder. SimpleX has its own sandbox, `client/src/os/mac/simplex.sb`, which also lets it start `simplex-chat` and listen on this Mac.

On Windows, `client/src/os/windows/jail.rs` puts a bridge in an AppContainer. still starts itself as `still --jail`, and that copy starts the bridge inside and ends with it. [SECURITY.md](../SECURITY.md#on-windows) says how the two sandboxes differ.

The `scripts/verify-*-build.sh` checks, which GitHub runs on every push, fail if code for typing, presence, or read receipts gets in, except the one WhatsApp read receipt you have to turn on.

## The pipe

The app and a bridge talk over the bridge's standard input and output, one JSON object per line.

- The app sends one word and its details: `send`, `read`, `photo`, `file`, `face`, `login`, `pin`, `resend`, or `ack`. Any other word ends the bridge.
- The bridge sends events in numbered batches. It tells the network a message arrived only after the app has saved that batch and answered `ack`. If still crashes first, the messages come again.

## Where data lives

| What | Where | Protected by |
|---|---|---|
| Messages, chats, address book | `messages.db` in still's folder | SQLCipher. The key is `still.messages` |
| Each network's login | `<network>/session.db` in still's folder | Encrypted. The key is `still.<network>` |
| SimpleX's own files | `simplex/` in still's folder | Encrypted by SimpleX's program. The key is in `session.db` |
| Media you view | memory, and temporary files for video, sound, and PDFs | not encrypted by still. Not kept, but a crash can leave a sound file behind |
| Files you save | Downloads | not encrypted by still |

still's folder is `~/Library/Application Support/still` on a Mac and `%LOCALAPPDATA%\still` on Windows. The keys are in the Keychain, or in Credential Manager.

[SECURITY.md](../SECURITY.md) has the full list of what is stored and sent.
