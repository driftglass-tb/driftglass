//! What's inside `${...}`: a small part of Adaptive Expressions.
//!
//! Anything that's missing, or can't be calculated, becomes nothing instead of an
//! error, because data often hasn't arrived yet. Only mistakes in the card are errors.

use super::value::Value;

/// How many brackets and such can be inside each other.
const DEEPEST: usize = 50;

/// What the names in an expression refer to.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub root: &'a Value,
    pub data: &'a Value,
    pub index: usize,
}

/// Fills in every `${...}`. A text that's nothing else keeps the type of its value.
pub fn fill(text: &str, scope: Scope) -> Result<Value, String> {
    let mut filled = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let mut parser = Parser { rest: &rest[start + 2..], scope, depth: 0 };
        let value = parser.either()?;
        let Some(after) = parser.rest.trim_start().strip_prefix('}') else {
            return Err(format!("There’s a mistake in “{text}”."));
        };
        if start == 0 && after.is_empty() && filled.is_empty() {
            return Ok(value);
        }
        filled += &rest[..start];
        filled += &value.show();
        rest = after;
    }
    Ok(Value::Text(filled + rest))
}

/// Calculates while it reads.
struct Parser<'a> {
    rest: &'a str,
    scope: Scope<'a>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn eat(&mut self, symbol: &str) -> bool {
        self.rest = self.rest.trim_start();
        let after = self.rest.strip_prefix(symbol);
        self.rest = after.unwrap_or(self.rest);
        after.is_some()
    }

    fn expect(&mut self, symbol: &str) -> Result<(), String> {
        if self.eat(symbol) { Ok(()) } else { Err(format!("“{symbol}” is missing before “{}”.", self.rest)) }
    }

    fn either(&mut self) -> Result<Value, String> {
        let mut left = self.both()?;
        while self.eat("||") {
            let right = self.both()?;
            left = Value::Bool(left.is_true() || right.is_true());
        }
        Ok(left)
    }

    fn both(&mut self) -> Result<Value, String> {
        let mut left = self.comparison()?;
        while self.eat("&&") {
            let right = self.comparison()?;
            left = Value::Bool(left.is_true() && right.is_true());
        }
        Ok(left)
    }

    fn comparison(&mut self) -> Result<Value, String> {
        let left = self.sum()?;
        // The longer ones first.
        let Some(symbol) = ["==", "!=", "<=", ">=", "<", ">"].into_iter().find(|symbol| self.eat(symbol))
        else {
            return Ok(left);
        };
        let right = self.sum()?;
        let numbers = left.number().zip(right.number());
        Ok(Value::Bool(match symbol {
            "==" => left == right,
            "!=" => left != right,
            "<=" => numbers.is_some_and(|(a, b)| a <= b),
            ">=" => numbers.is_some_and(|(a, b)| a >= b),
            "<" => numbers.is_some_and(|(a, b)| a < b),
            _ => numbers.is_some_and(|(a, b)| a > b),
        }))
    }

    fn sum(&mut self) -> Result<Value, String> {
        let mut left = self.product()?;
        loop {
            if self.eat("+") {
                let right = self.product()?;
                let is_text = matches!(left, Value::Text(_)) || matches!(right, Value::Text(_));
                left = if is_text {
                    Value::Text(left.show() + &right.show())
                } else {
                    calculate(&left, &right, |a, b| a + b)
                };
            } else if self.eat("-") {
                left = calculate(&left, &self.product()?, |a, b| a - b);
            } else {
                return Ok(left);
            }
        }
    }

    fn product(&mut self) -> Result<Value, String> {
        let mut left = self.single()?;
        loop {
            if self.eat("*") {
                left = calculate(&left, &self.single()?, |a, b| a * b);
            } else if self.eat("/") {
                left = calculate(&left, &self.single()?, |a, b| a / b);
            } else {
                return Ok(left);
            }
        }
    }

    fn single(&mut self) -> Result<Value, String> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err("There’s too much inside each other in “${…}”.".into());
        }
        let value = self.value();
        self.depth -= 1;
        value
    }

    fn value(&mut self) -> Result<Value, String> {
        if self.eat("!") {
            return Ok(Value::Bool(!self.single()?.is_true()));
        }
        if self.eat("-") {
            return Ok(calculate(&Value::Number(0.0), &self.single()?, |a, b| a - b));
        }
        if self.eat("(") {
            let value = self.either()?;
            self.expect(")")?;
            return Ok(value);
        }
        if self.eat("'") {
            let end = self.rest.find('\'').ok_or("A text has no closing quote.")?;
            let text = &self.rest[..end];
            self.rest = &self.rest[end + 1..];
            return Ok(Value::Text(text.to_string()));
        }
        if self.rest.starts_with(|c: char| c.is_ascii_digit()) {
            let number = self.take(|c| c.is_ascii_digit() || c == '.');
            let value = number.parse().map_err(|_| format!("“{number}” isn’t a number."))?;
            return Ok(Value::Number(value));
        }
        let name = self.name()?;
        if self.eat("(") {
            return self.function(name);
        }
        let mut value = match name {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" => return Ok(Value::Null),
            "$root" => self.scope.root,
            "$data" => self.scope.data,
            "$index" => return Ok(Value::Number(self.scope.index as f64)),
            name => self.scope.data.get(name),
        };
        loop {
            if self.eat(".") {
                value = value.get(self.name()?);
            } else if self.eat("[") {
                let index = self.either()?;
                self.expect("]")?;
                value = match index {
                    Value::Number(index) => value.list().get(index as usize).unwrap_or(&Value::Null),
                    name => value.get(name.text()),
                };
            } else {
                return Ok(value.clone());
            }
        }
    }

    fn take(&mut self, belongs: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !belongs(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let name = self.take(|c| c.is_alphanumeric() || c == '_' || c == '$');
        if name.is_empty() { Err(format!("Something is missing before “{}”.", self.rest)) } else { Ok(name) }
    }

    /// After the opening bracket.
    fn function(&mut self, name: &str) -> Result<Value, String> {
        let mut given = Vec::new();
        while !self.eat(")") {
            if !given.is_empty() {
                self.expect(",")?;
            }
            given.push(self.either()?);
        }
        match (name, &given[..]) {
            ("if", [condition, yes, no]) => Ok(if condition.is_true() { yes } else { no }.clone()),
            ("round", [number]) => Ok(calculate(number, &Value::Number(1.0), |a, _| a.round())),
            ("round", [number, digits]) => Ok(calculate(number, digits, |a, digits| {
                let scale = 10f64.powi(digits as i32);
                (a * scale).round() / scale
            })),
            _ => Err(format!("There’s no “{name}” that takes {} values.", given.len())),
        }
    }
}

