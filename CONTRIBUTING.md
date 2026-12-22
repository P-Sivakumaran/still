# Contributing

Bug reports and pull requests are welcome. For a big change, open an issue first.

Never paste real messages, phone numbers, cookies, or your `messages.db` into an issue. Use `--demo` for screenshots.

## Layout

| Folder | What's in it |
|---|---|
| `client/` | The app, in Rust. `src/app.rs` draws everything into character cells. The terminal shows the cells, and `src/glyphs.rs` paints them as pixels. |
| `client/src/app/settings.rs` | Settings and chat options. A new choice is a row here, not a new key. |
| `client/src/store.rs` | The encrypted message file. |
| `bridges/` | One Go program per network, and the code they share. Each runs in a macOS sandbox and talks to the app over a pipe. |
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

The last five fail if code for sending typing or presence gets in. Read receipts fail too, except the one place in the WhatsApp bridge that a person has to turn on. For SimpleX, the check reads still's source, not SimpleX's program. GitHub runs all of this on every push, in `.github/workflows/test.yml`.

To save pictures of the screens, set `STILL_PICTURES` to an existing folder and run the Rust tests.

## Rules

- Test with the demo or a fake bridge, not a real account.
- Nothing is sent unless the person asked for it.
- A failed message is never sent again by itself, because it may have arrived.
- still has no cryptography of its own. Don't add any.
- If a change affects what is stored or sent, update `SECURITY.md` in the same pull request.

Contributions are licensed under AGPL-3.0-or-later.
