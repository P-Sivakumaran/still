# Brand

The line is "chat, holding still".

![The mark and the name in six themes](images/brand.png)

## Mark

A speech bubble that is also a picture frame, around one pixel of light. The same light is the dot of the i. There is only ever one light, and it takes the theme's accent color.

- Draw it only from `client/src/brand.rs`. It is pixels: scale by whole numbers, never smooth, tilt, or outline it.
- Keep two of its pixels clear on every side.
- The menu bar uses the mark in one color.
- The Dock icon is one full square of the amber ink, with the mark centered. macOS rounds that square. A second frame drawn inside it shows up as a tile inside the Dock's own tile.

![The Dock icon, before macOS rounds the square](images/icon.png)

## Icons

Everyday signs people already know, 16 by 16 pixels, drawn only from `client/src/icons.rs`. They are not the mark, and they do not use its light.

- Status: a clock, one check, two checks, two checks in a solid block, `!` for not sent, `?` for not confirmed. Each has its own shape, because two themes have no second color.
- Keep the word beside the picture. The chat list is the one place a status stands alone.
- The eye means hiding words on screen. It never means "seen".
- Actions with a key stay words, because the letter is the key.

## Name

Always lowercase in text: still. The Mac app file is `Still.app`, because Finder sorts and shows apps that way.

## Color and type

Ink `#100e0a`, cream `#e8e2d2`, light `#f0c448`. These are the amber theme, which is the face of still. The other five are outfits. Type is GNU Unifont, 8 by 16.

## Voice

Short, plain, lowercase where the screen is quiet. Say what happened and what to press. No exclamation marks, no jokes in errors, no "oops".

- Yes: "offline: no network. Press r to reconnect"
- No: "Oops! Something went wrong"

Never claim more than `SECURITY.md` does.
