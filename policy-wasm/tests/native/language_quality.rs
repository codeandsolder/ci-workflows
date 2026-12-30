use super::*;
use crate::test_fixture::Fixture;
use std::os::unix::fs::{PermissionsExt, symlink};

fn git(root: &Path, args: &[&str]) -> Result<()> {
    if !Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()?
        .success()
    {
        return Err("fixture Git operation failed".into());
    }
    Ok(())
}

#[test]
fn discovery_uses_tracked_existing_regular_sources_and_preserves_extension_rules() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    git(root, &["init", "-q"])?;
    for (name, body) in [
        ("src/main.rs", "fn main() {}"),
        ("ghidra_scripts/UEFI Helper.java", "class Helper {}"),
        ("tools/check.bash", "#!/bin/bash\ntrue"),
        ("scripts/release", "#!/usr/bin/env bash\nexit 0"),
        (".TSX", "export const x = true"),
        ("public/index.js", "console.log(true)"),
        ("shader.wgsl", "@compute @workgroup_size(1) fn main() {}"),
        ("ci/check.py", "pass"),
        ("ignored.JAVA", "ignored"),
        ("example.java.txt", "ignored"),
        (".bashrc", "#!/bin/sh"),
        ("removed.java", "removed"),
    ] {
        fixture.write(name, body)?;
    }
    symlink("src/main.rs", root.join("link.java"))?;
    git(root, &["add", "-A"])?;
    fs::remove_file(root.join("removed.java"))?;
    fixture.write("Generated.java", "untracked")?;
    let discovery = detect(root, None)?;
    let actual = &discovery.sources;
    assert_eq!(actual["rust"], ["src/main.rs"]);
    assert_eq!(actual["java"], ["ghidra_scripts/UEFI Helper.java"]);
    assert_eq!(actual["shell"], ["scripts/release", "tools/check.bash"]);
    assert_eq!(actual["typescript"], [".TSX"]);
    assert_eq!(actual["javascript"], ["public/index.js"]);
    assert_eq!(actual["python"], ["ci/check.py"]);
    assert_eq!(actual["wgsl"], ["shader.wgsl"]);
    assert_eq!(report(&discovery)["has_javascript"], true);
    Ok(())
}

fn git_text(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err("fixture Git command failed".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn commit(root: &Path, message: &str) -> Result<String> {
    git(root, &["add", "-A"])?;
    git(root, &["commit", "-qm", message])?;
    git_text(root, &["rev-parse", "HEAD"])
}

#[test]
fn upstream_scope_checks_all_downstream_changes_across_commits_and_renames() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    git(root, &["init", "-q"])?;
    git(root, &["config", "user.name", "CI fixture"])?;
    git(root, &["config", "user.email", "fixture@example.invalid"])?;
    git(root, &["config", "commit.gpgsign", "false"])?;
    for (name, body) in [
        ("legacy.sh", "inherited"),
        ("tools/change.sh", "original"),
        ("tools/rename.sh", "original"),
        ("tools/delete.sh", "original"),
        ("shader/common.wgsl", "original"),
        ("shader/module.wgsl", "original"),
        ("shader/deleted.wgsl", "original"),
    ] {
        fixture.write(name, body)?;
    }
    let older = commit(root, "upstream")?;
    fixture.write("upstream-new.sh", "inherited")?;
    let baseline = commit(root, "updated upstream")?;
    fixture.write("tools/change.sh", "downstream")?;
    git(root, &["mv", "tools/rename.sh", "tools/renamed space\n.sh"])?;
    git(root, &["rm", "tools/delete.sh", "shader/deleted.wgsl"])?;
    fixture.write("shader/module.wgsl", "modified")?;
    fixture.write("tools/extensionless", "#!/bin/sh\ntrue")?;
    commit(root, "first downstream change")?;
    fixture.write("outside/extra.py", "pass")?;
    commit(root, "second downstream change")?;
    fixture.write("untracked.sh", "ignored")?;
    let scoped = detect(root, Some(&baseline))?;
    assert_eq!(
        scoped.sources["shell"],
        [
            "tools/change.sh",
            "tools/extensionless",
            "tools/renamed space\n.sh"
        ]
    );
    assert_eq!(scoped.sources["python"], ["outside/extra.py"]);
    assert_eq!(scoped.sources["wgsl"], ["shader/module.wgsl"]);
    assert_eq!(
        scoped.tracked_wgsl,
        ["shader/common.wgsl", "shader/module.wgsl"]
    );
    assert!(scoped.validate_wgsl);
    assert!(detect(root, Some(&older))?.sources["shell"].contains(&"upstream-new.sh".to_owned()));
    assert!(detect(root, None)?.sources["shell"].contains(&"legacy.sh".to_owned()));
    fixture.write(
        WGSL_CONFIG,
        r#"{"format":1,"modules":[],"negative_tests":[]}"#,
    )?;
    commit(root, "change shader composition")?;
    let config_changed = detect(root, Some(&baseline))?;
    assert_eq!(config_changed.sources["wgsl"], config_changed.tracked_wgsl);
    for invalid in [
        "HEAD",
        &baseline[..12],
        "0000000000000000000000000000000000000000",
    ] {
        assert!(detect(root, Some(invalid)).is_err());
    }
    let unrelated = git_text(root, &["commit-tree", "HEAD^{tree}", "-m", "unrelated"])?;
    assert!(detect(root, Some(&unrelated)).is_err());
    Ok(())
}

#[test]
fn shader_deletion_and_composition_only_changes_trigger_validation() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    git(root, &["init", "-q"])?;
    git(root, &["config", "user.name", "CI fixture"])?;
    git(root, &["config", "user.email", "fixture@example.invalid"])?;
    git(root, &["config", "commit.gpgsign", "false"])?;
    fixture.write("inherited.WGSL", "inherited")?;
    let baseline = commit(root, "upstream")?;
    assert!(!detect(root, Some(&baseline))?.validate_wgsl);
    git(root, &["rm", "inherited.WGSL"])?;
    commit(root, "remove shader")?;
    let deleted = detect(root, Some(&baseline))?;
    assert_eq!(deleted.sources["wgsl"], [] as [String; 0]);
    assert!(deleted.validate_wgsl);
    let no_shader = git_text(root, &["rev-parse", "HEAD"])?;
    fixture.write(
        WGSL_CONFIG,
        r#"{"format":1,"modules":[],"negative_tests":[]}"#,
    )?;
    commit(root, "composition only")?;
    assert!(detect(root, Some(&no_shader))?.validate_wgsl);
    Ok(())
}

