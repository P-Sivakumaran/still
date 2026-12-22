# Security and privacy

still runs on your Mac and connects straight to WhatsApp, Instagram, Messenger, and Telegram. This page says what it stores, what it sends, and what it can't protect.

No outside audit has been done.

## Report a problem

Use [private vulnerability reporting](https://github.com/P-Sivakumaran/still/security/advisories/new). Please don't open a public issue, and don't include real messages or logins.

## What leaves your Mac

- **Messages, when you press Enter.** Reactions go when you choose one. Unsending asks first. A failed message is never retried by itself, because it may have arrived.
- **Delivery receipts.** WhatsApp tells people when a message reaches you (two gray ticks), but only after still has saved it.
- **Media requests.** Photos, GIFs, and stickers under 8 MB, and videos up to 32 MB, load when they're on screen, so the network can see when you view them. Videos play silently until you click. Voice notes and files load when you open them. In settings, "media in chats" can hold videos back until you click, or make everything wait for a click.
- **Old WhatsApp media, from your phone.** When WhatsApp's server no longer has a photo or video you open, still asks your phone to upload it again, as WhatsApp's own apps do. When history arrived without a photo's key, still asks your phone to send that part of the chat again, once per chat. Both happen only when the media is on screen or opened, and only if your phone answers.
- **Profile pictures and about lines, for people you look at.** When someone is on screen in the address book, still asks WhatsApp for their about line and picture id, at most once a week per person. If the picture changed, it downloads WhatsApp's small preview from WhatsApp's picture server. WhatsApp can see whose profile you looked at, as it can on your phone.
- **Links, only when you click one.** still opens web links in your browser and nothing else, so a message can't start a program. It doesn't fetch a link to show a preview.
- **Maps, only when you open one.** The small map in a chat came with the message. Opening it, moving it, or zooming asks Apple for that area, so Apple can see which place you looked at. `o` hands the place to the Maps app.
- **WhatsApp read receipts, only if you turn them on.** "Tell WhatsApp I read" in settings is off at first. With it on, opening a WhatsApp chat tells WhatsApp you read it, which clears it on your phone. People see blue ticks unless read receipts are off in WhatsApp's privacy settings. If still can't learn that setting, it sends nothing.
- **No typing or presence, and no read receipts on Instagram, Messenger, or Telegram.** The code for sending them isn't in the bridges, and the `scripts/verify-*-build.sh` checks fail if it gets in. Those checks are run by hand. Instagram and Facebook may still show you as active while still is connected.

Photos you send as JPEG or PNG are re-encoded without location, time, or camera details. Other files go as they are.

## What stays on your Mac

- **Messages** are in an SQLCipher database. Each network's login is in its own encrypted file. The keys are random and live in the macOS Keychain.
- **Who has seen your messages** is kept as one line per person per chat. You can turn it off in settings, which also erases it.
- **Your address book** keeps each WhatsApp contact's name and number, and the name and Instagram username of each person you have a direct chat with on Instagram or Messenger. For Telegram it keeps the name, @username, and number, when Telegram shows them, of each person you have a direct chat with. All of it is in the same database as messages. Which cards you joined into one is kept there too, and is never sent. A number is shown only when WhatsApp gave one. It also keeps their about line and a 48 by 48 gray version of their picture. The photo itself is not kept. Notes you write about someone are kept with them, and never sent anywhere. Deleting a chat deletes that person's entry and your note. When the eye hides words and pictures, it hides these too.
- **Pins, mutes, archives, and unread marks** are local. The network isn't told. Reading a WhatsApp chat on your phone also marks it read here.
- **Drafts and unsent messages** are only in memory, and go when still quits.
- **Viewed media** isn't kept, but some of it passes through temporary files that still's encryption doesn't cover. For PDFs, video pictures, and most GIFs, the file loses its name before anything is written to it, so no file is left behind, even after a crash. To play sound, still writes the whole voice note, song, or video to a file only your user account can read, and deletes it when playback stops. A voice note you record goes through a file like that too. If still crashes or is force quit, that file can stay in the temporary folder.
- **Saved files** go to Downloads, outside still's encryption.

Deleted and expired messages are removed from the database while still is open, or the next time it opens. You can delete one chat, or everything from an unlinked network, from this Mac. After you delete one chat, its media keys stay in the encrypted login file until the messages expire or you unlink.

View-once photos and videos are never shown or stored.

## How the bridges are contained

Each network has its own process in a macOS sandbox. It can use its own folder, look up names, and connect out on port 443. It can't read your home folder, start programs, or listen for connections. The app talks to it over a private pipe. Nothing listens on a port.

Videos and most GIFs are decoded by ffmpeg in a sandbox with no network and no access to your files. A GIF on screen is decoded without a click. So is a video, if you let videos load by themselves. Sound plays through ffplay, which isn't sandboxed.

PDFs are drawn by macOS in the same kind of sandbox, one page at a time, after you open one. Maps and the sign-in window each run in a process of their own, which isn't sandboxed and doesn't hold your messages.

Names, messages, and errors lose terminal control characters before they're shown. Message logging is off.

## On screen

The menu-bar panel covers message text until you point at it. The eye button changes that, and the window has its own setting. Names, times, and unread counts stay visible. While messages are covered, still asks macOS to keep the window out of screenshots, but some apps can ignore that.

There are no notification banners, because macOS stores their text outside still's encryption.

## Instagram and Messenger

- **You sign in on the network's own page, in a window still opens.** The window's title shows which site it is on. still doesn't read what you type. Once you're signed in, it takes the few login cookies the bridge needs, and the window's other data is dropped when it closes. For Messenger, the window and the bridge both give the same Chrome browser name, so Facebook sees one browser. The page can still tell it runs in Safari's engine, so Meta may ask you to confirm the login.
- **The login is a browser session.** Anyone who gets those cookies is logged in as you, on all of Instagram or Facebook.
- **You can copy the login from your browser instead.** still clears the clipboard once it finds a login there. If it doesn't find one, what you copied stays, so clear it yourself. A clipboard history app may keep a copy either way.
- **still looks like a Chrome browser to Meta.** If Meta refuses the connection, still stops instead of retrying.
- **Meta can read chats that aren't end-to-end encrypted.** That includes ordinary Instagram messages and many Messenger groups.
- **Linking Messenger adds a device to your account.** Your contacts may be told. If Facebook refuses this Mac for encrypted chats while linking, still keeps plain chats working and tries to add the device again later, on its own, while it is running. Encrypted chats are never sent as plain text.
- **Your Messenger PIN opens old encrypted chats.** still sends it once and doesn't save it. Meta allows a limited number of wrong tries.
- **Previews may download when a message arrives,** only from Meta's own servers. That includes the picture of a shared post. No picture of a shared story is kept, because stories go away.
- **Playing a shared Instagram reel asks Instagram for it as you,** like opening it on the website. It only happens when you click, whatever "media in chats" says.
- **Message requests stay on your phone** until you accept them there.
- **Instagram messages unsent while still is closed** stay in still, because Instagram doesn't list them later.

## Telegram

- **You make the API key yourself** at my.telegram.org. still keeps it in the encrypted Telegram file. It never uses a key published by another app.
- **Linking is a code you scan with Telegram on your phone.** Telegram gives still its own session key, kept in the encrypted Telegram file. It shows up in Telegram's Devices list as "still" on macOS.
- **Your two-step verification password** is sent once, to Telegram only, and isn't saved.
- **Unlinking asks Telegram to log still out,** then empties the file. If Telegram can't be reached, the session stays open and still doesn't say so. Check Telegram's Devices list, and end it there.
- **The Telegram file also remembers people you don't chat with directly,** such as members of your groups: their name, @username, and number, when Telegram shows them. Unlinking erases this.
- **Telegram can read ordinary chats.** Only secret chats are end-to-end encrypted, and still doesn't show those. Broadcast channels aren't shown either.
- **Photos, videos, voice notes and files download from Telegram's servers** when you open them, or when "media in chats" says to. Each one stops at 32 MB. A view-once photo or video is never downloaded.
- **Telegram's file servers are reached on port 443 only,** like everything else still does.
- **Reactions are kept one per person per message,** in the encrypted Telegram file, so still can tell when someone takes theirs back.

## What still can't protect you from

- **Malware running as you.** It can read the screen or ask the Keychain for the keys.
- **A compromised bridge or dependency.** Versions are pinned, but a bad one could send messages as you.
- **The networks.** They see who you talk to and when, and they can ban accounts that use unofficial apps.
- **Meta AI.** Meta reads what you write to it.
- **Pictures from strangers.** They're decoded in the main app, in Rust, with size limits, but outside a sandbox.

The sandbox uses Apple's `sandbox-exec`, which is deprecated. If Apple removes it, the bridges won't start.

## If you lose your Mac

Log still out from another device:

- **WhatsApp:** Settings, Linked devices, still, Log out.
- **Telegram:** Settings, Devices, still, then end that session.
- **Instagram and Facebook:** Settings, Accounts Center, Password and security, Where you're logged in.
