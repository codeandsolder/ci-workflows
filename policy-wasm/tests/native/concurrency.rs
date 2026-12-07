use super::*;
use crate::test_fixture::Fixture;
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    format: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    files: BTreeMap<String, String>,
    expected_errors: Vec<String>,
    expected_substring: Option<String>,
}

fn normalized(errors: Vec<String>) -> Vec<String> {
    let mut errors: Vec<_> = errors
        .into_iter()
        .map(|error| {
            let error = error.replace('\\', "/");
            error.split_once(": invalid YAML:").map_or_else(
                || error.clone(),
                |(prefix, _)| format!("{prefix}: invalid YAML"),
            )
        })
        .collect();
    errors.sort();
    errors
}

#[test]
fn frozen_concurrency_corpus() -> Result<(), Box<dyn std::error::Error>> {
    let corpus: Corpus = serde_json::from_str(include_str!("../../fixtures/concurrency.json"))?;
    assert_eq!(corpus.format, 1);
    assert_eq!(corpus.cases.len(), 56);
    for (index, case) in corpus.cases.into_iter().enumerate() {
        let fixture = Fixture::create()?;
        let paths = case
            .files
            .iter()
            .map(|(name, body)| fixture.write(&format!(".github/workflows/{name}"), body))
            .collect::<Result<Vec<_>, _>>()?;
        let actual = inspect(fixture.root(), paths)?;
        if let Some(expected) = &case.expected_substring {
            assert!(
                actual.iter().any(|error| error.contains(expected)),
                "fixture {index}: missing {expected}; {actual:?}"
            );
        }
        assert_eq!(
            normalized(actual),
            normalized(case.expected_errors),
            "fixture {index}: {:?}",
            case.files
        );
    }
    Ok(())
}
