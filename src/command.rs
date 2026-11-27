//! The subset of gdb commands that command scripts and the prompt accept.

/// One debugger command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `run`
    Run,
    /// `continue`
    Continue,
    /// `break <location>`
    Break(Location),
    /// `delete <n>`: removes breakpoint or watchpoint `n`.
    Delete(u32),
    /// `stepi`
    StepInstruction,
    /// `step`
    Step,
    /// `next`
    Next,
    /// `backtrace`
    Backtrace,
    /// `info locals`
    InfoLocals,
    /// `print <expr>`
    Print(Expression),
    /// `x/1dw <expr>`
    Examine(Expression),
    /// `set var <lvalue> = <value>`
    SetVar { lvalue: Expression, value: Literal },
    /// `watch <expr>`
    Watch(Expression),
}

/// Where a breakpoint goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// `break <function>`
    Function(String),
    /// `break <file>:<line>`
    Line { file: String, line: u32 },
    /// `break *<address>`
    Address(u64),
}

/// An expression naming a value in the debuggee.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// A local or parameter name, or `this`.
    Name(String),
    /// `<expr>.<field>`
    Field(Box<Expr>, String),
    /// A register such as `$rax`, stored without the `$`.
    Register(String),
    /// An address under `*(int*)`.
    Int(i64),
    /// `*(int*)((char*)<base> + <offset>)`, or `*(int*)<base>` with offset 0:
    /// the 32-bit int at a byte offset from an address.
    IntAt { base: Box<Expr>, offset: i64 },
}

/// The value `set var` stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Literal {
    Int(i64),
    Bool(bool),
}

/// An expression's syntax tree and its original spelling (excluding outer whitespace).
/// The engine uses `expr` for evaluation and `text` for transcript events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expression {
    pub expr: Expr,
    pub text: String,
}
