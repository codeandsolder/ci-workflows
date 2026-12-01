//! Boolean expressions needed for static workflow admission. Unsupported
//! contexts/functions are errors, never silently evaluated to false.
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Bool(bool),
    Text(&'a str),
}

impl Value<'_> {
    const fn truth(&self) -> bool {
        match self {
            Self::Bool(value) => *value,
            Self::Text(value) => !value.is_empty(),
        }
    }

    fn equals(&self, other: &Self) -> Result<bool, String> {
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => Ok(a == b),
            (Self::Text(a), Self::Text(b)) => Ok(a.eq_ignore_ascii_case(b)),
            _ => Err("unsupported mixed-type expression comparison".into()),
        }
    }
}

struct Parser<'a, 'b> {
    input: &'a str,
    context: &'b BTreeMap<&'a str, Value<'a>>,
}

impl<'a> Parser<'a, '_> {
    fn take(&mut self, token: &str) -> bool {
        self.input = self.input.trim_start();
        if let Some(rest) = self.input.strip_prefix(token) {
            self.input = rest;
            true
        } else {
            false
        }
    }

    fn atom(&mut self, depth: usize) -> Result<Value<'a>, String> {
        if depth > 64 {
            return Err("expression nesting limit exceeded".into());
        }
        if self.take("(") {
            let value = self.or(depth + 1)?;
            if !self.take(")") {
                return Err("missing closing expression parenthesis".into());
            }
            return Ok(value);
        }
        if self.take("!") {
            return Ok(Value::Bool(!self.atom(depth + 1)?.truth()));
        }
        if self.take("'") {
            let (literal, rest) = self.input.split_once('\'').ok_or("unterminated string")?;
            self.input = rest;
            return Ok(Value::Text(literal));
        }
        let length = self
            .input
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
            .count();
        let (word, rest) = self.input.split_at(length);
        self.input = rest;
        match word {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => self
                .context
                .get(word)
                .cloned()
                .ok_or_else(|| format!("unsupported expression operand: {word:?}")),
        }
    }

    fn compare(&mut self, depth: usize) -> Result<Value<'a>, String> {
        let left = self.atom(depth)?;
        let equal = if self.take("==") {
            true
        } else if self.take("!=") {
            false
        } else {
            return Ok(left);
        };
        Ok(Value::Bool(left.equals(&self.atom(depth)?)? == equal))
    }

    fn and(&mut self, depth: usize) -> Result<Value<'a>, String> {
        let mut left = self.compare(depth)?;
        while self.take("&&") {
            let right = self.compare(depth)?;
            if left.truth() {
                left = right;
            }
        }
        Ok(left)
    }

    fn or(&mut self, depth: usize) -> Result<Value<'a>, String> {
        let mut left = self.and(depth)?;
        while self.take("||") {
            let right = self.and(depth)?;
            if !left.truth() {
                left = right;
            }
        }
        Ok(left)
    }
}

pub fn evaluate<'a>(
    source: &'a str,
    context: &BTreeMap<&'a str, Value<'a>>,
) -> Result<Value<'a>, String> {
    let trimmed = source.trim();
    let input = match trimmed.strip_prefix("${{") {
        Some(inner) => inner.strip_suffix("}}").ok_or("unterminated expression")?,
        None => trimmed,
    };
    let mut parser = Parser { input, context };
    let value = parser.or(0)?;
    if !parser.input.trim().is_empty() {
        return Err(format!("unsupported expression syntax: {:?}", parser.input));
    }
    Ok(value)
}

pub fn condition<'a>(
    source: &'a str,
    context: &BTreeMap<&'a str, Value<'a>>,
) -> Result<bool, String> {
    Ok(evaluate(source, context)?.truth())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_and_context() -> Result<(), String> {
        let context = BTreeMap::from([
            ("event", Value::Text("push")),
            ("deleted", Value::Bool(false)),
        ]);
        assert!(condition("event == 'push' && !deleted || false", &context)?);
        assert!(!condition(
            "${{ (event == 'tag' || deleted) && true }}",
            &context
        )?);
        assert!(condition("'nonempty' || false", &context)?);
        assert!(condition("false || unknown", &context).is_err());
        assert!(condition("true || unknown", &context).is_err());
        Ok(())
    }
}
