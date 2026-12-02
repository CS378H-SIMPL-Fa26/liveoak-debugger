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
  breakpoint and watchpoint bookkeeping and variable inspection.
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
  supplies base file names, a `Value::Ref` for each object held in a field,
  and a `Value::HeapRef` for each non-null reference argument in a backtrace.

## Memory watch semantics

`watch` accepts integer, boolean, Object and String memory locations, including
parameters, globals supported by the resolver, and nested fields. Each watch
resolves its address once and consumes one of four hardware slots. Integers use
four bytes, booleans one, and references eight; natural alignment is required.
Register-based memory expressions remain supported; direct register watches do
not. Reference assignment through `set var` remains unsupported.

Reference watches compare the raw pointer stored in the slot. Different pointers
report even if their displayed objects or strings are identical. A same-pointer
write or a mutation of the pointee does not report a reference change. The watch
does not follow intermediate reassignments, moving GC, or frame lifetimes; delete
stack watches before returning and use fixtures without collection.

Displayed values are owned snapshots. A reference expression renders null, an
object's dynamic class and fields, or String contents, just like `print`. References
nested within that object render only their class. The old snapshot is never
reconstructed by dereferencing the old pointer after execution. Unchanged writes
do not update it. At the start of each user execution command (`run`, `continue`,
`stepi`, `step`, `next`), all baselines are refreshed, including debugger edits;
internal stepping and resume loops never refresh baselines.

A readable reference slot whose pointee cannot be decoded is accepted and displays
`<reference cannot be rendered>`. Pointer changes still report, including changes
between two such unavailable values. This diagnostic deliberately omits unstable
addresses. Failure to read the slot itself is an error: installation creates no
watch, and refresh/hit reads commit no baselines unless every required slot read
succeeds. A failed command-start refresh prevents resumption. A hit-read failure
leaves the process stopped and preserves prior baselines.

These are this debugger's chosen fixed-address semantics, not a claim of full GDB
equivalence. Watch reports continue to use RIP minus one for the write site;
coincident breakpoints use actual RIP and follow watch reports in the transcript.
