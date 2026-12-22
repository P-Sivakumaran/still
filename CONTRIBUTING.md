# Contributing

Bug reports and pull requests are welcome. For a big change, open an issue first.

Never paste real messages, phone numbers, cookies, or your `messages.db` into an issue. Use `--demo` for screenshots.

## Layout

| Folder | What's in it |
|---|---|
| `client/` | The app, in Rust. `src/app.rs` draws everything into character cells. The terminal shows the cells, and `src/glyphs.rs` paints them as pixels. |
| `client/src/app/settings.rs` | Settings and chat options. A new choice is a row here, not a new key. |
| `client/src/store.rs` | The encrypted message file. |
| `client/src/os/` | What only the system can do. `mac.rs` and `windows.rs` have the same functions. |
| `bridges/` | One Go program per network, and the code they share. Each runs in a sandbox and talks to the app over a pipe. |
| `scripts/` | Builds and checks. |

`--fixture`, `--homeserver`, and the `verify-*.mjs` scripts belong to an older Matrix viewer that is still in the code.

## Test

```sh
cargo test --manifest-path client/Cargo.toml
for net in whatsapp instagram messenger simplex; do (cd bridges/$net && go test ./...); done
scripts/verify-bridge-build.sh
scripts/verify-instagram-build.sh
scripts/verify-messenger-build.sh
scripts/verify-signal-build.sh
scripts/verify-simplex-build.sh
```

The last five fail if code for sending typing or presence gets in. Read receipts fail too, except the one place in the WhatsApp bridge that a person has to turn on. For SimpleX, the check reads still's source, not SimpleX's program. GitHub runs all of this on every push, on a Mac and on Windows, in `.github/workflows/test.yml`. Each green run also has the Windows app to download.

To save pictures of the screens, set `STILL_PICTURES` to an existing folder and run the Rust tests.

## Two systems

still is one app for Mac and Windows, and a change has to work on both.

- Most code is shared, and needs nothing from you. A setting, a screen, or a bridge change reaches both at once.
- If a change needs the system, add a function to `client/src/os/mac.rs` and `client/src/os/windows.rs`, with the same name. If one of them can't have it yet, let it return an error that says so, and say it in the pull request.
- Words that differ go through `word!`, in `client/src/os.rs`: `word!(computer)` is "Mac" or "PC", and `word!(cmd)` is the key.
- No Windows PC? Push the branch. GitHub tests both, and builds the Windows app.

To build on Windows 11, install [Rust](https://rustup.rs), [Go](https://go.dev/dl/), and [Git](https://git-scm.com), and in PowerShell:

```powershell
winget install StrawberryPerl.StrawberryPerl BrechtSanders.WinLibs.POSIX.UCRT Kitware.CMake Ninja-build.Ninja NASM.NASM Google.Protobuf MSYS2.MSYS2
```

SimpleX also needs [GHCup](https://www.haskell.org/ghcup/). Then the same commands work in Git Bash, and `scripts/update-app.sh` builds still and installs it.

Signal and SimpleX take long to build, on both systems. To leave them out while you work on something else:

```sh
STILL_WITHOUT="signal simplex" scripts/build-bridge.sh
```

## Rules

- Test with the demo or a fake bridge, not a real account.
- Nothing is sent unless the person asked for it.
- A failed message is never sent again by itself, because it may have arrived.
- still has no cryptography of its own. Don't add any.
- If a change affects what is stored or sent, update `SECURITY.md` in the same pull request.

Contributions are licensed under AGPL-3.0-or-later.
