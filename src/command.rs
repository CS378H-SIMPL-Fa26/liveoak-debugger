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

/// An expression naming a value in the debuggee: gdb's C syntax, cut down to
/// the forms the command set uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// A local or parameter name, or `this`.
    Name(String),
    /// `<expr>.<field>`
    Field(Box<Expr>, String),
    /// A register such as `$rax`, stored without the `$`.
    Register(String),
    /// An integer literal.
    Int(i64),
    /// `&<lvalue>`: where a name or field lives.
    AddressOf(Box<Expr>),
    /// `(char*)<expr>`: an address that `+` and `-` move by bytes.
    BytePointer(Box<Expr>),
    /// `<expr> + <expr>` or `<expr> - <expr>`.
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// `*(int*)<expr>`: the 32-bit int at an address.
    IntAt(Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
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
