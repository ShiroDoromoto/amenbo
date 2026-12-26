# devtool

Amenbo's portable developer-support CLI — a single static Go binary (no runtime,
no venv) you can drop into any project regardless of its language.

On macOS it gives a task its own throwaway **dev GUI** — bundle, app-data and
all — so several implementation sessions can run in parallel without installing
over each other, and it stands up a **fake outside world** the dev GUI can be
verified against — including the failures the real one will not produce on
demand. It also raises the throwaway **macOS VM** that GUI is driven in — and
walks a pre-distribution screen road inside it — so verification takes a screen
that is not the one being worked on.

## Build

It is **optional**, and so is its toolchain: Amenbo builds, tests and ships
without Go, and nothing outside this directory depends on it. Build it only if
you want it.

```sh
make devtool        # installs to ~/.cargo/bin/devtool, to type by hand
# or: cd devtool && go build -o ~/.cargo/bin/devtool .
```

That copy is **for a person to type**, and it is one file for the whole machine.
The root makefile's own targets do not call it: they build `devtool/.bin/devtool`
from the checkout they are running in and call that, so what a build runs is the
tree in front of it rather than whoever installed last. Two checkouts each
installing their own is otherwise how a target comes to ask for a subcommand the
installed copy has not got — after the minutes it spent building.

## Model

The checkout a task is written in is a git worktree **outside the repo**, in a
sibling dir, cut by `amenbo worktree start`:

```
<repo>/../<repo-name>-worktrees/<id>/    git worktree checkout on task/<id>
```

devtool reads that layout and cuts none of it. Two tools, two jobs, and neither
reaching into the other's: **Amenbo** holds the backlog and the checkout, and
**devtool** holds the one piece of isolation it cannot give — a GUI bundle, which
is installed machine-wide and so cannot live in a checkout at all.

Outside-the-repo is what makes the checkout a **pure development environment**.
Two concerns are kept physically apart:

- **Project management** (status / comment / done) → the **prod `amenbo` binary,
  run from the MAIN repo**, against the real backlog.
- **Debug verification** (does my code work) → the worktree's **dev build**
  against a **throwaway store** (e.g. `make verify`), inside the worktree.

Because the worktree has no repo `.amenbo` in its ancestry, Amenbo commands run
there cannot reach the real backlog — they fall to an isolated/throwaway store.
That is the containment guarantee, and it also makes `make verify` isolate
cleanly (no `.amenbo` ancestor to hijack the mktemp store).

### The task's own dev GUI

A GUI bundle is installed machine-wide, so a worktree cannot contain it. The
task gets its own throwaway instead — its own bundle identifier, product name
and app-data — and the shared `amenbo (dev)` app stays where it is, as the
permanent place a grown setup (projects, notification targets, classifications)
lives.

| | shared dev app | the task's instance |
|---|---|---|
| identifier | `work.amenbo.app.dev` | `work.amenbo.app.dev.<id>` |
| app-data | `amenbo-dev` | `amenbo-dev-<id>` |
| bundle | `/Applications/amenbo (dev).app` | `/Applications/amenbo (dev <id>).app` |
| executable | `amenbo-app-dev` | `amenbo-app-dev-<id>` |
| header badge | `DEV` | `DEV AMB-T-<id>` |
| the CLI it names | `amenbo-dev` | `amenbo-dev` — it installs none of its own |
| built by | `make install-gui-dev` | `make install-gui-dev AMB-T-ID=<id>` |
| deleted by | nothing — it is permanent | `devtool devgui rm <id>` |

