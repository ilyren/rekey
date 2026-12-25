//! Values and expressions: numbers, text, variables, math, comparisons and ranges.

use crate::keys::{Key, check_trigger, parse_key};
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;

pub type Vars = HashMap<String, Value>;

/// Where expressions get what is not written in them.
pub trait Context {
    fn var(&self, name: &str) -> Option<Value>;
    fn call(&mut self, function: &str, args: Vec<Value>) -> Result<Value, String>;
    fn is_held(&self, key: Key) -> bool;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Num(f64),
    Text(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Value::Num(n) => write!(f, "{n}"),
            Value::Text(s) => write!(f, "{s}"),
        }
    }
}

impl Value {
    pub fn num(&self) -> Result<f64, String> {
        match self {
            Value::Num(n) => Ok(*n),
            Value::Text(s) => Err(format!("\"{s}\" is not a number")),
        }
    }

    pub fn is_true(&self) -> bool {
        match self {
            Value::Num(n) => *n != 0.0,
            Value::Text(s) => !s.is_empty(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Value(Value),
    Var(String),
    /// Function name and arguments.
    Call(String, Vec<Expr>),
    /// Whether the user holds this key.
    Held(Key),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Op(&'static str, Box<Expr>, Box<Expr>),
    /// Joined as text.
    Template(Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token<'a> {
    Num(f64),
    Text(&'a str),
    /// A variable, or an operator that is a word.
    Name(&'a str),
    /// `held(key)`. One token, because key names such as 5 are not values.
    Held(Key),
    Symbol(&'static str),
}

const SYMBOLS: [&str; 15] = ["..", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "%", "(", ")", ","];

/// Operators from loosest to tightest.
const LEVELS: [&[&str]; 6] =
    [&["or"], &["and"], &["==", "!=", "<=", ">=", "<", ">", "in"], &[".."], &["+", "-"], &["*", "/", "%"]];
const COMPARE: usize = 2;

// Expressions are worked through recursively, so these keep them from overflowing the stack.
const MAX_TOKENS: usize = 1000;
const MAX_DEPTH: usize = 50;
const TOO_LONG: &str = "this calculation is too long. Split it up with variables";

pub fn is_name(s: &str) -> bool {
    let reserved = ["and", "or", "not", "in", "true", "false"];
    s.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !reserved.contains(&s)
}

fn tokenize(mut s: &str) -> Result<Vec<Token<'_>>, String> {
    let mut tokens = Vec::new();
    loop {
        s = s.trim_start();
        let Some(c) = s.chars().next() else { return Ok(tokens) };
        let len;
        if c == '"' {
            let end = s[1..].find('"').ok_or("missing closing \"")?;
            tokens.push(Token::Text(&s[1..1 + end]));
            len = end + 2;
        } else if c.is_ascii_digit() {
            let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
            let whole = digits(s);
            // "1..5" is a range, "1.5" a number.
            let fraction = s[whole..].strip_prefix('.').map_or(0, digits);
            len = if fraction > 0 { whole + 1 + fraction } else { whole };
            tokens.push(Token::Num(s[..len].parse().map_err(|_| format!("bad number '{}'", &s[..len]))?));
        } else if c.is_alphabetic() || c == '_' {
            len = s.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(s.len());
            if &s[..len] == "held"
                && let Some(rest) = s[len..].trim_start().strip_prefix('(')
            {
                let (key, rest) = rest.split_once(')').ok_or("missing ')'")?;
                let key = parse_key(key.trim())?;
                check_trigger(key)?;
                tokens.push(Token::Held(key));
                s = rest;
                continue;
            }
            tokens.push(Token::Name(&s[..len]));
        } else {
            let symbol = SYMBOLS.into_iter().find(|&y| s.starts_with(y));
            let symbol = symbol.ok_or_else(|| format!("unexpected '{c}'"))?;
            len = symbol.len();
            tokens.push(Token::Symbol(symbol));
        }
        s = &s[len..];
    }
}

struct Tokens<'a> {
    rest: std::iter::Peekable<std::vec::IntoIter<Token<'a>>>,
    depth: usize,
}

impl Tokens<'_> {
    /// Takes the next token if it is one of these operators.
    fn take(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        let (Token::Name(next) | Token::Symbol(next)) = *self.rest.peek()? else { return None };
        let op = ops.iter().find(|&&op| op == next)?;
        self.rest.next();
        Some(op)
    }

    fn deeper(&mut self, parse: impl FnOnce(&mut Self) -> Result<Expr, String>) -> Result<Expr, String> {
        if self.depth == MAX_DEPTH {
            return Err(TOO_LONG.into());
        }
        self.depth += 1;
        let expr = parse(self);
        self.depth -= 1;
        expr
    }

    fn binary(&mut self, level: usize) -> Result<Expr, String> {
        let Some(ops) = LEVELS.get(level) else { return self.deeper(Self::unary) };
        if level == COMPARE && self.take(&["not"]).is_some() {
            return Ok(Expr::Not(Box::new(self.deeper(|t| t.binary(level))?)));
        }
        let mut left = self.binary(level + 1)?;
        while let Some(op) = self.take(ops) {
            let right = self.binary(level + 1)?;
            if op == "in" && !right.is_range() {
                return Err("'in' needs a range, such as 1..10".into());
            }
            left = Expr::Op(op, Box::new(left), Box::new(right));
            // 1 < x < 10 would compare the 0 or 1 from 1 < x with 10.
            if level == COMPARE && self.take(ops).is_some() {
                return Err("comparisons can't be chained. Use x in 1..10, or 'and'".into());
            }
        }
        Ok(left)
    }

    /// What a function is called with, after the "(".
    fn args(&mut self) -> Result<Vec<Expr>, String> {
        let mut args = Vec::new();
        if self.take(&[")"]).is_some() {
            return Ok(args);
        }
        loop {
            args.push(self.binary(0)?);
            match self.take(&[",", ")"]) {
                Some(",") => {}
                Some(_) => return Ok(args),
                None => return Err("missing ')'".into()),
            }
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.take(&["-"]).is_some() {
            return Ok(Expr::Neg(Box::new(self.deeper(Self::unary)?)));
        }
        if self.take(&["("]).is_some() {
            let inner = self.binary(0)?;
            return self.take(&[")"]).map(|_| inner).ok_or("missing ')'".into());
        }
        match self.rest.next() {
            Some(Token::Num(n)) => Ok(Expr::Value(Value::Num(n))),
            Some(Token::Text(s)) => Ok(Expr::Value(Value::Text(s.into()))),
            Some(Token::Held(key)) => Ok(Expr::Held(key)),
            Some(Token::Name("true")) => Ok(Expr::Value(Value::Num(1.0))),
            Some(Token::Name("false")) => Ok(Expr::Value(Value::Num(0.0))),
            Some(Token::Name(name)) if is_name(name) => {
                let name = name.to_string();
                Ok(if self.take(&["("]).is_some() { Expr::Call(name, self.args()?) } else { Expr::Var(name) })
            }
            Some(Token::Name(s) | Token::Symbol(s)) => Err(format!("expected a value, found '{s}'")),
            None => Err("expected a value".into()),
        }
    }
}

impl Expr {
    pub fn parse(s: &str) -> Result<Expr, String> {
        let tokens = tokenize(s)?;
        if tokens.len() > MAX_TOKENS {
            return Err(TOO_LONG.into());
        }
        let mut tokens = Tokens { rest: tokens.into_iter().peekable(), depth: 0 };
        let expr = tokens.binary(0)?;
        match tokens.rest.next() {
            None => Ok(expr),
            Some(_) => Err(format!("can't understand '{}'", s.trim())),
        }
    }

    /// Text with {expressions} in it. "{{" is a plain "{".
    pub fn parse_template(mut s: &str) -> Result<Expr, String> {
        let text = |s: &str| Expr::Value(Value::Text(s.into()));
        let mut parts = Vec::new();
        while let Some(i) = s.find('{') {
            parts.push(text(&s[..i]));
            s = &s[i + 1..];
            if let Some(rest) = s.strip_prefix('{') {
                parts.push(text("{"));
                s = rest;
            } else {
                let (inner, rest) = s.split_once('}').ok_or("'{' without '}'. Write {{ to type a {")?;
                parts.push(Expr::parse(inner)?);
                s = rest;
            }
        }
        parts.push(text(s));
        Ok(Expr::Template(parts))
    }

    /// Shows this expression and every one inside it to `f`.
    pub fn visit(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Neg(e) | Expr::Not(e) => e.visit(f),
            Expr::Op(_, a, b) => [a, b].iter().for_each(|e| e.visit(f)),
            Expr::Call(_, parts) | Expr::Template(parts) => parts.iter().for_each(|e| e.visit(f)),
            Expr::Value(_) | Expr::Var(_) | Expr::Held(_) => {}
        }
    }

    pub fn is_range(&self) -> bool {
        matches!(self, Expr::Op("..", ..))
    }

    /// Both ends of a range, lowest first.
    pub fn range(&self, context: &mut dyn Context) -> Result<(f64, f64), String> {
        let Expr::Op("..", a, b) = self else { return Err("expected a range, such as 1..10".into()) };
        let (a, b) = (a.eval(context)?.num()?, b.eval(context)?.num()?);
        Ok((a.min(b), a.max(b)))
    }

    pub fn eval(&self, context: &mut dyn Context) -> Result<Value, String> {
        match self {
            Expr::Value(v) => return Ok(v.clone()),
            Expr::Var(name) => {
                return context.var(name).ok_or_else(|| format!("unknown variable '{name}'"));
            }
            Expr::Call(name, args) => {
                let args = args.iter().map(|arg| arg.eval(context)).collect::<Result<_, _>>()?;
                return context.call(name, args);
            }
            Expr::Held(key) => return Ok(truth(context.is_held(*key))),
            Expr::Neg(e) => return Ok(Value::Num(-e.eval(context)?.num()?)),
            Expr::Not(e) => return Ok(truth(!e.eval(context)?.is_true())),
            Expr::Template(parts) => {
                let mut all = String::new();
                for part in parts {
                    all += &part.eval(context)?.to_string();
                }
                return Ok(Value::Text(all));
            }
            // A range used as a value picks a random number from it.
            Expr::Op("..", ..) => {
                let (low, high) = self.range(context)?;
                return Ok(Value::Num(random_in(low, high)));
            }
            Expr::Op(..) => {}
        }
        // 1 + 2 + 3 is (1 + 2) + 3. Going through it in a loop keeps long ones from filling the stack.
        let (mut first, mut rest) = (self, Vec::new());
        while let Expr::Op(op, a, b) = first
            && *op != ".."
        {
            rest.push((*op, b));
            first = a;
        }
        let first = first.eval(context)?;
        rest.into_iter().rev().try_fold(first, |a, (op, b)| operate(op, a, b, context))
    }
}

fn operate(op: &str, a: Value, b: &Expr, context: &mut dyn Context) -> Result<Value, String> {
    match op {
        "and" => return Ok(truth(a.is_true() && b.eval(context)?.is_true())),
        "or" => return Ok(truth(a.is_true() || b.eval(context)?.is_true())),
        "in" => {
            let (n, (low, high)) = (a.num()?, b.range(context)?);
            return Ok(truth(low <= n && n <= high));
        }
        _ => {}
    }
    let b = b.eval(context)?;
    match (op, &a, &b) {
        ("==", ..) => return Ok(truth(a == b)),
        ("!=", ..) => return Ok(truth(a != b)),
        ("+", Value::Text(_), _) | ("+", _, Value::Text(_)) => return Ok(Value::Text(format!("{a}{b}"))),
        _ => {}
    }
    let (a, b) = (a.num()?, b.num()?);
    Ok(match op {
        "<" => truth(a < b),
        ">" => truth(a > b),
        "<=" => truth(a <= b),
        ">=" => truth(a >= b),
        "+" => Value::Num(a + b),
        "-" => Value::Num(a - b),
        "*" => Value::Num(a * b),
        _ if b == 0.0 => return Err("can't divide by zero".into()),
        "/" => Value::Num(a / b),
        _ => Value::Num(a.rem_euclid(b)),
    })
}

fn truth(b: bool) -> Value {
    Value::Num(b.into())
}

/// From 0 up to but not including 1. The standard library has no random numbers, but its hasher is randomly seeded.
fn random() -> f64 {
    (RandomState::new().hash_one(0) >> 11) as f64 / (1u64 << 53) as f64
}

fn random_in(low: f64, high: f64) -> f64 {
    if low.fract() == 0.0 && high.fract() == 0.0 {
        low + (random() * (high - low + 1.0)).floor()
    } else {
        low + random() * (high - low)
    }
}

/// Functions that every script has, unless it defines its own with the same name. Both take two numbers.
pub const BUILT_IN: [&str; 2] = ["random", "gaussian"];

pub fn call_built_in(name: &str, a: f64, b: f64) -> f64 {
    match name {
        "random" => random_in(a.min(b), a.max(b)),
        // Box-Muller. 1 - random() is never 0, which has no logarithm.
        _ => a + b * (-2.0 * (1.0 - random()).ln()).sqrt() * (std::f64::consts::TAU * random()).cos(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Context for Vars {
        fn var(&self, name: &str) -> Option<Value> {
            self.get(name).cloned()
        }

        /// Every function joins its name and arguments.
        fn call(&mut self, function: &str, args: Vec<Value>) -> Result<Value, String> {
            let args: Vec<String> = args.iter().map(Value::to_string).collect();
            Ok(Value::Text(format!("{function}:{}", args.join("|"))))
        }

        fn is_held(&self, key: Key) -> bool {
            key == 0x35
        }
    }

    fn eval(s: &str) -> Result<String, String> {
        let mut vars = Vars::from([("x".into(), Value::Num(5.0)), ("name".into(), Value::Text("bob".into()))]);
        Ok(Expr::parse(s)?.eval(&mut vars)?.to_string())
    }

    #[test]
    fn evaluates() {
        for (s, expected) in [
            ("1 + 2 * 3", "7"),
            ("(1 + 2) * 3", "9"),
            ("10 - 3 - 2", "5"),
            ("-x + 0.5", "-4.5"),
            ("-7 % 5", "3"),
            ("1 + 1 == 2 and not x < 3", "1"),
            ("x in 1..5", "1"),
            ("not x in 1..x-1", "1"),
            ("false or name == \"bob\"", "1"),
            ("\"hi \" + name + x", "hi bob5"),
            ("\"5\" == x", "0"),
            ("f() + g(1, h(x), (2 + 3) * 2)", "f:g:1|h:5|10"),
            ("not held(a) and held( 5 )", "1"),
            ("true and false", "0"),
            // "not" binds tighter than "or".
            ("not false or true", "1"),
            ("not \"\"", "1"),
            ("not name", "0"),
            ("6 / 4", "1.5"),
            ("5 != 3", "1"),
            ("5 != 5", "0"),
            ("name != \"al\"", "1"),
            ("2 <= 2", "1"),
            ("3 <= 2", "0"),
            ("2 >= 2", "1"),
            ("1 >= 2", "0"),
            // The right side would fail if it ran.
            ("true or nope", "1"),
        ] {
            assert_eq!(eval(s).as_deref(), Ok(expected), "{s}");
        }
    }

    #[test]
    fn explains_errors() {
        for (s, expected) in [
            ("nope", "unknown variable 'nope'"),
            ("name * 2", "\"bob\" is not a number"),
            ("1 / 0", "can't divide by zero"),
            ("1 +", "expected a value"),
            ("1 + and", "expected a value, found 'and'"),
            ("(1", "missing ')'"),
            ("f(1 2)", "missing ')'"),
            ("f(1,)", "expected a value, found ')'"),
            ("1 2", "can't understand '1 2'"),
            ("1 < x < 10", "comparisons can't be chained. Use x in 1..10, or 'and'"),
            ("1 == x in 1..5", "comparisons can't be chained. Use x in 1..10, or 'and'"),
            ("x in 5", "'in' needs a range, such as 1..10"),
            ("\"a", "missing closing \""),
            ("1 & 2", "unexpected '&'"),
        ] {
            assert_eq!(eval(s), Err(expected.to_string()), "{s}");
        }
    }

    #[test]
    fn a_range_picks_every_whole_number_in_it() {
        let mut seen: Vec<String> = (0..500).map(|_| eval("3..1").unwrap()).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen, ["1", "2", "3"]);
    }

    #[test]
    fn a_range_with_a_fraction_picks_any_number_in_it() {
        // One whole end is not enough to pick whole numbers only.
        for (range, low, high) in [("0.5..1.5", 0.5, 1.5), ("10..10.5", 10.0, 10.5), ("9.5..10", 9.5, 10.0)] {
            let picks: Vec<f64> = (0..500).map(|_| eval(range).unwrap().parse().unwrap()).collect();
            assert!(picks.iter().all(|n| (low..=high).contains(n)), "{range}: {picks:?}");
            assert!(picks.iter().any(|n| n.fract() != 0.0 && *n != low), "{range}: {picks:?}");
        }
    }

    #[test]
    fn gaussian_has_the_mean_and_deviation_it_is_given() {
        let picks: Vec<f64> = (0..20_000).map(|_| call_built_in("gaussian", 25.0, 10.0)).collect();
        let mean = picks.iter().sum::<f64>() / 20_000.0;
        let deviation = (picks.iter().map(|n| (n - mean).powi(2)).sum::<f64>() / 20_000.0).sqrt();
        assert!((mean - 25.0).abs() < 0.6 && (deviation - 10.0).abs() < 0.6, "{mean} {deviation}");
        // About 68% are within one deviation. Evenly spread numbers would have 58%.
        let near = picks.iter().filter(|n| (*n - 25.0).abs() < 10.0).count();
        assert!((13_000..14_300).contains(&near), "{near}");
    }

    #[test]
    fn endless_nesting_is_an_error() {
        // On a stack as small as that of the window.
        let check = || {
            let deep = |open: &str, close: &str| format!("{}1{}", open.repeat(50_000), close.repeat(50_000));
            for text in [deep("(", ")"), deep("-", ""), deep("not ", ""), deep("f(", ")"), deep("1 + ", "")] {
                assert!(Expr::parse(&text).unwrap_err().contains("too long"));
            }
            assert!(Expr::parse(&format!("{}1{}", "(".repeat(49), ")".repeat(49))).is_ok());
            // The longest calculation that is allowed.
            let sum = Expr::parse(&format!("{}1", "1 + ".repeat(499))).unwrap();
            assert_eq!(sum.eval(&mut Vars::new()), Ok(Value::Num(500.0)));
            // Pasted JSON has braces everywhere, and that is fine.
            let text = Expr::parse_template(&"{{".repeat(50_000)).unwrap();
            text.visit(&mut |_| {});
            assert_eq!(text.eval(&mut Vars::new()), Ok(Value::Text("{".repeat(50_000))));
        };
        std::thread::Builder::new().stack_size(1 << 20).spawn(check).unwrap().join().unwrap();
    }

    #[test]
    fn templates() {
        let text = |s| Expr::parse_template(s)?.eval(&mut Vars::from([("x".into(), Value::Num(5.0))]));
        assert_eq!(text(" a {x + 1}{{b} "), Ok(Value::Text(" a 6{b} ".into())));
        assert!(text("{x").is_err());
    }
}
