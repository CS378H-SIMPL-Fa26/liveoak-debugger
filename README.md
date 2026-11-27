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

`set var` writes a local, parameter, global, field (including `this.field`
and nested fields), full-width register, or `*(int*)` address expression.
Values are integer or boolean literals. Integers in memory must fit signed
32-bit storage; boolean destinations store 0 for zero and 1 otherwise.
Boolean literals used for integers/registers become 0 or 1. Registers accept
signed 64-bit integers and preserve their two's-complement bit pattern.
Reference replacement is currently rejected. Successful assignments emit no
transcript output; invalid locations and values report errors.

Assignment reuses inspection's DWARF home-slot and field resolution. Memory
writes contain exactly four bytes for an int or one for a bool; the ptrace
backend preserves the remaining bytes of each affected machine word. Register
writes start from the stopped process's current register snapshot.

Run the optional LiveOak assignment test on genuine Linux x86-64 after compiling
`tests/fixtures/inspection.lo` with `-g`:

```sh
LIVEOAK_INSPECTION_BINARY=/absolute/path/to/inspection cargo test \
  --test inspection_linux assigns_live_values_and_changes_execution -- --ignored
```

The live ptrace tests (`tests/ptrace_linux.rs`) run only on Linux x86-64 and
assemble their debuggees with `cc`.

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