The right-hand column is where it lands on **this machine**. The same instance goes
into the throwaway VM instead with `make install-gui-dev-vm AMB-T-ID=<id>`, or
built on a CI runner and placed with `devtool devgui install <id> --vm --from-run
<run id>` — same names, same layout, another machine — and every command that addresses it answers
for that machine with `--vm`. See [`devgui install`](#devtool-devgui-install-id---vm)
and [the destination flag](#which-machine-a-command-is-about----vm).

Each build runs under an executable name of its own — production keeps
`amenbo-app` — so a name reaches one app and not another: `pgrep -x
amenbo-app-dev-<id>` finds that one instance, and `System Events` lists it under
the same name. A *click* aimed at a point still lands on whichever window is in
front; `click-named <pid> <name>` fronts the pid it was given before pressing,
so that one reaches the instance named and not whatever was there.
The badge is how you tell them apart *inside* the window: it sits in the header,
so it survives a cropped screenshot, and production carries none at all. To
reach one without a click, ask for its pid (`devgui pid` below) and drive that
pid — the badge tells you afterwards what you shot, the pid decides beforehand
what you shoot. Shooting it is `devgui shot`, which walks that same pid to the
window and captures only it.

So **verify a task in its own app**: with no hand reaching the shared bundle,
two parallel sessions cannot install over each other, and the collision is gone
by construction rather than by taking turns.

What the instance opens on is the shared dev store as it stood when the bundle
was built. Anything a screen needs *beyond* that is put there with
[`devgui cli`](#devtool-devgui-cli-id---no-build----amenbo-args) below, in the
instance's own store — never in the shared one, which no task may edit.

devtool seeds and reclaims the instance; the Makefile builds it. That split is
deliberate — a bundle costs minutes to build and ~38MB on disk, so only the
tasks that actually look at a GUI pay for one. Beyond that instance's app-data,
devtool provisions no Amenbo store of its own.

All of this is macOS-only, which is where the dev GUI is installed at all;
elsewhere the `devgui` commands are no-ops.

#### The record the instance leaves in Background Task Management

Installing the tick from an instance (or turning its login item on) registers it
with macOS under a label of its own — `work.amenbo.tick.amenbo-dev-<id>`,
parented to `work.amenbo.app.dev.<id>` — and **that registration is not
`devgui rm`'s to take back**. Deleting the bundle does not remove it, and
`SMAppService`'s unregister only flips it to `disabled` (both measured). macOS
exposes no per-item delete either: `sfltool` offers `resetbtm` alone, which
wipes every app on the machine.

So a `sfltool dumpbtm` read during verification can hold rows for numbers nobody
will type again. **Tell them apart by identifier**: the row under test is
`2.work.amenbo.app` / `8.work.amenbo.tick` with nothing after it, and anything
carrying `.dev.<id>` or `-dev-<id>` is an instance's. The `Name` cannot do that
job — it freezes at whatever was registered first and never updates.

They do not accumulate forever, though. Measured 2026-08-21: the rows an earlier
round of tick verification left (3354 / 3355 / 3358 / 3359) are gone, while
production's own two kept counting their generations up — so no `resetbtm` ran.
The machine had rebooted in between and nothing in the log names the removal, so
the reboot is what fits, not what is proven.

What does survive every reboot is launchd's disabled ledger
(`launchctl print-disabled gui/$(id -u)`), which still names instances torn down
long ago. It holds a label and nothing else, and `launchctl` writes entries
there without ever deleting one.

## Commands

### `devtool devgui seed <id>`

Clones the shared dev store into the app-data of task `<id>`'s own dev GUI
(`work.amenbo.amenbo-dev-<id>`), so the instance opens on the setup grown in the
shared app rather than an empty one.

`make install-gui-dev AMB-T-ID=<id>` runs this, so a task that builds its
instance the ordinary way never types it. Details:

- **An app-data already sitting there is left alone.** It is the session's own
  work, and a fresh clone would throw it away.
- **A number with no checkout under it is refused.** An instance belongs to a
  task being written somewhere; app-data under a number no worktree claims is
  precisely what the sweep goes looking for.
- **Everything past that reports and carries on.** No shared store to clone, or
  a clone that failed, leaves an instance that opens empty — a poorer screen to
  verify, never a reason to fail the build that asked.
- The bundle itself is not built here; that is the Makefile's, and only the
  tasks that look at a GUI pay for one.

### Which machine a command is about — `--vm`

Every command that addresses an instance reads **this machine** by default, and
answers for the guest with `--vm`:

```sh
devtool devgui pid   696 --vm --front     # the pid in there
devtool devgui shot  696 --vm             # shot in there, png brought back here
devtool devgui cli   696 --vm -- …        # writes the store in there
devtool devgui rm    696 --vm             # reclaims it in there
devtool devgui sweep --vm                 # what is in there, and what is orphaned
```

**The default does not move.** A clone or a fork with one Mac has no VM, so the
host route has to keep working unchanged; `--vm` is a second destination.

Only the machine asked changes. The guest layout mirrors this one, so the same
names, the same paths and the same pid lookup do the work — a listing becomes an
`ls` over ssh, a removal an `rm -rf`, and the screen tool driven is the copy
`devtool vm screen` put in there. The sweep cannot be typed in the guest at all:
it needs `git worktree list`, which only this machine can answer.

### `devtool devgui install <id> --vm [--app <path> | --from-run <run id>]`

Puts the task's own dev GUI **in the throwaway VM** instead of on this machine —
the screen it is driven on, so a verification run does not take this Mac's
keyboard and mouse:

```sh
make install-gui-dev-vm AMB-T-ID=696     # build it here, put it in there
devtool devgui install 696 --vm          # put the built bundle in there again
# /Applications/amenbo (dev 696).app

# or build it on a CI macOS runner, and only place it from here
gh workflow run devgui-build-manual.yml -f task=696 -f branch=task/696
devtool devgui install 696 --vm --from-run <run id>
```

**The bundle can be built on CI instead of here.** `devgui-build-manual.yml` runs
the same `make gui-dev AMB-T-ID=<id>` on a macOS runner, over a pushed branch, and
uploads the `.app` as `devgui-<id>-macos-arm64`. `--from-run` downloads that
artifact here with `gh run download` and places it; `--app` takes one already
downloaded, as the `.zip` or unpacked. The artifact is fetched on this machine and
sent across, so the guest holds neither `gh` nor a token (19.5MB zip: 7.6s to
download, 0.28s across). Two checks come before the placing:

- **It is this task's bundle** — its name carries the number, and so does every
  name inside it.
- **It was built from the worktree's HEAD.** CI embeds the commit it built in
  the app, and `scripts/verify-gui-front.sh --commit` looks for the worktree's
  HEAD in there. That stands in for the frontend check the local route makes
  against `app/dist`, which a build made elsewhere has nothing to compare with.
  A worktree with uncommitted changes gets a warning: none of them are in it.

The two builds differ only in the header badge: a CI build carries the commit
and the time it was built, and a local build carries neither.

**One build per id at a time.** The make route runs under a lock named for the id
(`~/Library/Caches/amenbo-devgui-<id>.lock`), and a second run of the same id stops
rather than queues behind the first. Two runs of one id share a worktree and so one
cargo `target`, where the second does not fail but waits ("Blocking waiting for file
lock on build directory") — so a build asked for twice looks alive from the outside
while neither side moves. Another id is another worktree and another `target`, and is
not held up by this. See `scripts/devgui-build-lock.sh`.

**Nothing is built in the guest.** Only the placing happens there, so the guest
needs neither Rust nor node, and a `.app` baked here or on CI runs in there
unchanged — same arch, same OS generation (43MB across in 0.96s, measured).

**This machine stays the default destination**, and that route is the Makefile's
own (`make install-gui-dev AMB-T-ID=<id>`): a clone or a fork with one Mac has no
VM, and a default that needed one would leave it unable to verify anything.
So `--vm` is not optional here — it is the whole reason the
command exists, and without it you are asking for the route that has one already.

- **It raises the VM if none is running.** When a clone is thrown away is a
  person's call (`devtool vm rm`); when one is raised is not.
- **It stops when somebody else is driving that screen** — a pre-distribution
  road walking in there, or another command holding the claim. See
  [one screen, two roles](#one-screen-two-roles). `devtool devgui pid` and
  `devtool devgui shot` stop the same way when they are asked to bring the
  window forward, and go through untouched when they are not.
- **The instance is quit in the guest first**, by executable name
  (`amenbo-app-dev-<id>`). An app replaced under itself writes its store back on
  the way out, over the bundle just sent. One that will not quit is a non-zero
  exit, not a half-replaced bundle.
- **What is sent is staged and moved into place**, never copied over what is
  there: `scp -r` onto an existing directory merges into it, and a bundle
  carrying files from an older build looks exactly like an implementation that
  does not work.
- **The store is this machine's shared dev store, sent across** — the same setup
  (projects, notification targets, classifications) a host instance is seeded
  from. The guest has no shared dev app of its own and never will: it is a clone
  thrown away at the end of a session. A store already in there is left alone, and everything past that
  reports and carries on — an instance that opens empty is a poorer screen, not
  a reason to fail the placing that asked.
- **The instance gets a folder of its own, bound to a project in its store** —
  `/Users/admin/amenbo-work-<id>`, which is where `devgui cli --vm` runs. An
  `.amenbo` pointer names exactly one store, so a single one in the guest's home
  belongs to one instance and is refused for every other (`pointer_other_store`),
  and that refusal is what `--actor ai` hits: the facet draws its reach from the
  pointer of the folder it stands in. It goes beside the store rather than inside
  it, because a throwaway store is a whole-directory clone and a pointer left in
  there would ride into the next instance. Binding is a human's act and is done
  under that facet, `--force`d past whatever the home still holds; the project is
  the store's lowest-numbered one, and re-pointing it is one command:
  `devtool devgui cli <id> --vm -- --actor human bind --project <n> --force`. A
  store holding no project at all gets one raised in the folder instead (`init`,
  which binds as it goes) — the same move `make verify INIT=1` makes on its own
  throwaway store. The bind is made with the CLI the bundle carries
  (`Contents/MacOS/amenbo-dev-<id>`), so nothing is built or sent for it.
- **The guest layout mirrors this machine's exactly** (`/Applications` bundle,
  `~/Library/Application Support` store), so what addresses an instance by path
  reads the same on both sides and only the machine it is asked of changes. One
  thing the guest holds has no counterpart here: the bound folder — on this
  machine every instance's store is a directory of its own, so a pointer beside
  one is already one instance's and no other's.
- **Nothing lands on this machine.** The bundle is read out of the build
  directory, so the host `/Applications` and the host app-data are untouched —
  and `devgui rm` reclaims neither of the guest's halves. Throwing the VM away is
  what reclaims those, all at once.

Opening it is one line — `devtool vm exec -- open -a '/Applications/amenbo (dev
696).app'` — and the printed path is that argument. macOS only, and it needs
`tart` the way everything under `vm` does.

### `devtool devgui cli <id> [--no-build] [--vm] -- <amenbo args…>`

Runs an Amenbo command against **the store the task's own dev GUI reads**, so a
screen can be given something to show. A dev GUI shows what is in its store: a
rejected task, a card with a due date, an axis with values on it all have to be
*put there* before the screen that renders them can be looked at.

```sh
devtool devgui cli 696 -- --actor human --project myproj task add --title 'due today' --due today
devtool devgui cli 696 -- --actor human --project myproj task reject 5 --reason 'out of scope'
```

The CLI is the **worktree's own** `target/debug/amenbo` — rebuilt first, unless
`--no-build` — pointed at that store with `AMENBO_HOME`. Nothing is built per
task that was not being built anyway: the app-data name is fixed at build time
(`AMENBO_APP_NAME`), but what it selects is a *directory*, and `AMENBO_HOME`
names the same one at run time — the seam `make verify` already isolates
through. The other way in is to rebuild the CLI with
`AMENBO_APP_NAME=amenbo-dev-<id>`: two minutes, for a binary one task can use.

Details worth knowing:

- **Arguments go after `--`.** Without it a `--json` of Amenbo's would be read
  as a flag of devtool's.
- **The exit code is Amenbo's**, so a seeding step that failed fails visibly.
- **It runs in the store's own directory.** Relative paths resolve there, and a
  `bind` writes its `.amenbo` beside the store it points into — which `devgui
  rm` reclaims with the rest of the instance. In the worktree that same pointer
  would be a live one for *any* Amenbo run there, the production binary
  included, which is the reach the worktree is kept outside the repo to deny.
  (`--vm` runs in the instance's bound folder instead — see below.)
- **The binary still introduces itself by its own channel** (it was not built
  with `AMENBO_APP_NAME`), so what is keyed to the channel rather than the store
  — the command name in guidance text, the perf log's default — reads as
  production. It writes the right store; it says the wrong name doing it.
- **It will migrate that store if the tree is ahead of it.** An isolated store
  is an arm of the migration gate, and that is the wanted answer here: the
  task's own GUI is built from the same tree and would carry it forward the
  moment it opened.

`--vm` writes the store of the instance in the guest instead, with **the CLI the
instance's bundle carries** (`Contents/MacOS/amenbo-dev-<id>`), run where it
already is and pointed at that store the same way. It is a build of the same
commit as the app, built with the instance's own app-data name, so it also
introduces itself by the instance's channel. Nothing is built or sent for it, so
the bundle has to be placed first, and `--no-build` is refused as having nothing
to skip.

Where it runs is the one place the two routes part: **in the guest it runs in the
instance's bound folder** (`/Users/admin/amenbo-work-<id>`), not in the store.
That is what makes `--actor ai` usable in there at all — a facet reaches only the
project the pointer of its folder names — so the examples above are the same ones
with `ai` in them:

```sh
devtool devgui cli 696 --vm -- --actor ai task add --title 'due today' --due today
```

The folder is cut and bound by `devgui install --vm`, and by this command when it
finds one missing (a placing that could not bind it reports and carries on). It is bound to the store's lowest-numbered project; re-point it with
`--actor human bind --project <n> --force`, which lands there like any other
command run through here.

macOS only, like everything else about the per-task instance.

### `devtool devgui pid [<id>] [--front] [--vm]`

Prints on **stdout** the pid of a running dev GUI, so it can be handed straight
to the tools that take one:

```sh
# every named element on the screen of the dev GUI this checkout launches, fronted
swift scripts/screen.swift find "$(devtool devgui pid --front)"
```

The bundle a process was executed out of is what the lookup matches, and only the
app process itself, so what comes back is a pid a window actually belongs to.
That is one step finer than a name: an executable name reaches the right
instance, but a helper process a bundle spawns carries none of its own.
`System Events`' front window is no help at all — it answers with whichever app
is in front, in practice the **production** one.

- With no `<id>` it answers for the dev GUI **this checkout** launches — a task
  worktree's own instance ahead of the shared app, the same order a launch takes.
  An `<id>` names one instance directly, from anywhere.
- `--front` brings it forward first. A window behind another Space cannot be
  found at all, and a shot of a window nobody fronted is a shot of whatever is
  over it.
- Nothing running is a **non-zero exit** with the build command named, not an
  empty answer that reads as a pid of zero.
- `--vm` answers for the instance in the guest, and the pid is a pid **in
  there** — what takes it is the screen tool in the guest, or `devtool vm exec`.
  There is no shared dev app to fall back on in the VM, so with no `<id>` it is
  the checkout's own task or nothing.

### `devtool devgui shot [<id>] [--no-front] [--vm]`

Captures the instance's **own window** and prints its png's path on stdout:

```sh
devtool devgui shot 696
# /var/folders/…/amenbo-devgui-696-2751829313.png
```

It resolves the pid and hands it to the screen tool
(`swift scripts/screen.swift shot <pid> <out.png>`), which finds the window and
shoots it. Finding the instance is devtool's half; operating a screen is the
tool's.

- **The id it shot by stays in the tool.** Nothing here can aim a click by a
  rectangle, which is the point: name the thing to press
  (`swift scripts/screen.swift click-named <pid> <name>`) and neither the shot's
  scale — an external panel shoots at 1 where the built-in one shoots at 2 — nor
  a screen that has moved since the shot is yours to get right.
- **An instance drawing two windows has to be told which one** — `--window
  <title>`, passed straight through to the tool, which matches the title drawn in
  the bar (whole first, then by part). Left out, the tool refuses and lists the
  titles that are up rather than shooting whichever was in front: a shot of the
  wrong window is a picture of a screen nobody asked for, and it looks exactly
  like a picture of the right one. An instance drawing one window says nothing
  and is answered, as it always was.
- **It fronts the instance first**, the opposite default from `pid`: a window
  behind another Space is not on-screen at all, so it cannot even be found.
  `--no-front` is for capturing a state that fronting would disturb.
- Screen recording has to be granted to the terminal running this, or nothing is
  written — which comes back as a non-zero exit saying so, not as an empty png.
- `--vm` shoots the window in the guest with the screen tool in there and brings
  the png **back out**, so the path printed is one on this machine — the thing
  that looks at a shot is here. Nothing has to be granted on this side for it:
  the recording is the guest's.

### `devtool devgui rm <id> [--vm]`

Deletes one task's instance: the `/Applications` bundle **and** its app-data,
naming each path it removed. Both live outside the checkout, so removing the
worktree leaves them where they are — skipping this costs ~38MB per task,
forever, and `devgui sweep` is the way back for a task that skipped it.

A **running** instance is asked to quit first, and if it will not, both halves
are left where they are. Deleting the store under a running instance does not
remove it — the instance writes its store back on the way out, and the removal
that reported it reclaimed reads as green while the leftover returns minutes
later.

`--vm` takes the instance in the guest, the same two halves the same way, plus
the one the guest alone holds: the bound folder. A pointer left behind would name
a store that has just been deleted. Throwing the VM away (`devtool vm rm`) takes
every instance in there at once, so this is for reclaiming one while the clone
goes on being used.

### `devtool devgui sweep [--yes] [--vm]`

Lists every per-task dev GUI on this machine and says which ones no worktree
claims any more. An instance outlives the checkout it belongs to, so a session
that died — or one that ended without `devgui rm` — leaves ~38MB of bundle plus
a store behind under a number nobody will type again.

- **An instance a worktree still owns is never touched, and never offered.** That
  is the same hands-off line a pre-existing worktree draws elsewhere: the
  worktree is the evidence a session owns that number, and whether the session is
  "really" still working is not this command's to judge.
- If `git worktree list` cannot be read, it **refuses** rather than guess — an
  unreadable answer would read as "nothing is claimed", i.e. delete everything.
- Reporting is the default; `--yes` reclaims. What goes is a store, and the
  report is the review.
- A running instance is asked to quit and skipped if it will not (see
  `devgui rm` above).

Only the digits form an instance: a hand-made `amenbo (dev wip).app` is
somebody's own, and the shared `amenbo (dev)` app is permanent.

`--vm` sweeps the guest instead. An orphan's bound folder still goes with
its halves without being one — a folder holding one JSON file is not evidence of
a dev GUI. And the sweep **can only be asked from here**: what makes an instance
live is a checkout, and the checkouts are on this machine.
Asked inside the guest, git has nothing to answer with — and a sweep that cannot
tell live from orphan refuses rather than guess, so it would simply never run.

### `devtool fixtures refresh`

Captures the outside world into `devtool/fixtures/`, from the real source:

```
devtool/fixtures/update/latest.json  the update check's answer
```

**It is a copy, never written by hand.** A hand-written fixture drifts from what
the producer actually sends, and the mismatch shows up as a green check over a
broken screen — a manifest that quietly stopped carrying a field is the kind of
thing only a real capture catches.

### `devtool fixtures gui [--fail <face>=<mode>] [--fresh] [--port n] [--app path] [--no-launch]`

Serves that fixture on a local host and starts the dev GUI pointed at it, through
the override the app already reads (`crates/amenbo-core/src/env.rs`)
— there is no development-only branch in the product. The GUI it starts is this
checkout's own instance when it has one, and the shared dev app otherwise;
either way the launch line names the binary, and `--app` picks one by hand — the
bundle (`/Applications/amenbo (dev <id>).app`) or the executable inside it, since
the executable is what the launch takes and the bundle is what a person has:

| face | env var | what it answers |
|---|---|---|
| `update` | `AMENBO_UPDATE_JSON_URL` | the update banner |

**`--fail` is the half the real world cannot be asked for.** `--fail update=429`
is a rate limit on demand, `--fail all=timeout` is a request that never comes
back, and any status works (`404`, `500`). These are the branches that never get
exercised against the real address, because the way to reach them there is to
spend the quota or unplug the network.

**`--fresh` runs against a throwaway store** (`AMENBO_HOME`), so every cache
starts cold. Without it the update check is answered from disk for a while, so the
fake world is often never asked and an injected failure never bites. The cost is
that the store is empty too: `--fresh` is for looking at the update banner, not at
tasks. Every request is logged, so "it did not ask" is distinguishable from "it
asked and the fixture was missing".

It replaces no test that talks to the real world: a fake answers what it was told
to answer, so it can only confirm what we already believe. The `#[ignore]`d tests
against the real API stay.

### `devtool vm up | stop | rm | status`

Raises the throwaway macOS VM the GUI is verified in, stops it, and throws it away.

```sh
devtool vm up          # prints the address on stdout
# 192.168.64.4
```

Driving a screen means posting `CGEvent`s to `cghidEventTap`, which takes the
keyboard and the mouse of whatever Mac it runs on for as long as it runs. The way
out is a second screen, and a guest of the same arch and OS generation is one the
existing tools work inside unchanged.

- **The golden image is never started.** `up` cuts a clone from it (0.03s, no
  disk of its own until it is written to) and starts that. A golden that has been
  booted has picked up state and stopped being a known ground.
- **A clone already running is used as it stands.** A test does not raise a second
  VM, and it does not throw away the one a session has been working in.
- **`rm` is the only thing that throws it away**, and nothing here decides on its
  own that a session is over.
- **`stop` shuts it down from inside and keeps it**; the next command that needs the
  VM starts it again. It leaves the VM running, with exit code 3, while somebody is
  using it: another automation run has a file saying so (see "One screen, two
  roles"), a command on this machine holds the screen, a pre-distribution road is
  walking, or a dev GUI is in there whose task still has a worktree. A VM that is
  not running is not an error.
- The VM is started `--no-graphics`: no window on the host, and a virtual display
  in the guest all the same. `system_profiler SPDisplaysDataType` answers empty in
  there and the display is nonetheless real — do not read that answer as "no
  screen".
- **The VM is started `--no-clipboard` too**, so the guest keeps a clipboard of
  its own. Shared, the host's is pushed in whenever it changes, and a ⌘V in the
  guest puts down whatever was copied at the host rather than what the run copied
  a moment ago — a path copied in the file panel came out of the paste as another
  session's text, having read back correctly from `pbpaste` just before. Nothing
  here carries anything in or out by clipboard, so there is nothing on the other
  side of the switch.
- **`up` waits for a GUI session, not for a ping.** `/dev/console` owned by the
  account is what says there is a screen to draw on; without one the screen tools
  fail in the shape that is hardest to read — exit 0, nothing delivered. Measured:
  address at ~7s, ssh at ~10s, console at ~11s.
- **`up` also settles what that screen is** — see below. A screen nobody set is
  not a screen anything can be asserted against twice.
- `tart run` is detached into its own process group, so a Ctrl-C on devtool does
  not take the VM with it. Its output goes to
  `$TMPDIR/amenbo-vm-amenbo-vm.log`, which is where a VM that failed to boot says
  so.
- `status` reports the golden, the clone, its address and the mode its screen is on.

#### The screen the guest comes up on

Two things have to be said for the guest to have a screen worth shooting, and
`up` says both:

1. **How big the panel is.** `up` sets it on the clone before starting it
   (`tart set --display 1920x1200`), rather than inheriting whatever the golden
   carried — a shot is only comparable against a shot taken on the same screen,
   and `vm golden --refresh` would otherwise move it. The size is read as
   **points**, so the panel behind it is 3840x2400 pixels. Asking in pixels
   instead (`1920x1200px`) builds a 1x panel, and text read off a 1x shot comes
   back wrong often enough to fail asserts that are sound (`Inbox ame`,
   `♥ Installed`).
2. **Which mode the desktop takes on it.** macOS does not take the panel's own:
   measured on a clone freshly cut from the golden with the panel set to
   1920x1200pt, the desktop comes up **1024x768pt stretched across it** — too
   narrow for the layouts that only appear on a wide window (the horizontal
   rail), and stretched under every shot. The mode is in the guest's own list
   the whole time; it has to be asked for, which `up` does for the session
   (nothing is written into the clone's preferences — the clone is thrown away,
   and `up` asks again every time).

The asking is a second small Swift tool, carried inside devtool and compiled and
sent the way the screen tool is. It is not a verb on `scripts/screen.swift`
because that one runs on a developer's own Mac as well, and something that
reconfigures a display does not belong next to click and type there.

#### The agent the guest comes up with

One pre-distribution road opens a pane on the first agent the machine really has
and reads what that agent does with a message that has a picture in it
(`verification/scenarios/send-a-message-with-a-picture-in-it.yaml`). The stand-ins
a stood-up machine puts in front of the `PATH` do not read pictures, so that road
is only worth walking against the product itself — and a clone cut from a bare
macOS has none. Measured during the 24.3.0 check: the row's first entry was
`shell`, and the road's own sentence came back as
`zsh: command not found: SCENARIO`.

So `up` puts **this machine's own Claude Code** into the clone, at the version
standing here and signed in with the credential standing here.

- **It is not baked into the golden**, and the credential is why. An image
  carrying a signed-in account hands that account to everyone who ever cuts a
  clone from it, and a token baked into an image is stale by the time the image
  is used. Written into the clone as it is raised, neither happens.
- **The version is the host's, not the latest.** What the road reports is that a
  wait measured against one version has stopped being enough, and an operator
  reading that has to be able to hold it against the build on their own machine.
  Updates are turned off in the guest for the same reason.
- **Five things have to be true before a pane opens on it**, and `up` sees to all
  five: the binary is there; `~/.local/bin` is on the **end** of the interactive
  shell's `PATH` (the installer says so and does not do it, and a pane is a login
  *and* interactive shell); the golden's own `~/bin/claude` is gone; onboarding
  is behind it and `/` is trusted, so the first screen in the pane is a prompt
  rather than a question; and the login keychain
  holds the credential. Trust is read up the tree, which is why `/` is what is
  trusted — a run's folder is made while the run is going, and nothing here can
  be told its name in advance.
- **The `PATH` line goes on the end, and is rewritten on every raise.** The
  screen roads hand the guest a directory of their own in front of the `PATH` and
  stand programs up in there under these same names, so a profile that prepended
  `~/.local/bin` would take `claude` back and a road reading a stand-in would be
  reading this install instead. Nothing is lost by being last once the golden's
  stand-in is gone, and the road that wants this one stands nothing up. The line is
  taken out before it is written, so a clone raised before it moved is corrected.
- **The golden's `~/bin/claude` is removed on every raise.** It is a stand-in that
  prints its arguments and turns into `/bin/sh`, on a `~/bin` the golden's
  `~/.zprofile` puts in front of the `PATH`. Left there, it answers to `claude`
  ahead of the seeded install, and an automation step's pane in the dev GUI opens
  on a plain `sh` prompt. The copy `vm verify cli` moves aside is removed too, so
  it is not put back later.
- **`~/.claude.json` is written over whatever is there**, because the install
  leaves one of its own: a write that stood back for a file already present
  wrote nothing, and the guest asked its theme question on the pane's first
  screen. What is lost is a throwaway guest's own accumulation.
- **The credential is written again on every raise**, as a delete and an add
  rather than an update — widening the access list of a standing keychain item
  is something the keychain asks a person about, and there is nobody at that
  screen.
- **Nothing here stops a raise.** A host with no `claude`, a locked keychain or a
  guest that could not reach the installer is said out loud and gone on from:
  almost everything built on the VM has nothing to do with agents, and the one
  road that needs it fails on its own asserts. `vm status` says which version is
  in there, or that there is none.
- **It costs one turn of the operator's own account** each time that road is
  walked, which is what that road was written knowing it would cost.

A first raise onto a clone with nothing in it takes about 18s for this; a raise
onto one already holding it is a single round trip.

### `devtool vm exec [--shell] -- <command…>` / `devtool vm push <local…> <remote>` / `devtool vm pull <remote…> <local>`

Reach into the running clone. `exec` runs a command in there with this process's
own stdio and **ends the way it ended**, so a step that failed in the guest does
not read as green out here; `push` sends files, recursively, since what is
usually sent is a `.app`; `pull` is its mirror, and brings back what was made in
the guest.

```sh
devtool vm exec -- stat -f %Su /dev/console
devtool vm push "/Applications/amenbo (dev 3578).app" /Users/admin/
devtool vm pull /Users/admin/shot.png .
```

`pull` is what a chain run inside the guest leaves its result through. Pressing a
button and shooting the screen in one `vm exec` is the only way to catch what is
on screen right after the press — `devgui shot` goes around through the host and
takes about two seconds — and the png it writes is in there.

It takes any path. [`vm verify pull`](#devtool-vm-verify-seed--install--run--step--log--pull)
is a different command: it knows the four paths a verification run writes and
brings those out by name.

Arguments to `exec` go after `--`, and each word is quoted for the guest before
it is sent. **This is not what `ssh` does**: ssh keeps no argument boundaries at
all — it joins what it is given with spaces and hands the result to a login shell
in there, so a path with a space or a bracket in it arrives as several words of
that shell's grammar. `open -a '/Applications/amenbo (dev 696).app'` reached zsh
as a glob it could not match, and the line devtool itself prints was one of
those. devtool's own flags go **before** the `--`, so they never reach the guest.

**`--shell` is for a line of shell** — a `;` between two presses, a `$(…)` read
in the guest. The words are then handed over whole rather than quoted, because
quoting them would leave the guest looking for a program by that entire name. It
is named rather than guessed from how many words were typed: a rule that turns on
the word count is one nobody can see at the call.

`exec` **holds the screen claim for as long as the guest command runs**, and
waits its turn when somebody else is holding, naming them on the way in. A
driving line fronts a window and then presses it; a front taken away in between
lands the press on the wrong window and still exits 0. See
[one screen, two roles](#one-screen-two-roles).

**`--front <guest pid>` is that first half, written here rather than in the
line.** devtool takes the claim, fronts the window, runs the command, and lets
go — one interval, with no half a caller can leave out. `--window <title>` picks
which window, for an instance drawing more than one. The pid is the guest's:
`devtool devgui pid <id> --vm` is what returns it.

```sh
# without it, the front is the caller's to remember — and forgetting it is silent
devtool vm exec --shell -- "/Users/admin/screen front 34083; /Users/admin/screen click 700 450"

# with it
devtool vm exec --front 34083 -- /Users/admin/screen click 700 450
```

A front that fails is warned about and carried past, the way `devgui shot`
carries its own: what was asked for is the command. Without `--front` nothing
changes — the claim and the line are what they were.

The host key is deliberately **neither checked nor remembered**: a clone is cut
fresh from the golden and carries a new one each time, so a pinned entry would
refuse the next clone rather than catch anything. What is reached is a VM on this
machine's own private network, raised from an image on this machine's own disk.

### `devtool vm screen`

Compiles this checkout's `scripts/screen.swift` on the host, puts the binary in
the guest at `/Users/admin/screen`, and prints that path on stdout.

Compiled and sent rather than baked into the golden: the golden then holds no copy
of a tool this tree keeps changing (12s to build cold, 0.09s to send — measured),
the guest needs no Swift toolchain, and the golden can be replaced without
anything having to be re-baked into it.

**`click`/`click-named` in there still want a `front` first.** The tool does not
call it, and a VM's bare desktop has a Terminal on it that a click is otherwise
taken by — exit 0, nothing delivered. Let `vm exec --front <pid>` take it rather
than writing it into the line: forgetting it is silent, and the front and the
press belong in one claim.

**`drop-file` carries a file that is in the guest.** A drop reads the disk the
screen is on, so what is dragged in is a path in there — `devtool vm push` is how
one gets there. The drag takes the front for as long as it lasts and gives it back
after, so a road can read the window it was dropped on straight away.

**A shortcut is one press: `key <keycode> --cmd`.** ⌘C is `key 8 --cmd`, ⌘V is
`key 9 --cmd`, and ⌃C — what ends what a terminal is running — is `key 8 --ctrl`.
`--shift` / `--opt` are there the same way. The modifier is really held down for
the length of the press and let go after: a flag written on the event alone is
read by nobody, and a ⌃C sent that way arrived at the HID tap carrying the flag
while the terminal it was aimed at went on sleeping. What that costs is the
window between the two — a run killed outright in there leaves the guest holding
a key nobody pressed, and the guest is thrown away.

**A press takes the same four.** `click` / `right-click` / `dblclick` and the
three `-named` forms are held under a modifier the way `key` is, on the event's
own flags: a list that adds to a selection with a held key is reached by
`click-named $PID <name> --cmd`, and a second row cannot be reached any other
way. Everything else — `drag`, `type`, `scroll` — refuses them rather than
ignoring them.

**`find`/`click-named` read one window, not the app.** They take the same
`--window <title>`, and with two windows up they refuse without it — a name
reached on the wrong window is a check that passed without looking at the screen
it was written for.

**The menu bar is read by a word of its own.** `menu $PID` lists the app's own
menu bar — each heading, and the items under it, whether or not anything is
pulled down — which is the one surface `find` cannot answer for. The Apple menu
is left off it: macOS draws that one in every app's bar, and its words are the
system's rather than the app's.

**A file panel is one of those windows.** While the app has one up it draws two,
so `find` refuses and lists `"Open"` beside the app's own title, and the panel is
walked and pressed by naming it — `find $PID --window Open`, `click-named $PID
Cancel --window Open`. Before, it was not counted at all: `find` printed the
window behind it as though nothing were in front, and `click-named` went on aiming
there and reported the press as made, while the panel took it.

**A name on two kinds of element is said apart with `--role <role>`.** The role is
the first column `find` prints. The task pane's assignee is an `AXPopUpButton`
called by the person it holds — `Assignee` is the static text beside it, and a
press on that exits 0 having done nothing — while the filter panel's checkbox
carries the same `Unassigned`. Without the role the tool refuses rather than
pressing one of them, and a point is what that costs.

**A date field is written with `set-date`, never clicked and typed into.** The
click that reaches one opens a picker, and the picker takes every key sent after
it — `type "12312099"` and a raw keycode arrive nowhere alike — while the year
moves one step per press of the up arrow, which is seventy presses to reach 2099.
`set-date <pid> <name> <yyyy-mm-dd>` puts the day in with one call and reads it
back. `--near <name>` says which row is meant, for a screen where one name reaches
several fields: the dimension manager's value rows each carry a `Start date` and
an `End date`, where the task pane carries one `Due date` and one `Start date`.

**A day nobody has named yet has no field to write into.** An empty date input
draws today as its placeholder, so both screens say the absence in words instead
and put the field up only once somebody asks for one — `None` with an `Add` beside
it on the task pane, `No start date` / `Ongoing` on a dimension's value. Press that
first, or `set-date` answers `no date field on screen is called <name>`.

### `devtool vm dismiss`

Takes down what the system is holding up over the guest's screen — a report of an
app that quit, a prompt about letting one take connections, a notification set to
stay until it is answered. It says which of the two it found, and holds the screen
claim while it runs.

**This is the one thing in the way that no evidence shows.** Such an alert is a
window of its own above every app, and a press landing inside it never reaches the
app underneath — which goes on being frontmost, and shows nothing in its log. A
shot does not show it either: what is shot is the app's window, not the screen
over it, so the picture is of an app that plainly ignored a press. Measured
2026-09-07 in the clone: one 260x364 wide had been standing over a pane's own row
for as long as anybody looked, swallowing every press on the row's menu and on the
control beside it, while both answered `AXPress`.

The screen tool no longer walks into it silently — a named press asks the system
whose the point is and refuses one another process answers for, naming that
process (`verification/README.md`). This is the answer to that refusal.

**It is typed rather than taken on a schedule.** One screen is shared by every
session on this machine, and what goes may be the machine saying something worth
reading. Whoever types this has just been told what is in the way, and is the one
who can decide it is not worth keeping.

The everyday banner is not this and is never in the way: those are drawn by
`NotificationCenter`, which keeps a window the size of the display up at all times
and lets presses through it.

### `devtool vm golden [--refresh | --prepare]`

Reports on the image clones are cut from — is the base pulled, is the golden
there, is the key where it is looked for — and with `--refresh` takes the base
again (`tart pull`) and cuts the golden from it anew. `--prepare` is the step
after that one, run on the golden while it is up.

The base is a third party's (`ghcr.io/cirruslabs/macos-tahoe-base`): SIP disabled,
TCC granted to `/usr/libexec/sshd-keygen-wrapper`, Gatekeeper off — none of which
we set, and all of which the screen tools need. Its contents are not inspected.
Only the way the golden is made would change to move off it.

- **The clone is checked before the pull.** The pull is the expensive half, and
  refusing afterwards would have spent it for nothing.
- **Enrolling the key is left to a person, and named rather than done.** It takes
  the image's password, which is a credential to type. `--refresh` prints the
  `ssh-copy-id` line to run, and then the `--prepare` that finishes the golden.

Cutting a golden is therefore three steps, and the last is `--prepare`:

```sh
devtool vm golden --refresh                     # pull the base, cut the golden
tart run amenbo-golden --no-graphics            # start it, only to be prepared
ssh-copy-id -i ~/.ssh/amenbo-vm.pub admin@$(tart ip amenbo-golden)
devtool vm golden --prepare                     # …and it stops the golden itself
```

`--prepare` gives the guest **the Japanese input method**, turns **live
conversion off** in it, and settles **the guest's own git** — no credential
helper, and an identity to commit under.

- **Why any of it.** The base image ships U.S. and the character palette and
  nothing else, so a screen in there cannot be typed at through an input method
  at all — and most of the world writes through one, a word being held by it, on
  the screen and in no field, until a person settles it. That gap is what
  `keep-the-word-the-keyboard-was-taken-away-from` is about, and without this
  there is no way to stand in it. The input method is installed in the image the
  whole time; it has to be enabled.
- **Why in the golden.** It is written into the account's preferences, so it is in
  the image clones are cut from and every clone comes up with it. Nothing has to
  be restarted for it: the session takes the change as it is made. Writing the
  preference into a running clone and restarting `loginwindow` to pick it up is
  the road that was tried first, and it left the guest taking clicks and no keys
  at all.
- **Why live conversion is off.** Left on — which is how a Mac ships — the input
  method converts as the keys arrive, so what stands unsettled is a guess made out
  of a dictionary and what has been typed on that machine before. A road reading
  it back would be reading the input method's guess rather than the build's
  behaviour, and it would move under the road. Off, what stands there is the
  reading as it was typed, which is a thing a road can name.
- **U.S. is left selected**, so that a second input method being available changes
  nothing about the ground every other road is walked on. Selecting one is the
  road's own move (`screen input-source`).
- **The tool goes in and comes out again.** It is compiled on the host and sent
  the way the screen tool is, and deleted before the golden is stopped: the golden
  holds no copy of a tool this tree changes.

- **Why git is in here too.** The base image points git at a credential manager of
  its own and gives it no identity, and each costs a road. The manager takes the
  question of who is sending before Amenbo is asked it, so the road about the
  window's own question never sees one and the push ends in
  `Authentication failed`. The missing identity turns every commit into git's
  complaint about it, and that text stands on the screen where a road reading what
  is *not* on the screen finds it. Both were taken off by hand for the v28.1.0
  check, which is a thing nobody should be doing every release.
- **Why in the golden rather than in a road.** They are the ground every road
  stands on, not a premise any one road is about — a road stating them would be
  standing the machine up rather than the product. The identity is `verify
  <verify@example.invalid>`, the same pair the shell harness writes on its own
  commits, so a run has one name whichever side made the commit.

`devtool vm status` says whether the running clone carries the input method and
what its git is set to, so a clone cut from a golden prepared before either of
them is told apart from one that can walk those roads.

### One screen, two roles

The guest has one screen, and two roles reach for it: a pre-distribution road
walking a scenario (`vm verify …`), and an implementation session's own dev GUI
(`devgui install --vm`). On 2026-09-05 the two met — six task instances went into
the clone while a road was walking, and the road's shots came back with somebody
else's window in front of the app it was pressing.

Two claims settle it, because the two roles are held by different things.

- **A command on this machine** holds the screen for as long as it runs:
  `vm verify seed`, `vm verify install`, `vm verify run`, `vm verify stop`,
  `devgui install --vm`,
  a `devgui pid` / `devgui shot` that fronts a window, and `vm exec`. The claim is
  a lock on this side (`~/Library/Caches/amenbo-vm-screen.lock`), the flock form
  the dev GUI build lock uses and for the reason that one gives: the kernel drops
  it when the last descriptor closes, so a session killed part-way leaves nothing
  a later one has to break by hand.
- **A road being walked** holds it for as long as the run lasts, which outlives
  the command that started it: a road is walked from separate commands with
  nothing alive between them. Nothing is written for this one — the harness
  process in the guest *is* the claim, and it clears itself by ending.

The command claim is taken two ways, and which one a command takes follows from
how long it holds.

- **Turned away naming the holder** is for a command that holds for minutes — a
  dev GUI placed in the guest, a road's own seed/install/run. Queuing behind one
  of those is indistinguishable from a hang, which is what the collision looked
  like from the outside.
- **Waited for, naming the holder on the way in**, is for the short lines that
  drive it: `vm exec`, and the front a `devgui pid` / `devgui shot` takes before
  it reads. `vm exec` is how the screen is driven at all — one line brings a
  window to the front and presses it, and the whole of it is under a second. What
  that line has to be protected from is another driver fronting something in
  between — a press that lands on the wrong window and still exits 0. Turning a
  driver away there would break the very command the lock exists to let through.
  `devgui shot --vm` holds from its front to the capture for the same reason, and
  `devgui pid --vm --front` lets go as soon as the window is forward.
  `vm verify stop` waits here too: it is one round trip, and taking a window off
  the screen in the middle of somebody's front-then-press is that collision from
  the other end.

**The road and the dev GUI are read asymmetrically, on purpose.** A road being
walked turns a dev GUI away, and does not turn away the road's own next command:
`vm verify run` already takes a stopped run's app down and starts over, and
whoever types it is the one walking that road. `vm verify stop` is the other way
out of that claim — for a road nobody is going to walk again.

**An automation run says it is using the VM with a file**, because it uses it from
separate commands and holds nothing between them. The file is
`~/Library/Caches/amenbo-vm-users/run-<number>`, the number being the `AMENBO_RUN` a
script step is started with; typed by hand, a command writes none.

- `devgui install --vm` and `vm verify cli` write it before they raise the VM, and
  leave it there when they end.
- `vm stop` removes its own run's file, and leaves the VM running while another
  run's is there. It asks `amenbo automation run-show` about each: the file of a run
  that has ended is removed, and a run that is running, paused or cannot be read
  counts as using the VM. Amenbo deletes old runs in time, and the file of one it no
  longer knows has to be removed by hand; the refusal prints its path.
- One lock (`~/Library/Caches/amenbo-vm-users.lock`) covers writing a file, and the
  whole of `vm stop` from its first look to the guest being down. So
  `devgui install --vm` and `vm verify cli` wait for a `vm stop` under way and then
  raise the VM again. Anything else holding the screen still turns
  `devgui install --vm` away.

What this does not cover: a window brought to the front by something that is not
a `devtool` command at all — a `.app` opened by hand in the guest's own Finder,
say. Every command out here that fronts or presses goes through the claim.

### `devtool vm verify seed | install | run | step | log | pull | stop`

Walks a **pre-distribution screen road** (`verification/scenarios/`) inside that VM.

```sh
devtool vm verify seed ~/dist/22.2.0/amenbo-darwin-arm64.pkg # optional: the version already there
devtool vm verify install ~/dist/amenbo-darwin-arm64.pkg     # or --from-run <run id>
devtool vm verify run verification/scenarios/link-a-folder.yaml
# … drive the screen in the guest, then:
devtool vm verify step --note 'pressed Link a folder'
devtool vm verify pull --out ./evidence
devtool vm verify stop                                       # done with it, verdict or not
```

**The harness is not changed, and nothing here repeats what it does.** `verify-gui` still launches
the shipped bundle, holds the pid that launch answered with, stands up the world the scenario
declares and shoots one screen per step. That is the reason the harness *moves into* the guest
rather than being driven from outside: a pid held on this side would name a process on that one.

What is added is the four things a run in there needs and a run here does not.

**`install`** sends and installs the shipped build, the harness, the scenarios, the fixtures and the
screen tool. The scenarios and fixtures folders in the guest are removed first, so a scenario this
checkout no longer has is not left there.

- **The build is a path, or `--from-run <run id>`** — the mac artifact of a CI run, never the
  release's download URL: a release download is counted, and a development one cannot be subtracted
  afterwards. Holding the bytes against what the release published is the release procedure's own
  step, upstream of this, which is what handing this command a path keeps room for.
- **A build for the other architecture is refused by name.** It installs cleanly and then will not
  start, which is a failure several steps away from its cause.
- **The install is run in the session that owns the guest's screen** (`launchctl asuser`), as the
  account rather than as root, and watched rather than waited on. That is what lets the postinstall's
  one-time migration ask its admin password where somebody can see it — and what answers it is this
  side, typing the image's password into the field the dialog opens focused and pressing Return.
  Measured 2026-09-05: 22.2.0 seeded system-wide, 22.3.0 installed over it, `/Applications/Amenbo.app`
  and `/usr/local/bin/amenbo` both gone afterwards. A machine with no old copy is asked nothing, and
  the install goes through untouched.
- **Nothing is built for the guest.** Host and guest are the same architecture, so the harness
  compiled here runs there, and the guest needs neither Rust nor node.
- The first `swift <source>` on a machine builds a module cache and takes some twenty seconds; every
  one after it is under a second. That is paid here, rather than inside the harness's own window for
  the app to draw a window — which that first call would otherwise run out.

**`seed`** puts a build in there and stops — no harness, no scenarios, no screen tool. It is what the
next `install` goes on over.

- **A clone is cut from a bare macOS, so an install into one is always a first install.** The road
  most people actually walk — a version already there, being replaced under a running app — was the
  one the VM could not reach. Two commands walk it: this one with the version they are on, then
  `install` with the one being shipped. `install` says what it went on over.
- **Whatever is installed is taken down first.** An installer skips a payload older than the bundle
  it finds — the component is version-checked — so a seed that only ran the installer would leave the
  newer build standing and answer with its version (measured in the guest: 22.2.0 seeded over 22.3.0
  answered 22.3.0). The store is not touched: a machine on that version has one, and it is what a
  migration is rehearsed against.
- **`--system-wide` leaves it where a release from before the per-user move did**: the bundle in
  `/Applications` owned by root, the CLI symlinked into it from `/usr/local/bin`, and no per-user
  copy or PATH line anywhere. That is the install whose postinstall asks for an admin password once,
  and the only elevation in a per-user lifetime.
- **The old build itself is not the seed — the shape is.** A build from that era is not obtainable
  any more, and it is not what the next install reads: the postinstall keys on those two paths
  (`scripts/build-pkg-mac.sh`) and on nothing else about what stood there.
- **The password is answered by `install`, on the guest's own screen.** What the seed gives is the
  machine the question is asked on; the asking is the next command's, and both halves of it are easy
  to lose. An install driven over ssh has no session to draw the dialog in — `osascript … with
  administrator privileges` comes back `-60007`, and the block being best-effort the install goes on
  without it — and an install run as root is never asked for a privilege it already holds. Either way
  the old copy and its link are still there afterwards, with the link still shadowing the new CLI on
  the stock PATH, and the run reads exactly like a migration that worked.

**`run`** starts one road and comes back when the harness has handed over its first step. It does
not wait for the run: a road is walked by somebody, and that somebody is whoever calls `step`
between one hand-over and the next.

- **`--screen` and `--fixtures` are passed explicitly.** The harness resolves both relative to its
  own executable, which in the guest is a path on this side of the machine. Without the first a run
  fails a minute in, having launched an app and photographed nothing; without the second a road that
  copies a fixture fails before that, standing up its world.
- A previous run's app is taken down first. The harness takes its own down when it ends, and the one
  case it cannot is the one that matters: a run somebody stopped part-way leaves a window that the
  next run's shots would have in front of them.
- **The app's window shape is forgotten before the road starts.** The app keeps it in the guest's
  localStorage (`amenbo.windowShape`), outside the throwaway store, so a road that splits the
  workspace into a window of its own leaves the next run's app opening two — and the harness gives up
  with `the app put no window on screen within 60s`. It is done here and not in the harness: on the
  host that localStorage is shared, by bundle identifier, with the user's own app.
- **The golden's `codex` is moved aside for the road**, for the reason `vm verify cli` (below)
  moves it: a road opened with `can-start` stops on its premise when `/opt/homebrew/bin/codex`
  answers ahead of the stand-in (v33.0.0 met this on its second screen road, and the name was changed
  by hand in the guest). Only `codex` — the road that reads a picture asks the real `claude`, and
  opens no `can-start`. It goes to `<path>.verify-cli-aside` after whatever a CLI run left aside is put
  back, and **comes back when the road is over**: at `stop`, or when a `step` finds the harness gone.

**`step`** sends one line and waits for the harness to say something next. **The steps come from a
file that is appended to, not from a pipe somebody holds** — the harness's stdin is `tail -n 0 -f`
over that file, so nothing has to stay alive between two commands, what was sent stays on disk to be
counted, and a run that has ended takes the tail down with it. `log` re-reads the same tail without
advancing.

**`pull`** brings the shots and the manifest out. They are what a `Review` step is closed from and
what a red one is read by, and they are of no use inside a machine that is thrown away.

**`stop`** ends a road. It takes down the two `run` takes down before it starts — the harness and the
app the road opened — puts `codex` back, and leaves the evidence and the log where they are.

- **A verdict is not an ending.** The harness goes on holding after it has said red or green: it is
  still on stdin, waiting for a line that is not coming. Its process is what says a road is walking,
  so a road walked away from goes on turning every `devgui install --vm` away until somebody ends it.
  Before this command the two ways past that were to walk the same road again or to throw the machine
  out (`devtool vm rm`), which takes every other session's instance with it.
- **The evidence stays.** Why a road was abandoned is read afterwards, and `pull` is still how it
  comes out.
- **A road that is not walking is not an error.** The command is typed to be sure there is none as
  often as to end one.

The road itself is still walked by whoever is driving. In the guest that is the screen tool:

```sh
devtool vm exec --shell -- 'PID=$(pgrep -f "Amenbo.app/Contents/MacOS/amenbo-app" | head -1);
  swift /Users/admin/screen.swift find $PID'
devtool vm exec --shell -- '… swift /Users/admin/screen.swift click-named $PID "Link a folder"'
devtool vm exec --shell -- '… swift /Users/admin/screen.swift set-date $PID "Due date" 2099-12-31'
```

### `devtool vm verify cli [<path.pkg>] [--from-run <run id>] [--json] [<scenario>…]`

Runs the **pre-distribution CLI set** (`verify-all`) inside that VM, against the CLI the release
ships, with the real agents moved out of the way for the length of the run.

```sh
devtool vm verify cli ~/dist/amenbo-darwin-arm64.pkg --json          # every scenario; or --from-run <run id>
devtool vm verify cli ~/dist/amenbo-darwin-arm64.pkg keep-a-ref-from-leaving-the-store
```

**Why the agents are moved.** A road opened with `can-start` writes stand-ins for the catalogued
agents into a directory it puts in front of the `PATH`, then asks a pane's own shell — login *and*
interactive zsh — which program answers to each name (`nothing_else_answers`,
`verification/cli/src/domain/workspace.rs`). Where a real `claude` or `codex` stands ahead of the
stand-ins, the premise stops and names the program that won. That is so on the maintainer's Mac,
and on the clone too: `vm up` seeds the real Claude Code into it for the one screen road that needs
the product. For v32.0.0 these three were moved aside by hand in the guest before `verify-all` was
run; this command is that, written down:

- `/Users/admin/bin/claude` — the golden's own; `vm up` removes it, but not when the host has no `claude` to seed
- `/Users/admin/.local/bin/claude` — the one `vm up` seeds
- `/opt/homebrew/bin/codex`

Each is renamed to `<path>.verify-cli-aside` and **put back when the run ends** — red, green or
Ctrl-C — because the screen road that reads a picture needs the real `claude` where it was. A run cut
off harder than that leaves them aside; the next `vm verify cli` puts them back when it ends, and
`vm verify run` puts them back before it starts a road, then moves `codex` aside again for that
road alone. The two are not run at once: `cli` is
refused while a road is walking, and `run` while `cli` is running.

Started by an automation run, it records that run as using the VM before raising it, and leaves the
record there when it ends: a release goes on to the screen roads, and its own `vm stop` removes it
("One screen, two roles" above).

What it does, in order:

1. **Takes the CLI out of the `.pkg` here** with `scripts/extract-shipped-cli.sh`, and sends the
   bare binary — never an expanded `Amenbo.app`, which the hourly tick can start by bundle id. The
   `.pkg` is a path or the mac artifact of `--from-run`, and one for the other architecture is
   refused, the same way `install` takes one.
2. **Builds `verify-all` here with `--release`** and sends it with the scenarios and the fixtures.
   Nothing is built in the guest. The scenarios and fixtures folders in the guest are removed
   first: `verify-all` walks the whole folder, and a scenario this checkout no longer has would
   count as one of its own.
3. **Makes this checkout's fixtures path in the guest**, as a link to the fixtures sent. The CLI
   driver reads fixtures from the path it was compiled at and `verify-all` has no flag to say
   otherwise, so without it the roads that `copy-fixture` would fail in there.
4. **Moves the agents aside, runs `verify-all --bin <the shipped CLI>`, and puts them back.**

- **Scenarios narrow the run** the way `verify-all`'s positional arguments do. A path in the tree or
  a bare id both name the file of that name under `verification/scenarios/`; one that is not there is
  refused before anything is sent. None named is the whole set, which is what a release runs.
- **`--json`** is passed on: `verify-all`'s machine-readable roll-up goes to stdout, and devtool's own
  lines go to stderr, so `2>/dev/null` leaves the JSON alone.
- **The exit code is `verify-all`'s**: 0 when every scenario is green, 1 when any is red or errored,
  2 when there was nothing to run. devtool's own failures before the run (no VM, no `.pkg`, a build
  that failed) also exit 1, with a `devtool:` line saying which.
- The guest's screen is not claimed: nothing here opens a window. A dev GUI can be placed in the
  guest meanwhile.

### Host and guest drifting apart

Every command that reaches the clone compares `sw_vers -productVersion` on both
sides and says when they have drifted, on major and minor. **Nothing is stopped
over it**: what the guest is for is standing in for this machine,
and a guest several releases away stops standing in for it — but what it costs to
be wrong about that is a rebuilt golden.

The patch is left out on purpose. A guest one security update behind is the
ordinary state of an image republished weekly, and reporting it every single run
is how a warning stops being read.

## Env

- `AMENBO_HOME` — not read, **set**: `devgui cli` puts the task's own store there
  for the CLI it runs. It is Amenbo's own isolation seam, the same one
  `make verify` points at a mktemp store.
- `AMENBO_PANE` / `AMENBO_PANE_RESUME` / `AMENBO_SESSION` / `AMENBO_SESSION_DIR`
  — not read, **taken off**: a pane of Amenbo's talk window hands these down to
  everything started in it, and an `amenbo` that finds them answers as though it
  were inside the window — announcing to that pane what it did against a
  throwaway store. Every child devtool starts gets an environment without them
  (`run.go`'s `environ`). A child that wants a pane is handed one by name.
