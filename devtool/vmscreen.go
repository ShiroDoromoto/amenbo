package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"syscall"
)

// The guest has one screen, and two roles reach for it.
//
// A pre-distribution road walks it a step at a time (`vm verify …`), pressing the shipped build by
// coordinates. An implementation session puts its own dev GUI in there (`devgui install --vm`) and
// opens it. On 2026-09-05 the two met: six task instances went into the clone while a road was
// walking, and the road's shots came back with somebody else's window in front of the app it was
// pressing — a run that had stopped working, several steps away from the reason.
//
// Two claims settle it, because the two roles are held by different things.
//
//   - **A command on this machine** holds the screen for as long as it runs. That is a lock on this
//     side, taken by everything that drives the guest's screen — the flock form the dev GUI build
//     lock uses (`scripts/devgui-build-lock.sh`), for the reason that one gives: the kernel drops
//     it when the last descriptor closes, so a session killed part-way leaves nothing a later one
//     has to break by hand.
//   - **A road being walked** holds it for as long as the run lasts, which outlives the command
//     that started it — a road is walked from separate commands with nothing alive between them.
//     Nothing is written for this one: the harness process in the guest *is* the claim, and it
//     clears itself by ending.
//
// The two are read asymmetrically, on purpose. A road being walked turns a dev GUI away, and does
// not turn away the road's own next command: `vm verify run` already takes a stopped run's app down
// and starts over, and whoever types it is the one walking that road. A road nobody is going to walk
// again leaves by `vm verify stop`, which is the only thing that ends the claim without ending the
// machine.
//
// The command claim is taken two ways, and which one a command takes follows from how long it holds.
//
//   - **Turned away** (vmTakeScreen) is for a command that holds the screen for minutes — a dev GUI
//     placed in the guest. Queuing behind one of those is indistinguishable from a hang.
//   - **Waited for** (vmHoldScreen) is for the short lines that drive it: `vm exec`, and the front
//     a `devgui pid` / `devgui shot` takes before it reads. `vm exec` is how the screen is driven
//     at all — one line brings a window to the front and presses it, and the whole of it is under a
//     second. What that line has to be protected from is somebody fronting another window between
//     the two halves — a press that lands on the wrong app and still exits 0. Turning the second
//     driver away there would break the very command the lock exists to let through, so it waits
//     its turn instead. `devgui shot` is the same shape on the other side of the screen: it holds
//     from the front to the capture, or what comes back in the png is whatever went in front.

// vmScreenLockName is the lock file's name, beside the per-id build locks in the same directory.
const vmScreenLockName = "amenbo-vm-screen.lock"

// vmScreenLockPath is where the claim is held. ~/Library/Caches rather than TMPDIR, the same choice
// the build lock makes: a command that drives the screen runs for minutes, and TMPDIR is swept —
// a lock file swept out from under one is a lock the next caller does not see.
func vmScreenLockPath() string {
	home, err := os.UserHomeDir()
	if err != nil {
		return filepath.Join(os.TempDir(), vmScreenLockName)
	}
	return filepath.Join(home, "Library", "Caches", vmScreenLockName)
}

// vmTakeScreen claims the guest's screen for the caller and answers with what releases it. The
// holder standing is named rather than waited for: waiting is what the collision looked like from
// the outside, both sides alive and neither moving.
func vmTakeScreen(label string) (func(), error) {
	return takeScreenLock(vmScreenLockPath(), label)
}

// vmHoldScreen claims the guest's screen for a command that drives it and waits for its turn when
// somebody else is there. See the asymmetry at the top of this file: `vm exec` is the driving, and a
// driver turned away is the collision the lock was put in to stop.
func vmHoldScreen(label string) (func(), error) {
	return holdScreenLock(vmScreenLockPath(), label)
}

// takeScreenLock is vmTakeScreen against a named file, so the refusal can be exercised without a VM.
func takeScreenLock(path, label string) (func(), error) {
	f, err := openScreenLock(path)
	if err != nil {
		return nil, err
	}
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		holder := screenLockHolder(path)
		f.Close()
		return nil, &vmInUseError{fmt.Sprintf("%s has the screen in %s — wait for it, or stop it, and run this again", holder, vmCloneName)}
	}
	return markScreenLock(f, label), nil
}

// holdScreenLock is vmHoldScreen against a named file, so the waiting can be exercised without a VM.
//
// The non-blocking claim is tried first only so the holder can be named: a caller that waits with
// nothing said reads as a command that has stopped responding, and the one line it prints is what
// tells the reader that it has not.
func holdScreenLock(path, label string) (func(), error) {
	return holdLock(path, label, "has the screen in "+vmCloneName)
}

