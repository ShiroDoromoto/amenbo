// Command devtool is amenbo's portable developer-support CLI: a single static
// Go binary (no runtime, no venv) that can be dropped into any project. It gives
// a task the throwaway dev GUI it is verified in, and it stands up a fake outside
// world (fixtures.go) for verifying the GUI against answers the real one will not
// give on demand.
//
// The checkout a task is written in is a git worktree outside the repo, cut by
// `amenbo worktree start`:
//
//	<repo>/../<repo-name>-worktrees/<id>/   git worktree checkout on task/<id>
//
// Outside-the-repo is what makes it a pure development environment. With no repo
// `.amenbo` in its ancestry, amenbo commands run there (e.g. running the dev
// build for debug verification) cannot reach the real backlog — they fall to an
// isolated/throwaway store. That keeps two concerns physically apart:
//
//   - Project management (status/comment/done) → the PROD `amenbo` binary
//     run from the MAIN repo, against the real backlog.
//   - Debug verification (does my code work) → the worktree's dev build against
//     a throwaway store (e.g. `make verify`), inside the outside worktree.
//
// devtool holds the half of that isolation git cannot: a GUI bundle is installed
// machine-wide, so a worktree cannot contain one. A task gets its own throwaway
// dev GUI instead — its own identifier and app-data, seeded from the shared dev
// store. devtool seeds, drives and reclaims that instance (devgui.go); the
// Makefile builds it, so only the tasks that look at a GUI pay for one.
//
// The backlog is amenbo's and the checkout is `amenbo worktree`'s: devtool
// speaks to neither.
// Beyond the instance's app-data it provisions no amenbo store — isolation comes
// from the worktree living outside the repo plus `make verify`'s mktemp store.
package main

