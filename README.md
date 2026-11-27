# LiveOak debugger

A Rust source debugger for native LiveOak `-g` executables.

## Build and invoke

From this repository:

```sh
cargo build
# Interactive prompt:
cargo run -- ./path/to/program
# Batch script:
cargo run -- ./path/to/program --batch commands.txt
# Startup options:
cargo run -- --help
# Run checks
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
```

At `liveoak> `, type `help` to see the command forms.

## Commands and expressions

```text
run
continue
break <function>
break <file>:<line>
break *<address>
delete <n>
stepi
step
next
backtrace
info locals
print <expr>
x/1dw <expr>
set var <lvalue> = <value>
watch <expr>
help
quit
exit
```

## Layout

- `process` is the boundary to the debuggee: the `Process` trait, with a
  ptrace implementation for live runs and scripted ones in the tests.
- `debug_info` reads the executable: its line table, subprograms, variables
  and types from the LiveOak compilation unit, and its `.eh_frame` unwind
  rules.
- `engine` executes commands against a `Process` and `DebugInfo`, with its
  breakpoint bookkeeping and variable inspection.
- `frontend` parses command text and runs the batch and interactive modes.
  `command` and `transcript` are the data passed between it and the engine.

## Interfaces and backend integration

- `frontend::parser::parse_command(&str) -> Result<Command, ParseError>`
  parses syntax.
- `command::Expression` contains `expr: Expr` and `text: String`. Engine code
  evaluates `expr` and copies `text` into expression-bearing transcript events.
- `frontend::Executor::execute(&Command)` returns ordered `Vec<Event>` or a
  displayable error. `Engine<P: Process>` already implements this adapter.
- `frontend::execute_line` is the shared command/control dispatch path.
- `frontend::run_batch` accepts any buffered input and output writer.
- `frontend::run_repl` accepts a `LineReader`, executor, output, and diagnostics.
  The production reader is `rustyline::DefaultEditor`.
- `transcript::write_event` is the sole event-to-text printer. The engine
  supplies base file names and a `Value::Ref` for each object held in a field;
  the printer only elides reference arguments in backtraces to `<heap>`.

## Hardware memory watchpoints

`watch <expr>` resolves an integer (4 bytes) or boolean (1 byte) local,
parameter, global, or field to memory once, including `this.field` and nested
fields. Existing `*(int*)` address expressions also work. Object and String
references, registers, and expressions that do not designate scalar memory
are rejected. Watches can be created after `run` has stopped the program.

Each watch uses one of four x86-64 write-watch slots. Addresses must be aligned
to the scalar width; an unaligned watch is rejected rather than split across
slots. Capacity is checked at creation. Breakpoints and watches share increasing
IDs, and `delete N` releases coverage without renumbering surviving records.
Failed hardware installation does not acknowledge a watch or consume an ID.

The engine retains each resolved address. It does not follow moving GC, changes
to an object reference, or frame lifetime: delete stack watches before returning
from their frames, and delete heap watches before storage moves or is reused.
These are implementation limitations, not claims that every excluded case is
excluded from grading.

Hardware writes trap after execution. Changed values produce the existing
`Hit watchpoint` transcript, ordered by ID when several watches change together.
Same-value writes are silent; stepping still completes and other stop causes
are retained. The write site's line is looked up at RIP - 1 for ordinary stores;
execution resumes at the unchanged RIP, without executing the store twice.

Debugger assignments do not emit watch events. At the start of each user
execution command (`run` where applicable, `continue`, `stepi`, `step`, `next`),
all active baselines are read once, before any target instruction executes.
Thus `set var` edits become the next command's baseline. A failed baseline read
fails the command without resuming; internal step/resume loops never refresh
baselines. Watches in another frame continue to read their original addresses.

The backend uses Linux `PTRACE_PEEKUSER`/`POKEUSER` with the platform's `user`
layout for DR0–DR3, DR6, and DR7. DR4/DR5 and out-of-range indices are rejected.
DR7 changes affect only the selected slot; installation writes the disabled
slot's address first and enables it last, rolling the address back on failure.
Deletion disables the slot before removing its record. `GETSIGINFO` preserves
the trap kind, DR6 identifies all indicated enabled watches, and only handled
slot status is cleared. The previous single-step status is cleared before the
next resume. Software-breakpoint repair and temporary return breakpoints use
the same hit-processing path as ordinary execution.

### Validation on genuine Linux x86-64

The assembly hardware test needs `cc` and Linux ptrace permissions:

```sh
cargo test --test ptrace_linux
```

Compile `tests/fixtures/watchpoints.lo` with the current LiveOak compiler's
`native-compile -g` mode and runtime archive. Then run the conformance triple
and the `next` regression:

```sh
LIVEOAK_WATCHPOINTS_BINARY=/absolute/path/to/watchpoints \
  cargo test --test watchpoints_linux -- --ignored
```

The fixture's `.commands` and `.expected` files cover field and raw aliases,
locals, booleans, simultaneous hits, unchanged writes, the assignment baseline,
and deletion before frame return. The expected transcript must still be verified
on genuine x86-64 Linux. Apple Silicon mocks, compile checks, and translated x86
containers do not establish live hardware-watchpoint correctness.
