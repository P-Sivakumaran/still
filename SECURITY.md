# Security and privacy

still runs on your Mac or Windows PC and connects straight to WhatsApp, Instagram, Messenger, Signal, and SimpleX. This page says what it stores, what it sends, and what it can't protect. Most of it is the same on both. [On Windows](#on-windows) says what is not.

No outside audit has been done.

## Report a problem

Use [private vulnerability reporting](https://github.com/P-Sivakumaran/still/security/advisories/new). Please don't open a public issue, and don't include real messages or logins.

## What leaves your computer

- **Messages, when you press Enter.** Reactions go when you choose one. Unsending asks first. A failed message is never retried by itself, because it may have arrived.
- **Delivery receipts.** WhatsApp and Messenger's encrypted chats tell the sender's app when a message reaches this computer, but only after still has saved it. still marks itself inactive, and WhatsApp's own apps don't show that kind of receipt. Signal is told the same for text. A Signal photo, reaction, or other message that is not text is marked delivered and not kept, so Signal does not retry it. still sends Signal no read receipts, and turns SimpleX's receipts off.
- **Media requests.** Photos, GIFs, and stickers under 8 MB, and videos up to 32 MB, load when they're on screen, so the network can see when you view them. Videos play silently until you click. Voice notes and files load when you open them. In settings, "media in chats" can hold videos back until you click, or make everything wait for a click.
- **Old WhatsApp media, from your phone.** When WhatsApp's server no longer has a photo or video you open, still asks your phone to upload it again, as WhatsApp's own apps do. When history arrived without a photo's key, still asks your phone to send that part of the chat again, once per chat. Both happen only when the media is on screen or opened, and only if your phone answers.
- **Profile pictures and about lines, for people you look at.** When someone is on screen in the address book, still asks WhatsApp for their about line and picture id, at most once a week per person. If the picture changed, it downloads WhatsApp's small preview from WhatsApp's picture server. WhatsApp can see whose profile you looked at, as it can on your phone.
- **Links, only when you click one.** still opens web links in your browser and nothing else, so a message can't start a program. It doesn't fetch a link to show a preview.
- **Maps, only when you open one.** The small map in a chat came with the message. Opening it, moving it, or zooming asks Apple for that area, so Apple can see which place you looked at. `o` hands the place to the Maps app. On Windows it is OpenStreetMap, and `o` opens its website.
- **WhatsApp read receipts, only if you turn them on.** "Tell WhatsApp I read" in settings is off at first. With it on, opening a WhatsApp chat tells WhatsApp you read it, which clears it on your phone. People see blue ticks unless read receipts are off in WhatsApp's privacy settings. If still can't learn that setting, it sends nothing.
- **No typing or presence, and no read receipts on Instagram, Messenger, Signal, or SimpleX.** The code for sending them isn't in the bridges, and the `scripts/verify-*-build.sh` checks fail if it gets in. GitHub runs those checks on every push. SimpleX's own program can send them, but still never asks it to. Instagram and Facebook may still show you as active while still is connected. Signal is not told that you are typing, and it is not told that you read a message.

Photos you send as JPEG or PNG are re-encoded without location, time, or camera details. Other files go as they are.

## What stays on your computer

- **Messages** are in an SQLCipher database. Each network's login is in its own encrypted file. The keys are random and live in the macOS Keychain, or in the Windows Credential Manager. SimpleX's own program keeps its messages in two more encrypted files, whose key is in still's SimpleX login file.
- **Who has seen your messages** is kept as one line per person per chat. You can turn it off in settings, which also erases it.
- **Your address book** keeps each WhatsApp contact's name and number, the name and number Signal's contact list includes, and the name and Instagram username of each person you have a direct chat with on Instagram or Messenger. All of it is in the same database as messages. Which cards you joined into one is kept there too, and is never sent. A number is shown only when WhatsApp or Signal gave one. It also keeps their about line and a 48 by 48 gray version of their picture. The photo itself is not kept. Notes you write about someone are kept with them, and never sent anywhere. Deleting a chat deletes that person's entry and your note. When the eye hides words and pictures, it hides these too.
- **Pins, mutes, archives, and unread marks** are local. The network isn't told. Reading a WhatsApp chat on your phone also marks it read here.
- **Drafts and unsent messages** are only in memory, and go when still quits.
- **Viewed media** isn't kept, but some of it passes through temporary files that still's encryption doesn't cover. For PDFs, video pictures, and most GIFs, the file loses its name before anything is written to it, so no file is left behind, even after a crash. To play sound, still writes the whole voice note, song, or video to a file only your user account can read, and deletes it when playback stops. A voice note you record goes through a file like that too. If still crashes or is force quit, that file can stay in the temporary folder.
- **Saved files** go to Downloads, outside still's encryption.

Deleted and expired messages are removed from the database while still is open, or the next time it opens. On Signal and SimpleX, a message that disappears lasts its full time from when still saves it, not from when you read it. You can delete one chat, or everything from an unlinked network, from this computer. After you delete one chat, its media keys stay in the encrypted login file until the messages expire or you unlink.

View-once photos and videos are never shown or stored.

## How the bridges are contained

Each network has its own process in a sandbox. This is the Mac's. [Windows](#on-windows) has another. It can use its own folder, look up names, and connect out on port 443. It can't read your home folder, start programs, or listen for connections. The app talks to it over a private pipe. Nothing listens on a port, except for [SimpleX](#simplex), whose port needs a password.

Videos and most GIFs are decoded by ffmpeg in a sandbox with no network and no access to your files. A GIF on screen is decoded without a click. So is a video, if you let videos load by themselves. Sound plays through ffplay, which isn't sandboxed.

PDFs are drawn by macOS in the same kind of sandbox, one page at a time, after you open one. Maps and the sign-in window each run in a process of their own, which isn't sandboxed and doesn't hold your messages.

Names, messages, and errors lose terminal control characters before they're shown. Message logging is off.

## On screen

The menu-bar panel covers message text until you point at it. The eye button changes that, and the window has its own setting. Names, times, and unread counts stay visible. While messages are covered, still asks macOS to keep the window out of screenshots, but some apps can ignore that.

There are no notification banners, because macOS stores their text outside still's encryption.

## Signal

- **still becomes a linked device.** You scan a code from Signal's own Linked devices screen. The name on the phone is "still". Linking does not download a message backup.
- **Messages that arrive while still is open are saved.** Older history stays on the phone. still does not ask Signal for it.
- **A delivery receipt for text goes out after the message is saved.** A photo, reaction, or other message that is not text is marked delivered and not shown, so Signal does not keep retrying it. Signal is not told that you read a message, and it is not told that you are typing. `scripts/verify-signal-build.sh` fails if read receipts or typing get in.
- **Text is saved and sent.** Photos, files, reactions, edits, and deletes are not sent yet. View-once messages are not saved.
- **Disappearing messages disappear from still too,** and what you send follows the chat's timer. still learns the timer from the messages it gets. Until one arrives in a chat, what you send there has no timer.
- **A message its sender deletes is deleted here.** One that a group's admin deletes for someone else stays.
- **The address book comes from the contact list on your phone.** Names and numbers in that list are stored with your other contacts, in the same encrypted database.

## SimpleX

- **still runs SimpleX's own program,** `simplex-chat`, built from its source. That program makes the connection. Its sandbox lets it start, reach the network on port 443, listen on this computer, and read Homebrew's libraries.
- **What that program saves is encrypted.** Your SimpleX messages, contacts, and the keys to your profile are in its two database files in `~/Library/Application Support/still/simplex`. The key is random, and is kept in still's encrypted login file. What the program prints is thrown away, because it prints the messages you send.
- **The program listens on a port while still is open.** Only this computer can reach it, and it asks for a password that is new each time still connects. The published program asks for none, so still adds that in `scripts/simplex-chat.patch`, and refuses to use a copy without it.
- **Deleting a SimpleX chat in still leaves that program's copy.** Unlinking SimpleX deletes its messages, contacts, and profile.
- **Unlinking can't be undone, and nobody is told.** The people you talk to there need a new invitation.
- **Only text with one person is shown.** Groups, files, reactions, and edits are not handled yet, and still can't delete for the other person. What they delete, and what disappears, goes from still. SimpleX's own file can keep a copy of a disappearing message until you unlink.

## Instagram and Messenger

- **You sign in on the network's own page, in a window still opens.** The window's title shows which site it is on. still doesn't read what you type. Once you're signed in, it takes the few login cookies the bridge needs, and the window's other data is dropped when it closes. For Messenger, the window and the bridge both give the same Chrome browser name, so Facebook sees one browser. The page can still tell it runs in Safari's engine, or in Edge's on Windows, so Meta may ask you to confirm the login.
- **The login is a browser session.** Anyone who gets those cookies is logged in as you, on all of Instagram or Facebook.
- **You can copy the login from your browser instead.** still clears the clipboard once it finds a login there. If it doesn't find one, what you copied stays, so clear it yourself. A clipboard history app may keep a copy either way.
- **still looks like a Chrome browser to Meta.** If Meta refuses the connection, still stops instead of retrying.
- **Meta can read chats that aren't end-to-end encrypted.** That includes ordinary Instagram messages and many Messenger groups.
- **Linking Messenger adds a device to your account.** Your contacts may be told. If Facebook refuses this computer for encrypted chats while linking, still keeps plain chats working and tries to add the device again later, on its own, while it is running. Encrypted chats are never sent as plain text.
- **Your Messenger PIN opens old encrypted chats.** still sends it once and doesn't save it. Meta allows a limited number of wrong tries.
- **Previews may download when a message arrives,** only from Meta's own servers. That includes the picture of a shared post. No picture of a shared story is kept, because stories go away.
- **Playing a shared Instagram reel asks Instagram for it as you,** like opening it on the website. It only happens when you click, whatever "media in chats" says.
- **Message requests stay on your phone** until you accept them there.
- **Instagram messages unsent while still is closed** stay in still, because Instagram doesn't list them later.

## What still can't protect you from

- **Malware running as you.** It can read the screen, or ask the Keychain or Credential Manager for the keys.
- **A compromised bridge or dependency.** Versions are pinned, but a bad one could send messages as you.
- **The networks.** They see who you talk to and when, and they can ban accounts that use unofficial apps.
- **Meta AI.** Meta reads what you write to it.
- **Pictures from strangers.** They're decoded in the main app, in Rust, with size limits, but outside a sandbox.

The Mac's sandbox uses Apple's `sandbox-exec`, which is deprecated. If Apple removes it, the bridges won't start.

## On Windows

Everything above holds there too, except for this.

**The sandbox is an AppContainer.** Windows' own store apps run in one. It needs no administrator.

- **A bridge can connect out on every port, not only 443.** Windows lets only an administrator narrow that.
- A bridge can use its own folder, look up names, and connect out. It can't read your other files, read another network's folder, start programs, or reach other programs on the PC. It can't see the screen or the clipboard.
- SimpleX's bridge and its program share a sandbox, so they can reach each other. No other program on the PC can reach that port. That sandbox is a little wider: Windows can limit it to one more program at a time, but not say which one, and the two are not kept from the screen, because SimpleX's program doesn't start without Windows' screen functions.
- ffmpeg and the program that draws PDFs have no network and none of your files. The program that draws maps has the network, and none of your files. On a Mac, that last one is not sandboxed.
- If the sandbox can't be made, the bridge doesn't start.

Tests on GitHub's Windows machine try what a program in each sandbox may not do, on every push.

**The window stays out of screenshots.** Windows Recall takes pictures of the screen by itself, so still asks Windows to leave its window out of all of them, and out of shared screens. "allow screenshots" in settings turns that off. The sign-in window is always left out.

**Your files are in `%LOCALAPPDATA%\still`.** Windows lets only you, administrators, and Windows itself read them, and they are encrypted. Keys are in Credential Manager, under names that start with `still.`.

**Files you save are marked as downloaded,** as a browser does, so Windows checks a program before it runs. A file that would act just by being in the folder, such as a shortcut, gets `.download` at the end of its name.

**Clipboard history can keep a login you copy.** If it is on (Windows key and V), clear it after copying a login from your browser. The sign-in window that still opens leaves nothing there.

**The download isn't signed yet,** so Windows warns before it runs. GitHub builds it from this repository. For a release, check that with `gh attestation verify still-windows-x64.zip --repo P-Sivakumaran/still`. "update still" gets the newest release from GitHub and compares it with the checksum beside it. That finds a damaged download, and not a release that somebody tampered with.

## If you lose your computer

Log still out from your phone:

- **WhatsApp:** Settings, Linked devices, still, Log out.
- **Signal:** Settings, Linked devices, still, then unlink it.
- **SimpleX:** there is nothing to log out of. If someone could unlock the computer, tell the people you talk to there, because your profile can't be shut off from anywhere else.
- **Instagram and Facebook:** Settings, Accounts Center, Password and security, Where you're logged in.