import (
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

func main() {
	args := os.Args[1:]
	if len(args) == 0 {
		usage()
		os.Exit(2)
	}
	switch args[0] {
	case "devgui":
		devGUICmd(args[1:])
	case "fixtures":
		fixturesCmd(args[1:])
	case "vm":
		vmCmd(args[1:])
	case "help", "-h", "--help":
		usage()
	default:
		logf("devtool: unknown command %q", args[0])
		usage()
		os.Exit(2)
	}
}

func usage() {
	logf(`devtool — amenbo developer-support CLI

Usage:
  devtool devgui seed      <id>
  devtool devgui cli       <id> [--no-build] [--vm] -- <amenbo args…>
  devtool devgui install   <id> --vm [--app <path.app|path.zip> | --from-run <run id>]
  devtool devgui pid       [<id>] [--front] [--vm]
  devtool devgui shot      [<id>] [--no-front] [--vm]
  devtool devgui rm        <id> [--vm]
  devtool devgui sweep     [--yes] [--vm]
  devtool fixtures refresh
  devtool fixtures gui     [--fail <face>=<status|timeout>] [--port n] [--app path] [--no-launch]
  devtool vm up | stop | rm | status
  devtool vm exec          [--front <guest pid>] [--window <title>] [--shell] -- <command…>
  devtool vm push          <local…> <remote>
  devtool vm pull          <remote…> <local>
  devtool vm screen
  devtool vm dismiss
  devtool vm golden        [--refresh | --prepare]
  devtool vm verify seed    [<path.pkg>] [--from-run <run id>] [--system-wide]
  devtool vm verify install [<path.pkg>] [--from-run <run id>]
  devtool vm verify run    <scenario.yaml>
  devtool vm verify step | log | pull | stop
  devtool vm verify cli    [<path.pkg>] [--from-run <run id>] [--json] [<scenario>…]

devgui seed  clone the shared dev store into the app-data of the task's own
             throwaway dev GUI, so the instance opens on the setup grown in the
             shared app rather than an empty one. 'make install-gui-dev
             AMB-T-ID=<id>' runs this and builds the bundle; an app-data already
             sitting there is left alone.
devgui cli   run an amenbo command against the store the task's own dev GUI
             reads, so a screen can be given something to show. The CLI is the
             worktree's own build (rebuilt first unless --no-build) pointed at
             that store with AMENBO_HOME, not a second CLI built for the task:
             what the app-data name fixes at build time is a directory, and
             that names the same one at run time. Arguments go after '--'.
             --vm writes the store of the instance in the VM, with the CLI its
             bundle carries (so the bundle has to be placed first; --no-build
             has nothing to skip there).
devgui install
             put the task's own dev GUI where it is to be driven from. --vm
             sends the bundle into the throwaway VM and gives it a store cloned
             from this machine's shared dev store; the guest needs neither Rust
             nor node. The bundle is the worktree's own build, or one a CI run
             made (devgui-build-manual.yml): --from-run downloads it, --app takes
             it already downloaded, and either is refused unless it was built
             from the worktree's HEAD. This machine
             stays the default destination and is the Makefile's own route
             ('make install-gui-dev AMB-T-ID=<id>'), so --vm is not optional
             here. It raises the VM if none is running -- when one is thrown
             away is a person's call, when one is raised is not.
devgui pid   print the pid of a running dev GUI, for the screen tool
             ('scripts/screen.swift') to aim at. The front window is whichever
             app is in front, which is rarely the one being verified; devtool
             matches on the bundle a process was executed out of, which names one
             instance exactly (each dev build also carries its own executable
             name -- 'amenbo-app-dev', 'amenbo-app-dev-<id>' -- against prod's
             'amenbo-app').
             Without an <id> it answers for the dev GUI this checkout launches
             (a task worktree's own instance ahead of the shared app); --front
             brings it forward first, since a window behind a Space cannot be
             found at all. --vm answers for the instance in the VM, where the
             pid is a pid in there -- what takes it is the screen tool in the
             guest, or 'devtool vm exec'.
devgui shot  capture that instance's own window and print the png's path. The
             screen tool is handed the pid and hands back the file: the id it
             shot by stays in there, so nothing here can aim a click by a
             rectangle -- press what a thing is called
             ('swift scripts/screen.swift click-named <pid> <name>') instead.
             An instance drawing more than one window is a question devtool
             cannot answer, so the tool refuses it rather than shooting
             whichever was in front: say '--window <title>'. It
             fronts the instance first, since a window behind a Space cannot be
             found at all; --no-front leaves the front alone. --vm shoots the
             instance in the VM with the screen tool in there and brings the png
             back out, so the path printed is one on this machine.
devgui rm    delete one task's instance — the installed bundle and its app-data
             both. They live outside the worktree, so removing the checkout
             leaves them behind; run this when the task is finished. --vm takes
             the one in the VM instead; throwing the VM away takes every
             instance in there at once.
devgui sweep list every per-task dev GUI on this machine and say which ones no
             worktree claims any more (a session that ended without 'devgui rm'
             leaves ~38MB of bundle plus a store behind). Reports only; --yes
             reclaims the orphans. An instance a worktree still owns is never
             touched, and if git cannot list the worktrees the sweep refuses
             rather than guess. --vm sweeps the VM instead, and it can only be
             asked from here: what makes an instance live is a checkout, which
             is on this machine, so the same command typed in the guest would
             refuse for good.

             The destination flag is the same everywhere: this machine unless
             --vm says otherwise, since a clone or a fork with one Mac has no VM
             at all. What --vm changes is only which machine is asked -- the
             names, the paths and the pid lookup are the guest's copies of the
             same ones.
fixtures     a fake outside world for GUI verification. 'refresh' captures
             latest.json from the real world (it is a copy, never written by
             hand); 'gui' serves it and starts the dev GUI pointed at it. --fail
             makes the face answer 429/500/404, or never answer at all — the
             responses the real address will not produce on demand, and so the
             branches nothing else reaches.
vm           the throwaway macOS VM the GUI is verified in. Driving a screen
             takes the keyboard and mouse of whatever Mac it runs on, so the
             screen is moved into a guest of the same arch and OS generation and
             the host's stays free. 'up' raises a clone of the golden (using the
             one already running if there is one) and prints its address; 'stop'
             shuts it down and keeps it, or leaves it running with exit code 3
             while somebody is using it; 'rm' throws it away — nothing here
             decides on its own that a session is over. 'exec' and 'push' reach in, 'pull' brings a file back out,
             'screen' compiles this tree's screen tool on the host and puts the
             binary in there, and 'golden' reports on the image clones are cut
             from, or takes it again with --refresh.
             'dismiss' takes down what the system is holding up over the guest's
             screen — a report of an app that quit, a prompt about letting one
             take connections, a notification set to stay until it is answered.
             One of those is a window above every app: a press inside it never
             reaches the app underneath, which stays in front and none the wiser,
             and no shot shows it, because what is shot is the window and not the
             screen over it. The screen tool refuses such a press and names the
             process answering for the point; this is the answer to that. It is
             typed rather than taken on a schedule: one screen is shared, and what
             goes may be the machine saying something worth reading. Host and guest macOS
             versions are compared whenever the clone is reached; a drift is
             said and never stopped over.
vm verify    walk a pre-distribution screen road inside that VM. The harness is
             not changed and nothing here repeats what it does — it still
             launches the shipped bundle, holds that pid, stands up the world
             and shoots one screen per step, which is why the harness moves into
             the guest rather than being driven from outside. 'seed' puts a
             build in there and stops, so the next install goes on over one
             instead of into a bare machine — with --system-wide it lands where
             a release from before the per-user move left one, which is the
             install that asks for a password once. 'install' sends and installs
             the shipped build (a path, or --from-run to take the mac artifact
             of a CI run), the harness, the scenarios and the screen tool — the
             install runs in the guest's own screen session, so that password is
             asked there and answered from here; 'run'
             starts one road and comes back when the first step is handed over;
             'step' sends one line and waits for what the harness says next; 'log' re-reads that without advancing; 'pull' brings the
             shots and the manifest back out; 'stop' ends a road walked away
             from, which otherwise goes on holding the screen against every
             dev GUI — a verdict is not an ending, and the evidence stays. The road itself is still walked by
             whoever is driving — the screen tool in the guest is how.
             'cli' runs the CLI set (verify-all) in there instead, against the
             CLI taken out of the shipped .pkg, with the real claude and codex
             moved aside for the length of the run and put back after it; it
             exits with verify-all's own code.`)
}

// parseAroundID parses `fs` over args in which the task id may sit on either side of
// the flags, and returns the id it found ("" if there is none).
//
// Go's flag package stops at the first non-flag word, so one `fs.Parse` reads only the
// flags that lead: in `devgui cli <id> --no-build` the flag goes unread. Peeling the
// leading word off as the id before parsing has the mirror failure — with a flag in
// front there is nothing to peel, the id stays empty, `fs.Parse` swallows it as a
// leftover nobody reads, and a command handed an id reports it missing. Looping takes
// both: each leftover leading word is a positional, and the rest is parsed again.
// Either order works, which is what every neighbouring tool (git, cargo, go itself)
// does. An extra positional comes back too, for the caller to refuse: two ids would
// silently start whichever came first.
func parseAroundID(fs *flag.FlagSet, args []string) (id string, extra []string) {
	for {
		fs.Parse(args)
		if fs.NArg() == 0 {
			return id, extra
		}
		if id == "" {
			id = fs.Arg(0)
		} else {
			extra = append(extra, fs.Arg(0))
		}
		args = fs.Args()[1:]
	}
}

// devGUICmd dispatches the `devgui` subcommands: the two that stand one task's instance up and take
// it down, the seeding CLI, the pid lookup, the window shot, and the report the machine-wide reclaim
// is the review for. `pid` and `shot` take an optional id (without one they answer for the checkout
// in hand); `sweep` takes none — the point there is the instances nobody named.
func devGUICmd(args []string) {
	if len(args) == 0 {
		usage()
		os.Exit(2)
	}
	sub := args[0]

	// One id per invocation: an instance's bundle and app-data are named after it, so a second
	// one is a typo, not a batch.
	refuseExtra := func(extra []string) {
		if len(extra) > 0 {
			logf("devtool: devgui %s takes one id, got extra argument(s): %s", sub, strings.Join(extra, " "))
			usage()
			os.Exit(2)
		}
	}

	switch sub {
	case "seed":
		fs := flag.NewFlagSet("devgui seed", flag.ExitOnError)
		id, extra := parseAroundID(fs, args[1:])
		refuseExtra(extra)
		id = mustID(id)
		if err := devGUISeed(id); err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
	case "cli":
		// The amenbo arguments are handed over after `--`, so a flag of theirs is never read as
		// one of ours (see splitDoubleDash).
		head, argv, ok := splitDoubleDash(args[1:])
		if !ok {
			logf("devtool: devgui cli passes its arguments to amenbo after `--`, e.g. `devtool devgui cli 696 -- task list`")
			os.Exit(2)
		}
		fs := flag.NewFlagSet("devgui cli", flag.ExitOnError)
		noBuild := fs.Bool("no-build", false, "run the CLI already built in the worktree, without rebuilding it")
		vm := fs.Bool("vm", false, "write the store of the instance in the VM instead of the one on this machine")
		id, extra := parseAroundID(fs, head)
		refuseExtra(extra)
		id = mustID(id)
		var code int
		var err error
		if *vm {
			// Nothing is built for the VM: the CLI there is the one the bundle carries. Refused rather
			// than ignored, so a line written for the old route says what changed.
			if *noBuild {
				logf("devtool: --no-build has nothing to skip with --vm — the CLI in there is the one the bundle carries, and nothing is built for it")
				os.Exit(2)
			}
			code, err = vmTaskCLI(id, argv)
		} else {
			code, err = taskCLI(id, *noBuild, argv)
		}
		if err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
		os.Exit(code)
	case "install":
		// The destination is named rather than defaulted: this machine is where a dev GUI goes
		// unless somebody says otherwise, and that route is the Makefile's own — it quits the
		// app, replaces the bundle and checks which frontend went in. Nothing here repeats it,
		// so a `--vm`-less call is one this command has no answer for.
		fs := flag.NewFlagSet("devgui install", flag.ExitOnError)
		vm := fs.Bool("vm", false, "put it in the throwaway VM instead of on this machine")
		app := fs.String("app", "", "place this bundle (a .app, or the .zip a CI run packs it in) instead of the worktree's build")
		fromRun := fs.String("from-run", "", "download the bundle from this run of devgui-build-manual.yml instead of taking the worktree's build")
		id, extra := parseAroundID(fs, args[1:])
		refuseExtra(extra)
		id = mustID(id)
		if !*vm {
			logf("devtool: devgui install puts an instance somewhere other than this machine — pass --vm; this machine's own is `make install-gui-dev AMB-T-ID=%s`", id)
			os.Exit(2)
		}
		if err := devGUIInstallVM(id, *app, *fromRun); err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
	case "rm":
		fs := flag.NewFlagSet("devgui rm", flag.ExitOnError)
		vm := fs.Bool("vm", false, "reclaim the instance in the VM instead of the one on this machine")
		id, extra := parseAroundID(fs, args[1:])
		refuseExtra(extra)
		id = mustID(id)
		if *vm {
			if err := vmRemoveTaskDevGUI(id); err != nil {
				logf("devtool: %v", err)
				os.Exit(1)
			}
			break
		}
		removeTaskDevGUI(id)
	case "pid":
		fs := flag.NewFlagSet("devgui pid", flag.ExitOnError)
		front := fs.Bool("front", false, "bring the instance to the front before printing its pid")
		window := fs.String("window", "", "with --front, raise the window with this title rather than leaving the app to choose")
		vm := fs.Bool("vm", false, "answer for the instance running in the VM instead of one on this machine")
		id, extra := parseAroundID(fs, args[1:])
		if len(extra) > 0 {
			logf("devtool: devgui pid takes one id at most, got extra argument(s): %s", strings.Join(extra, " "))
			usage()
			os.Exit(2)
		}
		if id != "" {
			id = mustID(id)
		}
		show := devGUIShowPID
		if *vm {
			show = vmDevGUIShowPID
		}
		if err := show(id, *front, *window); err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
	case "shot":
		// Fronting is the default here and opt-in for `pid`: a window behind another Space is not
		// on-screen, so it cannot be located at all, and one nobody fronted is shot with whatever
		// is over it. `--no-front` is for the caller who is capturing a state that fronting would
		// disturb.
		fs := flag.NewFlagSet("devgui shot", flag.ExitOnError)
		noFront := fs.Bool("no-front", false, "shoot the instance where it is, without bringing it to the front")
		window := fs.String("window", "", "shoot the window with this title (needed once an instance draws more than one)")
		vm := fs.Bool("vm", false, "shoot the instance running in the VM, and bring the png back out")
		id, extra := parseAroundID(fs, args[1:])
		if len(extra) > 0 {
			logf("devtool: devgui shot takes one id at most, got extra argument(s): %s", strings.Join(extra, " "))
			usage()
			os.Exit(2)
		}
		if id != "" {
			id = mustID(id)
		}
		shoot := devGUIShot
		if *vm {
			shoot = vmDevGUIShot
		}
		if err := shoot(id, !*noFront, *window); err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
	case "sweep":
		fs := flag.NewFlagSet("devgui sweep", flag.ExitOnError)
		apply := fs.Bool("yes", false, "actually remove the orphans (without it, only report)")
		vm := fs.Bool("vm", false, "sweep the instances in the VM instead of the ones on this machine")
		fs.Parse(args[1:])
		if fs.NArg() > 0 {
			logf("devtool: devgui sweep takes no arguments, got: %s", strings.Join(fs.Args(), " "))
			usage()
			os.Exit(2)
		}
		sweep := devGUISweep
		if *vm {
			sweep = vmDevGUISweep
		}
		if err := sweep(*apply); err != nil {
			logf("devtool: %v", err)
			os.Exit(1)
		}
	default:
		logf("devtool: unknown devgui subcommand %q", sub)
		usage()
		os.Exit(2)
	}
}

// mustID validates the task reference and returns its canonical form: the
// conversational number (digits only), with an optional leading '#' stripped.
// Requiring the number — not a ULID or an id-prefix — is what makes one task name
// exactly one instance and one checkout: paths() and the devgui names derive
// themselves verbatim from this string, so two references to the same task in
// different forms would otherwise address two differently-named app-data
// directories, and a sweep would read one of them as a stranger's. Pinned to the
// number, every route to a task lands on the same one.
func mustID(id string) string {
	canon, err := canonicalID(id)
	if err != nil {
		logf("devtool: %v", err)
		os.Exit(2)
	}
	return canon
}

// canonicalID normalizes a task reference to its conversational number (digits
// only), stripping an optional leading '#'. It rejects any other form (ULID,
// id-prefix, empty) — that rejection is the whole point (see mustID's doc).
func canonicalID(id string) (string, error) {
	id = strings.TrimPrefix(id, "#")
	if id == "" {
		return "", fmt.Errorf("missing <id>")
	}
	for _, r := range id {
		if r < '0' || r > '9' {
			return "", fmt.Errorf("task ref %q must be the conversational number (digits only, e.g. 696 or #696) — not a ULID or id-prefix, so one task names one checkout and one dev GUI instance", id)
		}
	}
	return id, nil
}

// paths resolves the main repo root and the per-task worktree dir for id. The worktree lives
// OUTSIDE the repo, in a sibling `<repo-name>-worktrees/` dir, so it has no repo `.amenbo` in its
// ancestry (see the package doc). The layout is `amenbo worktree start`'s, read back here rather
// than cut: an instance belongs to a checkout, and finding one means naming where it sits.
func paths(id string) (root, worktree string, err error) {
	cwd, err := os.Getwd()
	if err != nil {
		return
	}
	root, err = gitRoot(cwd)
	if err != nil {
		return "", "", fmt.Errorf("not inside a git repository: %w", err)
	}
	worktree = filepath.Join(filepath.Dir(root), filepath.Base(root)+"-worktrees", id)
	return
}
