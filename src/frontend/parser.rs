//! Shared, syntax-only parser for script and interactive commands.

use crate::command::{BinOp, Command, Expr, Expression, Literal, Location};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ParseError(pub String);

type Result<T> = std::result::Result<T, ParseError>;

/// Parse one debugger command. Blank lines, comments and REPL controls are
/// handled by the frontend before reaching this function.
pub fn parse_command(line: &str) -> Result<Command> {
    let line = line.trim();
    let (verb, rest) = split_word(line);
    match verb {
        "run" => no_args(rest, Command::Run),
        "continue" => no_args(rest, Command::Continue),
        "stepi" => no_args(rest, Command::StepInstruction),
        "step" => no_args(rest, Command::Step),
        "next" => no_args(rest, Command::Next),
        "backtrace" => no_args(rest, Command::Backtrace),
        "info" if rest == "locals" => Ok(Command::InfoLocals),
        "break" => Ok(Command::Break(parse_location(rest)?)),
        "delete" => {
            let n = rest
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| error("expected a positive breakpoint/watchpoint number"))?;
            Ok(Command::Delete(n))
        }
        "print" => Ok(Command::Print(parse_expression(rest)?)),
        "x/1dw" => Ok(Command::Examine(parse_expression(rest)?)),
        "watch" => Ok(Command::Watch(parse_expression(rest)?)),
        "set" => {
            let (kind, assignment) = split_word(rest);
            if kind != "var" {
                return Err(error("expected set var <lvalue> = <value>"));
            }
            let (left, right) = assignment
                .split_once('=')
                .ok_or_else(|| error("expected set var <lvalue> = <value>"))?;
            Ok(Command::SetVar {
                lvalue: parse_expression(left)?,
                value: parse_value(right)?,
            })
        }
        _ => Err(error("unknown command; use help for supported commands")),
    }
}

fn error(message: &str) -> ParseError {
    ParseError(message.to_owned())
}

fn split_word(text: &str) -> (&str, &str) {
    match text.find(char::is_whitespace) {
        Some(i) => (&text[..i], text[i..].trim()),
        None => (text, ""),
    }
}

fn no_args(rest: &str, command: Command) -> Result<Command> {
    if rest.is_empty() {
        Ok(command)
    } else {
        Err(error("unexpected command arguments"))
    }
}

fn parse_location(text: &str) -> Result<Location> {
    if let Some(address) = text.strip_prefix('*') {
        return Ok(Location::Address(unsigned(address.trim())?));
    }
    if let Some((file, line)) = text.rsplit_once(':') {
        // A numeric suffix denotes a source line; other colons may be part
        // of a qualified function name.
        if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
            let line = line
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| error("source line must be a positive 32-bit integer"))?;
            if file.is_empty() {
                return Err(error("expected a source filename"));
            }
            return Ok(Location::Line {
                file: file.to_owned(),
                line,
            });
        }
        if !text.contains("::") {
            return Err(error("expected a positive source line after the colon"));
        }
    }
    if text.is_empty() || text.chars().any(char::is_whitespace) || text.ends_with(':') {
        return Err(error("expected a function, file:line, or *address"));
    }
    Ok(Location::Function(text.to_owned()))
}

fn unsigned(text: &str) -> Result<u64> {
    let value = if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
    } else {
        text.parse()
    };
    value.map_err(|_| error("expected a decimal or hexadecimal integer in range"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Name(String),
    Number(String),
    Symbol(char),
}

fn tokenize(text: &str) -> Result<Vec<Token>> {
    let mut chars = text.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let token = if c.is_ascii_alphabetic() || c == '_' {
            let mut name = String::from(c);
            while chars
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                name.push(chars.next().unwrap());
            }
            Token::Name(name)
        } else if c.is_ascii_digit() {
            let mut number = String::from(c);
            while chars.peek().is_some_and(|c| c.is_ascii_alphanumeric()) {
                number.push(chars.next().unwrap());
            }
            Token::Number(number)
        } else if "().$*+-&".contains(c) {
            Token::Symbol(c)
        } else {
            return Err(error("unexpected character in expression"));
        };
        tokens.push(token);
    }
    Ok(tokens)
}

/// Parse an `<expr>`: a local or parameter name with any `.field`s, a
/// `$register`, an integer, `&`, `(char*)` and `*(int*)` forms, and `+` and
/// `-` between them, as in `*(int*)((char*)c + 16)` or `(a + b)`. The
/// original spelling is kept for the transcript.
pub fn parse_expression(text: &str) -> Result<Expression> {
    let text = text.trim();
    Ok(Expression {
        expr: parse_with(text, ExprParser::expr)?,
        text: text.to_owned(),
    })
}

