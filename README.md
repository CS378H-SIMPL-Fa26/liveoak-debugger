# LiveOak debugger

A Rust source debugger for native LiveOak `-g` executables. The interactive
REPL and batch runner share the command parser, engine interface, and transcript
printer.

## Current status

The frontends are implemented. Process launch and engine execution are still
backend stubs: debugger commands currently report `live process backend is not
implemented yet`. They do not run or inspect a debuggee. `help`, `quit`, input
validation, and script handling work without a backend. The two entry-point stubs
return `ENOSYS` instead of panicking; the other process-method scaffolds remain
unimplemented.

Frontend tests use a scripted executor to exercise command dispatch and exact
transcripts, including the example from the project specification. Live debugging
will require the backend implementation and genuine x86-64 Linux hardware.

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
```

The built executable supports the same arguments:

```sh
./target/debug/liveoak_debugger ./path/to/program
./target/debug/liveoak_debugger ./path/to/program --batch commands.txt
```

From the parent `CS378H_SIMPL` directory, use
`cargo run --manifest-path liveoak-debugger/Cargo.toml -- ...` instead.
Paths are relative to the current working directory, not the script directory.
The executable path is required; it is passed to the backend on the first engine
command. Launch is deferred so help and syntax checking remain accessible.

At `liveoak> `, type `help` to see the command forms. For a frontend-only smoke
check, enter an invalid command, then `help`, then `quit`. To exercise backend
error recovery, enter `run` before `quit`: the current stub reports an error and
returns to the prompt. No debuggee is launched by this smoke check.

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

Expressions support local/parameter names, chained fields such as `this.radius`,
registers such as `$rax`, signed integer and boolean literals, `*(int*)base`, and
`*(int*)((char*)base + offset)`. Integers accept decimal and hexadecimal notation;
byte offsets also accept subtraction. The original expression spelling, including
internal whitespace, accompanies the AST for transcript output. This is a small
syntax parser, not a C expression evaluator. Name resolution, register validation,
lvalue validity, and all memory/type operations belong to the engine.

Blank lines and full-line `#` comments are ignored in both modes. There are no
command aliases, inline comments, or repeat-last-command behavior. History is
in-memory for the current REPL session. Ctrl-C at the prompt cancels input; EOF,
`quit`, and `exit` end the frontend. Interrupting an executing debuggee is a
backend responsibility. Line editing, history keys, and Ctrl-C cancellation require
a supported terminal (`TERM=xterm-256color` works for automated terminal sessions).
With `TERM=dumb`, Rustyline falls back to plain input and the terminal may handle
Ctrl-C by terminating the program.

Batch mode emits no prompts, banners, or command echo. Successful debugger
commands print only their returned events; `delete` and `set var` therefore
remain silent when the engine returns no events. Explicit `help` prints help in
either mode, and `quit`/`exit` stop reading either input source. Graded scripts
should use the spec's debugger commands only.

Batch processing stops at the first syntax, engine, or I/O error and exits with
status 1. Diagnostics go to stderr and identify the script and line number;
stdout contains only output emitted before the error. Successful frontend
completion exits with status 0, independently of the debuggee's reported exit
code. REPL syntax and engine errors go to stderr and leave the prompt usable.
A debuggee exit event is printed without closing the REPL or stopping script
reading; the engine decides what subsequent commands permit.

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
- `transcript::write_event` is the sole event-to-text printer. Values have their
  own formatting, with separate reference elision for backtrace arguments and
  object fields.

`main.rs::Session` calls `PtraceProcess::launch` on the first engine command,
constructs `Engine`, and forwards commands to `Engine::execute`. It introduces
no debugger execution policy. Complete those backend methods to enable live
commands. The engine currently accepts only a process: supplying parsed ELF/DWARF
metadata is a backend initialization contract still to settle, at this one wiring
point. `elf::Executable` already loads symbols and DWARF section data.

The engine owns breakpoint/watchpoint IDs and state, expression evaluation,
stepping, frame selection/filtering, ordered locals/arguments, and source lookup.
The process layer owns ASLR disabling, child-output isolation, signals, and child
cleanup on session drop. Frontend shutdown drops the executor/session. Before
launch is implemented, the backend must ensure dropping a session releases its
traced child. Neither frontend calls `Process` primitives directly.

The current engine uses `nix::Result`; the generic executor boundary can also
accept a future engine-specific error type without changing either input loop.

## Checks

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
```

Tests cover command/expression parsing, original expression spelling, exact
transcript output, silent commands, batch failure/line numbers, REPL recovery,
EOF/quit/Ctrl-C, and agreement between both modes. A preexisting test that reads
its own ELF executable runs only on x86-64 Linux, because macOS test executables
are Mach-O. Rustyline 18 is used for compatibility with Rust 1.93.1; version 19
uses a library feature unavailable on that compiler.
