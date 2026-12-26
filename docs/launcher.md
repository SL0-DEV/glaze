# The launcher

The Windows key (or the `start` module) opens one search field over everything on the PC. Nothing
typed leaves the PC, except to a site or assistant you pick from the results.

## Finding things

Results come from apps, open windows, Windows' and Glaze's settings, commands, themes, your links
and snippets, and files. A name matches whole, by its beginning, by a word's beginning, by initials
(`vsc`), by the beginnings of several words (`vi co`), inside, by a search word, and with typos.
Accents and capitals never matter, and text typed on the wrong keyboard layout (Arabic for Latin)
is understood. A file with the typed name goes before an app whose name is only a typo away.

- **Words inside** pictures and PDFs count too, from three letters on, with the words around them:
  screenshots as Glaze Capture saves them, and whatever Files or Photos looked through before.
- **It learns.** What you choose for `ma` comes first for `m` and `ma` from then on. A name typed in
  full still wins. *Reset its ranking* forgets one result, *Forget what the launcher learned* all.
- **Short names.** *Give it a short name* makes `ps` mean exactly that result.
- **Hidden results** stay away until *Bring back hidden results*.

The tabs under the field narrow the search to one kind: Ctrl+1 to 9, or Ctrl+Tab. `:` at the start
looks for emoji, `>` runs the rest in the terminal, and a typed path (`%appdata%`, `~\Downloads`)
opens it.

## Keys

| Key | Does |
|---|---|
| Enter | What the footer's right end says: open, switch, paste, copy, run |
| Ctrl+K, Ctrl+Enter, right click | Everything else that can be done with the result; type to narrow it |
| Ctrl+Shift+C | Copies its path, address or text |
| Ctrl+Tab, Ctrl+1 to 9 | Another tab |
| Escape, Backspace in the empty field | One step back, then closes |

## Answers

Worked out while typing; Enter copies the number.

| Typed | Answer |
|---|---|
| `12% of 80`, `(3 + 4)^2`, `0xff in binary` | Sums, percentages and number bases |
| `5 ft 10 in to cm`, `100 km/h to mph`, `70 f` | Units |
| `100 usd to eur`, `$20` | Money, at rates fetched from the [Exchange Rate API](https://www.exchangerate-api.com) at most twice a day (`launcher.currency`) |
| `#7aa2f7`, `rgb(122, 162, 247)` | A color and its other notations |
| `time in tokyo`, `3pm london to cairo`, `days until march 1` | Times and dates |

## Quick typing

A line that says what and when is kept with Enter. The day and the time can stand anywhere in it.

| Typed | Kept |
|---|---|
| `lunch 13:00`, `dentist friday at 3pm`, `call Ada 5 jan at 9` | A plan in the calendar |
| `remind me to stretch in 20 minutes`, `remind me about the oven at 6` | The same |
| `standup 10:00 https://meet.google.com/abc-defg-hij` | A plan with a **Join** button |
| `todo buy milk`, `remind me to buy milk` | Something to do |
| `note the door code is 4711` | A line in the note *Quick notes* |
| `timer 10 tea`, `10 minute timer` | A timer on the bar, or in Clock when no bar shows one |

A plan shows in the bar's live pill ten minutes before it starts, or on a card where no bar has
one, and rings at its time. With a link in it the pill and the card have a button for its page,
until ten minutes after the start: **Join** for a call (Zoom, Google Meet, Teams, Webex and the like)
and **Open** for any other. The plans of a connected Google or Microsoft calendar show up the same
way, with the call their calendar names or one written into them. Only `https` links count, and
nothing opens by itself. Plans and to-dos are in `%APPDATA%\glaze\agenda.json`; the calendar
shows them too, and [agents](agent-control.md) can read and add to them.

With an [assistant](assistant.md) on, a question that ends in **?** offers to ask it.

## Lists of its own

- **Clipboard** is Windows' own history (Win+V), with the whole text or picture beside it. Enter
  pastes into the window you came from (`launcher.paste`; off, it only copies). Ctrl+Shift+V pastes
  plain text, and a link without the parts that only follow you around (`utm_…`, `fbclid`, `si`).
  - **Several at once:** Space (Ctrl+Space while you search) or Ctrl+click numbers entries in the
    order you choose them. Enter pastes them together, one per line; Shift+Enter hands them out one
    per Ctrl+V, for forms. A card shows what comes next; closing it, copying something else or five
    minutes end it, and Ctrl+V is an ordinary paste again.
- **Files** searches Glaze's index, with a preview, size and dates beside the list.
- **Windows** switches to an open window; its actions close, minimize or end it. Below them are your
  **window layouts**: *Save the window layout* keeps which windows are where under a name, on every
  display. Choosing it later puts them back, over everything else, and starts the apps that aren't
  open. Its actions save it anew or delete it. *Put windows back* undoes the last move, of a layout
  or of one window; running it again returns to the layout. Windows of programs that run as
  administrator stay where they are. Layouts are kept in `%LOCALAPPDATA%\glaze\window-layouts.json`.
- **Emoji** has Unicode's whole set, by name and search word.
- **Themes** shows Studio's ready-made themes in their colors; Enter puts one on the whole PC.
- **Commands** runs power, sound, screenshot, recording, Recycle Bin and window commands: halves,
  thirds, quarters, maximize, center and the next display, for the window you came from. `volume 40`
  and `brightness 60` take a number.

## Links and snippets

A link with `{}` in its address is a search: `yt cats` searches YouTube. *New quick link* and *New
snippet from the clipboard* add your own; their actions delete them. Studio edits snippets on its
Start menu page. In a snippet `{date}`, `{time}` and `{clipboard}` are filled in when it is pasted,
and the cursor goes to `{cursor}`.

A snippet with a `short` unfolds while you type, in any program (*Unfold it while typing* in its
actions, or *Unfolds from* in Studio). A short that begins with a mark, such as `;addr`, unfolds as
soon as it is typed; one that begins with a letter or a digit, such as `omw`, waits for the space or
mark after it. Neither unfolds within a word, and `Omw` gives the text a capital too. A short text is
typed; a long one, or one with several lines, is pasted, and the clipboard gets back what it held.

For this the shell looks at the keys typed, only while a snippet has a short and never in a
full-screen program or in Windows' password fields. It keeps the last 34 characters, in memory, and
forgets them with every click, shortcut, arrow key and change of window.

## `bars.json`

```json
"launcher": {
  "winKey": true,
  "layout": "win11",
  "size": "regular",
  "files": true,
  "web": "duckduckgo",
  "paste": true,
  "currency": true,
  "links": [{ "keyword": "yt", "name": "YouTube", "address": "https://www.youtube.com/results?search_query={}" }],
  "snippets": [{ "name": "Sign-off", "text": "Best regards, sent {date}", "short": ";bye" }]
}
```

`layout` is `win11` (pinned apps first) or `compact`; `size` is `regular`, `large` or `larger`.
Without `links`, YouTube, GitHub, Wikipedia, Google Maps, Google Translate, Reddit and Stack
Overflow are there.
