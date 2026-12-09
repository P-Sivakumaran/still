# Getting started

## What you need

- macOS 13 or later.
- [Rust](https://rustup.rs) and [Go](https://go.dev/dl/), to build still.
- `ffmpeg`, for video and voice notes. With [Homebrew](https://brew.sh): `brew install ffmpeg`.

There are no ready-made downloads yet. You build still on the Mac that runs it, and it is signed only for that Mac.

## Try it without an account

```sh
git clone https://github.com/P-Sivakumaran/still.git
cd still
cargo run --release --manifest-path client/Cargo.toml -- --demo --window
```

This opens made-up chats and connects to nothing. Use it to look around, and for screenshots.

## Install the app

```sh
scripts/update-app.sh
```

This builds `Still.app`, puts it in `~/Applications`, and opens it in the menu bar. Click the icon to drop the panel. Press `cmd enter` to open it as a window instead.

## Link an account

Press `w`, or open settings with `,` and choose an account under "accounts". still warns you first, because linking is against each network's rules.

| Network | How it links |
|---|---|
| WhatsApp | still shows a code. On your phone, open WhatsApp, go to Linked devices, and scan it. still becomes one of your linked devices. |
| Instagram | still opens Instagram's own sign-in page in a window. Sign in there. still keeps only the session the page gives back, never your password. |
| Messenger | The same, with Facebook's sign-in page. Encrypted chats may ask for your secure-storage PIN once. You can skip it. |
| Telegram | First make an API key of your own: log in at [my.telegram.org](https://my.telegram.org), open "API development tools", and create an app with any name. Type its api_id and api_hash into still. Then still shows a code: on your phone, open Telegram, go to Settings, Devices, Link Desktop Device, and scan it. If your account has a password, still asks for it once. |

Your history arrives over the first few minutes. Old WhatsApp history comes from your phone, so keep WhatsApp open on it while it does.

To unlink, open settings, choose the account, and press `enter`. still asks first.

## Update

From settings, choose "update still". Or run this in the folder you cloned:

```sh
git pull
scripts/update-app.sh
```

Both rebuild still, replace `~/Applications/Still.app`, and reopen it. Your chats and links stay.

## Remove still

1. Unlink each account in settings, so the networks drop still as a device.
2. Quit still with `q`.
3. Delete `~/Applications/Still.app`.
4. Delete `~/Library/Application Support/still`. This removes every saved message.
5. In Keychain Access, delete the items with account `still`: `still.messages`, `still.whatsapp`, `still.instagram`, and `still.messenger`.

On your phone, check that still is gone from WhatsApp's Linked devices.
