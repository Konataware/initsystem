// Copyright (C) 2026 João Henrique, João Pedro, João Venturini, Luãn Fernandes
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Rustinit - a minimal init system written in rust!
//!
//! this is the first process (pid 1) that the linux kernel executes.
//! its job is to bring up the system, spawn a shell, and keep running
//! in the background to reap zombie processes and forward signals.
//!
//! the design is intentionally simple and educational, we use the `nix`
//! crate for safe posix bindings and `libc` for low-level syscalls that
//! aren't wrapped yet. the whole codebase fits in under 190 lines as can be seen (excluding comments that is).
//! Licensed under GPL3

use nix::sys::signal::{sigaction, SaFlags, SigAction, SigHandler, SigSet, Signal, sigprocmask, SigmaskHow, kill};
use nix::sys::wait::{waitpid, WaitPidFlag, WaitStatus};
use nix::unistd::{fork, ForkResult, execvp};
use nix::mount::{ MsFlags };
use nix::errno::Errno;
use std::ffi::CString;
use std::fs::create_dir_all;
use std::process::exit;
use std::sync::atomic::{AtomicBool, Ordering};
use libc::{ self, siginfo_t, timespec, EAGAIN };

// -----------------------------------------------------------------------------
// signal handling & zombie reaping (braaains...)
// -----------------------------------------------------------------------------

// this flag is set by the sigchld handler when the main child (the shell) exits.
// it's atomic because its read from the main loop and written from the signal handler.
static CHILD_EXITED: AtomicBool = AtomicBool::new(false);

// the sigchld handler runs whenever a child process terminates.
// we call waitpid with wnohang to reap any zombies, this prevents them
// from accumulating and consuming kernel resources.
//
// "reaping" means we read the child's exit status so the kernel can remove
// the process from the process table. if we don't do this, the process stays
// around as a "zombie" (defunct) until its parent, which is rustinit, collects it.
//
// a good way to think about reaping is that the kernel kills the child process and now
// it's up to the parent (PID 1) to bury that process's corpse instead of leaving it rotting
extern "C" fn handle_sigchld(_: i32) {
    // loop until there are no more children to reap!
    // waitpid returns 0 when no more children are available
    loop {
        match waitpid(None, Some(WaitPidFlag::WNOHANG)){
            // WaitStatus::Exited -> child terminated normally (exit() or return from main)
            // WaitStatus::Signaled -> child was killed by a signal (segfault, sigterm, etc.)
            // either way, the child is gone and we set the flag to tell the main loop
            Ok(WaitStatus::Exited(_, _)) | Ok(WaitStatus::Signaled(_, _, _)) => {
                CHILD_EXITED.store(true, Ordering::Relaxed);
            }
            // WaitStatus::StillAlive -> child is still running, no more zombies to reap!
            Ok(WaitStatus::StillAlive) => break,
            // other statuses (stopped, continued, etc.). we ignore them in this codebase, its a limitation of rustinit
            Ok(_) => break,
            // waitpid failed, probably no children left (echild) or some other error
            Err(_) => break,
        }
    }
}

// -----------------------------------------------------------------------------
// virtual filesystem mounting
// -----------------------------------------------------------------------------

// we need to mount these virtual filesystems so the shell and basic tools work.
// without devtmpfs, there's no /dev/null, /dev/tty, or /dev/console.
// without proc, commands like ps and top can't read process info.
// without sysfs, hardware information is unavailable.
//
// these mounts happen before we fork, so both parent and child inherit them.
fn mount_filesystems() {
    // create the mount points if they don't exist yet
    let _ = create_dir_all("/dev");
    let _ = create_dir_all("/proc");
    let _ = create_dir_all("/sys");

    // devtmpfs is a special filesystem that the kernel populates with device nodes.
    // it gives us /dev/null, /dev/console, /dev/tty, /dev/ttyS0, etc.
    // this is critical for interactive shells and redirection.
    if let Err(e) = nix::mount::mount(
        Some("devtmpfs"),
        "/dev",
        Some("devtmpfs"),
        MsFlags::empty(),
        None::<&str>,
    ) {
        eprintln!("[ERROR] Failed to mount devtmpfs: {}", e);
    } else {
        println!("Mounted devtmpfs on /dev");
    }

    // procfs exposes process and kernel information as a filesystem.
    // commands like ps, top, and tools that read /proc/meminfo, /proc/cpuinfo depend on it.
    if let Err(e) = nix::mount::mount(
        Some("proc"),
        "/proc",
        Some("proc"),
        MsFlags::empty(),
        None::<&str>,
    ) {
        eprintln!("Failed to mount proc: {}", e);
    }

    // sysfs exposes kernel objects, devices, and drivers.
    // it's used by tools like udev, lsusb, lspci, and many others.
    let _ = nix::mount::mount(
        Some("sysfs"),
        "/sys",
        Some("sysfs"),
        MsFlags::empty(),
        None::<&str>
    );
}

