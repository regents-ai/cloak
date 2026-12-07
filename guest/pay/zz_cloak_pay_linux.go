// cloak-pay Linux guest entrypoint. init() runs before the daemon's main and exits,
// so none of the daemon's local API commands run.
package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"syscall"
	"time"

	"github.com/ethereum/zkapi/zkapi-clientd/internal/config"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/relay"
	"github.com/ethereum/zkapi/zkapi-clientd/internal/zkapi"
	"golang.org/x/sys/unix"
)

func init() {
	logger := log.New(os.Stderr, "cloak-pay ", log.LstdFlags)
	if err := payMain(os.Args[1:], logger); err != nil {
		logger.Printf("ERROR %s", err)
		os.Exit(1)
	}
	os.Exit(0)
}

func payMain(args []string, logger *log.Logger) error {
	if len(args) != 0 {
		return errors.New("usage: cloak-pay")
	}
	c, err := payConfig()
	if err != nil {
		return err
	}
	dir, err := config.DefaultDir()
	if err != nil {
		return err
	}
	if err := config.EnsureDir(dir); err != nil {
		return err
	}
	signalled, stop := payLife()
	defer stop()
	life, end := context.WithCancel(signalled)
	companion, err := startPayCompanion(life, c, dir)
	if err != nil {
		end()
		return err
	}
	defer func() {
		end()
		<-companion.done
		companion.proxy.Close()
	}()
	go func() { <-companion.done; end() }()

	p, err := newPay(life, c, dir, logger)
	if err != nil {
		return err
	}
	if err := waitCompanion(life, c); err != nil {
		return err
	}
	readiness, err := p.wallet.Readiness(life)
	if err != nil {
		return err
	}
	state := "no note"
	if readiness.HasNote {
		state = "a note"
	}
	logger.Printf("wallet: %s", state)
	listener, err := listenVsock()
	if err != nil {
		return err
	}
	fmt.Println("ready")
	if err := p.run(life, listener); err != nil {
		return err
	}
	if signalled.Err() == nil {
		return errors.New("the companion stopped")
	}
	logger.Print("stopped")
	return nil
}

type payCompanion struct {
	proxy *relay.ConnectProxy
	done  chan struct{}
}

func startPayCompanion(ctx context.Context, c config.Config, dir string) (*payCompanion, error) {
	client, err := relay.NewClient(c.RelayURL)
	if err != nil {
		return nil, err
	}
	proxy, err := relay.StartConnectProxy(ctx, c.RelayURL)
	if err != nil {
		return nil, err
	}
	cmd, err := zkapi.CompanionCommand(ctx, zkConfig(c, client), zkapi.CompanionConfig{
		Binary: c.ZKAPI.Binary, SetupDir: c.ZKAPI.ProofSetupDir,
		StateDir: filepath.Join(dir, "zkapi"), VerifierURL: c.VerifierURL, ProxyURL: proxy.URL,
	})
	if err != nil {
		proxy.Close()
		return nil, err
	}
	cmd.Stdout, cmd.Stderr = io.Discard, io.Discard
	cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
	cmd.WaitDelay = 5 * time.Second
	if err := cmd.Start(); err != nil {
		proxy.Close()
		return nil, errors.New("failed to start zkAPI companion")
	}
	companion := &payCompanion{proxy: proxy, done: make(chan struct{})}
	go func() { _ = cmd.Wait(); close(companion.done) }()
	return companion, nil
}

func waitCompanion(ctx context.Context, c config.Config) error {
	runtime := configuredRuntime(c)
	ctx, cancel := context.WithTimeout(ctx, runtime.timeout)
	defer cancel()
	for runtime.companion(ctx, c) != nil {
		select {
		case <-ctx.Done():
			return errors.New("the companion did not start")
		case <-time.After(runtime.interval):
		}
	}
	return nil
}

// payVsock wraps a non-blocking vsock listener so Close wakes a blocked Accept.
type payVsock struct {
	file *os.File
	raw  syscall.RawConn
}

func listenVsock() (payVsock, error) {
	fd, err := unix.Socket(unix.AF_VSOCK, unix.SOCK_STREAM|unix.SOCK_NONBLOCK|unix.SOCK_CLOEXEC, 0)
	if err != nil {
		return payVsock{}, err
	}
	file, ok := os.NewFile(uintptr(fd), "vsock"), false
	defer func() {
		if !ok {
			file.Close()
		}
	}()
	if err := unix.Bind(fd, &unix.SockaddrVM{CID: unix.VMADDR_CID_ANY, Port: payPort}); err != nil {
		return payVsock{}, err
	}
	if err := unix.Listen(fd, unix.SOMAXCONN); err != nil {
		return payVsock{}, err
	}
	raw, err := file.SyscallConn()
	if err != nil {
		return payVsock{}, err
	}
	ok = true
	return payVsock{file, raw}, nil
}

// Accept returns the next connection from the host; other CIDs are closed unanswered.
func (v payVsock) Accept() (io.ReadWriteCloser, error) {
	for {
		var (
			fd   int
			peer unix.Sockaddr
			err  error
		)
		if waitErr := v.raw.Read(func(listener uintptr) bool {
			fd, peer, err = unix.Accept4(int(listener), unix.SOCK_NONBLOCK|unix.SOCK_CLOEXEC)
			return err != unix.EAGAIN
		}); waitErr != nil {
			return nil, waitErr
		}
		if err != nil {
			return nil, err
		}
		conn := os.NewFile(uintptr(fd), "vsock")
		if vm, ok := peer.(*unix.SockaddrVM); ok && payFromHost(vm.CID) {
			return conn, nil
		}
		conn.Close()
	}
}

func (v payVsock) Close() error { return v.file.Close() }
