# Plan: Signal and SimpleX

Three new networks, each built as a bridge like the existing ones. Each milestone is one pull request that leaves `main` working. PRs are stacked: each branches from the one before, and the order is listed in its body. Nothing is merged until the owner says so.

still also runs on Windows. [WINDOWS.md](WINDOWS.md) says what is still open there.

## How to resume

1. Read this file (`ROADMAP.md`). The open work is Signal, then SimpleX. iMessage is written below and waits.
2. `git fetch` and check out the branch named on that milestone. If it doesn't exist, branch from the previous milestone's branch, or from `main` if that one is merged.
3. Every ticked box was pushed in the same commit that ticked it. Finish the open box, run the milestone's checks, push, and tick it.
4. The definition of done below applies to every milestone.

## What the spikes found (10 December 2026)

- **Licenses.** still is AGPL-3.0. mautrix-signal, libsignal and mautrix-imessage are AGPL-3.0, and whatsmeow is MPL-2.0. All are compatible.
- **Signal.** `go.mau.fi/mautrix-signal/pkg/signalmeow` needs `libsignal_ffi.a`, built from Rust at the libsignal commit the module pins (`10415b1c` for the version checked). That bridge alone needs `CGO_ENABLED=1`.
  - still builds libsignal from source. It never downloads a prebuilt binary.
  - The spike built `libsignal_ffi.a` (130 MB) at that commit with the installed Rust in 7.5 minutes, so the build needs caching.
- **iMessage.** `~/Library/Messages/chat.db` is protected by Full Disk Access, and this shell has none, so the live spike is still open. The owner must grant Full Disk Access to Still.app, and the Messages Automation prompt for sending.
  - The app is signed ad hoc, and macOS ties those grants to the exact build. So a stable signing identity (a local self-signed certificate) has to come first, or every update drops the grant.

## Definition of done, for every network

- **App:** a `Net` variant with name, slug, prefix and tag. The variant is added in the same PR as a bridge that links.
- **Build:** the bridge is in the build and codesign lists, with its own sandbox profile.
- **Build check:** `scripts/verify-<net>-build.sh` fails if code for typing, presence or read receipts is linked in.
- **Pipe:** the app never sends a verb the bridge doesn't handle, because an unknown verb makes the bridge exit.
- **Login storage:** an encrypted `session.db`, with its key in the Keychain item `still.<net>`.
- **Address book:** `people` cards for direct chats.
- **Docs:** README, docs/getting-started.md, docs/using-still.md, docs/troubleshooting.md, docs/architecture.md, and **SECURITY.md**.
- **Tests:** Go tests for conversion on fixtures, Rust tests for the linking screens, and a snapshot.
- **PR body:** lists the paths that haven't run against a real account.

## Milestones

### M0: groundwork for more networks. Branch `feat/networks-groundwork`
- [x] Plan file
- [x] `Net::ALL` used everywhere, with no fixed count (`Net::COUNT`). Account keys go through `Net::numbered`, which checks bounds.
- [x] Build scripts take the bridge list from `scripts/nets.sh`: build, copy, codesign, and checksum exceptions. A test keeps it equal to `Net::ALL`.
- [x] Each bridge picks its sandbox profile (`Net::sandbox`). The default is `bridge.sb`.
- [x] Test: number keys pick only networks that exist, and links are indexed by network.

### Removed: Telegram

Telegram linked, synced, and showed media, then was taken out. The bridge, the network, and the docs are gone. Chats, contacts, and the key that opened its login are deleted. Do not put Telegram back.

### M3: a stable signing identity. Branch `feat/stable-signing`. Held until Signal and SimpleX link.
- [ ] `scripts/` makes or finds a local self-signed code-signing identity, with the owner's consent. `build-app.sh` signs with it when present, and falls back to ad hoc otherwise.
- [ ] Docs explain why Full Disk Access and Automation survive updates only with it.

### M4: iMessage, reading. Branch `feat/imessage`
- [ ] Spike: a sandboxed bridge reads `chat.db` once Full Disk Access is granted, including rows still in the WAL. If that fails, read it in the app process instead and update this plan.
- [ ] `bridges/imessage` opens `chat.db` read only and polls by ROWID. It never writes.
- [ ] Decodes `attributedBody` (typedstream) when `text` is NULL. Fixtures with no real messages.
- [ ] Sandbox profile: no network at all; read access to `~/Library/Messages` only.
- [ ] Chats, people from handles, attachments read from `~/Library/Messages/Attachments`.
- [ ] Definition of done.

### M5: iMessage, sending. Branch `feat/imessage-send`
- [ ] Sending through `osascript` to Messages. The sandbox allows only that program and only Apple Events to `com.apple.MobileSMS`.
- [ ] Direct chats first. Groups only if tested.
- [ ] Definition of done.

### M6: Signal, build and link. Branch `feat/signal`
- [x] `scripts/build-libsignal.sh` fetches the pinned commit and builds `libsignal-ffi`, cached under `client/target`.
- [x] `bridges/signal` with signalmeow, `CGO_ENABLED=1` for this bridge only.
- [x] Linking by QR as a secondary device. Tried with a real account on 14 December 2026: the phone linked, and a later sync connected. No new text arrived while it was open.
- [ ] Definition of done for linking.

### M7: Signal, messages and media. Branch `feat/signal-messages`
- [ ] Receiving and sending text, replies, reactions, edits, deletes.
- [ ] Attachments in and out.
- [ ] Confirm signalmeow doesn't send read receipts on its own, and that the build check bans them.
- [x] Disappearing timers and deletes by the sender are followed. A group admin's delete is not.
- [ ] Definition of done.

### M8: SimpleX, linking and text. Branch `feat/simplex`
- [x] Build `simplex-chat` from source. still does not download a prebuilt binary.
- [x] `bridges/simplex` starts only that program and talks to its local WebSocket. The sandbox allows that one program and localhost, and nothing else.
- [x] Linking creates a profile and a one-time invitation. Text in and out. Port 443 is open so the invitation can be created.
- [x] `simplex-chat` gets a random database key, kept in `session.db`, and its port asks for a password. Both need `scripts/simplex-chat.patch`. When the pinned commit moves, check that the patch still applies.
- [ ] Definition of done for linking and text.

## Order

Signal first: the spike already chose signalmeow, and linking is a QR code like WhatsApp. SimpleX next: it has no Go library, so the bridge talks to the official program. iMessage waits: it needs the signing identity and Full Disk Access.