#[test]
fn tool_executes_real_arguments_and_rejects_escape_and_missing_sources() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    fixture.write("scripts/hello world.sh", "")?;
    fixture.write("scripts/build.zsh", "")?;
    let tool = fixture.write("tool", "#!/bin/bash\nprintf '%s\\n' \"$@\" >>calls\n")?;
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700))?;
    let tool = tool.to_str().ok_or("UTF-8 tool path")?;
    let manifest = json!({"format":1,"shell":["scripts/hello world.sh","scripts/build.zsh"]});
    assert_eq!(quality(root, "shellcheck", &manifest, tool, false)?, 0);
    assert_eq!(
        fs::read_to_string(root.join("calls"))?,
        "--severity=warning\n--\nscripts/hello world.sh\n"
    );
    fs::remove_file(root.join("calls"))?;
    assert_eq!(quality(root, "shfmt", &manifest, tool, true)?, 0);
    assert_eq!(
        fs::read_to_string(root.join("calls"))?,
        "--diff\n./scripts/hello world.sh\n./scripts/build.zsh\n"
    );
    assert!(
        quality(
            root,
            "shellcheck",
            &json!({"format":1,"shell":["../outside"]}),
            tool,
            false
        )
        .is_err()
    );
    assert!(
        quality(
            root,
            "shellcheck",
            &json!({"format":1,"shell":["missing"]}),
            tool,
            false
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn batch_failures_do_not_skip_remaining_checks_and_shellcheck_sees_all_sources() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    let paths: Vec<_> = (0..81).map(|i| format!("scripts/{i}.sh")).collect();
    for path in &paths {
        fixture.write(path, "")?;
    }
    let tool = fixture.write("tool", "#!/bin/bash\nprintf '%s\\n' \"$#\" >>calls\n[[ \"$*\" != *'./scripts/0.sh'* ]] || exit 7\n")?;
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700))?;
    let tool = tool.to_str().ok_or("UTF-8 tool path")?;
    let manifest = json!({"format":1,"shell":paths});
    assert_eq!(quality(root, "shellcheck", &manifest, tool, false)?, 0);
    assert_eq!(fs::read_to_string(root.join("calls"))?, "83\n");
    fs::remove_file(root.join("calls"))?;
    assert_eq!(quality(root, "shfmt", &manifest, tool, false)?, 7);
    assert_eq!(fs::read_to_string(root.join("calls"))?, "80\n1\n");
    fs::remove_file(root.join("calls"))?;
    assert_eq!(
        quality(root, "shfmt", &json!({"format":1,"shell":[]}), tool, false)?,
        0
    );
    assert!(!root.join("calls").exists());
    Ok(())
}

#[test]
fn javascript_and_typescript_use_one_exact_argument_set() -> Result<()> {
    let fixture = Fixture::create()?;
    let root = fixture.root();
    fixture.write("web/file.js", "")?;
    fixture.write("web/client.tsx", "")?;
    let tool = fixture.write(
        "tool",
        "#!/bin/bash\nprintf '%s\\n' \"$@\" >calls\nexit 7\n",
    )?;
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700))?;
    let manifest = json!({"format":1,"javascript":["web/file.js"],"typescript":["web/client.tsx"]});
    assert_eq!(
        quality(
            root,
            "javascript",
            &manifest,
            tool.to_str().ok_or("non-UTF8 path")?,
            false
        )?,
        7
    );
    assert_eq!(
        fs::read_to_string(root.join("calls"))?,
        "-D\ncorrectness\n--\nweb/file.js\nweb/client.tsx\n"
    );
    Ok(())
}
