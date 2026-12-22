# Getting started

## What you need

- macOS 13 or later.
- [Rust](https://rustup.rs) and [Go](https://go.dev/dl/), to build still.
- `ffmpeg`, for video and voice notes. With [Homebrew](https://brew.sh): `brew install ffmpeg`.
- To install the app, Homebrew in `/opt/homebrew`, `brew install openssl@3`, and about 8 GB of free space. The first build compiles Signal's library and SimpleX's program from source, so it takes a while.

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

Press `w`, or open settings with `,` and choose an account under "accounts". still warns you about the risk first. WhatsApp, Instagram, Messenger, and Signal don't allow third-party apps.

| Network | How it links |
|---|---|
| WhatsApp | still shows a code. On your phone, open WhatsApp, go to Linked devices, and scan it. still becomes one of your linked devices. |
| Instagram | still opens Instagram's own sign-in page in a window. Sign in there. still keeps only the session the page gives back, never your password. |
| Messenger | The same, with Facebook's sign-in page. Encrypted chats may ask for your secure-storage PIN once. You can skip it. |
| Signal | still shows a code. On your phone, open Signal, go to Settings, Linked devices, and link a new device. still becomes one of your linked devices. Messages that arrive while still is open are saved. Older ones stay on your phone. |
| SimpleX | still makes a new profile on this Mac and shows an invitation. The other person scans it in SimpleX. One invitation links one person. Read [what SimpleX leaves unencrypted](../SECURITY.md#simplex) first. |

Your history arrives over the first few minutes. Old WhatsApp history comes from your phone, so keep WhatsApp open on it while it does. Signal does not send that older history, and SimpleX starts empty.

To unlink, open settings, choose the account, and press `enter`. still asks first.

## Update

From settings, choose "update still". Or run this in the folder you cloned:

```sh
git pull
scripts/update-app.sh
```

Both rebuild still, replace `~/Applications/Still.app`, and reopen it. Your chats and links stay.

## Remove still

1. Unlink each account in settings. still asks WhatsApp and Signal to log it out, and deletes the SimpleX profile. For Instagram and Messenger, it only deletes the login on this Mac.
2. Quit still with `q`.
3. Delete `~/Applications/Still.app`.
4. Delete `~/Library/Application Support/still`. This removes every saved message.
5. In Keychain Access, delete the items with account `still`: `still.messages`, `still.whatsapp`, `still.instagram`, `still.messenger`, `still.signal`, and `still.simplex`.

Then check that each network has let go of still:

- **WhatsApp and Signal:** Settings, Linked devices.
- **Instagram and Facebook:** Settings, Accounts Center, Password and security, Where you're logged in. Log still out there yourself.
