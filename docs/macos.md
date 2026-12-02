# Run the LiveOak debugger on an Apple Silicon Mac

The debugger uses Linux x86-64 `ptrace` to control an x86-64 ELF executable.
Run the debugger and the executable inside an x86-64 Linux VM. An AMD64
container on an ARM Linux kernel can launch ordinary programs through
emulation, but debugger operations such as single-stepping can fail with
`EIO`. Colima's QEMU backend can boot an x86-64 kernel on Apple Silicon.

## Start the VM

Run on macOS. This uses the existing `liveoak-amd64` Colima profile.
If Lima reports `guest agent binary could not be found for Linux-x86_64`,
install Homebrew's additional Lima guest agents first:

```sh
brew install lima-additional-guestagents
```

```sh
colima start --profile liveoak-amd64 --arch x86_64 --vm-type qemu --memory 3
colima ssh --profile liveoak-amd64
```

Run the remaining commands inside the VM. `uname -m` should print `x86_64`.

## Try the prebuilt demo

On this Mac, the debugger and `stepping.lo` executable are already built
under `target/mac-demo`. The demo uses compiler commit `9b6a99b` and
debugger commit `7f2eb44`. From the VM shell, run this for a smoke test.

```sh
demo=/Users/tejguntuku/TEJ/CS378H_SIMPL/liveoak-debugger/target/mac-demo
"$demo/liveoak_debugger" "$demo/stepping" --batch "$demo/commands.txt"
```

For the interactive prompt, omit `--batch "$demo/commands.txt"`. The
[walkthrough below](#run-the-debugger) shows the commands and expected output.
If you clean the debugger's `target` directory, rebuild with the steps below.

## Install the build tools

Building from source needs `cc`, Git, Rust and an opam switch with
OCaml 5.4.0. For a fresh Ubuntu guest, install the prerequisites once.

```sh
sudo apt-get update
sudo apt-get install -y build-essential binutils bubblewrap ca-certificates \
  curl git libgmp-dev m4 opam pkg-config unzip
curl -fsS https://sh.rustup.rs | sh -s -- -y --profile minimal
. "$HOME/.cargo/env"
opam init -y --bare
opam switch create liveoak ocaml-base-compiler.5.4.0 -y
opam install --switch=liveoak -y 'dune>=3.23' core core_unix ppx_let
```

## Build the debugger and a sample program

The compiler's `origin/feature/native-dwarf-types` ref provides
`native-compile -g`. The debugger's `origin/feature/breakpoints` ref
provides the breakpoint commands used below. Colima mounts the Mac home
directory by default. Copy the source into the VM's own filesystem so
Cargo and Dune build against Linux tools and build directories.

```sh
project=/Users/tejguntuku/TEJ/CS378H_SIMPL
work="/var/tmp/liveoak-debug-$USER"
mkdir -p "$work/compiler/runtime" "$work/debugger"

git -C "$project/Liveoak" archive origin/feature/native-dwarf-types |
  tar -xf - -C "$work/compiler"
git -C "$project/Liveoak/runtime" archive 82257ac |
  tar -xf - -C "$work/compiler/runtime"
git -C "$project/liveoak-debugger" archive origin/feature/breakpoints |
  tar -xf - -C "$work/debugger"

cd "$work/compiler"
cargo build --manifest-path runtime/rust/Cargo.toml --release --lib --locked
opam exec --switch=liveoak -- dune build bin/main.exe
_build/default/bin/main.exe native-compile -g ../debugger/tests/fixtures/stepping.lo \
  -runtime-lib runtime/rust/target/release/liblo_runtime.a -o ../stepping

cd "$work/debugger"
cargo build --locked
```

To debug another `.lo` program, change the input path and the `-o` path in
the `native-compile -g` command. Use the full path to the mounted Mac file
or copy it into the guest first.

## Run the debugger

In the VM, launch the built executable directly. You only need to rebuild
when you change the debugger or the LiveOak program.

```sh
cd "/var/tmp/liveoak-debug-$USER/debugger"
./target/debug/liveoak_debugger ../stepping
```

At the `liveoak>` prompt, enter these commands.

```text
break stepping.lo:11
run
step
continue
quit
```

The debugger prints this transcript.

```text
Breakpoint 1 at stepping.lo:11 (main)
Hit breakpoint 1: stepping.lo:11
Stopped: stepping.lo:4
Debuggee exited with code 4
```

To step over the call, start a fresh debugger session, repeat `break` and
`run`, then enter `next`. It stops at line 12. Exit code 4 is the sample
program's return value.

The breakpoint branch also handles `stepi`, `continue` and `delete`.
Inspection commands such as `info locals` and `print` still return
`not implemented yet` on that branch.

## Run the tests

Run from the debugger directory in the VM. The first command includes the
live Linux ptrace tests. The second gives the source-stepping regressions
the executable they need.

```sh
cargo test --locked
LIVEOAK_STEPPING_BINARY="$PWD/../stepping" \
  cargo test --locked --test source_stepping_linux -- --ignored
```

To reproduce the interactive walkthrough in batch mode, use the same
executable and commands.

```sh
printf '%s\n' 'break stepping.lo:11' run step continue > /tmp/lo-commands.txt
./target/debug/liveoak_debugger ../stepping --batch /tmp/lo-commands.txt
```

## Test changes from your Mac checkout

To test uncommitted debugger edits, copy the Rust sources from the mounted
checkout into a separate guest directory. Repeat the copy and build after
editing on macOS.

```sh
project=/Users/tejguntuku/TEJ/CS378H_SIMPL
work="/var/tmp/liveoak-debug-$USER"
mkdir -p "$work/debugger-dev"
tar -C "$project/liveoak-debugger" -cf - Cargo.toml Cargo.lock src tests |
  tar -xf - -C "$work/debugger-dev"
cd "$work/debugger-dev"
cargo test --locked
cargo build --locked
./target/debug/liveoak_debugger ../stepping
```

On the source-stepping checkout, enter `run` to verify that the debugger
launches the sample and reports exit code 4.

## Troubleshooting

- **`EIO: I/O error` on a live command**. In the shell running the
  debugger, check `uname -m` and run directly in the QEMU guest. Avoid
  routing debugger commands through Docker Desktop's AMD64 emulation.
- **`unknown flag -g`**. Check that you built the compiler with the
  DWARF branch above. The `codex/fsd-revision` checkout predates that flag.
- **`not implemented yet` from `break`**. Check which debugger you built.
  The `feature/source-stepping` checkout predates breakpoints.
- **`runtime/rust/Cargo.toml` missing**. Check the runtime export above and
  run the runtime build from the compiler directory. If the Mac runtime
  submodule is missing, initialize it from `Liveoak` with
  `git submodule update --init runtime`.
- **`dune: command not found`**. Create the `liveoak` opam switch and install
  its dependencies, then invoke Dune through `opam exec --switch=liveoak --`.
