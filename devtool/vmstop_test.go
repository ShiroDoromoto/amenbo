package main

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

// TestOnlyAnInstanceWithAWorktreeHoldsTheVM: a leftover nobody claims must not keep the VM up for good,
// and a session between two commands shows as nothing but the instance it placed.
func TestOnlyAnInstanceWithAWorktreeHoldsTheVM(t *testing.T) {
	bundles := []string{"Safari.app", taskDevBundle("7") + ".app", taskDevBundle("8") + ".app"}
	got := liveInstanceIDs(instancesFrom(bundles, nil, vmGuestHome, macAppsDir, []string{"8", "9"}))
	if !slices.Equal(got, []string{"8"}) {
		t.Errorf("held by %v, want only task 8", got)
	}
}

// TestAHeldScreenReadsAsInUse: `vm stop` ends with a code of its own for it, apart from a failure.
func TestAHeldScreenReadsAsInUse(t *testing.T) {
	lock := filepath.Join(t.TempDir(), vmScreenLockName)
	release, err := takeScreenLock(lock, "`devtool devgui install 7 --vm`")
	if err != nil {
		t.Fatal(err)
	}
	defer release()
	_, err = takeScreenLock(lock, "`devtool vm stop`")
	var inUse *vmInUseError
	if !errors.As(err, &inUse) {
		t.Errorf("a held screen came back as %v, not as in use", err)
	}
}

