//! What the engine reports.
//!
//! The engine returns these as data; turning them into exact transcript text
//! is the printer's job, so the byte-for-byte format lives in one place.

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
    /// An object with its dynamic class and fields.
    Object {
        class: String,
        fields: Vec<(String, Value)>,
    },
    /// An object held in a field, shown by its dynamic class only.
    Ref {
        class: String,
    },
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
    /// The lines of `backtrace`.
    Backtrace(Vec<Frame>),
    /// `EXPR = V`, with the expression as written in the script.
    Value { expr: String, value: Value },
    /// The lines of `info locals`; empty prints `No locals.`
    Locals(Vec<(String, Value)>),
    /// `Debuggee exited with code D`
    Exited(i32),
}
