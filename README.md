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

On Linux x86-64, `stepi` can start at the initial exec stop. Each invocation
requests one machine instruction and reports the resulting instruction pointer
as `Stopped: 0xADDRESS`, or reports a signal stop or process exit.

## Interfaces and backend integration

- `parser::parse_command(&str) -> Result<Command, ParseError>` parses syntax.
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

`main.rs` launches the debuggee with `PtraceProcess::launch`, wraps it in an
`Engine`, and hands the engine to the chosen frontend. It introduces no debugger
execution policy. The engine currently accepts only a process: supplying parsed ELF/DWARF
metadata is a backend initialization contract still to settle, at this one wiring
point. `elf::Executable` already loads symbols and DWARF section data.
