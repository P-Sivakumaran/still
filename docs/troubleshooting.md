# Troubleshooting

Messages at the bottom of the screen say what happened and what to press. This page explains the ones people ask about.

## Connection

| You see | What it means | What to do |
|---|---|---|
| `offline` | still has no connection to that network. | Press `r` to reconnect. |
| "another still is already using this link" | A second copy of still is open with the same account. | Quit one of them. |
| "WhatsApp unlinked this device" | still was removed from Linked devices on your phone, or WhatsApp dropped it. | Link again with `w`. Saved messages stay on your computer. |
| "Signal unlinked this device" | still was removed from Linked devices in Signal, or Signal dropped it. | Link again with `w`. Saved messages stay on this computer. |
| "the code was not scanned in time" | The Signal code expired before it was scanned. | Link again. On the phone: Settings, Linked devices, Link a new device. |
| "SimpleX was linked before still encrypted its files" | An older build of still kept SimpleX's files without encryption. This one won't open them. | Unlink SimpleX in settings, which deletes them, then link it again. The people you talk to there need a new invitation. |
| "simplex-chat was built without still's changes" | The SimpleX program next to still doesn't ask for a password. | Update still. |
| "WhatsApp temporarily banned this account" | WhatsApp has limited your account. | Stop using still with that account. See the warning in the [README](../README.md). |
| "WhatsApp needs a newer bridge" | WhatsApp changed something still depends on. | Update still. If that doesn't fix it, [open an issue](https://github.com/P-Sivakumaran/still/issues). |
| Facebook locks your account, or asks you to confirm it's you | Facebook flagged the login as unusual. still can't undo this. | Unlock the account in your usual browser or the Facebook app first, and approve any login alert there. Turn on two-factor authentication, which upstream recommends to lower the risk. Then link once with `w`. If it fails, note the message rather than trying again and again: each try is a brand-new login. |
| "Encrypted Messenger chats are off on this computer" | Facebook didn't accept this computer for encrypted chats yet, or refused that connection. Plain Messenger chats keep working. | Wait: still tries again on its own, every 5 minutes at first, then up to once an hour. If it says Facebook did not trust this sign-in, unlink Messenger and link it again. If Facebook never accepted this computer, encrypted messages from that time reach your phone but not still. |

## Messages

**"a message only your phone can show"**
WhatsApp doesn't give some messages to linked devices. These include view-once media and some messages from businesses. Read them on your phone.

**A verification code went to your phone but not to still**
This is expected. Codes for password resets and sign-ins often come as messages WhatsApp shows only on the phone. still shows the note above instead.

**"Not confirmed. Check your phone"**
The message may or may not have arrived. still never sends it again by itself. Check your phone first, because sending it again could deliver it twice.

## Media

**"asked your phone to send this again. try again in a minute"**
Old WhatsApp history sometimes arrives without the key a photo needs. still has asked your phone for that part of the chat. Keep WhatsApp open on your phone, wait a minute, and open the photo again. This doesn't work for the very last message in a chat.

**"Your phone did not answer"**
WhatsApp's server no longer has the file, and your phone didn't upload it again in time. Open WhatsApp on your phone and try again.

**"Your phone no longer has this either"**
The file is gone from both WhatsApp's server and your phone. It can't be recovered.

**Videos or voice notes don't play**
Install `ffmpeg`, then restart still. On a Mac: `brew install ffmpeg`. On Windows: `winget install ffmpeg`.

**A voice note can't be recorded**
still needs the microphone. On a Mac: System Settings, Privacy & Security, Microphone. On Windows: Settings, Privacy & security, Microphone, and let desktop apps use it.

## On Windows

**Windows protected your PC**
The download isn't signed yet, so Windows warns about it. [SECURITY.md](../SECURITY.md#on-windows) says how to check that GitHub built it. Then choose More info, Run anyway.

**There is no icon next to the clock**
Windows puts a new one behind the `^`. Drag it out to keep it in sight.

**Screenshots of still are black, or it is missing from a shared screen**
That is on purpose, because Windows can take pictures of the screen by itself. "allow screenshots" in settings turns it off.

**The sign-in window doesn't open**
It needs Microsoft's WebView2, which comes with Windows 11. If it was removed, install it from Microsoft. still also tells you how to copy the login from your browser.

## Updating

**"update failed. nothing changed"**
The new version didn't build or download, so your installed app was left as it was. On a Mac, run `scripts/update-app.sh` in the folder you cloned to see the error. On Windows, it is in `%TEMP%\still-update.log`.

**"updated, but this copy stayed open"**
The new app is installed, but the old one didn't close. Quit still and open it again.

## What still doesn't do

- Calls, stories, and typing indicators.
- Answering polls and events. You answer those on your phone.
- Sending anything but text and photos on Instagram, or anything but text on Signal and SimpleX.
- Ready-made downloads for the Mac. You build still on your own.

## Still stuck

[Open an issue](https://github.com/P-Sivakumaran/still/issues/new/choose). Never paste real messages, phone numbers, cookies, or your `messages.db`. Use `--demo` for screenshots. Report security problems privately, as [SECURITY.md](../SECURITY.md) explains.
