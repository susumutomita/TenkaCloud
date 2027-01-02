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
   In the list of challenges it stands below the card's own button, and asks the same.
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
6. **A phone has its own layout.** One column and buttons of 44 px height. Every place of the menu is
   at the top, never behind a button, alone and in an event: in one row, or in two where the names
   need it. The menu goes away with the page, so it covers nothing.
7. **What just happened is in view.** An answer that was right or wrong, or keys that were issued,
   come into view by themselves. No part of a page scrolls on its own.
8. **Advice only where it holds.** "Start here" stands above something easy, never above what somebody
   searched for.
9. **The same bar everywhere.** Signing in and naming a team stand under the bar of all other pages.
10. **One word for one thing.** Points are 点 in Japanese, like in the texts of the challenges, and a
   challenge is solved (解いた), not cleared, completed or finished.

## Who is there, and what comes next

| Screen | Who, and what for | Seen first | The main action | Afterwards |
| --- | --- | --- | --- | --- |
| Play | One person who wants a challenge | The challenge to begin with | Play | The challenge |
| A challenge | A player, alone or in a team | What happened, and the first step | Open the environment, then check the answer | Solved |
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
                                   (1) Enter AWS, or Open environment
                                       [ Open SSO Credentials ]
                                       The region and the values that the text needs
                                   (2) Enter the value you found
                                       field  ( Check my answer )
                                       Hints with their price

What there is to learn, once it is solved
Stop the lab (a container only)
Stop this challenge (one's own run only)
```

The line with the way back and the clock stays below the bar, and the page goes under it. The story
of a challenge stands at the beginning of its instructions, so its summary is only on the cards, and
on a page that is still closed.

A wrong answer changes the score at once. The result of a run accounts for its points: what the
challenge was worth, and what wrong answers and hints took from it.

After the last answer the filled button is "Choose another challenge" in an event, and the lab
becomes quieter. One's own run turns into its result: that it is solved, the points, and the next
one. What there is to learn stays below.

When an event is over, the steps go, because nothing in them counts any more. The text, the score,
the answers that were right and the hints that were opened stay, under a word that answers are
closed.

Every other page of the event says so too: Home shows the final result and offers to read the
problems again, the list offers nothing to start, SSO Credentials says that AWS is closed, and the
clock only says that the event has ended.

The values of an environment stand in step 1, because that is where somebody uses them. Each says in
plain words what it is, and has the name that the text calls it by. Names with which TenkaCloud
itself finds the environment, such as its prefix and the role behind the button, are there only when
the text or an opened hint asks for them. How a challenge is scored is in its text. When points came
last stands beside the score, where they come by the minute.

The texts of the challenges name some headings and buttons, such as "Deployment outputs (details)",
"Access URLs" and "Start scoring". Keep these words, or change the texts first. "Deployment outputs
(details)" is only there where the text says so.

On a phone the right column follows the left one. A challenge with a terminal or an editor has one
column everywhere, because both need the width.

## The ways into AWS

An account in AWS has one entrance, the screen "SSO Credentials". It is in the menu, and step 1 of a
challenge leads to the entry of that challenge. A button that opened the console from the challenge
would hide that there are keys for commands as well.

```text
← Back to the problem                             Time left 00:41:10
SSO Credentials
There are two ways into AWS ...

AWS account · Region

AWS console                        Keys for the CLI
What it is for                     What they are for
[ Open AWS Console ]               ( Issue keys )
Pages that the text names
```

( Issue keys ) turns into the keys: first the button that copies all of them, then each value, then
how to use them in a terminal, and last how to issue new ones or close them.

Both ways are always there. One that a challenge does not have says so, and why. Keys are issued
only when somebody asks for them, and their secret parts stay covered until somebody uncovers them.
From the menu of an event the same screen shows every challenge in a cloud, each under its name.

A page of the AWS console that a challenge names, such as CloudShell, stands below the button for the
console, because it opens with the same rights. A challenge that is played on its own web page, in a
container or in a terminal is not entered through AWS, so its step 1 has its own button.

A server in AWS is entered as on AWS: from the console, with Session Manager in EC2. The page of the
challenge has no terminal for it, because a shell beside the text does not tell whose it is. Only the
smaller Simulator, whose console opens no server, still needs one there.

## What happens without anybody pressing anything

Everything renews itself: a run of one's own every 10 seconds, an event every 30, unless somebody
switches "Auto refresh" off. When services of a challenge stop answering, every page says so with a
message, because whoever works in the console or reads another page sees no score. The message turns
into "back" after the next check that finds all of them, and somebody can close it at any time.

### The actions of a challenge

| Action | Before | Now |
| --- | --- | --- |
| Back to the list | A button beside the title, or in a row with the clock | A line of text above the title, the same in an event |
| Clean up | A button beside the title of an event started from Play | Removed there. It is "End", last on the page, after a question |
| End | A plain button beside the clock | Last on the page, after a question |
| Open AWS Console | Above a box about the problem, in the bar of an event, and beside some addresses | Only on "SSO Credentials". Step 1 has a filled button that leads there |
| Go to the challenge | A filled button that only scrolled down | Removed |
| Open the page of a challenge | Once as the main button and once more in a list | Only in step 1 |
| Start or resume a container | In a box with the details | In step 1 |
| Stop a container | Beside starting it | At the end of the page, under its own heading |
| Copy a value of the environment | None: it had to be selected by hand | Beside each value that is typed, in step 1 |
| Check my answer | "Submit flag", at the right edge, below the hints | In step 2, right below the field and above the hints |
| Show a hint | A button in a colored message, "Reveal" in one place and "Open" in another | "Show" in step 2, with its price. It asks before points are lost |
| Refresh | In the bar, and twice more on the home and the score screens | Only in the bar, for everything on the screen |
| Language | In the bar and again in the menu | Only in the bar |
| Attack results, endpoints, network | Inside the box of the answer | Parts of their own, below the steps |
