# Project 4 debugger conformance tests

Each test has a LiveOak source file, a debugger command file, and a golden
stdout transcript. The runner compiles each source with `native-compile -g`,
runs the debugger, and diffs the transcript byte for byte. The
`invalid_command` test also checks that batch mode fails with a diagnostic
and that interactive mode recovers at the same stop.

| Case | Behavior under test |
| --- | --- |
| `breakpoint_watchpoint` | Stop on two source lines before calls to a method and report the watched field change inside each call. |
| `constructor_backtrace` | Unwind a constructor and two callers with frame-specific arguments and lines. |
| `mutual_backtrace` | Unwind alternating methods with distinct parameter values, then inspect the stack after they return. |
| `recursive_next` | Step over recursion at the original stack depth, interrupt `next` with a callee breakpoint, and enter a call with `step`. |
| `typed_cycle` | Render primitive values, a null reference, and a base-typed reference to a cyclic subclass instance. |
| `watchpoint_slots` | Reuse a deleted slot, preserve shared breakpoint numbering, and report changes to four live addresses. |
| `memory_register_write` | Write a named field, observe the new value in the program, then write and read a register at the same stop. |
| `runtime_abort` | Report LiveOak runtime exit code 120 after an inspectable stop. |
| `invalid_command` | Reject an unknown command in batch mode and continue accepting commands in the REPL. |

The scripts address fields and locals by name and set breakpoints by function
or source line. Watchpoint locations identify the source statement that writes
the value. The register test ends after reading back the debugger-written
value, so compiler register allocation cannot affect the result. The invalid
command check allows different diagnostic wording and interactive prompts.

## Generate assembly on macOS and run in Linux

Build the compiler on your Mac from the DWARF-enabled compiler ref
`origin/feature/native-dwarf-types`. From the shared debugger checkout,
set `compiler` to the absolute path of its `_build/default/bin/main.exe`,
then generate assembly for the suite.

```sh
mkdir -p target/conformance-asm
for source in tests/conformance/*.lo; do
  name=$(basename "$source" .lo)
  "$compiler" native-asm -g "$source" > "target/conformance-asm/$name.s" || break
done
```

Open the same debugger checkout inside the x86-64 Linux guest. With the
debugger and Linux x86-64 runtime archive already built, the assembly mode
uses the guest's `cc` to link each case.

```sh
cargo build --locked &&
python3 tests/conformance/run.py \
  --asm-dir target/conformance-asm \
  --runtime-lib ../Liveoak/runtime/rust/target/release/liblo_runtime.a \
  --debugger target/debug/liveoak_debugger \
  --build-dir target/conformance
```

Adjust `--runtime-lib` if the Linux archive lives elsewhere. This workflow
requires no guest OCaml toolchain. Regenerate the assembly after editing
a fixture or changing the compiler.

## Start an x86-64 Linux guest from an M1 Mac

Run these on macOS. A fresh profile keeps the setup independent of the old
`liveoak-amd64` profile. You can also use the course x86-64 Linux host and
copy the compiler, runtime, and debugger sources there.

```sh
brew install colima qemu lima-additional-guestagents
colima start --profile liveoak-p4 --arch x86_64 --vm-type qemu --memory 4
colima ssh --profile liveoak-p4
```

Run the remaining commands in the guest. `uname -m` should print `x86_64`.
Live tests use Linux `ptrace` and x86 hardware debug registers, so run the
debugger directly in the guest. An AMD64 Docker container on an ARM guest can
fail at single-stepping even when compiling the program works.

### Guest prerequisites

On a fresh Debian or Ubuntu guest, install the tools and create an opam
switch. If you already have a switch named `liveoak` with these dependencies,
reuse it.

```sh
sudo apt-get update
sudo apt-get install -y build-essential binutils bubblewrap ca-certificates \
  curl git libgmp-dev m4 opam pkg-config python3 unzip
curl -fsS https://sh.rustup.rs | sh -s -- -y --profile minimal
. "$HOME/.cargo/env"
opam init -y --bare
opam switch create liveoak ocaml-base-compiler.5.4.0 -y
opam install --switch=liveoak -y 'dune>=3.23' core core_unix ppx_let
```

### Build the compiler, runtime, and debugger

Colima normally mounts the Mac home directory at the same path inside the
guest. The example below uses this workspace's path. It exports the compiler
ref that supports `-g` and its pinned runtime into the guest filesystem. It
copies the debugger from the current checkout so it includes any local tests.

```sh
project=/Users/tejguntuku/TEJ/CS378H_SIMPL
work="/var/tmp/liveoak-p4-$USER"
compiler_ref=origin/feature/native-dwarf-types
runtime_ref=$(git -C "$project/Liveoak" rev-parse "$compiler_ref:runtime")
mkdir -p "$work/compiler/runtime" "$work/debugger"

git -C "$project/Liveoak" archive "$compiler_ref" |
  tar -xf - -C "$work/compiler"
git -C "$project/Liveoak/runtime" archive "$runtime_ref" |
  tar -xf - -C "$work/compiler/runtime"
tar -C "$project/liveoak-debugger" -cf - Cargo.toml Cargo.lock src tests |
  tar -xf - -C "$work/debugger"

cd "$work/compiler"
opam exec --switch=liveoak -- dune build bin/main.exe
cargo build --manifest-path runtime/rust/Cargo.toml --release --lib --locked

cd "$work/debugger"
cargo build --locked
```

### Compile and run the fixtures

```sh
cd "$work/debugger"
python3 tests/conformance/run.py \
  --compiler "$work/compiler/_build/default/bin/main.exe" \
  --runtime-lib "$work/compiler/runtime/rust/target/release/liblo_runtime.a" \
  --debugger "$work/debugger/target/debug/liveoak_debugger" \
  --build-dir "$work/cases"
```

Append fixture names such as `typed_cycle invalid_command` to run a subset.
The runner leaves the executables and command scripts in `"$work/cases"`.
To rerun one manually:

```sh
./target/debug/liveoak_debugger "$work/cases/typed_cycle" \
  --batch "$work/cases/typed_cycle.commands"
```

On macOS you can run the platform-independent debugger tests with
`cargo test --locked` from the debugger directory. They cover the Rust
frontend and other portable logic. The live cases above require the guest
or the course host.

## Reference memory watch cases

| Case | Behavior under test |
| --- | --- |
| `reference_slots` | Null/object transitions, identical objects at distinct pointers, same-pointer stores, old snapshots after pointee mutation, four mixed slots, deletion/reuse, and simultaneous reports in ID order. |
| `reference_strings` | Distinct runtime concatenations with identical text, same-pointer stores, and replacements with different text. |
| `reference_fields` | Reference fields written through the GC write barrier, and a nested field whose fixed address remains watched after its intermediate reference changes. |
| `reference_parameters` | Reference parameter replacement by an identically rendered object, same-pointer stores, null assignment, and deletion before return. |

These cases use the same runner and triple format above. All allocations occur
before watch installation; none of the cases deliberately invokes collection or
allocates in a loop. Stack watches are deleted before returning. The String case
uses runtime concatenation twice to avoid depending on literal interning; LO
rejects null assignment to a String, so null transitions use Object references.

The goldens were checked on x86-64 Linux against the course's gdb oracle
(lo-debugger-gdb-oracle, gdb 12.1), which agrees with `reference_slots`,
`reference_strings` and, with its breakpoint set by line, `reference_parameters`.
`reference_fields` stores through the GC write barrier, where the oracle has no
LiveOak line to report and these goldens give the line the caller resumes at.
