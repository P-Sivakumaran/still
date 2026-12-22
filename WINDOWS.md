# still on Windows

still runs on Windows with real accounts, from the same code as the Mac app. This page says how the two are kept together, what was decided, and what is still open. For how to work on both, see [CONTRIBUTING.md](CONTRIBUTING.md#two-systems).

Nothing is merged until the owner says so.

## What replaces what

| On the Mac | On Windows | Where |
|---|---|---|
| Keychain | Credential Manager, one entry per key | `client/src/os/windows.rs` |
| `~/Library/Application Support/still` | `%LOCALAPPDATA%\still` | `client/src/os/windows.rs` |
| `sandbox-exec` | AppContainer, and a job object that ends the program with still | `client/src/os/windows/jail.rs` |
| SQLCipher on CommonCrypto | SQLCipher on OpenSSL, built in | `client/Cargo.toml` |
| `pbcopy`, `open`, quarantine mark | The clipboard, the shell, and the Mark of the Web | `client/src/os/windows.rs` |
| Apple's emoji | Segoe UI Emoji, drawn with DirectWrite | `client/src/os/windows/emoji.rs` |
| Sign-in window, WebKit | WebView2, private | `client/src/helper/windows/sign_in.rs` |
| PDF pages, CoreGraphics | Windows' own PDF code, in the sandbox | `client/src/helper/windows.rs` |
| Maps, MapKit | OpenStreetMap's pictures, put together in the sandbox | `client/src/helper/windows.rs` |
| Voice, avfoundation | ffmpeg with `dshow`, and the default microphone | `client/src/os/windows.rs` |
| Menu bar, Dock count and bounce | Tray, a dot and a number on the icons, and a flash | `client/src/shelf_host.rs` |
| `cmd` | `ctrl`. Words move with `ctrl` arrows, and Home and End stay on their line | `client/src/input.rs` |
| `Still.app`, built on the Mac that runs it | `still-windows-x64.zip`, built by GitHub | `scripts/build-windows.sh`, `scripts/install.ps1` |

## Decided

1. **A bridge can use every port, not only 443.** Narrowing it needs an administrator. `SECURITY.md` says so.
2. **People get a ready-made download.** Few would install what building needs.
3. **Windows 11 on x64 first.** Not Windows 10, whose support has ended. ARM later, because SimpleX publishes only x64.
4. **The window is always out of screenshots,** because of Recall. A setting turns that off.

## What proves it

GitHub runs all of this on every push, on a Mac and on Windows:

- The same Rust and Go tests, and the same `verify-*-build.sh` checks.
- On Windows, that a program in the sandbox can use its own folder and the network, and can't read another file, read another network's folder, start a program, reach a program on the PC, or see the clipboard.
- That the download installs, that each network gets as far as linking from inside its sandbox, that what it saves is encrypted, that no bridge outlives still, and that removing it leaves nothing. `scripts/verify-windows.sh` does this.

## Not done yet

- [ ] **Real accounts.** Linking was tried up to the code or the sign-in page, which is as far as a machine without a phone gets. Each network needs one try: link, history, text both ways, a photo, and unlink. SimpleX needs no account, and its two-profile test runs on Windows.
- [ ] **A person's screen.** The window, panel, tray, and terminal were tried on GitHub's machine, at normal size, on one screen. Try them at 125% and 150%, on two screens with different scales, and with a real microphone.
- [ ] **Signing.** Without it, SmartScreen warns. SignPath Foundation signs open-source projects for free, and has to be applied for. Microsoft's Artifact Signing takes individuals only in the USA and Canada, and organizations in Australia since July 2026. A certificate from an authority is about $150 to $300 a year.
- [ ] **The first release.** Set the version in `client/Cargo.toml`, and push a tag with the same number, such as `v0.1.0`. GitHub tests everything, and makes a draft release for the owner to publish. "update still" works from then on.
- [ ] `winget`, once there is a signed release.

## Risks

| Risk | What to do |
|---|---|
| Antivirus blocks an unsigned program that reads chats | Sign it, and report false alarms to Microsoft. |
| Any program running as you can read Credential Manager | The same as on the Mac, where any program can ask `security` for still's keys. `SECURITY.md` says so. |
| Two systems slow every change down | What differs is in `client/src/os/`, and a test keeps it there. |
| Networks ban unofficial apps | The same as on the Mac. The warning stays on every link screen. |
| OpenStreetMap limits programs that ask for too much | still says who it is, keeps what it got until it closes, and opens two connections at most. |

## Not planned

Windows 10, the Microsoft Store, and iMessage, which only a Mac can do.
