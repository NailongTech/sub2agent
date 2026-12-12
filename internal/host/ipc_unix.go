//go:build !windows

package host

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"syscall"
)

// maxSocketPath leaves room under the smallest sun_path (104 on macOS).
const maxSocketPath = 100

var errLocked = errors.New("locked")

// runDir is $XDG_RUNTIME_DIR/sub2agent, or a per-user directory in /tmp.
func runDir() (string, error) {
	if x := os.Getenv("XDG_RUNTIME_DIR"); x != "" && filepath.IsAbs(x) {
		return filepath.Join(x, "sub2agent"), nil
	}
	return filepath.Join("/tmp", "sub2agent-"+strconv.Itoa(os.Getuid())), nil
}

// privateDir creates dir 0700 if needed and checks it is ours.
func privateDir(dir string) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	return checkPrivateDir(dir)
}

// checkPrivateDir refuses a runtime directory another user could reach:
// a symlink, a directory owned by someone else, or one open to others.
func checkPrivateDir(dir string) error {
	st, err := os.Lstat(dir)
	if err != nil {
		if os.IsNotExist(err) {
			return ErrNotRunning
		}
		return err
	}
	if !st.IsDir() {
		return fmt.Errorf("%s is not a directory", dir)
	}
	sys, ok := st.Sys().(*syscall.Stat_t)
	if !ok || int(sys.Uid) != os.Getuid() {
		return fmt.Errorf("%s is not owned by you: refusing to use it", dir)
	}
	if st.Mode().Perm()&0o077 != 0 {
		return fmt.Errorf("%s is open to other users (mode %o): run chmod 700 %s", dir, st.Mode().Perm(), dir)
	}
	return nil
}

func isSocket(st os.FileInfo) bool { return st.Mode()&os.ModeSocket != 0 }

func lockFile(f *os.File) error {
	if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		if errors.Is(err, syscall.EWOULDBLOCK) {
			return errLocked
		}
		return err
	}
	return nil
}

func unlockFile(f *os.File) { _ = syscall.Flock(int(f.Fd()), syscall.LOCK_UN) }
