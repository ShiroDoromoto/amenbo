package main

import (
	"errors"
	"path/filepath"
	"slices"
	"testing"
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