// holdLock waits for the lock in `path`. `holding` finishes the sentence about whoever has it, after
// their label.
func holdLock(path, label, holding string) (func(), error) {
	f, err := openScreenLock(path)
	if err != nil {
		return nil, err
	}
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		logf("devtool: %s %s — waiting for it", screenLockHolder(path), holding)
		if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX); err != nil {
			f.Close()
			return nil, fmt.Errorf("waiting for %s: %w", path, err)
		}
	}
	return markScreenLock(f, label), nil
}

// openScreenLock opens the claim file, making its directory when this is the first claim ever taken
// on this machine.
func openScreenLock(path string) (*os.File, error) {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return nil, fmt.Errorf("making room for %s: %w", path, err)
	}
	f, err := os.OpenFile(path, os.O_RDWR|os.O_CREATE, 0o644)
	if err != nil {
		return nil, fmt.Errorf("opening %s: %w", path, err)
	}
	return f, nil
}

// markScreenLock writes who is holding and answers with what lets go. The label goes in once the
// lock is held, and the file is emptied again on the way out, so what a later caller reads is the
// holder standing now and never the one before it.
func markScreenLock(f *os.File, label string) func() {
	_ = f.Truncate(0)
	_, _ = f.WriteAt([]byte(label+"\n"), 0)
	return func() {
		_ = f.Truncate(0)
		_ = f.Close()
	}
}

// screenLockHolder is the line the holder left, or a stand-in when it left none. A caller is being
// turned away either way, so the sentence has to read even when the file is empty — which it is for
// the moment between a lock being taken and the label being written.
func screenLockHolder(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return "another command on this machine"
	}
	line := strings.TrimSpace(strings.SplitN(string(b), "\n", 2)[0])
	if line == "" {
		return "another command on this machine"
	}
	return line
}

// ---------------------------------------------------------------------------
// which automation runs are using the clone
// ---------------------------------------------------------------------------

// An automation run uses the clone from separate commands, with stretches between them when nothing of
// it is running and the screen is free. So a run says it is using the clone with a file of its own,
// `run-<number>`, and `vm stop` leaves the clone up while another run's is there.
//
// The file is written by the two commands a run starts using the clone with (`devgui install --vm` and
// `vm verify cli`), before they raise it, and removed by the run's own `vm stop`. A run that ended
// without one leaves its file behind; the next `vm stop` asks Amenbo about that run and removes it.
//
// One lock covers the files: a writer holds it while it writes, and `vm stop` from before it looks
// until the guest is down. A run that starts while the clone is going down therefore waits, and then
// raises it again. Whoever takes both locks takes this one before the screen's.

const (
	// vmRunVar carries the run's number to a script step's program
	// (`RUN_VAR`, crates/amenbo-core/src/session.rs). Unset when devtool is typed by hand.
	vmRunVar = "AMENBO_RUN"
	// vmUsersDirName holds the runs' files, and vmUsersLockName is the lock over them. Both sit beside
	// the screen's lock.
	vmUsersDirName  = "amenbo-vm-users"
	vmUsersLockName = "amenbo-vm-users.lock"
)

// vmRunNumber is what a run's number looks like: it goes into a file name and onto a command line.
var vmRunNumber = regexp.MustCompile(`^[0-9]+$`)

func vmUsersDir() string {
	return filepath.Join(filepath.Dir(vmScreenLockPath()), vmUsersDirName)
}

func vmUsersLockPath() string {
	return filepath.Join(filepath.Dir(vmScreenLockPath()), vmUsersLockName)
}

// holdUsersLock takes the lock over the runs' files, waiting for whoever has it.
func holdUsersLock(path, label string) (func(), error) {
	return holdLock(path, label, "is starting to use "+vmCloneName+", or stopping it")
}

// vmStartUse records that the run devtool was started for is using the clone, waiting for a `vm stop`
// that is under way.
func vmStartUse(label string) error {
	release, err := holdUsersLock(vmUsersLockPath(), label)
	if err != nil {
		return err
	}
	defer release()
	return writeRunFile(vmUsersDir(), os.Getenv(vmRunVar))
}

// vmStartUseWithScreen is vmStartUse for a command that then claims the screen, and answers with what
// releases that claim.
func vmStartUseWithScreen(label string) (func(), error) {
	return startUseWithScreen(vmUsersLockPath(), vmUsersDir(), os.Getenv(vmRunVar), vmScreenLockPath(), label)
}

// startUseWithScreen is vmStartUseWithScreen against named files. The screen is claimed before the
// runs' lock is let go: a `vm stop` getting in between would have the screen, and this caller would be
// turned away. Anybody else holding the screen still turns it away.
func startUseWithScreen(usersLock, dir, run, screenLock, label string) (func(), error) {
	release, err := holdUsersLock(usersLock, label)
	if err != nil {
		return nil, err
	}
	defer release()
	if err := writeRunFile(dir, run); err != nil {
		return nil, err
	}
	return takeScreenLock(screenLock, label)
}

