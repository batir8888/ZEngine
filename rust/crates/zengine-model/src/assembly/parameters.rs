//! Small, deterministic expression language for mechanical dimensions. Values
//! carry the powers of metres and degrees until substitution into a recipe.
use crate::{ModelError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub type Values = BTreeMap<String, Expression>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Expression {
    Number(f64),
    Formula(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Parameters {
    pub values: Values,
}

type Dimension = [i16; 2];
const SCALAR: Dimension = [0, 0];
const LENGTH: Dimension = [1, 0];
const ANGLE: Dimension = [0, 1];

#[derive(Clone, Copy, PartialEq, Debug)]
struct Quantity {
    value: f64,
    dim: Dimension,
}

impl Quantity {
    fn new(value: f64, dim: Dimension) -> Result<Self> {
        if !value.is_finite() || dim.iter().any(|d| d.abs() > 8) {
            return Err(ModelError::invalid("non-finite result or dimension exponent outside -8..8"));
        }
        Ok(Self { value, dim })
    }
    fn same(self, other: Self) -> Result<Dimension> {
        match (self.dim, other.dim) {
            (a, b) if a == b => Ok(a),
            (SCALAR, b) if self.value == 0. => Ok(b),
            (a, SCALAR) if other.value == 0. => Ok(a),
            _ => Err(ModelError::invalid("incompatible dimensions in expression")),
        }
    }
    fn scalar(self, dim: Option<Dimension>) -> Result<f64> {
        if self.dim != SCALAR && (dim.is_some_and(|d| d != self.dim) || !matches!(self.dim, LENGTH | ANGLE)) {
            return Err(ModelError::invalid("unexpected dimension for recipe field"));
        }
        if !(self.value as f32).is_finite() {
            return Err(ModelError::invalid("recipe parameter out of range"));
        }
        Ok(self.value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Number(Quantity),
    Name(&'a str),
    Op(u8),
}

fn identifier(source: &str) -> bool {
    source.as_bytes().first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        && source.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn tokenize(expression: &Expression) -> Result<Vec<Token<'_>>> {
    let source = match expression {
        Expression::Number(v) => return Ok(vec![Token::Number(Quantity::new(*v, SCALAR)?)]),
        Expression::Formula(s) => s.strip_prefix('=').unwrap_or(s).trim(),
    };
    if !source.is_ascii() || source.is_empty() || source.len() > 2048 {
        return Err(ModelError::invalid("use an ASCII expression of 1..2048 characters"));
    }
    let bytes = source.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            op @ (b'+' | b'-' | b'*' | b'/' | b'(' | b')' | b',') => {
                i += 1;
                tokens.push(Token::Op(op));
            }
            b'0'..=b'9' | b'.' => {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    i += 1;
                    if matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let value =
                    source[start..i].parse::<f64>().map_err(|_| ModelError::invalid("invalid numeric literal"))?;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let unit = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let (factor, dim) = match &source[unit..i] {
                    "" => (1., SCALAR),
                    "mm" => (0.001, LENGTH),
                    "cm" => (0.01, LENGTH),
                    "m" => (1., LENGTH),
                    "in" => (0.0254, LENGTH),
                    "ft" => (0.3048, LENGTH),
                    "deg" => (1., ANGLE),
                    "rad" => (180. / std::f64::consts::PI, ANGLE),
                    unknown => return Err(ModelError::invalid(format!("unknown unit '{unknown}'"))),
                };
                tokens.push(Token::Number(Quantity::new(value * factor, dim)?));
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token::Name(&source[start..i]));
            }
            _ => return Err(ModelError::invalid(format!("unexpected expression character at {i}"))),
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token<'a>],
    at: usize,
    vars: &'a BTreeMap<String, Quantity>,
}

impl Parser<'_> {
    fn take(&mut self, op: u8) -> bool {
        if self.tokens.get(self.at) == Some(&Token::Op(op)) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn eval(&mut self, precedence: u8, depth: usize) -> Result<Quantity> {
        if depth > 32 {
            return Err(ModelError::invalid("parameter expression exceeds 32 levels"));
        }
        let token = self.tokens.get(self.at).copied().ok_or_else(|| ModelError::invalid("missing expression term"))?;
        self.at += 1;
        let mut a = match token {
            Token::Number(v) => v,
            Token::Op(sign @ (b'+' | b'-')) => {
                let mut value = self.eval(3, depth + 1)?;
                if sign == b'-' {
                    value.value = -value.value;
                }
                value
            }
            Token::Op(b'(') => {
                let a = self.eval(0, depth + 1)?;
                if !self.take(b')') {
                    return Err(ModelError::invalid("missing ')' in expression"));
                }
                a
            }
            Token::Name(name) if self.take(b'(') => {
                let a = self.eval(0, depth + 1)?;
                let q = match name {
                    "abs" => Quantity::new(a.value.abs(), a.dim)?,
                    "sqrt" if a.dim.iter().all(|d| d % 2 == 0) => Quantity::new(a.value.sqrt(), a.dim.map(|d| d / 2))?,
                    "sin" | "cos" => {
                        let radians = a.scalar(Some(ANGLE))?.to_radians();
                        Quantity::new(if name == "sin" { radians.sin() } else { radians.cos() }, SCALAR)?
                    }
                    "min" | "max" if self.take(b',') => {
                        let b = self.eval(0, depth + 1)?;
                        let dim = a.same(b)?;
                        Quantity::new(if name == "min" { a.value.min(b.value) } else { a.value.max(b.value) }, dim)?
                    }
                    _ => return Err(ModelError::invalid(format!("invalid parameter function or arguments '{name}'"))),
                };
                if !self.take(b')') {
                    return Err(ModelError::invalid(format!("expected ')' after {name}")));
                }
                q
            }
            Token::Name("pi") => Quantity::new(std::f64::consts::PI, SCALAR)?,
            Token::Name(name) => {
                *self.vars.get(name).ok_or_else(|| ModelError::invalid(format!("unknown parameter '{name}'")))?
            }
            _ => return Err(ModelError::invalid("expected value, parameter or '('")),
        };
        while let Some(&Token::Op(op)) = self.tokens.get(self.at) {
            let priority = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if priority <= precedence {
                break;
            }
            self.at += 1;
            let b = self.eval(priority, depth + 1)?;
            a = match op {
                b'+' => Quantity::new(a.value + b.value, a.same(b)?)?,
                b'-' => Quantity::new(a.value - b.value, a.same(b)?)?,
                b'*' => Quantity::new(a.value * b.value, [a.dim[0] + b.dim[0], a.dim[1] + b.dim[1]])?,
                _ if b.value == 0. => return Err(ModelError::invalid("division by zero in parameter expression")),
                _ => Quantity::new(a.value / b.value, [a.dim[0] - b.dim[0], a.dim[1] - b.dim[1]])?,
            };
        }
        Ok(a)
    }
}

/// Keep dependencies independent of declaration order, and avoid using the
/// program stack to resolve long chains or cycles.
#[derive(Default)]
pub(super) struct Environment {
    vars: BTreeMap<String, Quantity>,
}

impl Environment {
    pub fn new(values: &Values) -> Result<Self> {
        Self::default().solve(values)
    }
    fn solve(mut self, values: &Values) -> Result<Self> {
        if values.len() > 512 {
            return Err(ModelError::invalid("use at most 512 parameters"));
        }
        let mut pending = BTreeMap::new();
        for (name, expr) in values {
            if !identifier(name) || name.len() > 96 || name == "pi" {
                return Err(ModelError::invalid(format!("invalid parameter name '{name}'")));
            }
            if self.vars.contains_key(name) {
                continue;
            }
            let tokens =
                tokenize(expr).map_err(|e| ModelError::invalid(format!("parameter '{name}': {}", e.message)))?;
            let mut needs = BTreeSet::new();
            for (i, &token) in tokens.iter().enumerate() {
                if let Token::Name(key) = token
                    && key != "pi"
                    && tokens.get(i + 1) != Some(&Token::Op(b'('))
                {
                    if !values.contains_key(key) {
                        return Err(ModelError::invalid(format!("parameter '{name}' references unknown '{key}'")));
                    }
                    needs.insert(key);
                }
            }
            pending.insert(name.as_str(), (tokens, needs));
        }
        while !pending.is_empty() {
            let Some(name) = pending
                .iter()
                .find(|(_, (_, needs))| needs.iter().all(|&k| self.vars.contains_key(k)))
                .map(|(&n, _)| n)
            else {
                return Err(ModelError::invalid(format!(
                    "cyclic parameter dependencies: {}",
                    pending.keys().copied().collect::<Vec<_>>().join(", ")
                )));
            };
            let (tokens, _) = pending.remove(name).unwrap();
            let q = self
                .evaluate(&tokens)
                .map_err(|e| ModelError::invalid(format!("parameter '{name}': {}", e.message)))?;
            self.vars.insert(name.to_owned(), q);
        }
        Ok(self)
    }

    fn evaluate(&self, tokens: &[Token<'_>]) -> Result<Quantity> {
        let mut parser = Parser { tokens, at: 0, vars: &self.vars };
        let result = parser.eval(0, 0)?;
        if parser.at != tokens.len() {
            return Err(ModelError::invalid("unexpected tokens in expression"));
        }
        Ok(result)
    }

    pub fn variant(&self, values: &Values, local: &Values) -> Result<Self> {
        let mut env = Self::default();
        for (name, expression) in local {
            let original = self
                .vars
                .get(name)
                .ok_or_else(|| ModelError::invalid(format!("unknown instance parameter '{name}'")))?;
            let mut q = self.evaluate(&tokenize(expression)?)?;
            if q.dim == SCALAR {
                q.dim = original.dim;
            }
            if q.dim != original.dim {
                return Err(ModelError::invalid(format!("wrong unit for parameter '{name}'")));
            }
            env.vars.insert(name.clone(), q);
        }
        env.solve(values)
    }

    pub fn distance(&self, expr: &Expression) -> Result<f32> {
        Ok(self.evaluate(&tokenize(expr)?)?.scalar(Some(LENGTH))? as f32)
    }

    pub fn expand(&self, item: &mut Value, key: &str) -> Result<()> {
        match item {
            Value::Object(obj) => {
                for (name, value) in obj {
                    self.expand(value, name)?;
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.expand(value, key)?;
                }
            }
            Value::String(s) if s.starts_with('=') => {
                let expected = match key {
                    _ if key.ends_with("_deg") => Some(ANGLE),
                    "scale" | "material" | "segments" | "height_segments" | "major_segments" | "minor_segments"
                    | "subdivisions" | "resolution" | "rings" | "pitch_ratio" | "teeth" | "segs_x" | "segs_z"
                    | "weights" => Some(SCALAR),
                    "height" | "radius" | "radius_top" | "width" | "depth" | "size" | "length" | "bore" | "pitch"
                    | "points" | "offset" | "position" | "center" | "at" | "profile" | "controls" | "major_radius"
                    | "minor_radius" => Some(LENGTH),
                    _ => None,
                };
                let n = self
                    .evaluate(&tokenize(&Expression::Formula(s.clone()))?)
                    .and_then(|v| v.scalar(expected))
                    .map_err(|e| ModelError::invalid(format!("field '{key}' expression '{s}': {}", e.message)))?;
                *item = if n.fract() == 0. && n.abs() < 9_007_199_254_740_992. { json!(n as i64) } else { json!(n) };
            }
            _ => {}
        }
        Ok(())
    }

    pub fn describe(&self) -> Value {
        let map = self
            .vars
            .iter()
            .map(|(name, v)| {
                let unit = match v.dim {
                    SCALAR => "1".to_owned(),
                    LENGTH => "m".to_owned(),
                    ANGLE => "deg".to_owned(),
                    [m, a] => format!("m^{m} deg^{a}"),
                };
                (name, json!({"value":v.value,"unit":unit}))
            })
            .collect::<BTreeMap<_, _>>();
        json!(map)
    }
}