/// Parse the `<value>` of `set var`: a signed integer, `true` or `false`.
pub fn parse_value(text: &str) -> Result<Literal> {
    parse_with(text.trim(), ExprParser::value)
}

fn parse_with<T>(text: &str, rule: fn(&mut ExprParser) -> Result<T>) -> Result<T> {
    let mut parser = ExprParser {
        tokens: tokenize(text)?,
        pos: 0,
        depth: 0,
    };
    let parsed = rule(&mut parser)?;
    if parser.pos != parser.tokens.len() {
        return Err(error("unexpected trailing expression input"));
    }
    Ok(parsed)
}

/// How deeply parentheses and prefix operators may nest.
const MAX_DEPTH: usize = 32;

struct ExprParser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl ExprParser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }
    fn symbol(&mut self, c: char) -> bool {
        if self.peek() == Some(&Token::Symbol(c)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char) -> Result<()> {
        if self.symbol(c) {
            Ok(())
        } else {
            Err(error(&format!("expected '{c}' in expression")))
        }
    }
    fn name(&mut self) -> Result<String> {
        match self.peek().cloned() {
            Some(Token::Name(name)) => {
                self.pos += 1;
                Ok(name)
            }
            _ => Err(error("expected an identifier")),
        }
    }
    fn type_name(&mut self, expected: &str) -> Result<()> {
        if self.name()? == expected {
            Ok(())
        } else {
            Err(error(&format!("expected {expected} cast")))
        }
    }
    fn number(&mut self) -> Result<u64> {
        let Some(Token::Number(number)) = self.peek() else {
            return Err(error("expected an integer literal"));
        };
        let value = unsigned(number)?;
        self.pos += 1;
        Ok(value)
    }
    fn signed(magnitude: u64, negative: bool) -> Result<i64> {
        let value = if negative {
            -(magnitude as i128)
        } else {
            magnitude as i128
        };
        i64::try_from(value).map_err(|_| error("integer is outside the signed 64-bit range"))
    }
    fn value(&mut self) -> Result<Literal> {
        if let Some(Token::Name(name)) = self.peek() {
            let value = match name.as_str() {
                "true" => true,
                "false" => false,
                _ => return Err(error("expected an integer, true or false")),
            };
            self.pos += 1;
            return Ok(Literal::Bool(value));
        }
        let negative = self.symbol('-');
        Ok(Literal::Int(Self::signed(self.number()?, negative)?))
    }
    /// `<unary> (('+' | '-') <unary>)*`, left to right.
    fn expr(&mut self) -> Result<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = if self.symbol('+') {
                BinOp::Add
            } else if self.symbol('-') {
                BinOp::Sub
            } else {
                return Ok(left);
            };
            left = Expr::Binary(op, Box::new(left), Box::new(self.unary()?));
        }
    }
    fn unary(&mut self) -> Result<Expr> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(error("expression is nested too deeply"));
        }
        let expr = self.unary_inner();
        self.depth -= 1;
        expr
    }
    fn unary_inner(&mut self) -> Result<Expr> {
        if self.symbol('*') {
            self.cast("int")?;
            return Ok(Expr::IntAt(Box::new(self.unary()?)));
        }
        if self.symbol('&') {
            return Ok(Expr::AddressOf(Box::new(self.unary()?)));
        }
        if self.peek() == Some(&Token::Symbol('(')) {
            if self.tokens.get(self.pos + 1) == Some(&Token::Name("char".into())) {
                self.cast("char")?;
                return Ok(Expr::BytePointer(Box::new(self.unary()?)));
            }
            self.pos += 1;
            let inner = self.expr()?;
            self.expect(')')?;
            return Ok(inner);
        }
        self.primary()
    }
    /// `(<name>*)`
    fn cast(&mut self, name: &str) -> Result<()> {
        self.expect('(')?;
        self.type_name(name)?;
        self.expect('*')?;
        self.expect(')')
    }
    /// A name with any `.field`s, a `$register` or an integer.
    fn primary(&mut self) -> Result<Expr> {
        match self.peek() {
            Some(Token::Symbol('$')) => {
                self.pos += 1;
                Ok(Expr::Register(self.name()?))
            }
            Some(Token::Number(_)) => Ok(Expr::Int(Self::signed(self.number()?, false)?)),
            Some(Token::Name(name)) if !matches!(name.as_str(), "true" | "false" | "null") => {
                let mut place = Expr::Name(self.name()?);
                while self.symbol('.') {
                    place = Expr::Field(Box::new(place), self.name()?);
                }
                Ok(place)
            }
            _ => Err(error(
                "expected a name, field, register, integer or address form",
            )),
        }
    }
}
