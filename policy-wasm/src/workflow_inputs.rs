//! Resolve reusable workflow input contracts from the exact pinned definition.
use crate::{
    workflow::{full_sha, pinned, triggers},
    yaml::{Node, field, get, parse, scalar},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, io};

#[derive(Deserialize)]
struct Request {
    workflow: String,
    inputs: BTreeMap<String, String>,
}

#[derive(Serialize, Debug)]
struct Contract {
    inputs: BTreeMap<String, Value>,
    references: BTreeMap<String, String>,
    checkouts: BTreeMap<String, Checkout>,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
struct Checkout {
    repository: String,
    revision: String,
}

fn checkout(node: &Node<'_>, output: &mut BTreeMap<String, Checkout>) -> Result<(), String> {
    let Some(inputs) = get(node, "with") else {
        return Ok(());
    };
    let Some(repository @ ("codeandsolder/ci-workflows" | "codeandsolder/rust-skills2")) =
        field(inputs, "repository")
    else {
        return Ok(());
    };
    let path = field(inputs, "path").ok_or("provider checkout requires a path")?;
    if path.is_empty()
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || path.contains(['\\', '$'])
    {
        return Err("invalid provider checkout path".into());
    }
    let revision = field(inputs, "ref")
        .filter(|value| full_sha(value))
        .ok_or("provider checkout requires an immutable revision")?;
    let pin = Checkout {
        repository: repository.into(),
        revision: revision.into(),
    };
    if output.get(path).is_some_and(|previous| previous != &pin) {
        return Err(format!("conflicting provider checkout: {path}"));
    }
    output.insert(path.to_owned(), pin);
    Ok(())
}

fn references(node: &Node<'_>, output: &mut Contract) -> Result<(), String> {
    if let Some(map) = node.as_mapping() {
        if let Some(uses) = field(node, "uses") {
            if uses.starts_with("codeandsolder/ci-workflows/")
                || uses.starts_with("codeandsolder/rust-skills2/")
            {
                let (path, revision) = uses
                    .rsplit_once('@')
                    .filter(|(_, revision)| full_sha(revision))
                    .ok_or_else(|| format!("mutable shared workflow/action: {uses}"))?;
                if let Some(previous) = output
                    .references
                    .insert(path.to_owned(), revision.to_owned())
                    && previous != revision
                {
                    return Err(format!("conflicting shared reference: {path}"));
                }
            } else if uses.starts_with("actions/checkout@") {
                if !pinned(uses, "actions/checkout@") {
                    return Err(format!("mutable checkout action: {uses}"));
                }
                checkout(node, &mut output.checkouts)?;
            }
        }
        for child in map.values() {
            references(child, output)?;
        }
    } else if let Some(seq) = node.as_vec() {
        for child in seq {
            references(child, output)?;
        }
    }
    Ok(())
}

fn value(kind: &str, raw: &str) -> Result<Value, String> {
    match kind {
        "string" => Ok(Value::String(raw.to_owned())),
        "boolean" => match raw {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err("expected boolean workflow input".into()),
        },
        "number" => match serde_json::from_str::<Value>(raw) {
            Ok(number @ Value::Number(_)) => Ok(number),
            _ => Err("expected numeric workflow input".into()),
        },
        _ => Err(format!("unsupported workflow input type: {kind}")),
    }
}

fn resolve(request: Request) -> Result<Contract, String> {
    let doc = parse(&request.workflow)?;
    let events = triggers(&doc);
    let call = events
        .get("workflow_call")
        .ok_or("missing reusable workflow_call declaration")?;
    let definitions = call.and_then(|node| get(node, "inputs"));
    let mut supplied = request.inputs;
    let mut inputs = BTreeMap::new();
    if let Some(definitions) = definitions {
        let definitions = definitions
            .as_mapping()
            .ok_or("expected workflow input definitions")?;
        for (name, definition) in definitions {
            let name = scalar(name).ok_or("non-scalar workflow input name")?;
            let kind = field(definition, "type").ok_or("missing workflow input type")?;
            let required = field(definition, "required").unwrap_or("false");
            if !matches!(required, "true" | "false") {
                return Err(format!("{name}: invalid required flag"));
            }
            let raw = match supplied.remove(name) {
                Some(raw) => raw,
                None if required == "true" => {
                    return Err(format!("missing required workflow input: {name}"));
                }
                None => field(definition, "default")
                    .unwrap_or(match kind {
                        "boolean" => "false",
                        "number" => "0",
                        _ => "",
                    })
                    .to_owned(),
            };
            if raw.contains("${{") {
                return Err(format!("unresolved workflow input: {name}"));
            }
            inputs.insert(
                name.to_owned(),
                value(kind, &raw).map_err(|error| format!("{name}: {error}"))?,
            );
        }
    }
    if !supplied.is_empty() {
        return Err(format!(
            "unknown workflow input(s): {:?}",
            supplied.keys().collect::<Vec<_>>()
        ));
    }
    let mut contract = Contract {
        inputs,
        references: BTreeMap::new(),
        checkouts: BTreeMap::new(),
    };
    references(&doc, &mut contract)?;
    Ok(contract)
}

pub fn execute() -> Result<(), Box<dyn std::error::Error>> {
    let request = serde_json::from_reader(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &resolve(request)?)?;
    Ok(())
}

pub fn native_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [workflow, inputs] = args else {
        return Err("Expected WORKFLOW INPUTS_JSON".into());
    };
    let request = Request {
        workflow: std::fs::read_to_string(workflow)?,
        inputs: serde_json::from_str(inputs)?,
    };
    serde_json::to_writer(io::stdout().lock(), &resolve(request)?)?;
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_defaults_and_unknown_options() -> Result<(), String> {
        let workflow = "on:\n  workflow_call:\n    inputs:\n      enabled:\n        type: boolean\n        default: true\n      count:\n        type: number\n      command:\n        type: string\n        required: true\njobs: {}\n";
        let request = Request {
            workflow: workflow.into(),
            inputs: BTreeMap::from([("command".into(), "cargo test".into())]),
        };
        let result = resolve(request)?;
        assert_eq!(result.inputs["enabled"], Value::Bool(true));
        assert_eq!(result.inputs["count"], Value::from(0));
        assert_eq!(result.inputs["command"], "cargo test");
        assert!(
            resolve(Request {
                workflow: workflow.into(),
                inputs: BTreeMap::new()
            })
            .is_err()
        );
        Ok(())
    }
}
