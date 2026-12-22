# Getting started

## Install on Windows

You need Windows 11 on a PC with an Intel or AMD processor.

1. Download `still-windows-x64.zip` from the [newest release](https://github.com/P-Sivakumaran/still/releases/latest). If there is none yet, open the newest green run of the [test workflow](https://github.com/P-Sivakumaran/still/actions/workflows/test.yml), and download `still-windows-x64` at the bottom of its page. GitHub asks you to sign in for that.
2. Extract it. Right-click `install.ps1` and choose Run with PowerShell.
3. still opens in the tray, next to the clock. Windows may put its icon behind the `^`. Drag it out to keep it in sight.

It is installed for you only, in `%LOCALAPPDATA%\Programs\still`, and needs no administrator. The download isn't signed yet, so Windows warns first. [SECURITY.md](../SECURITY.md#on-windows) says how to check that GitHub built it.

Video and voice notes need `ffmpeg`: `winget install ffmpeg`.

In a terminal, still is `%LOCALAPPDATA%\Programs\still\still.exe`.

## Install on a Mac

There is no ready-made download yet. You build still on the Mac that runs it, and it is signed only for that Mac. You need:

- macOS 13 or later.
- [Rust](https://rustup.rs) and [Go](https://go.dev/dl/).
- `ffmpeg`, for video and voice notes. With [Homebrew](https://brew.sh): `brew install ffmpeg`.
- `brew install openssl@3`, and about 8 GB of free space. The first build compiles Signal's library and SimpleX's program from source, so it takes a while.

```sh
git clone https://github.com/P-Sivakumaran/still.git
cd still
scripts/update-app.sh
```

This builds `Still.app`, puts it in `~/Applications`, and opens it in the menu bar.

## The first minute

Click the icon to show the panel. Press `cmd enter`, or `ctrl enter` on Windows, to open it as a window instead.

## Try it without an account

Start still with `--demo --window`. In the folder you cloned, that is:

```sh
cargo run --release --manifest-path client/Cargo.toml -- --demo --window
```

This opens made-up chats and connects to nothing. Use it to look around, and for screenshots.

## Link an account

Press `w`, or open settings with `,` and choose an account under "accounts". still warns you about the risk first. WhatsApp, Instagram, Messenger, and Signal don't allow third-party apps.

| Network | How it links |
|---|---|
| WhatsApp | still shows a code. On your phone, open WhatsApp, go to Linked devices, and scan it. still becomes one of your linked devices. |
| Instagram | still opens Instagram's own sign-in page in a window. Sign in there. still keeps only the session the page gives back, never your password. |
| Messenger | The same, with Facebook's sign-in page. Encrypted chats may ask for your secure-storage PIN once. You can skip it. |
| Signal | still shows a code. On your phone, open Signal, go to Settings, Linked devices, and link a new device. still becomes one of your linked devices. Messages that arrive while still is open are saved. Older ones stay on your phone. |
| SimpleX | still makes a new profile on this computer and shows an invitation. The other person scans it in SimpleX. One invitation links one person. |

Your history arrives over the first few minutes. Old WhatsApp history comes from your phone, so keep WhatsApp open on it while it does. Signal does not send that older history, and SimpleX starts empty.

To unlink, open settings, choose the account, and press `enter`. still asks first.

## Update

From settings, choose "update still". Your chats and links stay.

On Windows, that gets the newest release. On a Mac, it builds the folder you cloned, so pull first:

```sh
git pull
scripts/update-app.sh
```

## Remove still

First, unlink each account in settings. still asks WhatsApp and Signal to log it out, and deletes the SimpleX profile. For Instagram and Messenger, it only deletes the login on this computer.

**On Windows,** open Settings, Apps, Installed apps, and uninstall still. Your messages stay. To delete them and the keys too, open Terminal and run this instead:

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\still\install.ps1" -Remove -Messages
```

**On a Mac:**

1. Quit still with `q`.
2. Delete `~/Applications/Still.app`.
3. Delete `~/Library/Application Support/still`. This removes every saved message.
4. In Keychain Access, delete the items with account `still`: `still.messages`, `still.whatsapp`, `still.instagram`, `still.messenger`, `still.signal`, and `still.simplex`.

Then check that each network has let go of still:

- **WhatsApp and Signal:** Settings, Linked devices.
- **Instagram and Facebook:** Settings, Accounts Center, Password and security, Where you're logged in. Log still out there yourself.
