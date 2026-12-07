use super::*;
use crate::test_fixture::Fixture;

#[derive(Deserialize)]
struct Corpus {
    schema: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    files: BTreeMap<String, String>,
    config: Option<String>,
    scan_root: String,
    production: usize,
    testing: usize,
    input: Value,
    expected: Option<Value>,
    error: Option<String>,
}

#[test]
fn frozen_classification_corpus() -> Result<(), Box<dyn Error>> {
    let corpus: Corpus = serde_json::from_str(include_str!("../golden/clone-policy.json"))?;
    assert_eq!(corpus.schema, 1);
    assert_eq!(corpus.cases.len(), 23);
    for case in corpus.cases {
        let fixture = Fixture::create()?;
        for (file, content) in &case.files {
            fixture.write(file, content)?;
        }
        if let Some(config) = &case.config {
            fixture.write(".doppelscan.toml", config)?;
        }
        let scan = fixture.root().join(&case.scan_root);
        fs::create_dir_all(&scan)?;
        let input = serde_json::to_vec(&case.input)?;
        let result = classify_report(
            fixture.root(),
            &scan,
            case.production,
            case.testing,
            input.as_slice(),
        );
        match (case.expected, case.error, result) {
            (Some(expected), None, Ok(actual)) => {
                assert_eq!(serde_json::to_value(actual)?, expected, "{}", case.name);
            }
            (None, Some(expected), Err(actual)) => {
                if !case.name.contains("not-table") {
                    assert!(
                        actual.to_string().contains(&expected),
                        "{}: {actual}",
                        case.name
                    );
                }
            }
            (_, _, Err(error)) => return Err(format!("{}: {error}", case.name).into()),
            _ => {
                return Err(format!("{}: expected rejection or invalid fixture", case.name).into());
            }
        }
    }
    Ok(())
}
