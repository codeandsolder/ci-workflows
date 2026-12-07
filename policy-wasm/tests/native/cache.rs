use super::*;
use crate::test_fixture::Fixture;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
struct Corpus {
    schema: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    workflow: String,
    files: BTreeMap<String, String>,
    strict_ref: Option<String>,
    expected: Vec<String>,
}

#[test]
fn frozen_sccache_policy_corpus() -> Result<(), Box<dyn std::error::Error>> {
    let corpus: Corpus = serde_json::from_str(include_str!("../golden/rust-ci-sccache.json"))?;
    assert_eq!(corpus.schema, 1);
    assert_eq!(corpus.cases.len(), 48);
    for case in corpus.cases {
        let fixture = Fixture::create()?;
        let workflow = fixture.write(".github/workflows/ci.yml", &case.workflow)?;
        for (file, source) in &case.files {
            fixture.write(file, source)?;
        }
        let mut actual = inspect(
            fixture.root(),
            case.strict_ref.as_deref(),
            "",
            vec![workflow],
        )?
        .into_iter()
        .map(|line| line.replace('\\', "/"))
        .collect::<Vec<_>>();
        actual.sort();
        assert_eq!(actual, case.expected, "{}", case.id);
    }
    Ok(())
}
