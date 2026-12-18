<div align="center">

<!-- The mark is drawn on no ground of its own, so the page lays one: black on a light ground,
     white on a dark one. GitHub picks between the two by the reader's theme. -->
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/web/mark-inv-512.png">
  <img src="assets/brand/web/mark-512.png" alt="" width="120" height="120">
</picture>

# amenbo

**Task management for AI agents — the record lives outside the AI.**

<!-- The badges belong on one line of source: a single newline is a hard break in GFM, so one per line
     would stack them into a column. -->
[![License: Apache-2.0](https://img.shields.io/github/license/ShiroDoromoto/amenbo?color=blue)](LICENSE) [![CI](https://img.shields.io/github/actions/workflow/status/ShiroDoromoto/amenbo/ci-change.yml?branch=main&label=CI)](https://github.com/ShiroDoromoto/amenbo/actions/workflows/ci-change.yml) [![Release](https://img.shields.io/github/v/release/ShiroDoromoto/amenbo?label=release)](https://github.com/ShiroDoromoto/amenbo/releases) ![OS: macOS | Windows | Linux](https://img.shields.io/badge/OS-macOS%20%7C%20Windows%20%7C%20Linux-informational)

**[Download](https://amenbo.work/en/start/)** · **[Docs](#contents)** · **[Commands](#commands)**

</div>

**[amenbo.work](https://amenbo.work/en/)** — the site: what this is for, and the installers.

The context you build up with an AI goes down with it: the session ends, or you move to
another agent, and none of what you worked out is written down anywhere. Amenbo keeps it
on your machine instead — tasks and decisions as connected records in one SQLite store,
which an agent writes through the CLI and you read in the desktop app.

- **Outside the agent** — the record belongs to the store, not to a session, so it does
  not reset when the agent you are working with changes. It is one SQLite file on your
  machine, and `amenbo export` writes all of it out whenever you want.
- **Connected records** — tasks carry dependency edges, decisions cross-link to the tasks
  they bear on, `task done --report` keeps what was done, and `task reject --reason` keeps why
  something was dropped.
- **The spec is in the binary** — `amenbo agent --json` is what an agent reads to work
  here: how to work in this folder, plus every command's flags, arguments and examples.
  It ships with the build, so there is no command reference to drift out of date.
- **Automations** — a picture drawn once and walked by agents: each step is a prompt and
  an agent to carry it out, and the way out a step leaves through decides what runs next.
  Taking a task, filing one, closing it, fetching what a run starts from, splitting by a
  classification and cutting a worktree are Amenbo's own built-ins, so a prompt is left with what
  needs an agent's judgement. A run starts from a task it takes: one a person files under one of
  its roles, one a trigger files, or one filed from what a run goes and fetches. A role that starts
  by a trigger takes none: the trigger starts its run straight, handing it a title, notes, data and files.
  A run opens one terminal per step and reads back what the step reports, so what has been
  done and what comes next is in the store rather than in an agent's memory of it.

<!-- Folded, not dropped: these three say how the store is built rather than what it is for,
     and the opening screen is for the latter. -->
<details>
<summary>Three more, on how the store holds up</summary>

- **The folder is the boundary** — an agent started in a folder you bound operates that
  folder's project, and reading or writing another project's tasks, decisions or comments
  is refused with `out_of_reach`. One machine holds every project you have.
- **Safe to write from two places at once** — concurrent writers to the store are
  serialized by an exclusive file lock, and the database runs in WAL mode.
- **CLI-first** — a Rust core library does the domain work; the CLI is a thin shell on top of it.

</details>

> Status: the core, the CLI, and a desktop GUI are implemented. The store is a local
> SQLite database — the single source of truth. There is no server, and nothing leaves
> your machine.

<div align="center">

<img src="assets/gui-board.png" alt="The Amenbo desktop app: a board with To do / In progress / Blocked / Done columns, where each card shows its priority, its assignee — some of them the AI — and its AMB-T id" width="880">

<sub>The desktop app — the same store the CLI writes to, on a board.</sub>

</div>

## Contents

- [Installing and updating](#installing-and-updating)
- [Commands](#commands)
- [Making your AI agent read the spec](#making-your-ai-agent-read-the-spec-optional)
- [Reaching Amenbo from an AI that cannot open a folder](#reaching-amenbo-from-an-ai-that-cannot-open-a-folder)
- [Encryption at rest](#encryption-at-rest)
- [Layout](#layout)
- [Toolchain](#toolchain)
- [Build and run](#build-and-run)
- [Contributing](#contributing)
- [License](#license)

## Installing and updating

<details>
<summary>Per-OS installers, in-place CLI self-update, and verifying a download</summary>

On macOS and Windows Amenbo ships as a single installer that carries both the GUI and
the CLI (a `.pkg` and an NSIS `.exe`), published on this repository's
[Releases](https://github.com/ShiroDoromoto/amenbo/releases). Download the one for
your platform and run it — it installs the desktop app and puts the `amenbo` CLI on
your PATH in one step. The macOS `.pkg` is signed with an Apple Developer ID and
notarized, so it installs and launches with no warning. The Windows installer is not
yet signed, so its first run shows SmartScreen's **More info** → **Run anyway**; once
approved it does not recur.

On Linux the GUI is an **AppImage**, published on the same page: a single
self-contained file that needs no root — place it on your PATH yourself (e.g.
`~/.local/bin`) and run it. It carries the GUI only; the `amenbo` command comes from
the CLI installer, which is per-user too.

If a system-wide `.deb`/`.rpm` from an older release is still installed, retire it
yourself when you move to the per-user AppImage/CLI — the per-user build cannot (it is
not root): `sudo apt remove amenbo` on Debian/Ubuntu, or `dpkg -r amenbo` / `rpm -e
amenbo` elsewhere. The CLI reminds you once while a `/usr/bin` copy is still present;
on the stock PATH `~/.local/bin` wins, so a leftover copy is harmless beyond the
version skew.

To update, download the latest installer and run it again — it replaces both the
desktop app and the CLI at once (on Linux the new AppImage replaces the GUI, and the
CLI updates on its own path). Amenbo notices when a newer version is out (see the
update check below) and points you at that installer. A **standalone CLI** (installed
without the desktop app) can also update itself in place: `amenbo update --apply`
downloads the new CLI over TLS and swaps this binary — no installer, no elevation. A
CLI installed alongside the desktop app is managed by it and is updated with the app,
not on its own (`--apply` there points you back to the installer). An `--apply` keeps the
binary it replaces beside the new one, so `amenbo update --rollback` undoes the last update
offline — no download — if the new version misbehaves. Either way, applying an update is
always your explicit call — Amenbo never updates itself in the background.

**Verifying a download (optional).** Every release is built by this repository's
public CI, and each asset carries a build attestation signed with the release
workflow's GitHub OIDC identity — not a key on anyone's laptop. With the
[GitHub CLI](https://cli.github.com) you can confirm an installer was built from
this source at a known commit, and not tampered with or produced elsewhere:

```bash
gh attestation verify amenbo-darwin-arm64.pkg --repo ShiroDoromoto/amenbo
```

A pass means the bytes you are about to run came from this repo's release workflow.
Substitute your platform's asset name.

On the network, Amenbo keeps two layers apart. **Feature-side communication stays
at zero**: no telemetry, no phone-home, no central server — your task data never
leaves your device. What does go out is **infra-side**, and there are two kinds.

The **update check** reads a small manifest from Amenbo's own update endpoint to
notice when a newer version is out. That request carries no task data, is on
by default, and can be turned off (`amenbo config set update_check false`, or
`AMENBO_UPDATE_CHECK=0`). Only a released Amenbo makes it at all: a build that did not
come out of the release workflow has no version to be measured against that manifest, so it
does not ask — which is also what keeps this repository's own builds and test runs off the
endpoint. The check only reads that manifest; Amenbo never updates
itself in the background — downloading and applying a new version is always something you
set off yourself (`amenbo update`, or `amenbo update --apply` for the standalone CLI).

**The Viewer** is the one road your records themselves travel, and it goes nowhere of
Amenbo's: `viewer setup` stands a server up in **your own** Cloudflare account, and what is
put there is sealed with a key this device holds — so the account it runs in cannot read it
either. Nothing is carried until you have stood that server up, and the switch that stops it
is in this device's own settings.

</details>

## Commands

<div align="center">

<img src="assets/cli-demo.gif" alt="A terminal recording: a person binds a folder with amenbo init, files two tasks and finishes creating them, handing one to their AI; the AI then lists its mailbox, reserves that task, reads the spec for the command it needs, and closes it" width="880">

<sub>One store, two hands — the person files the work, their AI takes it (filmed from <a href="assets/cli-demo.tape">this script</a>).</sub>

</div>

<details>
<summary>The full command tour — projects, tasks, dimensions, decisions, automations, attachments, backup/restore, worktrees, notifications, the Viewer, hooks</summary>

The CLI surface is self-documenting: `amenbo <cmd> --help` and `amenbo agent --json`
are the authoritative spec (there is no separate command reference to drift out of date).

```bash
amenbo                       # today's tasks + suggested next actions (discover)
amenbo agent --json          # how to work here + an index of the commands (the AI's entry point)
amenbo agent --command "task add"   # one command's full spec — flags, args, examples
amenbo agent --full          # every command's full spec inline

# Projects, tasks
amenbo project add --name "Website refresh" --dir ~/work/website-refresh --view board
# Creating a task is two steps. What `task add` returns is still being created: it is on the
# board and in every listing, but out of the mailbox and refused a reservation, so you can
# draw its dependencies, premises and classification before anyone picks it up. Say the
# writing is finished with `task finish-creating` — nobody's approval is being asked for
amenbo task add --title "Wireframes" --project "Website refresh" --due tomorrow --priority high
amenbo task add --title "Pick colors" --project "Website refresh"
amenbo task finish-creating <n>            # each one, once it is written (<n> is what add handed back)
# Every id is the number amenbo shows you: task AMB-T-<n> is `<n>`, decision AMB-D-<n> is `<n>`
amenbo task depend <n> --on <m>            # <n> waits on <m> (dependency, not a subtask)
# A project may have several folders linked to it. Say which one a task is worked in
# (`--at` on add or update, `--clear-at` to take it back). Left out on add, it is the
# linked folder you typed it in, or the project's only folder; with several and typed
# outside them all, add asks for `--at`. It refuses nothing: nothing is stopped for
# being worked somewhere else
amenbo task add --title "Fix the mail face" --project "Website refresh" --at website-mailer
# A task can be worked under a role, one an automation of its project defines
# (`--role <id>` on add or update, the id `automation role-list` shows; `--clear-role`
# takes it off). It is not the assignee: handing a task back to a person leaves its role
amenbo task update <n> --role 3
# A task ends one of two ways. Work you carried out ends at `done`, with a report of
# what was done — it lands on the timeline as a comment, in the same write as the end
amenbo task done <n> --report "wireframes for all three pages, linked in the notes"
# Work you decided against ends here, not at `done` (a history that claims what never
# happened) or `delete` (the reasoning gone with the row) — the reason is required,
# and lands on the timeline as a comment
amenbo task reject <n> --reason "measured it — too thin to be worth the change"

# Dimensions: user-defined classification axes (categories, phases, or anything
# you need). New projects seed none — create the axes you want. --ordered gives
# the values an order; --time-axis marks the ordered time lane (roadmap stages),
# with ordering ("don't start later work yet") enforced by dependencies, not the axis.
amenbo dimension add --project "Website refresh" --name "Area" --ordered
amenbo dimension value-add Area --name "Design"
# Files a task or a decision on the axis. Here the kind code is required, not optional:
# the two number independently, so a bare number would not say which is meant.
amenbo dimension set AMB-T-<n> Area Design
amenbo dimension set AMB-D-<n> Area Design
amenbo task add --title "Palette" --project "Website refresh" --dim "Area=Design"  # or file it as you create it
# On a time-axis, each value spans a period; an open end means it is ongoing.
# A new task starts on whichever value covers today — never forced, always yours
# to change with `dimension set` / `unset`.
amenbo dimension value-add Era --name "Beta" --start 2026-07-08
amenbo dimension value-update Era Beta --end 2026-12-31
# --show-on-card puts the axis on the board's task cards, so a card says which value
# it carries without being opened. Off by default, and the axis carries the answer —
# it is the project's, not this device's.
amenbo dimension update Area --show-on-card true
# --required makes the axis refuse to be left empty: a task carrying no value on it
# cannot finish its creation, and the refusal names the axis. It bites at that one
# door, so raising it never disturbs a task already filed. The axis has to offer a
# value before it can demand one.
amenbo dimension update Area --required true
# --closable marks an axis whose values get retired rather than deleted — a release, a
# theme, anything the axis keeps raising and finishing. Closing a value files nothing
# new under it and takes nothing away: the tasks already on it keep it, and a filter
# naming it goes on answering, which a delete cannot do. Closed values leave the
# listings until --closed asks for them; reopening is free on any axis.
amenbo dimension update Release --closable true
amenbo dimension value-close Release v18.0.0
amenbo task list --filter "dim:Release=v18.0.0" --json   # still answers
amenbo dimension value-reopen Release v18.0.0
# --sequential reads the order as the stages the whole axis moves through: a task waits
# until every value ordered before its own is closed. It goes on an ordered, closable,
# single-select axis that classifies tasks, and says how many tasks it now holds back.
# Closing a value is refused while unfinished tasks are still on it, and the refusal
# names the filter that lists them.
amenbo dimension update Release --sequential true
# An axis and each of its values also carry a slug: a readable key for naming one
# outside Amenbo, where a display name may not go and an id says nothing. Lower-case
# letters, digits and hyphens, starting with a letter. Nobody has to pick one — a row
# is born with the key its id gives it — and `--slug` is there for the one somebody
# outside has to type. A reference resolves by id, then slug, then name.
amenbo dimension update Area --slug area
amenbo dimension value-add Area --name "Design" --slug design
amenbo dimension list --project "Website refresh" --json   # axes + their open values, keys included
amenbo dimension list --project "Website refresh" --closed --json   # the closed ones too
# Slice tasks by any axis. `dim:` repeats: different axes AND, the same axis twice
# ORs. `=none` = unassigned on that axis; `time_axis:` is sugar for whichever axis
# you marked --time-axis.
amenbo task list --filter "dim:Area=Design dim:Kind=none" --json
amenbo task list --filter "dim:Area=Design dim:Area=Copy" --json   # either value
amenbo task list --filter "time_axis:v2 done:false" --json

# Words are not one of the filter keys: `search` is the one place they go. It answers
# with the places a word is written — tasks, decisions, the comments on both, the labels
# either is filed under, the names of what is attached — one line per place, with an
# excerpt and where the record it points at stands. Words are ANDed; --filter takes the
# same grammar as `task list`, and since
# that grammar is task vocabulary, a search carrying one is a search of tasks. A project
# is an axis both sides carry, so it rides its own flag instead — narrowing to one keeps
# the decisions in the answer. Which record the words are on (--kind) and which face of it
# they are on (--face) are two axes judged apart, so naming both asks for their product.
amenbo search notification target --json
amenbo search rollout --kind decision --limit 5 --json
amenbo search rollout --kind decision --face comment --json   # the remarks on decisions
amenbo search backup --filter "status:todo" --json
amenbo search rollout --project "Website refresh" --json
amenbo search 12 --json                  # a word written as a ref pins that record to the top; a number
                                         # alone names both spaces, so this pins task 12 AND decision 12
                                         # (--kind keeps the side you name), and 12 goes on being a word

# Comments, assignees. There are exactly two: you (`me`) and your AI (`me-ai`).
amenbo config set human_name "Alice"        # change your own display name (ai_name renames your AI)
amenbo task assign 12 --to me
amenbo task add --title "Triage" --project "Website refresh" --to me --ai  # create + delegate (here to your AI) in one step
amenbo comment add 12 --text "waiting on client"
amenbo comment list 12                      # oldest first; each line starts with the comment's id
amenbo comment edit 42 --text "corrected"    # rewrite one in place (id, timeline slot and attachments stay)
amenbo comment rm 42 --yes                  # delete one posted by mistake (permanent, attachments go too)

# Attachments: ingest a file as a content-addressed blob (bytes kept out of the
# truth source), or attach an external link. Works on tasks, decisions, and
# individual comments (a comment's attachments are kept separate from its parent's).
amenbo task attach 12 ./design.png              # ingest a file (blob; mime from the file's extension)
amenbo task attach 12 ./design.png --name "the first cut"   # ...under a name of your own (it keeps the .png)
amenbo task attach 12 https://example.com/spec --url --name spec   # external link
amenbo decision attach AMB-D-<n> ./benchmark.csv
amenbo comment attach 42 ./note.png             # attach to one task comment (id from `comment list`)
amenbo decision comment-attach 7 ./note.png     # attach to one decision comment (id from `decision comment-list`)
amenbo attach ls AMB-T-<n>                       # list a task's or decision's attachments (the kind code names the space)
amenbo attach ls --task-comment 42              # a comment is named by a flag: the two comment tables number apart
amenbo attach open 3                            # open a blob (OS opener) or the URL (id from `attach ls`)
amenbo attach save 3 --out ./spec.pdf           # write a blob's bytes to a file (or a dir → its own filename); --force to overwrite
amenbo attach rm 3 --yes                        # remove (confirms without --yes; the file's bytes go with it once nothing else references them)

# Re-home a task to another project (a task belongs to exactly one project)
amenbo task move 12 --project "Mobile app"

# Commit SHAs: anchor a task to the git commits that implemented it (1 task : many).
# amenbo stores each SHA opaquely — it never reads git or knows which forge it lives on;
# the chain runs history -> task, since a public commit carries no store-local reference.
amenbo task commit-add 12 0123456789abcdef0123456789abcdef01234567   # full-length hex only
amenbo task commit-list 12                   # oldest first (git show <sha> goes the other way)
amenbo task commit-rm 12 <sha> --yes         # forget one (permanent)
amenbo task list --filter "commit:<full-sha>" --json # walk history -> task inside amenbo: which task(s) recorded this commit (an unknown SHA is empty, not an error)

# Dependencies: this task must wait for a blocker to be done first
amenbo task depend 13 --on 12                # 13 is blocked until 12 is done
amenbo task undepend 13 --on 12
# A task is ready when no blocker is open, every decision linked to it is settled and written
# out, its declared start day has arrived, it is no longer being created, and — on a --sequential
# axis — every value ordered before its own is closed; ready:yes hides what is not ready, ready:no
# lists what's waiting — and every task says which of the five is
# holding it back. Reserving a task that is not ready is refused (not_ready) — resolve the
# premise; there is no --force
amenbo task list --filter "ready:yes" --json
# start:future is the waiting queue on its own — what a start still ahead holds back (a day after
# today, or a time after now; start:today = the start has come, start:none = no start declared)
amenbo task list --filter "start:future" --json
# draft:yes is the same doorway onto the fourth premise — the tasks still being put
# together, which are listed like any other but cannot be reserved (draft:no is the rest)
amenbo task list --filter "draft:yes" --json
# waiting_on_values:yes is the doorway onto the fifth — the tasks waiting for a value before
# theirs to close
amenbo task list --filter "waiting_on_values:yes" --json

# Decisions: the premises that hold now (a Task sibling, not a task —
# no mailbox workflow, its own device-global number space)
amenbo decision add --title "SQLite as the source of truth" \
  --body "the local SQLite store is the single truth source" --project "Website refresh"
amenbo decision add --title "…" --body "…" --dim "Area=Core"  # or classify it as you record it
# ...an axis the project marked required is not demanded here: the record goes through and the
# response names what is still to classify, and the demand is read where the writing ends
amenbo decision finish-writing AMB-D-<n>      # end the writing: the draft flag goes down and the decision is settled
amenbo decision finish-writing AMB-D-<n> --reason "agreed after the perf review" # ...and note why (reason lands as a decision comment)
amenbo decision reject AMB-D-<n> --reason "the simpler one covers it" # turn down one still being written (draft -> rejected), with a reason comment
amenbo decision edit AMB-D-<n> --body "…refined rationale…" # edit title/body in place — still being written or settled alike (supersede to overturn; rejected is terminal)
amenbo decision comment-add AMB-D-<n> --text "revisited after the 10k benchmark — still holds" # discuss on the timeline (comments are the discussion around the body)
amenbo decision comment-list AMB-D-<n> --json # oldest first; --limit/--offset page
amenbo decision comment-edit 7 --text "corrected" # rewrite one in place (this edits a comment, not the decision's own body)
amenbo decision comment-rm 7 --yes           # delete one posted by mistake (permanent, attachments go too)
amenbo decision reopen AMB-D-<n>              # raise the draft flag again on one finished too soon (the status stays decided; editing needs no reopen)
amenbo decision supersede AMB-D-<n> --replaces AMB-D-<m> # record a replacement (chain)
amenbo decision amend AMB-D-<n> --amends AMB-D-<m> # partial revision (target stays current, not superseded)
amenbo decision builds-on AMB-D-<n> --on AMB-D-<m> # the premise: read it first, and revisit this one if it is overturned
amenbo decision delete AMB-D-<n> --yes        # retire a decision (permanent; supersede keeps it instead)
amenbo decision link AMB-D-<n> AMB-T-<n>       # cross-link a decision and its task
amenbo task list --filter "decision:AMB-D-<n> status:todo" --json # walk the link: the open work a decision produced
amenbo decision list --filter "task:AMB-T-<n>" --json          # ...and the other way: the decisions a task rests on
amenbo decision list --filter "status:decided draft:no" --json
amenbo decision list --filter "dim:Area=Design" --json           # the same axes the tasks are filed on, folded the same way (`=none` is unclassified)
amenbo decision list --filter "status:decided superseded:no" --with-body --limit 20 --json # bodies too (projection; composes with filter/paging) — read a bounded slice to scan for semantic contradictions (propose only; a human confirms as supersede/amend). To narrow by keyword, `amenbo search <word> --kind decision` says which ones to read

# Automations: a picture drawn once and walked, in three layers. An automation places library
# actions; an action holds steps; one step is one prompt and the ways out it may leave through.
# Who carries a step out is chosen where its action is placed. An edge says what happens after each
# way out is taken, and a wire hands one spot's result to the next. A run opens a terminal per step and
# waits for that step to report, so the loop belongs to the store.
# Taking a task, filing one, closing it, fetching, splitting by a classification or by an input, cutting
# and folding a worktree, and waiting are Amenbo's built-ins: actions it carries out itself,
# with no terminal and no prompt. One is placed on a picture as an action of its
# own, never put inside an action you wrote. A prompt is left with what needs an agent's judgement:
# the work itself, a review, how a PR and its CI are handled. A name in <angle brackets> below is a
# built-in's own, as `builtin-list` prints it.
# A role starts its round one of two ways (`role-add --starts-by`). One started by a task starts it at
# take_task, which takes a task of that role its filter finds and waits for one to turn up; a take_task
# placed anywhere else is refused by the launch check. One started by a trigger starts it anywhere but
# take_task, when a trigger aimed at it fires, holding no task. A launch is refused while a role starts
# its round nowhere. `start` hands the run nothing: work is a task filed under a role (`task add --role`,
# its files by `task attach`), for that take_task to take, or what a trigger hands on. fetch goes to a URL,
# a file path or a command set beforehand; placed in a round, what it fetches is filed through make_task.
# A way out of split_by_dim with no line drawn from it refuses no save and no launch: a task with that
# value stops the run there, so leave such tasks to the filter of the take_task. The app shows split_by_dim
# as "branch by a classification" and split_by_value as "branch by the input", each in its own
# language; the keys are what a command takes.
amenbo automation add --name "Work the queue"          # the picture itself; what every step is told first is Amenbo's own
amenbo automation builtin-list                         # take_task, make_task, fetch, split_by_dim, split_by_value, cut_worktree, fold_worktree, close_task, hand_back_task, defer_task, wait — with the names of what each reads, hands on and leaves by
amenbo automation place-add 3 --builtin take_task      # 31: where a run starts, first placed; reserves the first task its filter finds
amenbo automation cfg-set 31 --name "<filter>" --assignee me-ai --dim "Area=Core" # which tasks it takes (unanswered: the ones handed to the AI)
amenbo automation place-add 3 --builtin cut_worktree   # 32: the task's worktree, from the newest of the remote's default branch
amenbo automation action-add --name "Implement"        # 7: a unit worth using twice, in the library
amenbo automation step-add 7 --name "Implement" --prompt - --work-dir worktree # 11: one step of it = one terminal, run in the folder it is handed
amenbo automation port-add --action 7 --name worktree --kind value --required  # what the action takes in
amenbo automation wire-add --in-action --from 0 --from-port worktree --to 11 --to-port worktree # `0` is the action itself: what it takes in, handed to a step
amenbo automation action-entry-set 7 --step 11         # the step a placement of it opens first (the first one written already is)
amenbo automation exit-add --action 7 --name "gave up" # a way out a placement may leave by (every one has the done one and `*`)
amenbo automation edge-add --in-action --from 11: --exit-to # inside an action: leave it by a way out it declares
amenbo automation edge-add --in-action --from "11:gave up" --exit-to "gave up"
amenbo automation action-scope-set 7 --global          # move it to the device's library (into a project: --project)
amenbo automation place-add 3 --action 7               # 33: put that action on the picture; a step nobody chooses for falls back to its role's agent, then the agent chosen for the project (Agent in Project settings); with none, the launch is refused
amenbo automation agent-set 33 --step 11 --agent claude-code # who carries that step out at this spot, ahead of its role's default (--model too)
amenbo automation role-update 8 --name Implement --entry 31 --agent claude-code # the role it was born with (8, from role-list): where its round starts — take_task, as a role started by a task does — and the agent its steps fall back to; 31 then takes only a task of that role
amenbo automation role-add 3 --name Intake --starts-by trigger   # 9: a role a trigger starts with no task filed; its --entry is anything but take_task, and failed rounds cannot be filed to it
amenbo automation update 3 --failures-to 8           # where a failed round is filed: a role of it started by a task (8, from role-list) or `human`; the save and the start are refused until one is named
amenbo automation update 3 --failure-dim "Category=bug" # the classification a failed round's task is filed with, one axis at a time (the others keep theirs; --no-failure-dim takes all off); the save and the start are refused while an axis the project requires has none
amenbo automation update 3 --run-limit 4               # the most runs that go at once, all its roles together (1 to 100); written on the draft, the next launch takes it up once saved; --no-run-limit: as many as the headcounts come to
amenbo automation update 3 --priority on --priority-order 9,8 # rank its roles (every role once, by id from role-list, the first the top), so the higher one takes the next seat the run limit frees; written on the draft; role-update 8 --priority 2 moves one role
amenbo automation place-add 3 --builtin fold_worktree  # 34: leaves by its way out for unmerged while the branch is not in
amenbo automation place-add 3 --builtin close_task     # 35: done, with the commit handed to it recorded
amenbo automation edge-add --from 32: --to 33         # what happens after each way out (--max-times caps a way back)
amenbo automation wire-add --from 32: --from-port worktree --to 33 --to-port worktree
amenbo automation edge-add --from 33: --to 34
amenbo automation edge-add --from "33:gave up" --halt  # stop the run; the round is filed to --failures-to, its notes saying why and where it stopped, the step's report, the run, the task and how many times in a row it has stopped
amenbo automation edge-add --from 34: --to 35
amenbo automation edge-add --from "34:<unmerged>" --to 33 --max-times 3
amenbo automation edge-add --from 35: --to 31          # and on to the next task
amenbo automation place-add 3 --builtin wait           # 36: waits for as long as its <hours>, <minutes> and <seconds> add up to, then goes on by done
amenbo automation cfg-set 36 --name "<minutes>" --number 30 # (unanswered ones count as none) — put it between two spots to space them apart
# A wait with a time wired to its input <time> waits until then instead, the settings set aside. A run
# waiting there is not stopped when the app is closed: opened again, it goes on at the first look once its
# time has passed, and it holds its seat of the role and its place under --run-limit all the while.
# When a step falls over, its error way out (`<box>:*`) hands on three values: <kind>, the kind of
# failure, as one fixed word — could not start, exit code, timed out, bad output, auth, billing, limit or
# other; <reason>, why; and <time>, when it can be tried again (RFC 3339 in UTC, as a usage limit says
# it; empty where the failure says none). The kinds are put in English here, but the words themselves are
# the same in every language the app is shown in, and `amenbo agent --command "automation exit-add"`
# lists them as they are written; <limit> below stands for one of them. To go one way per
# kind, wire <kind> into split_by_value and name its ways out with those words, copied as they are. A
# value no way out is named — a kind Amenbo adds later included — and an empty one leave by <unmatched>,
# which is no failure of the step: with no line drawn from it, the run stops there and the round is filed
# to --failures-to, as an error way out with no line does.
amenbo automation action-add --builtin split_by_value --name "By the kind of failure" # 12: born with <unmatched>
amenbo automation exit-add --action 12 --name "<limit>" # one way out per value, named as the value is written
amenbo automation action-save 12
amenbo automation place-add 3 --action 12              # 37
amenbo automation place-add 3 --builtin wait           # 38
amenbo automation edge-add --from "33:*" --to 37       # Implement fell over: split on why
amenbo automation wire-add --from "33:*" --from-port "<kind>" --to 37 --to-port "<value>"
amenbo automation edge-add --from "37:<limit>" --to 38 # a usage limit: wait until it lifts...
amenbo automation wire-add --from "33:*" --from-port "<time>" --to 38 --to-port "<time>"
amenbo automation edge-add --from 38: --to 33 --max-times 5 # ...and try again
amenbo automation edge-add --from "37:<unmatched>" --halt # any other kind stops the run
# A way back is capped like any --to edge (--max-times, 10 unless given, counted for each task). The step
# it comes back to starts over: it reads its inputs again, each from the newest output of the box wired
# to it. A clean room step's folder is made afresh; a worktree and what is uncommitted in it stay. The
# agent carries no conversation over and starts from the beginning — so does a step a person talks to —
# and reads that it fell over before under "What has happened so far" (left out with --no-history).
amenbo automation action-save 7                        # keep what is inside the action as its next version, once its own check passes (`action-discard 7` throws away what is written since)
amenbo automation place-version 33 2                   # move a placement onto another saved version of its action — Amenbo never moves it by itself
amenbo automation save 3                               # keep the automation as its next version, once the launch check passes (`discard 3` throws away what is written since)
amenbo automation list                                 # what this project has, and how built each is
amenbo automation show 3                               # one whole definition, every spot resolved
amenbo automation show 3 --saved                       # ...as it was saved last, which is what a launch uses
amenbo automation export 3 --out review.json           # write the newest saved version out as one file, with the actions it places, to take into another project
amenbo automation import review.json                   # take that file in as a new automation with new actions; save it once looked over
# An automation written before automations had roles is kept only to be exported: it is not started or edited. Export it, rebuild it and import it as a new automation — or archive it and delete it
amenbo automation action-list                          # the library this project reaches
amenbo automation action-show 7                        # one action, and the picture inside it
amenbo automation action-show 7 --saved                # ...as it was saved last, which is what a placement put down now stands on
amenbo automation test-run 3                           # walk the draft through first: every step and the prompt each agent would get, with nothing started and nothing kept
amenbo automation start 3                              # away it goes, from the newest saved version (refused if never saved, and with no app up: the app opens the steps)
amenbo task add --title "Login loses the password field" --project "Website refresh" --role 7 --to ai   # hand it work as a task with one of its roles (from role-list); the start only opens the run, and that role's seat takes the task
amenbo task attach 42 ./issue.md                       # ...and attach what the task needs to it
amenbo automation trigger 4 --every 60 --title "Look over the inbox"   # ...or add a trigger that files that task every hour while the app is up, however busy its role is — the run takes it once a seat is free and the run limit leaves room; an automation may have several, each listed by `automation show` with its id
amenbo automation trigger 4 --every 60 --name "Inbox" --role 7 --title "Look over the inbox"  # ...called "Inbox" on the timeline of each task it files, which is worked under role 7 (one of this automation's, from role-list) and counted in that role's seats; left out, no name and the automation's first role
amenbo automation trigger 4 --when-idle --title "Look over the inbox"  # ...or whenever no seat of its role is taken, a minute after the last one it filed at the soonest
amenbo automation trigger 4 --when-idle --if-tasks "status:todo" --fewer-than 3 --title "Look over the inbox"  # ...only while fewer than 3 of the project's tasks are todo; --if-tasks alone files one whenever that holds
amenbo automation trigger 4 --when-idle --if-tasks "status:todo" --fewer-than 3 --if-tasks-role 7 --title "Look over the inbox"  # ...counting only the tasks worked under role 7 (one of this automation's)
amenbo automation trigger 4 --if-script /usr/local/bin/has-mail --title "Look over the inbox"  # ...or whenever that program writes {"version":1,"file":true} to $AMENBO_OUTPUT (its exit code only says it ran to the end); --script-arg and --script-timeout-minutes go with it, and it may be laid on the others too (on --every, it is asked every so many minutes, whether it says yes or no)
amenbo automation trigger 4 --if-script /usr/local/bin/next-issue --task-from-if-script  # ...the program writing {"version":2,"start":true,"title":"…","notes":"…","data":{…},"key":"…"} and its files in out/ next to that file: what it found is handed on in place of --title
amenbo automation trigger 4 --every 60 --title "Look over the inbox" --dim "Area=Core" --priority high --data '{"box":"support"}' --file /opt/notes/rules.md  # ...filed with that classification (an axis the project requires must be given one) and priority, the data closing its notes as a JSON code block, and the file read from that path each time and attached; a file not there starts nothing
amenbo automation trigger 4 --every 60 --title "Look over the inbox" --at website  # ...worked in that folder, one of the project's linked folders, by its path or name; left out, the project's only one, or none when it has none, and with several the trigger is refused until you name one (test-run --title takes --at the same way)
amenbo automation trigger 4 --if-script /usr/local/bin/next-issue --task-from-if-script --role 9  # ...aimed at role 9, started by a trigger: no task is filed: a pending start of that role is written, and a run takes it in a seat once one is free and the run limit leaves room, handed the title, notes, data and files (a prompt step reads them in its prompt, a script step in input.json's `start` and in/start/); none is written while a run of that role with the same key is running or paused, or a pending start of it with the same key is left — and a --when-idle, --if-tasks or --if-script trigger writes none while one it wrote is left
amenbo automation trigger 4 --every 60 --task-from-file /opt/notes/inbox-task.md  # ...the task read from that file each time instead of --title: a JSON object gives its title, notes, data, files and key ({"version":2,"title":"…","notes":"…","data":{…},"files":["/full/path"],"key":"…"}), any other file its first line as the title and the rest as the notes; a file not there starts nothing, and `automation show` says on the trigger's line when and why it could not start one
amenbo automation trigger 4 --when-idle --task-from-script /usr/local/bin/next-mail  # ...or written each time by that program, as {"version":1,"title":"…","notes":"…"} in $AMENBO_OUTPUT (or version 2 with data, a key and files in out/); --task-script-arg and --task-script-timeout-minutes go with it
amenbo automation trigger --trigger 12 --every 30 --title "Look over the inbox"  # ...write trigger 12 afresh, keeping its id, whether it is on, when it last filed a task and when it last could not start one
amenbo automation trigger --trigger 12 --off                                  # ...have it asked no more, kept as it is; --on has it asked again
amenbo automation trigger --trigger 12 --skip-next                            # ...skip its next time, moved on by one --every while it stays on (only an --every trigger with no --if-script)
amenbo automation trigger --trigger 12 --rm -y                                # ...take it away, the automation's other triggers left as they are
amenbo automation trigger-list --project 3            # the triggers of one project (every project's without --project; an AI reads its own): on or off, what holds each, and whether the triggers are held
# A round started by a trigger that stops where no way out of its step answers is filed to --failures-to like any
# failed round; its pending start goes back to waiting, and is taken again once the task filed for it is closed
amenbo automation stop 4                               # stop it starting new rounds: start is refused and its triggers file nothing, and each run pauses once its round is over (one waiting to take its next task — for a task to turn up, or for room — at once); --off lets it start them again
amenbo automation pause 7                              # ...at the end of the action under way (a wait under way included: the run pauses once its time is up)
amenbo automation pause 7 --before-next-task           # ...or where it would take its next task (one already waiting there pauses now)
amenbo automation cancel 7                             # a paused run ends canceled, handing the task back to todo and to the person
amenbo automation cancel 7 --force                     # ...or one still going, now: the step under way is cut off where it stands
amenbo automation acknowledge 7                        # a failed run has been seen: off the running tab, onto the history (whoever says it is kept)
amenbo automation launch-show 4                        # launch 4 (run-show names a run's launch): whether it is running, paused or ended, the most runs at once and the ranking of its roles beside the definition's, then each role: its place in the ranking, the definition's headcount, this launch's, the runs under way, the seats still to go, and whether it is stopped — and under it, how many of its tasks (or, for a role started by a trigger, its pending starts) wait to be taken, the first three, whether they wait for the most runs at once, and what keeps them waiting on a person where none is ready
amenbo automation launch-headcount-set 4 --role 2 --headcount 3  # 1 to 10, for this launch alone: raised, it takes tasks at once; lowered, a seat goes once its run finishes the task it is on
amenbo automation launch-headcount-reset 4 --role 2    # ...back at the definition's headcount
amenbo automation launch-limit-set 4 --limit 3         # the most runs that go at once in this launch alone (--no-limit for none): raised, runs start at once; lowered, a run past it ends once it finishes the task it is on
amenbo automation launch-limit-reset 4                 # ...back at the definition's most runs at once
amenbo automation launch-priority-set 4 --on --order 3,1,2  # rank this launch's roles alone (--off: the longest waiting goes first again): where the most runs at once holds them back, the higher role takes the next seat
amenbo automation launch-priority-reset 4              # ...back at the definition's ranking, on or off and the order both
amenbo automation launch-role-hold 4 --role 2          # stop the role once its task is done: its runs take no new task, its headcount stays
amenbo automation launch-role-release 4 --role 2       # ...take it up again, up to the headcount it had
amenbo automation launch-stop 4                        # stop the launch now, as closing its pane does: its runs are force-canceled and it ends (refused inside a step)
amenbo automation launch-stop 4 --stop-triggers        # ...and switch off the automation's triggers that are on, so none starts it again (`automation trigger --trigger <id> --on` switches one back on)
amenbo automation trigger-pause --for 1h               # hold the bound project's triggers for an hour (`--for today`, or `--until-resume`); `--all-projects` holds every project's (a person's)
amenbo automation trigger-resume                       # ...resume them before then; a trigger whose time came while they were held starts once
# Inside a step's own terminal, the agent carrying it out reports through two more: `automation
# step-out` (each thing it hands on) and `automation step-done` (the way out taken — by the id the
# step's text lists for it — and what it did). The task the run works is taken by a built-in, never
# by the step. Those two, with `list` / `show` /
# `action-list` / `action-show` / `run-list` / `run-show` to read where it stands, are all that
# terminal reaches — every other verb here is typed outside a run. Past `automation`, it still files
# tasks and changes their edges and fields (`task depend`, `decision link`, `dimension set`, `task
# update`); a task's status and who it is assigned to stay the run's, and no decision is written there.
amenbo automation run-list --task AMB-T-<n> --json     # the runs that worked one task
amenbo automation run-show 7                           # one run in full, step by step, and whether it is waiting for room

# Status and data ownership
amenbo status                               # overdue / today / in-progress summary
amenbo task list --filter "done:false due:today priority:high" --json
amenbo task list --filter "status:todo,in_progress priority:high,medium" --json # a key takes a set of values (comma = any-of)
amenbo export --out ./amenbo-export         # everything: a directory — export.json plus every attachment's bytes
amenbo export > ./amenbo-export.json        # ...or the same JSON on stdout (records only — a stream cannot carry files)
amenbo backup ./everything.amenbo-backup      # archive: the store plus its attachments (disaster recovery)
amenbo restore ./everything.amenbo-backup --yes # destructively restore this device from the archive

# A checkout of the task's own. Where it goes is not a question anyone is asked:
# `<the repository's parent>/<its name>-worktrees/<id>`, on branch `task/<id>` — beside the
# project rather than inside it, since a checkout cut within inherits the project's pointer.
# What `start` writes on stdout is one `cd` line, so the line is run rather than read.
eval "$(amenbo worktree start 123)"         # ...or `iex (amenbo worktree start 123)` in PowerShell
amenbo worktree finish 123                  # take it and its branch away — refused while there is work nobody committed, or commits main does not have
amenbo worktree finish 123 --force          # ...or discard both on purpose (the only way to); a branch left with no worktree is deleted too

# Notifications: where this device can send, and what each project reports through it. A
# connection is written once under a name, and a project selects from that shelf — so a
# webhook that changes is one edit rather than one per project.
amenbo notify target-add --kind slack team  # raise it on the shelf under a name; the connection itself is written next
printf %s "$WEBHOOK" | amenbo notify target-set 1 --secret -   # `-` reads it from stdin, keeping it off argv and out of shell history
amenbo notify target-list                   # the shelf: every connection, its kind, and which one a new project starts on
amenbo notify target-test 1                 # send one message through it, to see it arrive
amenbo notify use 1                         # this project reports through that connection (`notify unuse` takes it back off)
amenbo notify event task.done               # ...and reports this (`--off` stops one); `notify on` / `notify off` is the whole project's switch
amenbo notify                               # both halves at once: the shelf, and what this project does with it

# The Viewer: read this store on a phone. The server stands in your own Cloudflare account,
# and what is put there is sealed with a key this device holds — so the account it runs in
# cannot read it either. There is one read code, not one per phone.
printf %s "$CF_API_TOKEN" | amenbo viewer setup   # stand the server up (the token is taken on stdin and written down nowhere)
amenbo viewer qr                            # draw the read code for a phone's camera — it carries the key, so the screen is the whole path
amenbo viewer send                          # carry what has moved; `viewer phones` asks the server who may read, `viewer revoke` takes them all off

# Keep amenbo's refs out of what leaves the store — an id resolves only for
# someone holding it, so `AMB-` refs are noise in a commit, a diff or a PR body.
# Read-only: it reports `path:line` and exits non-zero, and never edits anything.
amenbo lint                                 # the staged diff: what the commit is about to add
amenbo lint .git/COMMIT_EDITMSG             # ...or a file — what git hands a commit-msg hook
amenbo lint --stdin < message.txt           # ...or piped text. Needs no store, so CI answers the same

# Run that lint on every commit: `pre-commit` reads the staged diff, `commit-msg` reads
# the message (git offers it nowhere else). Installing writes into your git plumbing, so
# amenbo asks once — for the lint as a feature — and that one answer covers every repository
# it works in, the ones you bind later included. It owns only its own marked block: where a
# hook from husky, lefthook or your own hand already sits, amenbo slips its block in after the
# shebang and both run, leaving that hook untouched; uninstall takes only the block back out.
amenbo hooks install                        # wire the lint hooks here (`git commit --no-verify` bypasses them)
amenbo hooks status                         # what is in each hook slot, and what this device answered
amenbo hooks uninstall                      # remove amenbo's hooks here, and opt this repository out

# Have this machine's own scheduler wake amenbo once an hour, so what a day owes gets
# said with no app open and nothing of ours left running. What is registered carries no
# meaning — amenbo works out once awake what is due — so however much comes to depend on
# it, this stays one row in your system settings, and switching that row off stops all of
# it. Registering writes into your scheduler, so amenbo asks once, for this device. On macOS
# that row outlives `tick uninstall`: the OS keeps its own record of it, amenbo has nothing
# further to take away, and nothing runs behind the row that is left.
amenbo tick install                         # register it (idempotent — run it again after an upgrade)
amenbo tick status                          # what the scheduler is holding, and what this device answered
amenbo tick uninstall                       # take it away, and record that this device does not want it

# The look, as a file. A skin is one zip — `skin.yaml` at its root beside the pictures, icons
# and face it names — kept beside the store and handed from person to person as an
# attachment. Nothing in it runs, and the `:root { … }` built from it is amenbo's own. One is
# worn at a time, and which one is a device setting, never synced. All of it is here as well
# as in the window, because a skin's one failure mode is a window nobody can read — and the
# way back is from out here: `skin use none`, or `skin use high-contrast`.
amenbo skin template ./my-skin.zip          # every name a skin may set, at this build's own values
amenbo skin validate ./my-skin.zip          # what would be dropped, and what falls under WCAG AA
amenbo skin add ./my-skin.zip               # take it in (a name already held needs --yes)
amenbo skin list                            # what is held, and which is on
amenbo skin use my-skin                     # wear it (`use none` goes back to the built-in colours)
amenbo skin write-out my-skin ./copy.zip    # the file it arrived in, byte for byte
amenbo skin rm my-skin                      # take it off the device

# Have this folder's AI run `amenbo agent` at session start, through its own tool's
# session-start hook. Unlike the lint hooks above, amenbo writes nothing here: it
# hands over a request to give the AI you work with (stdout is that text, and
# nothing else), and records the answer you gave when it asked. See "Making your AI
# agent read the spec".
amenbo agent-hook snippet claude-code       # the text for one tool (claude-code / github-copilot / cursor / codex-cli / gemini-cli)
amenbo agent-hook snippet cursor --copy     # ...onto this machine's clipboard instead
amenbo agent-hook answer yes                # record what a person answered, for this project

# Serve a folder or more over MCP, for an AI that cannot run amenbo in the folder
# itself. A host starts this, never a hand — what goes over the two streams is
# JSON-RPC. See "Reaching amenbo from an AI that cannot open a folder".
amenbo mcp --dir /path/to/a /path/to/another  # one server, and a call names one

# Identity
amenbo whoami                               # this store's identity
amenbo init --name Alice                    # create the store (genesis)
```

Output and conventions:

- Read commands (`status`/`list`/`show`/`config`/`doctor`/`validate`/`lint`/
  `project`/`dimension`/`user`/`comment`/`decision list`/`decision show`/
  `hooks status`) support `--json`.
- Write commands return a common envelope (`ok`/`action`/`noop`/`changed` + the
  resulting resource) under `--json`.
- Destructive operations (`delete`, …) prompt by default; pass `--yes`/`-y` for
  non-interactive use. Exit codes: `0` success, `1` error, `2` bad arguments.
- `export` is one way: Amenbo writes your data out, and has no command that reads
  it back in. Putting your own data back is `restore` from a `backup` archive.

**Crash & corruption safety.** The store is a SQLite database in WAL mode, so a
crash mid-write never leaves a half-written store — an interrupted write rolls back
to the last consistent state. Two complementary nets sit on top, with distinct roles:

- **`amenbo export`** — a portable, human-readable dump you can run anytime. This is
  the format for *migration, inspection, and data ownership* (no lock-in), and it is
  **one way**: it hands your data to whatever you move to next, and nothing reads it
  back into Amenbo (the way back is a `backup` archive and `restore`). It covers
  **everything** — this device's database, every project in it — and there is no
  narrower shape: an excerpt or a human-readable table would not get you moved. With
  `--out <dir>` it writes a directory: `export.json` (the records) next to
  `attachments/`, holding every attachment's actual file, laid out under the task or
  decision it hangs on — a one-way export that left the files behind would not be
  taking your data with you. With no `--out` the same JSON streams to stdout for
  piping (records only — a stream has nowhere to put the files). An AI never gets
  that stream: the whole device's content landing in a caller's terminal is what a
  closed reach is closed to, so a call of theirs with no `--out` writes
  `amenbo-export-<UTC stamp>` under the current folder and answers with its path.
- **`amenbo backup [path]`** — a byte-faithful physical snapshot for *disaster
  recovery*. It bundles everything on this device — one database, holding every project —
  into one verified `.amenbo-backup` archive at `path`: the database is snapshotted via
  `VACUUM INTO` (no torn DB+WAL of a hand-copied file), bounded-verified (integrity check +
  a COUNT probe, never a full load, so a huge store won't stall it), and stamped with its
  format generation in a `manifest.json`.
  Attachment bytes ride along: every blob is bundled beside the snapshot, so a
  restore on another machine brings the files back, not just the rows that point at them.
  To recover, `amenbo restore <path>` destructively replaces the database with the archive's;
  the snapshot is gated on its generation before anything
  is swapped in (all-or-nothing), the previous truth source is set aside with a timestamp, and
  a mid-swap failure rolls back — so a bad restore can never leave you worse off. An archive
  from a *newer* Amenbo is refused (update first), and so is one written before the store became a
  single database (restore it with the Amenbo that wrote it). Both prompt and allow cancellation.
  Restore replaces the database rather than reading it, so it is the one command that still runs
  when this build cannot open the store at all — which is what makes the backup a real way back
  when a *newer* Amenbo has already carried your data past this one (there is no downgrade).
  Save the archive wherever your own backup regime keeps files — an external drive, an iCloud
  folder — so it survives a lost PC; recovery needs no key or passphrase on any machine.
- **Older archives** — an archive written before the store consolidation (several stores plus a
  root overview store) is refused rather than partially applied: restore it with the build that
  wrote it. That shape is the only place several stores still appear — a device this build opens
  holds one database, and its archives carry one snapshot.

Neither carries key material: Amenbo holds no secrets or encryption keys at all, so a
backup or export has nothing sensitive to include (machine-local identity — the display
name and hardware binding — is likewise left out of an archive, so a restore never
overwrites the destination machine's identity). The store itself is plaintext (see *Encryption at rest*
below), so an archive or snapshot is self-contained — recovery needs no key or
passphrase on any machine.

At the start of every command Amenbo also runs a read-only integrity check of the store and
prints a warning if anything looks off — it never repairs automatically (use `amenbo doctor --fix`
for that, which also sweeps attachment rows whose record is gone and reclaims the files
nothing references any more). Turn it off
with `amenbo config set startup_integrity_check false`. The app warns on launch too, and
adds the bound folders whose `.amenbo` pointer is gone or still in a legacy format — an AI
started there would not reach the project, and nothing else would have told you. The full
face is under *Settings → Integrity*: press the check there and it lists everything `amenbo
doctor` finds — the store and this machine's bound folders — and runs the same repairs, so the
CLI is never required to fix what the app shows you. It checks when you press and not when you
open the screen: the folder half of it starts git three times per bound folder, and everything
that needs a hand has already been said on a banner.

</details>

## Making your AI agent read the spec (optional)

<details>
<summary>Point your AI at the agent spec, wire your tool's session-start hook, and how the binding bounds its reach</summary>

`amenbo init` writes a small managed block into the folder's `CLAUDE.md` /
`AGENTS.md` whose one job is to tell the AI: *before you work here, run `amenbo
agent --json` and follow it.* That block is a thin, frozen pointer — the actual
workflow and rules live in `amenbo agent --json` (in the binary, so an update
ships them immediately), not duplicated in the block. In a terminal an automation
run opened for one of its steps, the same command answers with that step's own
short entry instead — what the step is, and the commands it reaches.

**The binding is also the AI's reach.** An AI (`--actor ai` — the one way a facet
is declared) started in a bound folder operates that folder's project and nothing else: it
cannot name another project (`--project` and the `project:` filter are yours, not
its), and reading or writing another project's tasks, decisions or comments is
refused with `out_of_reach`. So one machine can hold every project you
have while an agent you start in one of them only ever sees that one — the folder
you launch it in is the boundary, and you draw it with `init` / `bind`.

Whether the agent actually runs `amenbo agent --json` still depends on the agent
reading that block. To have the instruction arrive over the protocol instead, wire
your tool's **session-start hook** — an **opt-in** step whose text Amenbo hands
you:

```sh
amenbo agent-hook snippet claude-code          # the text to give the AI you work with
amenbo agent-hook snippet cursor --copy        # ...or straight onto the clipboard
```

What it prints is a **request**, written to be handed to that AI: it carries the
settings, the file they belong in, and that whatever is already in that file
stays. So a folder whose settings are not empty needs no merge worked out by hand,
which is the case for everyone who already has hooks of their own.

The catalog covers the five providers whose wiring is a settings file and nothing
more — `claude-code`, `github-copilot`, `cursor`, `codex-cli`, `gemini-cli` — and
the argument refuses any other name, listing the ones it takes. The settings are
deliberately not reproduced here: each provider spells its hook differently (JSON
depth, event casing, which key carries the command) and each revises that format
on its own schedule, so a copy in this file would go stale with nobody noticing.
The command reads the catalog inside the binary you are running, which an update
replaces.

**Amenbo writes no settings file.** `agent-hook snippet` puts that text on stdout
and nothing else — so it pipes into a clipboard — and says on stderr which file it
is about; `--copy` takes the clipboard route and prints the text on stderr as it
goes, so you read it before you hand it on. Whether to give it to an AI, and what
that AI then changes, stays yours. When Amenbo asks whether this folder's AI may
be started on Amenbo at all, `agent-hook answer <yes|no>` records what you said and
touches no settings file either; a `no` only stops the asking, and the text stays
available.

What the hook injects is the **launch instruction** — the same line the managed
block carries — and **not** the output of `amenbo agent --json`: the spec is 40 KB
(~12k tokens), and an agent that has the instruction runs the command itself, so
injecting the spec as well puts the same content in the context twice. What the
hook adds over the block is reach, not content — the instruction arrives over the
protocol instead of depending on a file being read. It also closes the gap where
`init` writes the block mid-session (so it does not bind until the *next* one).

**"Wired" is as far as anyone can tell you.** Amenbo reads those settings files
and reports whether the wiring is written in them; it never claims the hook fires.
What happens after that is outside Amenbo — some providers load project-level
settings only under trust, some do not feed a session-start hook's output into the
context at all, and a release has been known to stop it firing. This is why the
managed block stays in place whatever the hook says: it is the one receiver that
survives every provider.

</details>

## Reaching Amenbo from an AI that cannot open a folder

<details>
<summary>The MCP server: one folder per server, three tools, and the two things it will not pass through</summary>

Everything above assumes the AI you work with can run `amenbo` in the folder
itself. Some cannot — a chat that has no terminal, or a tool whose commands run in
a sandbox somewhere other than your machine. For those, `amenbo mcp` speaks **MCP**
(JSON-RPC on stdin/stdout), and the host you configure starts it.

It is a **mediator, not a second Amenbo**. Every tool call re-runs the same
executable in the folder that call named and hands back what that run wrote, so
the startup, the integrity check and the reach are the CLI's own — and a folder
that is not bound is refused in the words you would read typing there yourself.

|  | CLI | MCP |
| --- | --- | --- |
| How the AI reaches Amenbo | runs `amenbo` itself | calls a tool on a server the host started |
| Where the project comes from | the folder the AI was started in | the folder the call names, out of the ones in the host's settings |
| How many projects one setup reaches | whichever folder it is standing in | the folders you listed, one per call |
| Which commands | all of them | all of them, less `bind` and `init` |
| Who declares the facet | whoever types `--actor` | the server, and it is always `ai` |

**You choose the folders; the AI chooses which one this call is for.** They arrive
on the command line the host was given, so nothing sent over the streams widens
that set, and naming a folder outside it comes back out of reach with the set
itself in the answer. Naming one is required even when you listed a single folder:
a default would put a call somewhere nobody said.

Three tools: **`agent`** (how to work in one folder, in full), **`agent_command`**
(one command's spec), and **`run`**, which types the words you would have typed
after `amenbo`. Each takes the folder it is for, and each carries the list of the
ones it may be called for, so the first call is already right about where it is
going. Passing the words through is what keeps `amenbo agent` the single
description of what can be typed, rather than one tool definition per command
going stale beside it.

Two things are named rather than passed through. The **facet** is the server's to
declare — an `--actor` the caller wrote is dropped and `ai` put in its place, since
one that could say `human` would have an AI's writes recorded as yours and its
reach widened past the bound project. And **`bind` and `init` are refused**: either
would let the AI re-point the folder it was given and step outside it, which is the
whole shape this rests on. Nothing else is added — `--yes` least of all, so a
destructive command still stops at the confirmation you are the one to give.

**Set it up from the desktop app, under "Connect via MCP".** The screen is the
app's rather than the project's, because a server is one per app: each app is
listed with whether it already holds one and which folders it reaches, and you
tick the projects that app may reach. Pressing the button writes the whole
selection, so the second time round is the same move as the first. A project's
settings screen carries a folded line pointing at that screen; the screen that has
just made one carries a plain line instead, and following it opens the screen with
the project you came from already ticked.

One app cannot run a command at all, so for that one Amenbo writes a file you open
and the app takes the server from it — with your selection baked in as the value
its own settings open on; every other app has an AI of its own, which is handed the
request and does the merge, the same way `agent-hook snippet` does. The settings
themselves are deliberately not reproduced here — each host spells them differently
and revises that format on its own schedule. What is stable is the line the server
is started with, for anyone who keeps their settings by hand:

```sh
amenbo mcp --dir /path/to/a/folder /path/to/another
```

One `--dir` takes them all — a folder that is not there is dropped with a line on
the host's log, and only a set with nothing left in it is refused. That is not a
command to type at a terminal: what goes over the two streams is JSON-RPC, so
typing it only leaves a process waiting for a protocol nobody is speaking.

</details>

## Encryption at rest

<details>
<summary>Plaintext store; on-device secrecy via full-disk encryption</summary>

The truth source is **plaintext** SQLite. Amenbo does not encrypt the store at the
application layer — on-device secrecy is delegated to the operating system's
full-disk encryption (FileVault on macOS, BitLocker on Windows), the standard
whole-disk protection for a single-machine, local-only tool. There is nothing to
turn on.

A store that a much earlier version wrote encrypted (SQLCipher) is no longer migrated
automatically: open it once with a transitional build (the one that shipped the
decrypt-on-open step) to convert it to plaintext before using this build. A new or
already-plaintext store needs nothing.

Concurrent writers to the same store are serialized by an exclusive file lock, so
nothing is lost. Different stores (different `AMENBO_HOME`) never contend, which is
what makes single-machine multi-store isolation safe.

</details>

## Layout

The directory tree is in [CONTRIBUTING.md](CONTRIBUTING.md#the-repository-tree),
with the rest of what a contributor needs.

Design points:

- **Persistence**: the local store is a single SQLite file — the single source of
  truth the queries run against. JSON is an export format you can produce anytime
  (`amenbo export`).
- **IDs**: the id **is** the conversational number — a task whose id is `<n>` is shown
  as `AMB-T-<n>`, a decision whose id is `<n>` as `AMB-D-<n>`. Numbers are device-global
  (one number names one task anywhere, no project context needed) and come from two
  sibling spaces, which the kind code disjoins. Every ref Amenbo shows carries the
  `AMB-` namespace, so it is self-declaring: another tracker's `T-<n>` is never
  mistaken for one of these. Reading is looser than writing — the bare forms
  (`<n>` / `#<n>` / `T-<n>` / `D-<n>`) still parse, so a ref pastes straight back.
- **Ordering**: fractional index; a task's placement (project, order) lives on the
  task itself. Classification (categories, phases, or any axis you define) is
  expressed with user-defined **dimensions**, not a fixed hierarchy.
- **Relationships**: a single dependency edge (`task depend`). There are no
  subtasks — decompose larger work into separate tasks linked by dependencies.
- **Deletes**: physical and irreversible. Deleting a project deletes the tasks,
  decisions and dimensions under it. To keep something without seeing it, archive
  it (`project archive`) instead.
- **One task, one project**: a task belongs to exactly one project; `task move`
  re-homes it — a row changing hands inside one database, not a copy.

## Toolchain

Pinned Node + Rust, one-shot setup, and the macOS-only GUI note:
[CONTRIBUTING.md](CONTRIBUTING.md#toolchain).

## Build and run

Build, the fast/full test split, the nextest + shell gates, and where data lives:
[CONTRIBUTING.md](CONTRIBUTING.md#build-and-run).

## Contributing

Issues — bug reports, questions, feature ideas — are welcome. For pull requests,
please open an issue to discuss first; see [CONTRIBUTING.md](CONTRIBUTING.md). Taking
part means holding to the [Code of Conduct](CODE_OF_CONDUCT.md). To report a security
vulnerability, don't use a public issue — follow [SECURITY.md](SECURITY.md).

## License

Apache License 2.0 — see [LICENSE](LICENSE). Copyright the Amenbo authors.

The license covers the code. It does **not** grant any right in the **Amenbo name or
the logo** (the water strider): Apache-2.0 grants no trademark rights, so a fork that
redistributes this code must carry its own name and mark.
