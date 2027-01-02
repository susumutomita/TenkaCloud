# Screen design

How the screens of TenkaCloud are laid out, and why. Whoever adds a button or a screen decides its
place with this page first. The parts are in
[`rust/crates/ui`](../../rust/crates/ui/src/parts/mod.rs), on the classes of Cloudscape.

## Rules for actions

1. **One main action.** A screen, or a step on it, has one filled button. It stands in the step that
   needs it, never beside the title.
2. **Everything else is quieter.** Other actions have an outline. Nothing has a third style, except
   the buttons of a dialog.
3. **Going somewhere is not an action.** The way back is a line of text, first on the page. The menu
   has the rest. Neither looks like a button.
4. **Ending comes last.** What removes an environment stands at the end of the page under its own
   heading, says what is lost and what stays, and asks once more.
5. **One name, one place.** The same action has the same words, look and place on each screen. It is
   there once.
6. **No button without an effect.** What somebody cannot do is not shown, or says what is missing.

## Rules for the layout

1. **Order of need.** What is this about, what do I do now, what can I look up.
2. **No frame inside a frame.** A frame holds one thing to do. Parts inside it have a heading and a line.
3. **Each fact once.** What the title or the menu says is not repeated below.
4. **Nothing to read or to set is folded away.** Only a hint that costs points waits for a press.
   A list that opens from its field is part of that field.
5. **A scale for everything.** The title of the page is 24 px, a step or a part 18 px, and text 14 px,
   or 15 px where somebody reads a whole task. Space is 8, 12, 20 or 24 px.
6. **A phone has its own layout.** One column, buttons of 44 px height and the menu in one row. The
   menu goes away with the page, so it covers nothing.

## Who is there, and what comes next

| Screen | Who, and what for | Seen first | The main action | Afterwards |
| --- | --- | --- | --- | --- |
| Play | One person who wants a challenge | The challenge to begin with | Play | The challenge |
| A challenge | A player, alone or in a team | What happened, and the first step | Open the lab, then check the answer | Solved |
| Solved | Somebody who just won | That it is solved, and the points | Choose the next one | Play |
| Home of an event | A team that arrives | Whether it has begun, and its score | See the challenges | The list |
| List of an event | A team that divides its work | What is still open | The cards themselves | A challenge |
| Create | Somebody with a topic | One question | Copy the instructions | Play |
| Host an event | An organizer with a date | What is still missing | Create the event | The event |
| An event | An organizer while it runs | How it stands | The next step of its phase | The same page |
| Cloud connections | An operator | Which accounts work | Add one, or finish the next | The same page |

## The page of a challenge

One's own run and an event have the same page. Only the menu and the bar at the top differ.

```text
← All challenges                                  Time left 00:41:10
Title
What kind it is · where it runs · how hard · how long

What to know and the goal          Worth · Score · Services
                                   (1) Open the lab
                                       [ Open AWS Console ]
                                   (2) Enter the value you found
                                       field  ( Check my answer )
                                       Hints with their price

What there is to learn, once it is solved
Lab details
Stop this challenge (one's own run only)
```

The line with the way back and the clock stays below the bar, and the page goes under it. The story
of a challenge stands at the beginning of its instructions, so its summary is only on the cards, and
on a page that is still closed.

After the last answer the filled button is "Choose another challenge" in an event, and the lab
becomes quieter. One's own run turns into its result: that it is solved, the points, and the next
one. What there is to learn stays below.

When an event is over, the steps go, because nothing in them counts any more. The text, the score,
the answers that were right and the hints that were opened stay, under a word that answers are
closed.

The texts of the challenges name some headings and buttons, such as "Deployment outputs (details)",
"Access URLs" and "Start scoring". Keep these words, or change the texts first.

On a phone the right column follows the left one. A challenge with a terminal or an editor has one
column everywhere, because both need the width.

### Its actions

| Action | Before | Now |
| --- | --- | --- |
| Back to the list | A button beside the title, or in a row with the clock | A line of text above the title, the same in an event |
| Clean up | A button beside the title of an event started from Play | Removed there. It is "End", last on the page, after a question |
| End | A plain button beside the clock | Last on the page, after a question |
| Open AWS Console | Above a box about the problem | The filled button of step 1 |
| Go to the challenge | A filled button that only scrolled down | Removed |
| Open the page of a challenge | Once as the main button and once more in a list | Only in step 1 |
| Start or resume a container | In a box with the details | In step 1 |
| Stop a container | Beside starting it | With the lab details |
| Check my answer | "Submit flag", at the right edge, below the hints | In step 2, right below the field and above the hints |
| Show a hint | A button in a colored message, "Reveal" in one place and "Open" in another | "Show" in step 2, with its price. It asks before points are lost |
| Language | In the bar and again in the menu | Only in the bar |
| Attack results, endpoints, network | Inside the box of the answer | Parts of their own, below the steps |