// -----------------------------------------------------------------------------
// signal handler registration
// -----------------------------------------------------------------------------

// we use sigaction (not signal) because it gives us more control:
// - SA_RESTART: automatically restart interrupted syscalls (like pause)
// - we can specify a signal mask to block during handler execution
// - it's the modern, reliable way to set up signal handlers
fn setup_signal_handler() -> Result<(), nix::Error> {
    let handler = SigHandler::Handler(handle_sigchld);
    let sig_action = SigAction::new(
        handler,
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );
    unsafe { sigaction(Signal::SIGCHLD, &sig_action) }?;
    Ok(())
}

// -----------------------------------------------------------------------------
// main entry point - this becomes PID 1
// -----------------------------------------------------------------------------

fn main() {
    // step 1: register the sigchld handler before we do anything else.
    // we want to catch any child exits from the very beginning.
    if let Err(e) = setup_signal_handler() {
        eprintln!("[ERROR] Failed to setup signal handler: {}", e);
        exit(1);
    }

    // step 2: mount virtual filesystems so the environment is usable.
    // this must happen before we spawn the shell, otherwise /dev/tty won't exist.
    mount_filesystems();

    // step 3: ignore sigttou in the parent.
    // when the child calls tcsetpgrp, the kernel sends sigttou to the background process group.
    // if we don't ignore it, the parent (which is in a different process group)
    // would be stopped, and the system would freeze.
    let ignore_action = SigAction::new(
        SigHandler::SigIgn,
        SaFlags::empty(),
        SigSet::empty(),
    );
    unsafe {
        let _ = sigaction(Signal::SIGTTOU, &ignore_action);
    }

    // step 4: block all signals except sigchld in the parent.
    // we block all signals except sigchld so they don't interrupt the main loop unpredictably.
    // sigchld stays unblocked because we handle it asynchronously in the signal handler.
    // the other signals (sigterm, sigint, etc.) are caught synchronously via sigtimedwait
    // in the main loop, allowing us to forward them to the child process.
    // this gives us fine-grained control over signal delivery.
    let mut sigset = SigSet::all();
    sigset.remove(Signal::SIGCHLD); // SIGCHLD is handled by the handler

    sigprocmask(SigmaskHow::SIG_BLOCK, Some(&sigset), None)
        .expect("[ERROR] sigprocmask block failed");

    // step 5: fork the child process.
    // this is where we split into two processes: the parent (rustinit) and the child (shell).
    // the parent stays as PID 1 and manages signals, while the child becomes the shell.
    match unsafe { fork() } {
        // -------------------------------------------------------------------------
        // parent process (PID 1)
        // -------------------------------------------------------------------------
        Ok(ForkResult::Parent { child }) => {
            let child_pid = child;

            // sig_info is where sigtimedwait stores information about the received signal.
            let mut sig_info: siginfo_t = unsafe { std::mem::zeroed() };

            // timeout for sigtimedwait - we wait 1 second, then check if the child exited.
            // this gives us a chance to periodically check the CHILD_EXITED flag.
            let mut timeout = timespec {
                tv_sec: 1,
                tv_nsec: 0,
            };

            // main event loop: wait for signals, forward them to the child, and reap zombies.
            // the loop runs until the child exits (CHILD_EXITED becomes true).
            loop {
                // wait for any blocked signal (everything except SIGCHLD).
                // returns the signal number, or -1 with errno set on timeout or error.
                let result = unsafe {
                    libc::sigtimedwait(
                        sigset.as_ref() as *const libc::sigset_t,
                        &mut sig_info as *mut siginfo_t,
                        &mut timeout as *mut timespec,
                    )
                };

                if result == -1 {
                    // if we got -1, check errno to see why we woke up.
                    let errno = Errno::last_raw();
                    if errno == EAGAIN {
                        // timeout occurred - no signal received in the last second.
                        // check if the child exited (the signal handler would have set the flag).
                        if CHILD_EXITED.load(Ordering::Relaxed) {
                            break;
                        }
                    } else {
                        // some other error - log it and exit.
                        eprintln!("[ERROR] sigtimedwait failed: {}", errno);
                        break;
                    }
                } else {
                    // we received a signal! result is the signal number.
                    let signal_num = result;

                    // if the child already exited, stop forwarding and exit.
                    if CHILD_EXITED.load(Ordering::Relaxed) {
                        break;
                    }

                    // forward the signal to the child process, but skip SIGCHLD
                    // (we already handle SIGCHLD in the signal handler, and it's meant for us anyway).
                    if signal_num != Signal::SIGCHLD as i32 {
                        // convert the raw signal number to a Signal enum for the `kill` function.
                        if let Ok(sig) = Signal::try_from(signal_num) {
                            // send the signal to the child process using kill(2).
                            if let Err(e) = kill(child_pid, sig) {
                                eprintln!("[ERROR] Failed to forward signal {:?}: {}", sig, e);
                            } else {
                                println!("Forwarded signal {:?} to child", sig);
                            }
                        } else {
                            eprintln!("[WARN] Received unknown signal number: {}", signal_num);
                        }
                    }
                }
            }
        }

        // -------------------------------------------------------------------------
        // child process (will become the shell)
        // -------------------------------------------------------------------------
        #[allow(unused_unsafe)]
        #[allow(unreachable_code)]
        Ok(ForkResult::Child) => {
            // open the serial console device (/dev/ttyS0) so we can make it the controlling terminal.
            // this is where the kernel console output goes when we use `console=ttyS0` in qemu.
            // we open it read-write to redirect stdin, stdout, and stderr to it.
            let tty_path = CString::new("/dev/ttyS0").unwrap();
            let fd = unsafe { libc::open(tty_path.as_ptr(), libc::O_RDWR) };
            if fd >= 0 {
                unsafe {
                    // redirect stdin, stdout, stderr to the serial console.
                    // after this, all input/output from the shell goes through /dev/ttyS0.
                    libc::dup2(fd, 0);
                    libc::dup2(fd, 1);
                    libc::dup2(fd, 2);
                    // close the original fd if it's > 2 (we already duplicated it).
                    if fd > 2 { libc::close(fd); }
                }
            }

            // become the session leader.
            // this detaches the child from the parent's session and creates a new session.
            // the child becomes the leader of this new session and the controlling process.
            unsafe { libc::setsid(); }

            // attach the terminal (now at fd 0) to this new session.
            // TIOCSCTTY makes fd 0 the controlling terminal for this session.
            unsafe { libc::ioctl(0, libc::TIOCSCTTY, 0); }

            // set this process group as the foreground process group of the terminal.
            // the foreground group receives input from the terminal and can handle signals
            // like SIGINT (ctrl+c) and SIGTSTP (ctrl+z).
            unsafe { libc::tcsetpgrp(0, libc::getpgrp()); }

            // execute /busybox sh -i - an interactive shell.
            // we use busybox because it's a single static binary that provides a shell
            // and many basic commands (ls, ps, cat, etc.) without external dependencies.
            // the `-i` flag tells the shell to run interactively (show prompts, enable job control).
            let shell = CString::new("/busybox").unwrap();
            let arg1 = CString::new("sh").unwrap();
            let arg2 = CString::new("-i").unwrap();
            let args = &[shell.as_c_str(), arg1.as_c_str(), arg2.as_c_str()];

            // execvp replaces the current process image with the new program (/busybox).
            // after this, the child process is no longer rustinit, it's the shell.
            // if execvp fails, it returns an error, and we panic: once in the program and twice in the real world.
            execvp(&shell, args).expect("execvp failed");
        }

        // -------------------------------------------------------------------------
        // fork failed. a sign of terrible times
        // -------------------------------------------------------------------------
        Err(e) => {
            eprintln!("[ERROR] Fork failed: {}", e);
        }
    }
}