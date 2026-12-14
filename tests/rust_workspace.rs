//! A Cargo artifact by itself is not an import. Match package IDs and
//! exact crate roots, including dependency aliases and local re-exports.

use cverif::rust::project::{parse, parse_with_metadata};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

fn artifact(path: &Path, package: &str, name: &str, kind: &str) -> String {
    let path = path.display().to_string().replace('\\', "\\\\");
    format!(
        r#"{{"reason":"compiler-artifact","package_id":"{package}","target":{{"kind":["{kind}"],"name":"{name}","src_path":"{path}"}},"features":[],"profile":{{"debug_assertions":false,"test":false,"overflow_checks":false}}}}"#
    )
}

const GRAPH: &str = r#"{"resolve":{"nodes":[
    {"id":"firmware","deps":[
        {"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]},
        {"name":"tools","pkg":"build","dep_kinds":[{"kind":"build"},{"kind":"dev"}]}
    ]},
    {"id":"math@1","deps":[]},
    {"id":"build","deps":[]}
]}}"#;

#[test]
fn only_links_compiled_libraries_in_the_resolved_graph() {
    let dir = fixture("cargo-graph");
    let root = dir.join("app.rs");
    let helper = dir.join("helper.rs");
    let main = artifact(&root, "firmware", "sensor", "bin");
    let lib = artifact(&helper, "math@1", "actual_math", "lib");
    let build = artifact(&dir.join("build.rs"), "build", "tools", "lib");
    let stream = format!("{main}\n{lib}\n{build}");
    let select =
        |messages: &str, graph: &str| parse_with_metadata(messages, Some(graph), &Default::default(), Some("sensor"));
    let targets = select(&stream, GRAPH).unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].path, helper);
    assert_eq!(targets[1].path, root);
    assert_eq!(
        targets[1].dependencies().collect::<Vec<_>>(),
        [("math", helper.as_path())]
    );
    // No metadata or manifest means no edges. Neither the crate name
    // nor the order of the artifacts implies visibility.
    assert_eq!(parse(&stream, &Default::default(), Some("sensor")).unwrap().len(), 1);
    let other = artifact(&dir.join("other.rs"), "math@2", "actual_math", "rlib");
    assert!(
        select(&format!("{stream}\n{other}"), GRAPH)
            .unwrap_err()
            .contains("ambiguous Cargo library")
    );
    let duplicate = GRAPH
        .replace("tools", "math")
        .replace(r#""build"},{"kind":"dev""#, "null");
    assert!(
        select(&stream, &duplicate)
            .unwrap_err()
            .contains("ambiguous Cargo dependency")
    );
    assert!(
        select(&stream, &GRAPH.replace("firmware", "different"))
            .unwrap_err()
            .contains("no node")
    );
    let cycle = GRAPH.replace(
        r#""math@1","deps":[]"#,
        r#""math@1","deps":[{"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]}]"#,
    );
    assert!(select(&stream, &cycle).unwrap_err().contains("cyclic Cargo"));
}

#[test]
fn package_binary_uses_its_own_library() {
    let dir = fixture("cargo-package");
    let root = dir.join("main.rs");
    let helper = dir.join("lib.rs");
    let main = artifact(&root, "package", "sensor", "bin");
    let lib = artifact(&helper, "package", "shared", "lib");
    let targets = parse(&format!("{main}\n{lib}"), &Default::default(), Some("sensor")).unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(
        targets[1].dependencies().collect::<Vec<_>>(),
        [("shared", helper.as_path())]
    );
}
