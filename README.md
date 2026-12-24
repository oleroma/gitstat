<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./media/logo_light.svg">
    <source media="(prefers-color-scheme: light)" srcset="./media/logo_dark.svg">
    <!-- The fallback image for older browsers -->
    <img alt="gitstat" src="./media/logo_light.svg" width="200">
  </picture>
  <br>
</h1>

# gitstat

A Windows tray app that watches every git repo in one folder, down to a few
levels below it (a whole development drive works too), and shows at a glance
whether they're in sync with their remotes. It's built with
[GPUI](https://www.gpui.rs/), the UI framework from Zed Industries.

- **Green ✓**: every repo is current.
- **Red with a number**: that many repos are unsynced.
- **Gray …**: the first check is still running.

**Settings ▸ Icon and badge ▸ Number on the icon and badge** picks what the number counts: unsynced repos
(the default), repos with uncommitted changes, repos to push, repos to pull,
open pull requests, pull requests needing you (a review asked of you, failing
checks, conflicts or requested changes), or reviews asked of you. The colour
still follows sync: red while any repo is unsynced, green with the number
once all are current, and the ✓ when that number is 0 too. The tooltip says
what the number counts.

**Settings ▸ Status views ▸ Sort repos by** sets the order of the repos, the same in the
panel and the big view: name (the default), status (worst first), last
commit on any branch, last worked on (where HEAD last moved, from the
reflog), last pull request activity, most open pull requests (the ones
needing you count first), or most hanging branches. The panel keeps the
unsynced repos above the synced ones and sorts within each group; the
GitHub-only repos stay at the end, sorted the same way.

The icon is drawn at the exact size the notification area uses at your
display scale, with smooth edges and Segoe UI digits, so it stays crisp at
125%, 150% and 200%. Above 99 it shows `99+`.

A repo counts as unsynced if it is ahead, behind, diverged, has uncommitted
changes, has no upstream branch, its fetch failed, a rebase, merge,
cherry-pick, revert or bisect is half done, or another of its local branches
has commits no remote has (ahead of its upstream, or never pushed; a branch
whose upstream was deleted, as after a merged pull request, doesn't count).
Status texts are `⬆2`, `⬇1`, `diverged`, `dirty`, `no upstream`,
`detached at 1a2b3c4`, `rebasing 3/7`, `merging`, `cherry-picking`,
`reverting`, `bisecting`, `wip unpushed` or `3 branches unpushed`,
`✓ current`, or the error. Stashes are shown (`2 stashed`) but don't make a
repo unsynced. Hover a repo for the details: the unpushed branches by name,
and the last lines git printed when a fetch failed.

gitstat only fetches. It never pulls, merges or pushes.

## Using it

**Left-click** the tray icon to open the **status panel**, a flyout next to
the taskbar. Unsynced repos come first, worst first; the synced ones are
folded into one "✓ N synced" row that expands on click. A repo that needs
something has an edge in its status colour, and the header sums them up: a
thin bar and counts of synced (✓), local-work (●) and needs-a-look (!)
repos. A row being checked has a thin line at its right edge. Double-click a
repo's name to open its row into its chronology, and
again to close it; right-click it for its menu. ↻ fetches every repo now, ⧉
turns the panel into the status window and ⚙ opens the settings. The panel
closes when you click elsewhere, press Esc or click the tray icon again.

Under the health bar runs **the last 24 hours**: a bar for each quarter of an
hour, agents' commits in blue and yours in grey, a thin line where you last
looked, and how many commits came in over the last hour. Rest the mouse on a
bar for its repos, or click it to glide every tree to that time. Beside the
panel's summary stands how much [in flight](#in-flight) needs you and how
much is being worked on; a click glides to that list.

After 15 minutes away, a line under the header says what came in **since you
looked**: commits, branches, merges and failures. Click it for a row per repo;
a click on one glides its tree to the oldest commit you haven't seen, opening
a folded section for as long as you look. Esc or another click folds the line.
Right after gitstat starts, the line glides in once the first fetches are
done, if there is news. In the trees, commits you haven't seen have a **halo**
around their dot until you rest the mouse on them. Right-click the line, or the strip of the last 24
hours, to copy that work as Markdown: a heading per repo and a line per piece
of work. The menu says so when the work kept starts later than that. Both are in the window too.

**Double-click** the tray icon to open the **status window**, a normal window
with every repo and a **Refresh now** button. Opening it from the panel
turns the panel into it (**Settings ▸ Status views ▸ Flip animation**, at
the **Flip speed** picked there; **Very slow** takes 5 seconds, for looking
at each frame). Closing or minimising it turns it back into the panel.

**Type** in the panel or the window to filter the repos: only those whose
name or branch holds what you typed are listed, with every section open.
Backspace takes a letter off, Enter opens the first repo listed, and Esc
clears the filter (a second Esc closes).

In the panel, **↑** and **↓** mark a row, **→** opens it into its chronology
and **←** closes that, and Enter opens the marked repo.

**Right-click** a repo, in the panel or the window, for its menu: **Open
folder**, **Open terminal here** (Windows Terminal, or PowerShell without
it), **Open in VS Code** (when `code` is on the `PATH`), **Open on GitHub**,
**Open session** (when the commit checked out links to the agent session that
made it; a commit's card has the link too),
**Copy branch name**, **Copy path**, **Fetch now** (also the way to retry a
failed fetch) and **Hide this repo**, which adds it to `ignore`. A GitHub
repo with no clone here offers only its page and hiding.

In the window each repo is a column. Its header shows the name and checkout,
then one row that sums the repo up: a small bar and coloured counts of its
branches (local and remote copies of a branch count once, the default branch
not at all), its worktrees and how long ago the last merge was. Purple
branches are **merged** into the default branch, by git or through a merged
GitHub pull request, which also catches squash merges. Green ones are **in
review**, with an open or draft pull request. Amber ones are **hanging**: not
merged and with no open pull request, so work that didn't make it or hasn't
yet. Click the row to open the details, which list the hanging and in-review
branches by name with their age, the worktrees and the last merge; click
again to fold them.

Click a column's header to show the repo's **health** in place of its
commits: its pull requests, its branches by fate, a 30-day activity chart and
its sync state.

Below the header runs the repo's history, newest at the top. The wheel
over it scrolls it; anywhere else in the window, column headers included, the
wheel scrolls the table sideways. Pressing and dragging pans the table
sideways, up and down or diagonally; let go while moving, it carries on until
the next press. A double-click on the health bar takes
every column back to its top. With
**Settings ▸ Status views ▸ Scroll columns together** (on by default) every column scrolls with it, row
for row like the panel's strips, and thin lines between the rows line them
up across the table; a column with fewer commits stops at its last.

**Click a row** to open it across the table: each commit in it shows its card
with the commit's whole message (long cards are capped; Ctrl+wheel scrolls
them), and the tree's lines stretch to fit. A double-click on a row goes to
the top without closing the row. **Ctrl+click** a commit to open that one
whole in its own column until the next row opens; in an open row, Ctrl+click
shows that cell whole until the next click.

**The clock button** in the top bar lays the table out in **time**: a time
ruler slides out at the window's left, and every column's commits glide
from their rows to where their times are on it, newest at the top, so
commits made at the same time line up across the table (time runs on
evenly, gaps and all). Faint lines run across the columns at each day,
month or year. The wheel on a column, or a drag, moves every column
through time together; Ctrl+wheel on a column, or the wheel on the
ruler, zooms about the mouse, down to a second a row. Commits too close
together overlap, the newest on top, until you zoom in. At the ruler's
top, two button pairs: **time** and **side by side** switch, as on the
panel's chronology, and **▲ newest** and **▼ oldest** glide to either end. The window opens in time, side by side, a month a row, with
the newest month already open into its days. Side by side, each row is one interval (each commit, an
hour, a day, a month or a year) and each column shows a stack there:
a card of fixed height with its newest commit's line, how many it holds
("40+" while older history is still loading) and that commit's card,
with plates under it for the rest. Cards keep their size: each line is
cut off with "…", and the wheel only scrolls the view. Ctrl+wheel on a
stack flips through it. A right click on a stack (or, in rows or in
time, on a commit) opens its commit whole over the column: its whole
message, its change as blocks, and each file it changed with its lines
as a bar, read on with the wheel. Ctrl+wheel there still flips the stack,
and another right click closes it. The ruler has a lane for each level, the
coarsest outermost: a row that opens is a dot on its level's lane, lit
under the mouse, and opened, it stretches into a pill down its lane beside
the rows it opened into, whose dots, darker, lie on the next lane in.
Single commits have no dot: they open only whole, with a right click. A click on a
row's words on the ruler, or on a stack, opens it into the stacks
under it: a year into months, a month into days, a day into hours, an
hour into minutes, a minute into its commits. Levels change on a double click, as a row opens into its
tree: a double click on a stack (or a ruler's words) opens it, a press on
an open row's pill on the ruler (a button, lit under the mouse) folds it
back into its dot. A stack opens
around the commit on its top: the finer stack holding it takes its place,
with that commit still on top and its card glowing a moment, and the rest
glide out around it; that commit doesn't move at all. A double click on a
single commit folds the row holding it back onto it, and the next double
click opens it again. Closing a level (on
the ruler, or **Esc**, which closes the last level opened, one a press)
folds it back onto the commit it was opened around, again on top and held
in place. In the window, Esc first closes a commit opened whole. Weeks don't nest. Its rows take its place between
its neighbours, with no gap, under a bar on the ruler with its name at
their head; a click on the bar or the name closes it. Side by side the
wheel (with Ctrl too, on the ruler) only scrolls; levels open and close
on the ruler. Zooming is the timeline's. In time, a click on a row opens that commit's
card over the rows under it. The panel's chronology opens side by side, a
month a slot (the newest open into its days), where the wheel only scrolls, and nests the same way. Each slot's card is a deck: its
picked commit open in a frame of fixed height (the wheel reads on down a
long one), three newer commits' lines over it and three older under it,
fading away from it. Ctrl+wheel flips the deck, and a click on a line picks
that commit. A right click on a deck opens its commit whole in its place, down to the strip's foot,
as in the window. A click on the deck, or on the slot's words on the ruler,
opens the slot into the slots under it, which take its place side by side,
with no gap, between its neighbours. The ruler has a lane for each level, the
coarsest on top, and grows a lane for each level opened. Every slot is a
pill on its lane holding its name, right over its stack, down to each
commit under a minute, whose pill gives the second it was made: a press on
one that opens opens it,
and opened it stretches over the slots it opened into, whose pills lie on
the lane under it; a press on it folds it back. A press on a pill with
nothing under it (a single commit, or a slot that doesn't open) folds the
slot holding it back onto that commit, as a double click on a single
commit's card does. Pills light under the
mouse, and the finer the level, the darker its pills, a year's lightest.
A tree scrolls back only until its first commit reaches the strip's left
end. Scrolling every strip at once (Shift+wheel), or panning the ruler,
past a tree's first commit greys that tree out: it has nothing older, and
no longer lines up with the others. Beside the ruler, by each lane, a button (**Ye**, **Mo**, **Da**, **Ho**,
**Mi**) opens every slot on that lane at once, and again folds them all;
beside them, **⇤ oldest** and **newest ⇥** glide the ruler to
either end of the timeline, the oldest end loading history as it goes;
under them, how many commits are in view. Side by side, a slot's dots on the tree spread evenly over its
card's width, newest at the right, and the dot whose card shows is ringed.
A slot or row holding a single commit doesn't open. A double click on a
commit's dot in a row's tree, open or not, opens the row and every slot
holding that commit, down to the level where it is alone, with it on top,
lit, under the mouse. The button
again glides the rows back. Closing the window turns the table back into rows before the flip,
and opening it turns it into time again after.

### Categories

The panel and the window sort the cloned repos into **categories**, each
with its label, colour and a collapse bar that counts what its repos have to
do. Out of the box there are two: "need you" (the unsynced repos) and
"synced" (the rest). **Settings ▸ Categories** adds, removes and reorders
them. A category picks repos by filters (unsynced, synced, uncommitted
changes, to push, to pull, no upstream, erroring, off the default branch,
stashes, open pull requests, pull requests needing you, reviews asked of you,
active lately, quiet for a while), matching any or all of them; one with no
filter takes every repo left. Each repo is in the first category that picks
it, top to bottom. Per category, switches show it in the panel, the big
window and the floating view, and it can keep its own order, optionally
turned round so the latest is at the bottom. The badge's number can count a
category.

A repo's name is its path below `path`, such as `dev\gitstat`, and lists
everywhere sort by it.

**Right-click** the tray icon for the menu:

- the summary and every repo (click one to open its folder)
- **Open status panel**, **Open status window**
- **Refresh now**
- **Settings…**, which opens the settings window: General (start with
  Windows, the folders to watch, folder depth, watching for changes, how
  often to fetch), Status views, Icon and badge (notifications, the corner
  badge, the number on the icon), Categories, Folder icons, GitHub and
  Diagnostics
- **Quit**

With the panel turned off, a left-click opens the window instead; with both
off, a left-click shows the menu. The right-click menu is always there.

### Notifications

**Settings ▸ Icon and badge ▸ Notifications** can have Windows tell you when
a pull request in your repos asks for your review, when one is opened, when
an open pull request's checks fail, when one has gone quiet with its checks
passed and is ready for you, when a fetch finds a repo behind its
remote, when a fetch brings in a branch that wasn't there, or when it brings
in new commits on any remote branch (with their count; your own pushes
don't count). Each is off until you turn it on. They come from the tray icon, several changes
at once as one notification, and Windows holds them back in Do not disturb.
Starting gitstat says nothing about what was already so.

### Corner badge

**Settings ▸ Icon and badge ▸ Show the corner badge** puts a small always-on-top circle in a corner of
the primary monitor's work area, showing the unsynced count (or ✓, ! for a
problem, … while checking). Clicking it opens the panel (or the window, if the
panel is off). It never takes focus, clicks outside the circle go to the
window underneath, and it follows resolution, DPI and taskbar changes within
about 2 seconds.

**Drag it** with the left mouse button to put it anywhere on the primary
monitor; a press that doesn't move is still a click. gitstat remembers the
spot as the nearest corner plus the distance from that corner's edges
(`overlay.corner`, `overlay.offset_x`, `overlay.offset_y`), so the badge keeps
its place relative to that corner when the resolution or the taskbar changes.
Picking a **Corner** in the settings puts it back `margin` from the edges. By default it hides while a fullscreen app or a presentation
is running; it can also hide while everything is synced.

**Right-click it** and it grows into a small floating view that stays on top
like the badge: a row per repo, its tree and its icon, with the words in
tooltips. It lists the repos you pin (**Pin to the floating view** in a repo's
right-click menu in the panel) and the ones you worked on in the last few
days. Click a repo's icon for its GitHub page, right-click it for its folder,
drag it to put the row somewhere else, and middle-click it to take the repo
out of the view (it asks first). After a change an undo button shows on its
own small plate under the view for a few seconds. The wheel over a tree
scrolls that tree through time, and resting the mouse on a commit's dot
shows its card, as in the panel. Drag the view by any empty spot, and drag its
free side edge to make it wider or narrower; a right click anywhere else on it
turns it back into the badge. **Settings ▸ Icon and badge ▸ Floating view**
has its corners, how see-through it is, how many days count as lately, its
health bar and pull request marks, and its commit cards.

### Folder icons in Explorer

**Settings ▸ Folder icons** gives each repo folder an icon that
shows its status (✓ synced, ⬆ ahead, ⬇ behind, ⬆⬇ diverged, ● dirty, – no
upstream, ! error) and a tooltip such as `gitstat: ⬆2, uncommitted changes`.
gitstat asks before turning it on.

What it changes in each repo folder:

- writes a hidden, system `desktop.ini` with `IconResource` and `InfoTip`
  pointing at icons in `%LOCALAPPDATA%\gitstat\icons`;
- sets the folder's read-only (or system) attribute, which is how Windows
  turns on custom folder icons;
- adds two lines to the repo's `.git/info/exclude`, `# gitstat folder icon`
  and `/desktop.ini`, so `git status` stays clean. These lines stay after the
  icons are removed; they are harmless.

It skips folders on network or removable drives, folders inside OneDrive,
repos that track a `desktop.ini`, and folders that already have a
`desktop.ini` of their own, which is never touched. The panel's footer shows
how many folders were skipped. The icon replaces the folder icon rather than
adding a small overlay, and icons don't update while gitstat isn't running.

To undo: untick the option, or quit gitstat and run
`gitstat --remove-folder-icons`, which also turns the option off in
config.json. Either restores every folder gitstat changed, from the list it
keeps in `%LOCALAPPDATA%\gitstat\folder-icons.json`.

The icons show in Explorer in every view and in the Files app. File Pilot is
**unverified**: it uses the shell's icons, so it should show them, possibly
only after F5.

#### Repo icons

The **Repo icon** style (`"folder_icon_mode": "repo-svg"`)
shows a repo's own picture instead, for every repo that has a
`.gitstat/icon.svg` (that exact name; any case on Windows). Repos without
one keep the status folder. The picture takes one of three colours:

- **green**: synced;
- **amber**: work that is only local: uncommitted changes, unpushed commits,
  or no upstream;
- **red**: needs you: behind, diverged, or an error.

The same picture, in the same colour, sits beside the repo's name in the
status panel and the window, whatever the folder icon style.

Every fill or stroke that is `currentColor` gets that colour, and every other
colour stays as drawn. A file that never mentions `currentColor` is drawn as
a silhouette instead: its shape, all in that colour. For example, this
icon.svg is a coloured disc with a white check mark:

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">
  <circle cx="8" cy="8" r="8" fill="currentColor"/>
  <path d="M4 8.5l2.5 2.5L12 5.5" fill="none" stroke="#fff" stroke-width="2"/>
</svg>
```

The picture is scaled to fill the icon square, keeping its proportions,
centred. gitstat draws it into `%LOCALAPPDATA%\gitstat\icons` (never into
the repo) whenever the file, the repo's colour or the style changes; saving
the file updates the folder within a second or so, and each sweep has
another look too. Old drawings are deleted once no folder uses them.

The file comes from the repo, so gitstat treats it with care: files over
1 MiB, links, DTD entities, deep nesting, filters, references that loop and
more than 10,000 shapes are refused, counting every copy that `<use>`,
patterns, gradients, clip paths, masks and markers make. Nothing it refers
to is loaded (other files, web addresses, embedded images, fonts: text isn't
drawn), and like any viewer gitstat shows only what is inside the `viewBox`.
If the file can't be used, the folder shows the status icon and the panel
counts it as skipped until the file changes. If it can't be read, or takes
more than 10 seconds to draw, gitstat tries again on a later check.

### In flight

At the bottom of the panel, and under the columns in the window, gitstat
lists the work under way in every repo: each open pull request, and each
branch without one that isn't merged and had a commit in the last two weeks.
What needs you comes first, by the longest wait, with an edge in its colour:
your review, failed checks, conflicts and changes asked (red or amber), and
pull requests that have gone quiet with their checks passed (green,
"ready"). Then what is being worked on, and what is quiet. After eight rows
the rest folds under a line such as "2 more · 9 older"; older is what had no
commit for three days, or what you set aside. A click on the heading folds
the list. As things change, rows glide to their new places, but not while the
mouse is over the list: they keep their order until it leaves.

Each row shows its repo, its title (or branch), how it stands and for how
long. While checks run, its dot is a **ring** that fills as they finish, with
how many are done and about how long is left. The name of a failed check
opens its page. **⇄** and a branch name says that merging the two branches
would conflict: gitstat tries the merge in a folder of its own and changes
nothing in the repo. Rest the mouse on a row for its number, branch, author,
review and checks, what it clashes with and in which files, how far it is
behind the default branch, and what is worth a look, such as removed tests or
changed CI. The clashing branches of one repo are also listed in its health
view.

Click a row to open its pull request, or without one to show its newest
commit in the tree. Right-click it for **Open pull request**, **Open
session** (the agent session its commits link to), **Open folder** (where the
branch is checked out), **Copy branch name** and **Set aside until it
changes**.

A repo whose default branch fails its checks says `main failing` in red
beside its name, with since when and which check in the tooltip.

**Settings ▸ GitHub ▸ Pull requests** (`"github_prs": true`, on by default)
is what reads the pull requests and checks; without it the list has branches
only.

gitstat reads them through the [GitHub CLI](https://cli.github.com/), so
`gh` must be on the `PATH` and signed in (`gh auth login`); gitstat stores no
token. It asks again every `interval_minutes` and on the refresh button, in
one GraphQL query per 20 repos. Like everything in gitstat this only reads:
nothing on GitHub or in the repos is ever changed.

### GitHub repos not cloned here

**Settings ▸ GitHub ▸ Repos not cloned here** (`"github_repos": true`, on by
default) adds every repo of the account `gh` is signed in to, and of its
organisations, that has no clone under the watched folders (archived repos are
left out; a clone counts when its `origin` points at the repo). They come
after the cloned repos: in the panel behind a "◌ N on GitHub only" row that
folds like the synced one, in the window as the last columns. Their trees
come from GitHub: the 30 most recently committed branches, 100 commits back
from each, read again when the repo is pushed to. Being remote only, they
have no dirty, unpushed or worktree marks, and never count as unsynced.
Clicking one opens it on GitHub.

The list is one more read-only GraphQL query per 100 repos every
`interval_minutes`, plus one per repo for its tree when it is first shown or
pushed to. gitstat never clones anything.

## Which repos

gitstat looks in `path` and up to `depth` folder levels below it (3 by
default; 1 is just the direct subfolders). A folder holding `.git` is a repo,
and gitstat doesn't look inside it, so nested repos and submodules aren't
listed separately. If `path` is itself a repo, it is the only one.

It never looks inside folders named `node_modules`, `target`, `build`,
`dist`, `out`, `venv`, `__pycache__`, `vendor`, `bin` or `obj`, folders whose
name starts with `.`, `$Recycle.Bin` and `System Volume Information`, hidden
or system folders, symlinks, junctions and other reparse points such as
OneDrive or other cloud-synced folders, or folders it can't read. (A folder
with one of those names, or of those kinds, that holds `.git` is still a
repo, so repos directly inside `path` are found even under OneDrive; repos in
a group folder below it are not.) A link straight to a repo is listed, unless
the repo itself is found too.

Repos named in `ignore` are left out altogether: never checked, fetched or
listed. **Hide this repo** in a repo's right-click menu adds its name. A
pattern is a name as gitstat shows it, such as `dev\gitstat\build\src`, or
`owner/name` for a GitHub repo with no clone here; `*` stands for any run of
characters (`*\build\src` hides every `build\src` worktree), `/` and `\`
are the same, and case doesn't matter.

It stops after looking at 50,000 folders or finding 500 repos. The menu and
the panel then show the count with a `+` (for example `500+ repos`), and the
panel's footer says which limit was hit; lower `depth` or point `path` at a
smaller folder. While the list is cut short, only the sweeps (and a removed
repo) make gitstat look again: new folders can't bring in more repos.

## How status stays current

**Local changes** (an edit, a commit, a checkout, a push, a new or removed
repo) are picked up from file-system events, usually within a second of the
last write. gitstat ignores what git ignores (so `cargo build` or
`npm install` churn costs nothing after the first check), and outside the
repos it only notices folders appearing or going within `depth` levels, so
the rest of a watched drive costs next to nothing. The search for new repos
runs in the background, within about 5 seconds of a folder change even while
the disk stays busy, and is spaced out so that on a big folder it is never
searching more than a tenth of the time. A commit or a moved branch is looked
at about a quarter of a second later, whatever else is being written or
fetched. It waits at least 2 seconds before it checks the same repo's files
again, and after a commit a few times as long as the last check took, and
doesn't wake up at all while nothing changes. Its own `git status` runs with `GIT_OPTIONAL_LOCKS=0`, so it
never rewrites `.git/index` or collides with your `index.lock`.

**Remote changes** can't be seen locally, so every `interval_minutes` gitstat
runs `git fetch --all --prune` in each repo (about 15 seconds after the PC
wakes from sleep, on **Refresh now**, and with a 1, 2, then 5 minute backoff
while a fetch keeps failing). Each sweep also rechecks local state, which
covers network drives and `\\wsl$`, where events are unreliable.

While **GitHub pull requests** is on, the same poll reads when GitHub last
saw a push to each repo whose `origin` is on GitHub. A sweep then fetches
only the repos pushed to since their last fetch, and gives the others a
local check; a repo the poll finds newly pushed to is fetched right away,
without waiting for the sweep. Every sixth sweep, the first one and
**Refresh now** still fetch every repo, which also covers other remotes
and deleted branches.

Worktrees of one repo share a fetch. When gitstat starts, what each repo's own
files say shows first, with *checking…* beside it until the fetches are in.

**At startup** the last run's state shows at once: every repo with its status,
its tree and its pull requests, and the GitHub repos not cloned here. The icon
and the badge say *checking…* until every repo has been looked at, each repo is
replaced as its own check comes in, and what changed while gitstat was off
sends no notifications. A tree whose branches haven't moved is kept rather than
read again. The state is saved at most once a minute while things change, and
on quit, in `%LOCALAPPDATA%\gitstat\snapshot.jsonl`. It holds the newest 300
commits' messages of each repo and the pull requests' titles, 8 MB at most (the
repos lowest in the panel then go without their trees), and leaves out hidden
repos and what is turned off in the settings. Without the file, or with other
folders in the config, the repos found are listed as *checking…* until their
check is in.

If the watch fails, the panel's footer says *Polling* and gitstat checks every
repo once a minute until it can watch again. Untick **Watch for changes** (or
set `"watch": false`) to check on the interval only, as before v0.3.

## Install

git must be on your `PATH` (Git for Windows puts it there).

Every build is published as a pre-release on its `build/<n>` tag, and the
newest build of `main` as the **Development build** release; its
`gitstat.exe` runs from any folder of its own. The first time, it writes
`config.json` next to itself; tick **Start with Windows** in the settings
to have it start on every login. To build it yourself, see
[Build from source](#build-from-source).

Each build on the PC installs itself to `%LOCALAPPDATA%\Programs\gitstat`
with a **gitstat** shortcut in the Start menu. The install never stops or
starts gitstat: it leaves the new build next to the installed one as
`gitstat.exe.new`. A running gitstat notices it within a few seconds, swaps
it in and restarts itself; one that isn't running switches at its next start.
A gitstat running from anywhere else, such as `build\gitstat.exe`, is handed
`gitstat.exe.handover` next to its exe: it starts the installed build and
quits, so the installed one takes over. Starting gitstat while one already
runs asks whether to restart it: **Yes** quits the running one and goes on
with the new start, so an older gitstat that doesn't hand over can be
replaced from the Start menu in one step.
The replaced exe is kept as `gitstat.exe.old` until the new gitstat removes
it. `config.json` there is kept between installs; the first install copies
`build\config.json`. If **Start with Windows** is on, it is pointed at the
installed exe.

## Configure

`config.json` lives next to `gitstat.exe`. Every key is optional, and a file
from an older version keeps working:

```json
{
  "path": "D:/dev",
  "more_paths": [],
  "depth": 3,
  "interval_minutes": 5.0,
  "watch": true,
  "panel": true,
  "window": true,
  "overlay": {
    "enabled": false,
    "corner": "bottom-right",
    "size": 44,
    "margin": 16,
    "hide_when_synced": false,
    "hide_in_fullscreen": true,
    "grown": false
  },
  "float": {
    "pinned": [],
    "hidden": [],
    "order": [],
    "recent_days": 3.0,
    "width": 220,
    "opacity": 1.0,
    "health": true,
    "prs": true
  },
  "folder_icons": false,
  "folder_icon_mode": "status",
  "github_prs": true,
  "github_repos": true,
  "repo_click": "folder",
  "badge_number": "unsynced",
  "sort": "name",
  "scroll_together": true,
  "flip_animation": true,
  "flip_ms": 560,
  "panel_slide_ms": 150,
  "ignore": [],
  "notify": {
    "review_requested": false,
    "new_pr": false,
    "checks_failed": false,
    "behind": false,
    "new_branch": false,
    "new_commits": false,
    "ready": false
  }
}
```

| key | default | meaning |
|---|---|---|
| `path` | the folder above gitstat's own | The folder your repos are in, at any level down to `depth`; a whole drive such as `D:/` works. `~` and variables like `%USERPROFILE%` are expanded. Use forward slashes or doubled backslashes. |
| `more_paths` | `[]` | More folders to watch besides `path`, each down to `depth`, such as `["E:/work", "~/src"]`. A folder inside or around one already listed is skipped. With more than one folder, repo names start with their folder's name (`dev\gitstat`, `work\api`). |
| `depth` | 3 | How many folder levels below `path` to look for repos, 1 to 8. 1 is only `path`'s direct subfolders, which is all earlier versions looked at: set it to keep an older config's repo list as it was, with two exceptions. A `path` that is itself a repo now shows only that repo, not the repos inside it, and a link to a repo that is listed anyway is dropped. See [Which repos](#which-repos). |
| `interval_minutes` | 5 | How often to fetch, 1 to 1440. |
| `watch` | true | Pick up local changes from file-system events. false checks on the interval only. |
| `panel` | true | A tray left-click (and a badge click) opens the status panel. |
| `window` | true | The status window is available from the menu, a double-click and the panel's ⧉ button. |
| `scroll_together` | true | **Settings ▸ Status views ▸ Scroll columns together**: every column of the big view scrolls with the one under the mouse, with thin lines between the rows. Off, each column scrolls on its own. |
| `overlay.enabled` | false | Show the corner badge. |
| `overlay.corner` | `bottom-right` | `top-left`, `top-right`, `bottom-left` or `bottom-right`. |
| `overlay.offset_x`, `overlay.offset_y` | unset | Where the badge was dragged to: px at 100% scale from the left or right, and the top or bottom, edge of the corner. Unset is `margin`. Written by dragging, removed by picking a corner from the menu. |
| `overlay.size` | 44 | Diameter in px at 100% scale, 24 to 128. |
| `overlay.margin` | 16 | Distance from the screen edges in px at 100% scale, 0 to 200, unless the badge was dragged. |
| `overlay.hide_when_synced` | false | Hide the badge while every repo is synced. |
| `overlay.hide_in_fullscreen` | true | Hide the badge while a fullscreen app or a presentation runs. |
| `overlay.radius` | unset | **Settings ▸ Icon and badge ▸ Corners**: the radius of the badge's and the floating view's corners in px at 100% scale. Unset is half the size: a disc. |
| `overlay.grown` | false | The badge is grown into the floating view. A right click on either turns it into the other. |
| `float.pinned` | `[]` | The repos pinned to the floating view, by name, from a repo's right-click menu. |
| `float.hidden` | `[]` | Repos taken out of the floating view (middle-click). Each stays out until something new happens in it after `float.taken_out` says it went; pinning one brings it back. |
| `float.taken_out` | `{}` | When each repo was taken out, Unix seconds, by name. |
| `float.order` | `[]` | The order the view's rows were dragged into; repos not named here follow. |
| `float.recent_days` | 3 | Repos something new happened in within this many days are listed after the pinned ones. 0 lists the pinned ones alone. |
| `float.on_commit`, `float.on_branch`, `float.on_pr`, `float.on_changes` | true | What counts as something new: a commit on any branch or a checkout, a new branch (made or fetched), a new pull request, files starting to change. |
| `float.events` | `{}` | When a new branch, pull request or change last came in each repo, by name, kept by gitstat. |
| `float.width` | 220 | The view's width in px at 100% scale, 120 to 1600. Drag its free side edge to change it. |
| `float.opacity` | 1.0 | How solid the view's background is, 0.2 to 1. |
| `float.health` | true | The bar of green, amber and red repos along the view's top. |
| `float.prs` | true | A mark per open pull request along the view's bottom. |
| `float.cards` | true | A commit's card when the mouse rests on its dot in the floating view. |
| `folder_icons` | false | Status icons on the repo folders, see above. Setting it by hand skips the confirmation. |
| `folder_icon_mode` | `status` | `status` for the status folders, `repo-svg` for each repo's own `.gitstat/icon.svg` where it has one, see [Repo icons](#repo-icons). Only matters while `folder_icons` is on. |
| `github_prs` | true | **Settings ▸ GitHub ▸ Pull requests**: open pull requests in the panel and big mode, read through `gh`, see [In flight](#in-flight). Also lets a sweep skip fetching repos with no new push, see [How status stays current](#how-status-stays-current). |
| `github_repos` | true | **Settings ▸ GitHub ▸ Repos not cloned here**: the signed-in account's GitHub repos with no clone under `path`, read through `gh`, see [GitHub repos not cloned here](#github-repos-not-cloned-here). |
| `badge_number` | `unsynced` | **Settings ▸ Icon and badge ▸ Number on the icon and badge**: what the number on the tray icon and the badge counts. `unsynced`, `dirty`, `ahead`, `behind`, `pull-requests`, `pull-requests-for-you`, `review-requests` or `needs-you` (what is [in flight](#in-flight) and needs you). |
| `sort` | `name` | **Settings ▸ Status views ▸ Sort repos by**: the order of the repos in the panel and the big view. `name`, `status`, `last-commit`, `last-worked`, `last-pull-request`, `open-pull-requests` or `hanging-branches`. |
| `repo_click` | `folder` | **Settings ▸ Status views ▸ Clicking a repo opens**: what a click on a repo (its name in big mode, or in the menu) opens. `folder` for its folder, `github` for its GitHub page; a repo whose `origin` isn't on GitHub opens its folder either way. |
| `flip_animation` | true | **Settings ▸ Status views ▸ Flip animation**: opening the window from the panel turns the panel into it, and closing turns it back. |
| `flip_ms` | 560 | **Flip speed**: how long the flip takes, in ms. Fast 350, Normal 560, Slow 900, Very slow 5000 (for looking at each frame). |
| `panel_slide_ms` | 150 | **Panel slides in**: how long the panel takes to slide in from the taskbar, in ms; 0 shows it at once. Very slow is 1500. |
| `ignore` | `[]` | Repos to leave out entirely, by name, with `*` for any run of characters, see [Which repos](#which-repos). **Hide this repo** in a repo's right-click menu adds to it. |
| `notify.review_requested`, `notify.new_pr`, `notify.checks_failed`, `notify.behind`, `notify.new_branch`, `notify.new_commits`, `notify.ready` | false | **Settings ▸ Icon and badge ▸ Notifications**, see [Notifications](#notifications). |

Edits apply within about a second, without a restart. **Edit config.json** in
the panel's footer opens the file. The menu's toggles write the file too;
if it doesn't parse (say, an edit in progress), they leave it alone and the
change lasts until gitstat quits.

Fetches never prompt for credentials. A repo whose remote needs a password
shows `fetch failed`, so use SSH keys or Git Credential Manager for those.

## Command line

```
gitstat --once                  print every repo's status and exit
gitstat --once --no-fetch       same, without fetching first
gitstat --config FILE           use another config file
gitstat --remove-folder-icons   turn folder icons off, restore every folder that got one, and exit
```

`--once` exits with code 1 if any repo is unsynced. `--remove-folder-icons`
exits with code 1 if some folder couldn't be restored (it lists them, and they
stay on the list for the next try), and refuses to run while the tray app is
running. gitstat.exe is a windowed app, so run it from PowerShell as
`.\gitstat.exe --once | Out-Host` to have the terminal wait for its output
and set `$LASTEXITCODE`, or from cmd as `start /wait gitstat.exe --once`.

## Phone app

`android/` holds gitstat for Android, built with the PC app as
`gitstat-phone.apk` (the same version number). It reads only GitHub, with a
fine-grained token that can only read, kept encrypted on the phone; nothing
is cloned there. A repo's dot is red while some branch has commits that
aren't on the default branch yet, green when everything is merged, and grey
while the repo, or some of its branches, couldn't be read. A repo that can't
be read keeps showing what was read last.

- **The app** shows one repo per screen with its tree filling the width:
  swipe sideways for the next repo (red ones first) and scroll down through
  its history under its header, which stays in view. Tapping the header shows the repo's health in place of its
  tree, as on the PC: open pull requests, branches by fate, the last 30
  days' commits and how the default branch stands (tap again, or back, for
  the tree). Each commit's row shows the first line of its message;
  tap a row to open it to a fixed height, as on the PC: the rest of the
  message runs on in a card under it with its id, author, time, size and
  branches. Every open card is the same height, its details and links
  at the bottom in the same place on every row; nothing scrolls, a long
  message is cut with "…". A long hold opens it to its full height,
  and it folds back to the fixed height when you swipe to another repo;
  tap it again to close it. As on the PC's table, thin lines part the
  rows, a row opens across every repo (swipe to the next and the same row
  is open there), and every repo's tree scrolls together: each row is as
  tall as its tallest cell in any repo, so swiping across repos reads like
  one big table, as on the PC.
- **The rows view** (↔) shows a row per repo, like the PC's panel. Tap a
  strip to open it into its **chronology**: its dots glide to when their
  commits were made, on a time ruler at the top that every open row shares,
  and each commit's card hangs under the tree (cards too close together
  stack; a card's tap shows the stack's next commit, its count zooms in).
  ⤢ opens the stack as a deck over the list, the screen's full width:
  the picked commit in front with its card, the rest set back behind it,
  as on the PC. The open card stays in place with three commits above it
  and at least three below (a long one is cut there); tap it to see the
  commit on its own, whole (a tap anywhere but its buttons goes back). Drag up or down to flip through it, and swipe
  sideways to the row's next card, older to the left. The repo's name rides just past its
  newest commit. Drag sideways to pan, pinch to zoom about the
  point between your fingers, down to a second a card wide. The button
  above the ruler toggles the timeline and **side by side**, where each
  commit gets a slot of its own, or each hour, day, week, month or year
  one card (chosen beside the button; a pinch there goes finer or
  coarser). A tap on its tree closes the row.
- **Filter, hide, menu**: the box at the top of the rows view keeps only
  repos whose name or a branch holds what you type. Holding a repo's name
  (or its header in the vertical view) opens its menu: Open on GitHub, Copy
  branch name, Copy address, Hide this repo; ⋮ > Hidden repos… shows them
  again. Hidden repos stay out of the widget too. Each page's header sums the
  repo up as the PC's column header does: its branches merged, in review and
  not merged, each count in its colour.
- **History**: a tree starts with the last 60 commits of the default
  branch and 25 of each other branch; scrolling near its end, in either view,
  reads older history from where each branch stops, so the trees run on as
  the PC's do. A refresh keeps what was read.
- **Local repos**: ⋮ > Local repos… picks a folder of shared storage
  (`/storage/emulated/0/dev` at first; it needs file access: All files access from Android 11 on), and
  gitstat reads every git repo in it as the PC reads its own folder, with
  JGit: the same status text (`⬆2 ⬇1 diverged dirty`, `✓ current`, …) in the
  same colours, under each page's header and beside each row's name. A
  refresh fetches them first. A repo's menu clones it there with its whole
  history, and a cloned repo's tree is read from the clone, every commit at
  once, with the commits GitHub has that the clone doesn't yet; the widget keeps drawing what GitHub sent.
- **Refresh**: pulling down in the vertical view reads only the repo on
  screen; in the rows view it reads them all, as ↻ at the top does.
- **Pull requests**: under the rows, every open pull request (the
  phone has no branches in flight): those asking your review first, then those with
  failing checks, conflicts or changes asked for, drafts last. One from a fork says so. Each shows its
  repo, number, title, branch and author, and what stands in its way; a tap
  opens it on GitHub.
- **The widget** lists a row per repo, red ones first, each with its dot,
  name and tree as a strip, newest commit on the right, as in the tray,
  with no title over them.
  A tap on a row shows that repo's tree, vertical as in the app, a
  commit per row with the first line of its message; a commit's tap
  opens the whole message with its id, author, time and size, as in the
  app's vertical view. A tap on the repo's icon and name at the top
  shows its health, as the app's header does, and ‹ goes back a step.
- **In the background** it refreshes every 15 minutes while online and
  notifies, as the PC does, of what ⋮ > Notifications picks: a repo turning
  red (on by default), a pull request asking your review, one opened, one's
  checks failing, a new branch, or new commits on any branch (your own don't
  count). The first read after signing in tells nothing, and hidden repos never do.

## Build from source

You need [Rust](https://rustup.rs/) and the Visual Studio C++ build tools with
a Windows SDK. GPUI compiles its shaders with the SDK's `fxc.exe`.

Builds run on the PC in Git Bash, with `bash .agents/agent-build pc <branch>`
from `D:\dev\gitstat` ([How builds run on Windows](.agents/docs/building.md) explains the
steps every repo shares): it runs the tests, checks out and builds the branch
in the repo itself and puts the newest `gitstat.exe` in `build\` (ignored by git). The
last 4 builds stay in `build\builds\<version>-<commit>\`. The repo's own steps
are in `.agents/hooks/` (`quick-test`, `build`, `full-check`). To run a build,
put a `config.json` next to `build\gitstat.exe` whose `path` points at your
repos folder, since a new config defaults to the folder above the exe's
folder. Plain `cargo build --release` still works for a quick check.

`cargo test` runs the status detection, file-watching, layout, config and
folder-icon tests. They also run on Linux, where only `--once` is available.

## How it works

- `src/git.rs` finds the repos (a breadth-first walk down to `depth`) and
  runs `git fetch` and `git status --porcelain=v2 --branch` in each one, with
  no console windows and no optional locks. `src/repo_refs.rs` reads a repo's
  refs in one call for the check and its tree, and keeps what git worked out
  from them until they move; worktrees of one repo share it.
- `src/monitor.rs` is the scheduler thread: one recursive watch on the root
  ([notify](https://crates.io/crates/notify)), the fetch sweep, up to six
  fetches at a time, and four to eight checks that don't fetch beside them. `src/watch.rs` decides which events matter and debounces
  them.
- `src/snapshot.rs` keeps the last state on disk for the next start, with each
  tree as `src/repo_graph/saved.rs` takes it apart and puts it together again.
- `src/app.rs` is the GPUI app: startup, and one loop that handles tray,
  monitor and badge input in batches. It wakes only on input.
- `src/view.rs`, `src/panel.rs` and `src/overlay.rs` are the status window,
  the flyout panel and the corner badge; `src/layout.rs` and `src/win.rs`
  place them.
- `src/view/panel_scene.rs` and `src/view/window_scene.rs` draw the panel and
  the window from `src/scene/`, which says where each part goes;
  `src/view/flight.rs` is the in flight list, `src/view/day.rs` the last 24
  hours, `src/view/digest.rs` the line of what came in,
  `src/view/gliding.rs` moves the rows in flight, and
  `src/view/glance.rs` keeps what one look at gitstat shows.
- `src/fleet.rs` is the thread that works those out: it keeps a journal of
  every commit seen (`src/journal.rs`), builds the in flight list
  (`src/flight.rs`) and tries merges for clashes (`src/clash.rs`). The rules
  are in `core/`.
- `src/motion.rs` is how everything answers the mouse: one clock for each
  frame, the spring every wash, scroll and switch moves by, and (in
  `src/motion/`) the parts that draw them.
- `src/tray.rs` owns the notification-area icon and menu
  ([tray-icon](https://crates.io/crates/tray-icon)). `src/icon.rs` draws the
  tray and folder icons, anti-aliased at their exact pixel sizes (the tray's
  digits with [ab_glyph](https://crates.io/crates/ab_glyph) from Segoe UI,
  or a built-in stroke font without it), `src/repo_icon.rs` draws a repo's
  own `.gitstat/icon.svg` ([resvg](https://crates.io/crates/resvg), with no
  text, fonts or image loading), and `src/folder_icons.rs` applies and
  reverts the desktop.ini icons.
- `src/repo_menu.rs` has the right-click menus, run on a thread of its
  own; `src/notify.rs` works out and shows the notifications;
  `src/settings.rs` is the settings window.
- `core/` is the crate the PC and the phone share: the tree layout
  (`graph.rs`) and its commits and refs, the chronology's calendar, ruler
  ticks and column time layout (`chrono.rs`), status words (`status.rs`), repo
  health (`health.rs`), pull request news (`news.rs`) and how pull requests
  and commits are read from GitHub (`github.rs`). `phone.rs` and
  `phone_github.rs` (the phone's GitHub queries and their reading) are the
  phone's JSON way in, which `android/native` wraps for JNI
  (`gitstat.core.Native`); the PC sends its queries through `gh`
  (`src/github.rs`), the phone over HTTPS with its token. The
  phone's app builds that library with cargo-ndk (arm64), and its `:core`
  tests build it for the machine they run on.
- `spec/` holds the cases the PC and the phone must agree on (tree layout,
  status text), tested on both sides; see `spec/README.md`.
- `android/core` is the phone app's model, GitHub transport and clones
  (`GitHub.kt` sends the core's queries, `Tree.kt` lays trees out through the
  core, `Local.kt` reads clones with JGit); `android/app` is its screens, widget and background
  refresh.
- `src/config.rs` reads and writes `config.json`. `src/autostart.rs` adds or
  removes gitstat under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
