# Rustinit

A minimal init system written in Rust, demonstrating core operating system concepts.

**License:** GPL‑3.0

---

## What it does

- Runs as PID 1 (the first process of the system)
- Forks and executes an interactive shell (`busybox sh -i`)
- Handles `SIGCHLD` with a proper signal handler
- Reaps all zombie children using `waitpid(-1, WNOHANG)`
- Forwards signals (`SIGTERM`, `SIGINT`, etc.) to the child process
- Mounts essential virtual filesystems: `devtmpfs`, `proc`, `sysfs`
- Sets up terminal control (`setsid`, `tcsetpgrp`, `TIOCSCTTY`)
- Supports job control in the shell (jobs, fg, bg)
- Encapsulated in a minimal initramfs with `busybox`

---

## Concepts demonstrated

- Linux syscalls: `fork`, `execvp`, `waitpid`, `sigaction`, `setsid`, `tcsetpgrp`, `mount`
- Process groups, sessions, and terminal control
- Signal handling and forwarding
- Zombie process reaping
- Initramfs construction and boot process
- Static binary compilation (musl target)

---

## Building

```bash
cargo build --release --target=x86_64-unknown-linux-musl
```

The binary will be at `target/x86_64-unknown-linux-musl/release/tinyinit`.

---

## Running with QEMU (for testing/demo)

```bash
./qemuhelper.sh
```

This script:
1. Compiles the binary statically
2. Downloads `busybox` (if not present)
3. Creates an initramfs containing `rustinit` as `/init` and `busybox`
4. Launches QEMU with the custom initramfs
5. Shows the system booting with `rustinit` as PID 1

---

## Running on bare metal (advanced)

Copy the static binary to `/boot/rustinit` and create an initramfs:

```bash
echo 'BINARIES=(/boot/rustinit)' | sudo tee /etc/mkinitcpio-rustinit.conf
sudo mkinitcpio -c /etc/mkinitcpio-rustinit.conf -g /boot/initramfs-rustinit.img
```

Then add to your kernel command line:
```
init=/boot/rustinit
```

---

## License

This project is licensed under the **GNU General Public License v3.0** – see the `LICENSE` file for details.

---

## Why this exists

This project was developed as a learning exercise for the **Administration of Operating Systems and Services** discipline (part of our technical school curriculum in Informatics). It serves a dual purpose which is both bridging the gap between theoretical OS concepts and also practical system programming, providing a gentle entry point into Linux kernel and systems development.

**Understanding the system from the ground up.** Most developers interact with Linux through high-level abstractions like systemd, containers, package managers, without ever seeing what happens between the kernel handoff and the first shell prompt. Building an init system from scratch forces you to confront process creation, signal delivery, terminal control, and filesystem mounting first-hand. These are the same primitives that power every container runtime, embedded system, and server daemons.

**Simplicity as a pedagogical tool.** The Rustinit codebase is intentionally minimal, under 200 lines of Rust, making it digestible for students with intermediate programming experience. Every line serves a clear purpose, and the code is commented to explain the "why" behind each syscall.

**An entry point to kernel development.** Once you understand what an init system does, the kernel's role becomes clearer. These discoveries naturally lead to deeper exploration of the Linux kernel source, device drivers, and the boot process. Rustinit lowers the barrier to that exploration.

**Rust as a teaching language.** Rust's safety guarantees (no use‑after‑free, no data races) allow students to focus on logic rather than memory corruption. The `nix` crate provides a clean, idiomatic wrapper around POSIX syscalls, reducing the friction of FFI while preserving the low‑level control needed for systems programming.

The code is intentionally minimal and commented to serve as a learning resource for students interested in system‑level Linux programming. It is not meant to replace systemd, OpenRC, or any production init. It is a learning repository and a testament that the core of a functional init can be understood in a few hundred lines of code.
---

## References

- [tini – a tiny but valid init for containers](https://github.com/krallin/tini) – inspiration for the core concept
- [nix crate documentation](https://docs.rs/nix/) – Rust bindings to POSIX APIs
- `man 2 fork`, `man 2 execve`, `man 2 waitpid`, `man 2 sigaction`, `man 2 setsid`
- [BusyBox – the Swiss Army knife of embedded Linux](https://busybox.net/)
- [Linux kernel initramfs documentation](https://www.kernel.org/doc/html/latest/filesystems/ramfs-rootfs-initramfs.html)