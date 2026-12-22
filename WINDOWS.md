# Plan: still on Windows

still already runs on Windows with made-up chats. This plan takes it to real accounts, one pull request at a time, without breaking the Mac app. Nothing is merged until the owner says so.

## How to resume

1. Read this file. The first unticked box is where work stopped.
2. `git fetch` and check out the branch named on that milestone. If it doesn't exist, branch from the previous milestone's branch, or from `main` if that one is merged.
3. Tick a box in the same commit that finishes it.
4. The definition of done below applies to every milestone.

## What was tried (22 December 2026)

On GitHub's `windows-latest` machine, with the code of `fix/simplex-lock-and-timers`:

| Part | Result |
|---|---|
| The app | Builds unchanged. 151 of 159 tests pass. The demo draws correctly, except emoji, which are empty boxes. |
| The 8 tests that fail | Seven start a Mac or Unix program, such as `/bin/sh`. One needs encryption, which Windows builds don't have yet. |
| Encrypted messages | Work with `rusqlite`'s `bundled-sqlcipher-vendored-openssl`. The test that proves it passes. It needs Strawberry Perl. The Perl that comes with Git is missing a module. |
| WhatsApp, Instagram, Messenger, and SimpleX bridges | Build unchanged. Opening `session.db` fails, because the path is not a valid address on Windows. With `Opaque` in place of `Path` in `bridges/pipe/pipe.go`, all but two tests pass. Those two check Unix file permissions and a `/` in a path. |
| Signal's library | Builds for `x86_64-pc-windows-gnu` in 13 minutes. |
| The Signal bridge | Links against it with MinGW, and starts. It needs an empty `libdl.a`, like the empty `libstdc++.a` on the Mac. |
| SimpleX's program | Not tried. SimpleX builds it for Windows itself, with GHC and MSYS2, and publishes it. |

**The hard part is not building. It is keeping the promises in `SECURITY.md` without the Keychain and `sandbox-exec`.**

## Decisions for the owner

Each has a suggestion. Only the first is needed before W4.

1. **The port 443 promise.** A Mac bridge can connect out on port 443 only. A Windows sandbox (AppContainer) can block the home folder, other programs, and incoming connections, but its internet permission covers every port. Filtering by port needs an administrator. *Suggestion: allow every port on Windows, and say so in `SECURITY.md`. Don't ask for administrator rights.*
2. **How people get it.** Building needs Rust, Go, MinGW, CMake, NASM, protoc, and Strawberry Perl, and SimpleX adds GHC and MSYS2. Few Windows users will do that. *Suggestion: ship a ready-made download, built by GitHub from a tagged commit. That is a change from "you build it yourself".*
3. **Signing.** Without a signature, SmartScreen warns strongly. *Suggestion: apply to SignPath Foundation, which signs open-source projects for free. The other ways cost money: Microsoft's Artifact Signing takes individuals only in the USA and Canada, and organizations in Australia since July 2026. A certificate from an authority is about $150 to $300 a year.*
4. **Which Windows.** *Suggestion: Windows 11 on x64 first. Not Windows 10, whose support has ended. ARM later, because SimpleX publishes only x64.*
5. **Windows Recall.** It takes pictures of the screen and keeps them. On the Mac, still hides its window from capture only while messages are covered. *Suggestion: on Windows, always hide it, with a setting to turn that off. Signal does the same.*

## What replaces what

| On the Mac | On Windows | Where |
|---|---|---|
| Keychain, through `security` | Credential Manager (`CredWriteW`), one entry per key, so people can see and delete them | `private.rs` |
| `~/Library/Application Support/still` | `%LOCALAPPDATA%\still` | `private.rs` |
| `/dev/urandom` | `BCryptGenRandom` | `private.rs` |
| `sandbox-exec` | AppContainer, plus a job object that ends the bridge with still and lets it start nothing | `whatsapp.rs`, `reel.rs`, `helper.rs` |
| SQLCipher on CommonCrypto | SQLCipher on OpenSSL, built in | `Cargo.toml` |
| `pbcopy`, `pbpaste` | The clipboard API, marked so clipboard history and cloud sync skip a login | `files.rs` |
| `open` | `ShellExecuteW`, for http and https only | `links.rs` |
| Quarantine mark | Mark of the Web (`Zone.Identifier`) | `files.rs` |
| Color emoji from CoreText | DirectWrite with Segoe UI Emoji | `glyphs.rs` |
| Sign-in window, WebKit | WebView2, with a private profile | `helper.rs` |
| PDF pages, CoreGraphics | `Windows.Data.Pdf`, in the sandbox | `helper.rs` |
| Maps, MapKit | The small map that came with the message. A click opens the place in the browser, after asking | `helper.rs` |
| Voice, avfoundation | ffmpeg with `dshow`. Stop it with `q` on its input, because there is no `kill -INT` | `voice.rs` |
| Dock badge and bounce | Taskbar overlay and flash | `shelf_host.rs` |
| `cmd` keys | `ctrl` keys, with the help text to match | `app.rs` |
| `.sh` build and update scripts | The same scripts in Git's shell where they fit, and PowerShell for install and update | `scripts/` |

The tray icon, the panel above it, the taskbar button, and hiding from screenshots already have Windows code. Nobody has used it yet.

## Definition of done, for every milestone