// writeRunFile leaves the file of `run` in dir. With no run there is nothing to write.
func writeRunFile(dir, run string) error {
	if run == "" {
		return nil
	}
	path, err := runFilePath(dir, run)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return fmt.Errorf("making room for %s: %w", path, err)
	}
	return os.WriteFile(path, nil, 0o644)
}

// removeRunFile takes the file of `run` out of dir. One that is not there is already gone.
func removeRunFile(dir, run string) error {
	if run == "" {
		return nil
	}
	path, err := runFilePath(dir, run)
	if err != nil {
		return err
	}
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return nil
}

func runFilePath(dir, run string) (string, error) {
	if !vmRunNumber.MatchString(run) {
		return "", fmt.Errorf("%s is %q, which is not a run number", vmRunVar, run)
	}
	return filepath.Join(dir, "run-"+run), nil
}

// refuseWhileRunsUse answers with a vmInUseError while a run with a file in dir may still be using the
// clone, and removes the files of runs that have ended. `status` asks what became of a run. One that
// cannot be read counts as in use, and the refusal names every file, so that a file whose run Amenbo no
// longer knows can be removed by hand.
func refuseWhileRunsUse(dir string, status func(run string) (string, error)) error {
	entries, err := os.ReadDir(dir)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil {
		return fmt.Errorf("reading which runs are using %s: %w", vmCloneName, err)
	}
	var using []string
	for _, e := range entries {
		run, ok := strings.CutPrefix(e.Name(), "run-")
		if !ok || !vmRunNumber.MatchString(run) {
			continue
		}
		path := filepath.Join(dir, e.Name())
		state, err := status(run)
		switch {
		case err != nil:
			logf("devtool: run %s: %v", run, err)
			using = append(using, fmt.Sprintf("run %s (state unreadable, %s)", run, path))
		case runEnded(state):
			if err := removeRunFile(dir, run); err != nil {
				return err
			}
			logf("  vm      : run %s is %s — removed the file it left", run, state)
		default:
			using = append(using, fmt.Sprintf("run %s (%s, %s)", run, state, path))
		}
	}
	if len(using) > 0 {
		return &vmInUseError{fmt.Sprintf("%s is in use by %s — if a run is known to be over, remove its file", vmCloneName, strings.Join(using, ", "))}
	}
	return nil
}

// runEnded reports whether a run's status is one it does not leave (`AutomationRunStatus`,
// crates/amenbo-core/src/model.rs). A status not known here counts as still going.
func runEnded(status string) bool {
	switch status {
	case "completed", "failed", "canceled":
		return true
	}
	return false
}

// amenboRunStatus asks Amenbo for a run's status. It asks from the main checkout: a task's worktree is
// not linked to Amenbo, and the command fails there.
func amenboRunStatus(number string) (string, error) {
	root, _, err := paths("0")
	if err != nil {
		return "", err
	}
	out, err := run(root, "amenbo", "automation", "run-show", number, "--json", "--actor", "ai")
	if err != nil {
		return "", err
	}
	return parseRunStatus(out)
}

// parseRunStatus reads the status out of `amenbo automation run-show --json`.
func parseRunStatus(out string) (string, error) {
	var shown struct {
		Run struct {
			Status string `json:"status"`
		} `json:"run"`
	}
	if err := json.Unmarshal([]byte(out), &shown); err != nil {
		return "", fmt.Errorf("amenbo automation run-show: %w", err)
	}
	if shown.Run.Status == "" {
		return "", errors.New("amenbo automation run-show named no status")
	}
	return shown.Run.Status, nil
}

// vmRoadWalking reports whether the pre-distribution harness is walking a road in the guest. Its own
// process is what says so: it is started detached and outlives the command that started it, so a
// file written by that command would say nothing about whether the road is still going.
func vmRoadWalking(ip string) bool {
	_, err := sshRun(ip, "pgrep -f "+vmVerifyBin+" > /dev/null")
	return err == nil
}

// vmRefuseWhileRoadWalking turns `what` away while a road is being walked in there. It is the guard
// the dev GUI side takes and the road's own commands do not.
func vmRefuseWhileRoadWalking(ip, what string) error {
	if !vmRoadWalking(ip) {
		return nil
	}
	return fmt.Errorf("a pre-distribution road is walking in %s — %s would put a window in front of the app it is pressing (`devtool vm verify log` reads where it stands, `devtool vm verify stop` ends it)", vmCloneName, what)
}
