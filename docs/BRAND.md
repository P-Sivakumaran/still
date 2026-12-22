# Brand

![The mark and the name in six themes](images/brand.png)

## Mark

A speech bubble that is also a picture frame, around one pixel of light. The same light is the dot of the i. The mark has one light, the name has one, and both take the theme's accent color.

- Draw it only from `client/src/brand.rs`. It is pixels: scale by whole numbers, never smooth, tilt, or outline it.
- Keep two of its pixels clear on every side. The Dock icon is the exception, with one.
- The menu bar uses the mark in one color. The Windows tray uses its light, and puts a red dot in the corner when something is unread.
- The Dock icon is one full square of the amber ink, with the mark centered. macOS rounds that square. A second frame drawn inside it shows up as a tile inside the Dock's own tile.

- Windows uses that same square as it is, from `client/icon/still.ico`. `still --brand FOLDER` draws it again.

![The Dock icon, before macOS rounds the square](images/icon.png)

## Icons

Everyday signs people already know, 16 by 16 pixels, drawn only from `client/src/icons.rs`. They are not the mark, and they do not use its light.

- Status: a clock, one check, two checks, two checks in a solid block, `!` for not sent, `?` for not confirmed. Each has its own shape, because two themes have no second color.
- Keep the word beside the picture. The chat list is the one place a status stands alone.
- The eye means hiding words on screen. It never means "seen".
- Actions with a key stay words, because the letter is the key.

## Name

Always lowercase in text: still. The Mac app file is `Still.app`, because Finder sorts and shows apps that way. On Windows, people see "still", and its files are lowercase.

## Color and type

Ink `#100e0a`, cream `#e8e2d2`, light `#f0c448`. These are the amber theme, which is the face of still. The other five are outfits. Type is GNU Unifont, 8 by 16.

## Voice

Short and plain. Say what happened and what to press. No exclamation marks, no jokes in errors, no "oops".

- Yes: "offline: no network. Press r to reconnect"
- No: "Oops! Something went wrong"

Case on screen:

- Labels, hints, and short status lines are lowercase: "open a chat first".
- Full sentences start with a capital: "This cannot be changed later." Warnings are always full sentences.
- "Not sent" and "Not confirmed" keep their capital. The app reads those words to choose the icon.
- still is lowercase everywhere, even at the start of a sentence.

Never claim more than `SECURITY.md` does.
