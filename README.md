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
resolves its address once, as gdb's `watch -l` does, and consumes one of four
hardware slots: it keeps watching that slot when an intermediate reference in
the expression changes, where gdb's plain `watch` would move to the new object.
Integers use four bytes, booleans one, and references eight; natural alignment
is required. Register-based memory expressions remain supported; direct register
watches do not. Reference assignment through `set var` remains unsupported.

A write is reported only when it changes the slot. A reference is compared by
pointer: a different pointer reports even if the objects or strings print
identically, and neither a same-pointer write nor a change inside the object
reports. Watches do not follow moving GC or frame lifetimes; delete stack watches
before returning.

A hit names the line of the instruction after the store, as gdb does, so a store
that ends a statement reports the next statement's line. A store the runtime makes
for LiveOak code, such as a reference field written by the GC write barrier,
reports the line LiveOak code returns to. A breakpoint on the same instruction is
reported too, and all of them in numbering order, as gdb does.

Old and new values are snapshots, printed like `print`: null, an object's dynamic
class and fields, or a String's contents. The old value is the one read when the
watch was set, at its last report, or at the last `set var`, which a debugger
write does not report. It is never re-read through the old pointer, so a change
inside the object since then is not shown in it.

A readable reference slot whose pointee cannot be decoded is accepted and displays
`<reference cannot be rendered>`. Pointer changes still report, including changes
between two such unavailable values. Failure to read the slot itself is an error:
installation creates no watch, and a `set var` refresh or a hit commits no
snapshots unless every slot read succeeds; a failed hit read leaves the process
stopped.
