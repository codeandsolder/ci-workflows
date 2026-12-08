//! Strict Rust/Python policy pins advance atomically from one reviewed revision.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{error::Error, io};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const RUST: &str =
    r"(repository: codeandsolder/rust-skills2\n\s+ref: )([a-f0-9]{40})( # ci-policy)";
const SOURCE: &str = r"(uses: codeandsolder/rust-skills2/\.github/actions/python-strict@)([a-f0-9]{40})( # ci-policy)";
#[derive(Deserialize)]
struct Input {
    rust: String,
    source: String,
    revision: Option<String>,
}
fn pin<'a>(content: &'a str, pattern: &regex::Regex) -> Result<&'a str> {
    let mut matches = pattern.captures_iter(content);
    let matched = matches.next().ok_or("Missing strict policy pin")?;
    if matches.next().is_some() {
        return Err("Expected exactly one strict policy pin".into());
    }
    Ok(matched
        .get(2)
        .ok_or("Missing strict policy revision")?
        .as_str())
}
fn inspect(input: &Input) -> Result<Value> {
    let rust = regex::Regex::new(RUST)?;
    let source = regex::Regex::new(SOURCE)?;
    let old = pin(&input.rust, &rust)?;
    if old != pin(&input.source, &source)? {
        return Err("Integrated Rust and Python strict policy pins differ".into());
    }
    if let Some(revision) = &input.revision {
        if !crate::workflow::full_sha(revision) {
            return Err("Expected full immutable strict policy SHA".into());
        }
        let replace = |pattern: &regex::Regex, content: &str| {
            pattern
                .replace(content, |caps: &regex::Captures<'_>| {
                    format!("{}{revision}{}", &caps[1], &caps[3])
                })
                .into_owned()
        };
        Ok(
            json!({"revision":revision,"rust":replace(&rust,&input.rust),"source":replace(&source,&input.source)}),
        )
    } else {
        Ok(json!({"revision":old}))
    }
}
pub fn execute() -> Result<()> {
    let input = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &inspect(&input)?)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_matching_pins_and_preserve_unrelated_source() -> Result<()> {
        let old = "a".repeat(40);
        let new = "b".repeat(40);
        let mut input = Input {
            rust: format!(
                "repository: codeandsolder/rust-skills2\n  ref: {old} # ci-policy\nunchanged"
            ),
            source: format!(
                "uses: codeandsolder/rust-skills2/.github/actions/python-strict@{old} # ci-policy\nother"
            ),
            revision: Some(new.clone()),
        };
        let result = inspect(&input)?;
        assert_eq!(result["rust"], input.rust.replace(&old, &new));
        assert_eq!(result["source"], input.source.replace(&old, &new));
        input.source = input.source.replace(&old, &"c".repeat(40));
        assert!(inspect(&input).is_err());
        Ok(())
    }
}