fn calculate(a: &Value, b: &Value, work: impl Fn(f64, f64) -> f64) -> Value {
    let result = a.number().zip(b.number()).map(|(a, b)| work(a, b));
    // Dividing by zero has no answer either.
    result.filter(|number| number.is_finite()).map_or(Value::Null, Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(text: &str) -> Result<Value, String> {
        let root = r#"{"cpu":0.256,"none":null,"list":[{"name":"C:"},{"name":"D:"}],"off":false}"#;
        let root = Value::parse(root).unwrap();
        fill(text, Scope { root: &root, data: root.get("list").list().first().unwrap(), index: 3 })
    }
    fn shown(text: &str) -> String {
        filled(text).unwrap().show()
    }

    #[test]
    fn calculates() {
        assert_eq!(shown("${round($root.cpu * 100)}% used"), "26% used");
        assert_eq!(shown("${1 + 2 * 3 - -(4 - 2) / 2}"), "8");
        assert_eq!(shown("${round(2.345, 1)}"), "2.3");
        assert_eq!(shown("${name} is ${$index}, ${$root.list[1].name} ${$root['cpu']}"), "C: is 3, D: 0.256");
        assert_eq!(shown("${if($root.cpu >= 0.25 && !$root.off, 'busy }', 'idle')}"), "busy }");
        assert_eq!(filled("${$root.list}").unwrap().list().len(), 2);
    }

    #[test]
    fn missing_data_is_nothing() {
        for text in ["${a.b[4].c}", "${100 - $root.none}", "${1 / 0}", "${round(name)}"] {
            assert_eq!(filled(text), Ok(Value::Null), "{text}");
        }
        assert_eq!(filled("${a > 1 || $root.off}"), Ok(Value::Bool(false)));
        assert_eq!(shown("Plain ${missing}text"), "Plain text");
    }

    #[test]
    fn mistakes_are_errors() {
        for text in ["${", "${a", "${a b}", "${1 +}", "${run('a')}", "${'a}", "${(1}", "${if(1)}", "${1.2.3}"] {
            assert!(filled(text).is_err(), "{text}");
        }
        for text in ["(", "!", "-", "a[", "if("] {
            assert!(filled(&format!("${{{}", text.repeat(100_000))).unwrap_err().contains("too much"), "{text}");
        }
        assert_eq!(shown(&format!("${{{}1{}}}", "(".repeat(DEEPEST - 1), ")".repeat(DEEPEST - 1))), "1");
    }
}
