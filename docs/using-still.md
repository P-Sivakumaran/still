# Using still

## Three ways to open it

| Way | How | Good for |
|---|---|---|
| Menu bar, or tray on Windows | the app, or `still --shelf` | a quick look. A click on the icon shows the panel |
| Window | `cmd enter` in the panel, or `still --window` | longer chats |
| Terminal | `still` | keyboard-only use, inside any terminal |

On Windows, `ctrl` does what `cmd` does here, and a new icon may be behind the `^` next to the clock. Drag it out to keep it in sight.

All three are the same app, with the same chats. In the terminal, pictures are sharpest in kitty, Ghostty, WezTerm, iTerm2, and foot. Other terminals draw them with half blocks.

## The screen

The chat list is on the left and the open chat on the right. A narrow window shows one at a time. The bottom line says what is happening and which keys matter now. Everything can be clicked.

## Keys

Press `?` in still for the full list. These are the ones worth learning first:

| Key | What it does |
|---|---|
| `enter` | open a chat, then write, then send |
| `esc` | go back |
| `alt enter` | new line while writing |
| `shift` arrows | select while writing. `alt` arrows move a word at a time, or `ctrl` arrows on Windows |
| `cmd a` `c` `x` `v` `z` | select all, copy, cut, paste, undo |
| `/` | find a chat or a message |
| `s`, or a click | pick a message to reply, react, copy, edit, or unsend. `c` copies its link |
| `i` | edit your message |
| `a` | attach a file |
| `v` | record a voice note |
| `o` | open or play |
| `end` | newest message |
| `alt up` `alt down` | previous or next chat |
| `.` | options for this chat |
| `u` `m` | mark unseen, mute |
| `\` | fold the chat list |
| `x` | hide or show messages |
| `P` | people, your address book |
| `b` | begin a chat |
| `w` | link an account |
| `r` | retry, or reconnect |
| `t` | next theme |
| `,` | settings |
| `q` | quit |

In the panel and its window, `cmd 1` to `cmd 9` move the panel like a number pad, `cmd 0` resets it, `cmd t` keeps it on top, and `cmd +` `cmd -` change the text size.

## Media

Photos, GIFs, and stickers under 8 MB, and videos up to 32 MB, load when they are on screen. Videos play silently until you click. Voice notes and files load when you open them. Click a picture to fill the screen.

"media in chats" in settings can hold videos back, or make everything wait for a click. "photos" switches between full color and the theme's own few colors.

Links open in your browser when you click them. still never fetches a link to show a preview.

## The address book

Click **people** at the top of the chat list, or press `P`. It lists your WhatsApp contacts and everyone you have a direct chat with on WhatsApp, Instagram, Messenger, Signal, and SimpleX. Each has their profile photo as a small pixel picture in your theme's colors, their about line, and their number. People with a hidden photo get a pattern of their own. Signal and SimpleX pictures are not loaded yet.

| Key | What it does |
|---|---|
| `/` | find someone by name, about line, or number. A local number like `0400 000 003` works too |
| `enter` | open their chat, or start one |
| `n` | write a note about them. `enter` keeps it, `alt enter` starts a new line, `esc` drops the change. Notes stay on this computer and are found by `/` |
| `m` | join this person with someone else, when they are the same person on another network. Pick them and press `enter` |
| `c` | copy their number |
| `esc` | clear what you typed, then go back to the chats |

The card also shows what you share: groups you are both in, the photos, videos, and files in your chat, and its newest links. Click a group to open it, or a link to open it in your browser.

When someone on another network has the same name, the card asks "maybe also them". Click **join** to put them on one card. **separate** under "also" splits them again. Joining is kept only on this computer.

## Hiding messages

The eye button, or `x`, covers every message until you point at it. The window and the panel each remember their own choice.

On Windows, still's window is also left out of screenshots, shared screens, and Recall. "allow screenshots" in settings changes that.

## Settings

Open them with `,`. Left and right change a value.

| Group | Settings |
|---|---|
| look | theme, chat list spacing, fold the chat list, photos in color or retro, media in chats |
| privacy | hide words until you point at them, keep who has seen your messages, tell WhatsApp you read |
| messages | type right away, a nudge from the Dock icon or the taskbar button when a message comes |
| accounts | link or unlink WhatsApp, Instagram, Messenger, Signal, and SimpleX |

The app adds text size, panel size, the unread count on its icons, keep on top, where the panel opens, reset position, and "update still", which gets the newest version and restarts the app.

`.` opens the same list for one chat: keep at the top, mute, archive, mark unseen, find in this chat, and delete this chat from this computer. None of these tell the network.

## Themes

There are six: amber, phosphor, pocket, paper, dos, and teletext. Press `t` to try the next one, or start with `still --theme paper`.

![One window in six themes](images/themes.png)
