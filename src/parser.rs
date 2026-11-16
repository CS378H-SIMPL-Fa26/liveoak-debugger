//! Shared, syntax-only parser for script and interactive commands.

use crate::command::{Command, Expr, Expression, Location};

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
                value: parse_expression(right)?,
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
        } else if "().$*+-".contains(c) {
            Token::Symbol(c)
        } else {
            return Err(error("unexpected character in expression"));
        };
        tokens.push(token);
    }
    Ok(tokens)
}

/// Preserve the spelling of an expression while parsing its structure.
pub fn parse_expression(text: &str) -> Result<Expression> {
    let text = text.trim();
    let mut parser = ExprParser {
        tokens: tokenize(text)?,
        pos: 0,
    };
    let expr = parser.expr(0)?;
    if parser.pos != parser.tokens.len() {
        return Err(error("unexpected trailing expression input"));
    }
    Ok(Expression {
        expr,
        text: text.to_owned(),
    })
}

struct ExprParser {
    tokens: Vec<Token>,
    pos: usize,
}

impl ExprParser {
    fn symbol(&mut self, c: char) -> bool {
        if self.tokens.get(self.pos) == Some(&Token::Symbol(c)) {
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
        match self.tokens.get(self.pos).cloned() {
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
    fn integer(&mut self) -> Result<i64> {
        let negative = self.symbol('-');
        if !negative {
            self.symbol('+');
        }
        let Some(Token::Number(number)) = self.tokens.get(self.pos) else {
            return Err(error("expected an integer literal"));
        };
        let magnitude = unsigned(number)?;
        self.pos += 1;
        let signed = if negative {
            -(magnitude as i128)
        } else {
            magnitude as i128
        };
        i64::try_from(signed)
            .map_err(|_| error("integer literal is outside the signed 64-bit range"))
    }
    fn expr(&mut self, depth: usize) -> Result<Expr> {
        if depth > 64 {
            return Err(error("expression nesting is too deep"));
        }
        let mut value = if self.symbol('*') {
            self.expect('(')?;
            self.type_name("int")?;
            self.expect('*')?;
            self.expect(')')?;
            // Recognize the restricted byte-offset form rather than a general
            // C cast/arithmetic grammar.
            let char_cast = [
                Token::Symbol('('),
                Token::Symbol('('),
                Token::Name("char".into()),
                Token::Symbol('*'),
                Token::Symbol(')'),
            ];
            if self.tokens[self.pos..].starts_with(&char_cast) {
                self.pos += char_cast.len();
                let base = self.expr(depth + 1)?;
                let offset = if self.symbol('+') {
                    self.integer()?
                } else if self.symbol('-') {
                    self.integer()?
                        .checked_neg()
                        .ok_or_else(|| error("offset is out of range"))?
                } else {
                    return Err(error("expected a byte offset after the address"));
                };
                self.expect(')')?;
                Expr::IntAt {
                    base: Box::new(base),
                    offset,
                }
            } else {
                Expr::IntAt {
                    base: Box::new(self.expr(depth + 1)?),
                    offset: 0,
                }
            }
        } else if self.symbol('$') {
            Expr::Register(self.name()?)
        } else if self.symbol('(') {
            let inner = self.expr(depth + 1)?;
            self.expect(')')?;
            inner
        } else {
            match self.tokens.get(self.pos) {
                Some(Token::Number(_)) | Some(Token::Symbol('-' | '+')) => {
                    Expr::Int(self.integer()?)
                }
                Some(Token::Name(_)) => match self.name()?.as_str() {
                    "true" => Expr::Bool(true),
                    "false" => Expr::Bool(false),
                    name => Expr::Name(name.to_owned()),
                },
                _ => return Err(error("expected an expression")),
            }
        };
        while self.symbol('.') {
            value = Expr::Field(Box::new(value), self.name()?);
        }
        Ok(value)
    }
}
