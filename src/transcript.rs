//! What the engine reports.
//!
//! The engine returns these as data; turning them into exact transcript text
//! is the printer's job, so the byte-for-byte format lives in one place.

use std::fmt;
use std::io::{self, Write};

use nix::sys::signal::Signal;

/// A source position, with the file as its base name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLoc {
    pub file: String,
    pub line: u32,
}

/// A typed debuggee value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// An `int`, or a register.
    Int(i64),
    Bool(bool),
    /// A `String`, by contents.
    Str(String),
    /// A null reference.
    Null,
    /// A non-null reference whose address and class are elided in a backtrace.
    HeapRef,
    /// An object with its dynamic class and fields. A field that holds an
    /// object is a [`Value::Ref`], never a nested `Object`.
    Object {
        class: String,
        fields: Vec<(String, Value)>,
    },
    /// An object held in a field, shown by its dynamic class only.
    Ref {
        class: String,
    },
    /// A value that cannot be read, shown as `<why>`.
    Unavailable(String),
}

/// One frame of a backtrace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub index: u32,
    pub function: String,
    /// Arguments in order, without the implicit `this`.
    pub args: Vec<(String, Value)>,
    pub loc: SourceLoc,
}

/// One entry of the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// `Breakpoint N at FILE:L (FN)`
    BreakpointSet {
        n: u32,
        loc: SourceLoc,
        function: String,
    },
    /// `Hardware watchpoint N: EXPR`
    WatchpointSet { n: u32, expr: String },
    /// `Hit breakpoint N: FILE:L`
    BreakpointHit { n: u32, loc: SourceLoc },
    /// `Hit watchpoint N: EXPR at FILE:L` with the old and new values.
    WatchpointHit {
        n: u32,
        expr: String,
        loc: SourceLoc,
        old: Value,
        new: Value,
    },
    /// `Stopped: FILE:L`
    Stopped(SourceLoc),
    /// `Stopped by signal SIGNAL`
    StoppedBySignal(Signal),
    /// The lines of `backtrace`.
    Backtrace(Vec<Frame>),
    /// `EXPR = V`, with the expression as written in the script.
    Value { expr: String, value: Value },
    /// The lines of `info locals`; empty prints `No locals.`
    Locals(Vec<(String, Value)>),
    /// `Debuggee exited with code D`
    Exited(i32),
    /// `Debuggee terminated by signal SIGNAL`
    Killed(Signal),
}

impl fmt::Display for SourceLoc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(n) => write!(f, "{n}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Null => f.write_str("null"),
            Self::HeapRef => f.write_str("<heap>"),
            Self::Str(s) => {
                f.write_str("\"")?;
                for c in s.chars() {
                    match c {
                        '"' => f.write_str("\\\"")?,
                        '\\' => f.write_str("\\\\")?,
                        '\n' => f.write_str("\\n")?,
                        '\r' => f.write_str("\\r")?,
                        '\t' => f.write_str("\\t")?,
                        '\0' => f.write_str("\\0")?,
                        _ => write!(f, "{c}")?,
                    }
                }
                f.write_str("\"")
            }
            Self::Ref { class } => write!(f, "{class}@<heap>"),
            Self::Unavailable(why) => write!(f, "<{why}>"),
            Self::Object { class, fields } => {
                write!(f, "{class}@<heap> (")?;
                for (i, (name, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{name} = {value}")?;
                }
                f.write_str(")")
            }
        }
    }
}

/// Render one event using the assignment's common transcript grammar.
/// This function never reads the debuggee or changes debugger state.
pub fn write_event(out: &mut impl Write, event: &Event) -> io::Result<()> {
    match event {
        Event::BreakpointSet { n, loc, function } => {
            writeln!(out, "Breakpoint {n} at {loc} ({function})")
        }
        Event::WatchpointSet { n, expr } => writeln!(out, "Hardware watchpoint {n}: {expr}"),
        Event::BreakpointHit { n, loc } => writeln!(out, "Hit breakpoint {n}: {loc}"),
        Event::WatchpointHit {
            n,
            expr,
            loc,
            old,
            new,
        } => {
            writeln!(out, "Hit watchpoint {n}: {expr} at {loc}")?;
            writeln!(out, "Old value = {old}")?;
            writeln!(out, "New value = {new}")
        }
        Event::Stopped(loc) => writeln!(out, "Stopped: {loc}"),
        Event::StoppedBySignal(signal) => writeln!(out, "Stopped by signal {signal}"),
        Event::Backtrace(frames) => {
            for frame in frames {
                write!(out, "#{} {} (", frame.index, frame.function)?;
                for (i, (name, value)) in frame.args.iter().enumerate() {
                    if i > 0 {
                        write!(out, ", ")?;
                    }
                    write!(out, "{name}=")?;
                    match value {
                        Value::Object { .. } | Value::Ref { .. } | Value::Str(_) => {
                            write!(out, "<heap>")?
                        }
                        _ => write!(out, "{value}")?,
                    }
                }
                writeln!(out, ") at {}", frame.loc)?;
            }
            Ok(())
        }
        Event::Value { expr, value } => writeln!(out, "{expr} = {value}"),
        Event::Locals(locals) => {
            if locals.is_empty() {
                writeln!(out, "No locals.")?;
            }
            for (name, value) in locals {
                writeln!(out, "{name} = {value}")?;
            }
            Ok(())
        }
        Event::Exited(code) => writeln!(out, "Debuggee exited with code {code}"),
        Event::Killed(signal) => writeln!(out, "Debuggee terminated by signal {signal}"),
    }
}