- **Mac:** every Mac test still passes, and the Mac app behaves the same.
- **Windows:** the Windows job passes, and a new test covers what was added.
- **Privacy:** `SECURITY.md` says what is different on Windows. A Mac promise is repeated for Windows only when a test there proves it.
- **Real accounts:** the pull request lists what has not run against one.

## Milestones

### W0: ground to stand on. Branch `win/ci`
- [ ] A Windows job in `.github/workflows/test.yml`: app, bridges, and Signal's library, cached.
- [ ] The path fix in `bridges/pipe/pipe.go`.
- [ ] Tests that fake a bridge start the test program itself instead of `/bin/sh`, as the SimpleX bridge's tests do.
- [ ] **Spike, and the go or no-go for this plan:** the WhatsApp bridge runs in an AppContainer without administrator rights. It opens its own folder, looks up a name, and connects out. It can't read another file, start a program, or listen. Look at the `rappct` crate, and call the Windows API directly if it doesn't fit.

### W1: one place for what differs. Branch `win/seams`
- [ ] `client/src/os/` with one small set of functions: keys, folder, random bytes, sandbox, clipboard, open, mark as downloaded, emoji, alert. `mac.rs` holds today's code, moved and not changed.
- [ ] No `/usr/bin`, `/bin`, or `target_os` outside `os/`, except in tests and the window code. A test checks it.
- [ ] The Mac app is the same. Nothing for Windows yet.

### W2: the demo feels like a Windows app. Branch `win/window`
- [ ] Tray icon, panel, window, and taskbar button, tried by hand on Windows 11, on two screens with different scales.
- [ ] `ctrl` keys, clipboard, links, emoji, and the icon.
- [ ] Opens without a console window from the Start menu, and still works in Windows Terminal.
- [ ] Hidden from screenshots, tried against Recall and the Snipping Tool.
- **Worth showing people:** the demo needs no account.

### W3: messages can be kept. Branch `win/store`
- [ ] SQLCipher in the Windows build. still already refuses to save real messages without it.
- [ ] Keys in Credential Manager, with the Mac's rule: never make a new key for a file that needs an old one.
- [ ] Files in `%LOCALAPPDATA%\still`, readable only by that person. A test checks the permissions.

### W4: WhatsApp, for real. Branch `win/whatsapp`
- [ ] The sandbox from W0, for every bridge. If it can't be set up, the bridge doesn't start.
- [ ] Linking by code, history, text, photos, and unlinking, with a real account.
- [ ] `SECURITY.md` has a Windows section.
- **The first version worth using.**

### W5: Instagram and Messenger. Branch `win/meta`
- [ ] The sign-in window with WebView2. It shows which site it is on, hands over only the login cookies, and leaves nothing behind.
- [ ] Copying the login from a browser, with the login kept out of clipboard history.
- [ ] Encrypted Messenger chats, and the PIN.

### W6: media. Branch `win/media`
- [ ] Saved files get the Mark of the Web, before their content.
- [ ] Videos and GIFs through ffmpeg in a sandbox with no network. The Mac's file without a name isn't possible here, so the file is set to delete itself when closed.
- [ ] Sound, voice notes, and PDFs. Places open in the browser.

### W7: Signal and SimpleX. Branch `win/signal-simplex`
- [ ] `scripts/build-libsignal.sh` builds for Windows, and the bridge is stripped. It was 153 MB unstripped.
- [ ] SimpleX's program builds with still's patch. Follow SimpleX's own workflow for GHC and MSYS2.
- [ ] The bridge and `simplex-chat` share one AppContainer, so they can reach each other and nothing else on this PC can reach them.

### W8: install and update. Branch `win/release`
- [ ] GitHub builds a download from a tag, with checksums, and signs it.
- [ ] An installer for one person, without administrator rights, that also removes everything: keys, messages, sandbox profiles.
- [ ] "update still" checks the signature before it replaces anything.
- [ ] A `winget` entry.

### W9: words. Branch `win/docs`
- [ ] README, getting started, using still, and troubleshooting for both systems. "Menu bar" becomes "tray" where it means Windows.
- [ ] `BRAND.md` covers the tray icon and `Still.exe`.
- [ ] Bug form asks which system.

## Order, and why

W0 answers the one question that could end this plan. W1 keeps the Mac safe from everything after it. W2 needs no accounts, so it can be shown early. W4 comes before the other networks because WhatsApp needs no sign-in window. W5, W6, and W7 don't depend on each other. W8 can start any time after W4, and signing has to be applied for, so ask early.

## Risks

| Risk | What to do |
|---|---|
| Go programs or name lookup don't work in an AppContainer | W0 finds out first. If it fails, stop, and don't ship bridges without a sandbox. |
| Any program running as you can read Credential Manager | The same as on the Mac, where any program can ask `security` for still's keys. Say so in `SECURITY.md`. |
| Antivirus blocks an unsigned program that reads chats | Sign from the first download. |
| Two systems slow every change down | W1 keeps them apart, and every push is tested on both. |
| Networks ban unofficial apps | The same as on the Mac. The warning stays on every link screen. |
| SimpleX takes long to build on Windows | It is last, cached, and can ship later than the rest. |

## Not in this plan

Windows 10, ARM, the Microsoft Store, and iMessage, which only a Mac can do.