// runFiles writes the files of these runs and answers with their folder.
func runFiles(t *testing.T, runs ...string) string {
	t.Helper()
	dir := filepath.Join(t.TempDir(), vmUsersDirName)
	for _, run := range runs {
		if err := writeRunFile(dir, run); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

func hasRunFile(t *testing.T, dir, run string) bool {
	t.Helper()
	_, err := os.Stat(filepath.Join(dir, "run-"+run))
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	return err == nil
}

// TestARunStillGoingHoldsTheVM: running, paused, a status this build does not know, and one that cannot
// be read all leave the VM up and the file where it is, named in the refusal.
func TestARunStillGoingHoldsTheVM(t *testing.T) {
	for _, c := range []struct {
		name, status string
		err          error
	}{
		{"running", "running", nil},
		{"paused", "paused", nil},
		{"unknown", "resting", nil},
		{"unreadable", "", errors.New("not_found")},
	} {
		t.Run(c.name, func(t *testing.T) {
			dir := runFiles(t, "7", "8")
			if err := removeRunFile(dir, "7"); err != nil {
				t.Fatal(err)
			}
			err := refuseWhileRunsUse(dir, func(string) (string, error) { return c.status, c.err })
			var inUse *vmInUseError
			if !errors.As(err, &inUse) {
				t.Fatalf("another run's file came back as %v, not as in use", err)
			}
			if !strings.Contains(err.Error(), filepath.Join(dir, "run-8")) {
				t.Errorf("the refusal does not name the file: %v", err)
			}
			if !hasRunFile(t, dir, "8") {
				t.Error("the other run's file was removed")
			}
		})
	}
}

// TestOnlyItsOwnFileLetsTheVMStop: a run's own file goes without anything being asked about it. Neither
// a folder that was never made nor a file that is not a run's holds the VM.
func TestOnlyItsOwnFileLetsTheVMStop(t *testing.T) {
	asked := func(run string) (string, error) {
		t.Errorf("asked about run %s", run)
		return "running", nil
	}
	dir := runFiles(t, "7")
	if err := os.WriteFile(filepath.Join(dir, ".DS_Store"), nil, 0o644); err != nil {
		t.Fatal(err)
	}
	if err := removeRunFile(dir, "7"); err != nil {
		t.Fatal(err)
	}
	if hasRunFile(t, dir, "7") {
		t.Error("the run's own file is still there")
	}
	for _, d := range []string{dir, filepath.Join(t.TempDir(), "not-there")} {
		if err := refuseWhileRunsUse(d, asked); err != nil {
			t.Errorf("the VM is held with no other run there: %v", err)
		}
	}
}

// TestAnEndedRunsFileIsRemoved: a run that ended without a `vm stop` of its own does not hold the VM.
func TestAnEndedRunsFileIsRemoved(t *testing.T) {
	for _, status := range []string{"completed", "failed", "canceled"} {
		dir := runFiles(t, "8")
		if err := refuseWhileRunsUse(dir, func(string) (string, error) { return status, nil }); err != nil {
			t.Errorf("a %s run holds the VM: %v", status, err)
		}
		if hasRunFile(t, dir, "8") {
			t.Errorf("the file of a %s run is still there", status)
		}
	}
}

// TestNoFileWithoutARun: devtool typed by hand has no AMENBO_RUN, and one that is not a number never
// becomes a path.
func TestNoFileWithoutARun(t *testing.T) {
	dir := runFiles(t)
	if err := writeRunFile(dir, ""); err != nil {
		t.Fatal(err)
	}
	if err := writeRunFile(dir, "../7"); err == nil {
		t.Error("a run that is not a number was taken")
	}
	if _, err := os.Stat(dir); !os.IsNotExist(err) {
		t.Errorf("something was written: %v", err)
	}
}

func TestTheRunStatusIsReadOutOfRunShow(t *testing.T) {
	if got, err := parseRunStatus(`{"run": {"id": 7, "status": "paused"}, "steps": []}`); err != nil || got != "paused" {
		t.Errorf("read %q, %v, want paused", got, err)
	}
	for _, out := range []string{"", "{}", "not json"} {
		if got, err := parseRunStatus(out); err == nil {
			t.Errorf("%q read as %q, want an error", out, got)
		}
	}
}

// TestStartingDuringAStopWaits: `vm stop` holds both locks until the guest is down. `devgui install
// --vm` waits for that and goes in, and is still turned away by anybody else holding the screen.
func TestStartingDuringAStopWaits(t *testing.T) {
	dir := runFiles(t)
	users := filepath.Join(t.TempDir(), vmUsersLockName)
	screen := filepath.Join(t.TempDir(), vmScreenLockName)
	const label = "`devtool devgui install 7 --vm`"

	releaseUsers, err := holdUsersLock(users, "`devtool vm stop`")
	if err != nil {
		t.Fatal(err)
	}
	releaseScreen, err := takeScreenLock(screen, "`devtool vm stop`")
	if err != nil {
		t.Fatal(err)
	}

	type claim struct {
		release func()
		err     error
	}
	started := make(chan claim, 1)
	go func() {
		release, err := startUseWithScreen(users, dir, "7", screen, label)
		started <- claim{release, err}
	}()
	select {
	case c := <-started:
		t.Fatalf("did not wait for the stop: %v", c.err)
	case <-time.After(100 * time.Millisecond):
	}
	if hasRunFile(t, dir, "7") {
		t.Error("the run's file was written while the stop was under way")
	}

	releaseScreen()
	releaseUsers()
	select {
	case c := <-started:
		if c.err != nil {
			t.Fatalf("turned away after the stop: %v", c.err)
		}
		defer c.release()
	case <-time.After(5 * time.Second):
		t.Fatal("never got in after the stop")
	}
	if !hasRunFile(t, dir, "7") {
		t.Error("the run's file was not written")
	}

	var inUse *vmInUseError
	if _, err := startUseWithScreen(users, dir, "8", screen, label); !errors.As(err, &inUse) {
		t.Errorf("a screen held by another command came back as %v, not as in use", err)
	}
}

// TestCLIScenariosWaitForAStop: `vm verify cli` takes no screen, so the lock over the runs' files is
// what it waits on. With no run it waits all the same, and writes nothing.
func TestCLIScenariosWaitForAStop(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	t.Setenv(vmRunVar, "")
	release, err := holdUsersLock(vmUsersLockPath(), "`devtool vm stop`")
	if err != nil {
		t.Fatal(err)
	}
	started := make(chan error, 1)
	go func() { started <- vmStartUse("`devtool vm verify cli`") }()
	select {
	case err := <-started:
		t.Fatalf("did not wait for the stop: %v", err)
	case <-time.After(100 * time.Millisecond):
	}
	release()
	select {
	case err := <-started:
		if err != nil {
			t.Fatalf("turned away after the stop: %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("never got in after the stop")
	}
	if _, err := os.Stat(vmUsersDir()); !os.IsNotExist(err) {
		t.Errorf("a file was written with no run: %v", err)
	}
}
