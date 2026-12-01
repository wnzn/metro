use super::*;

fn ids(query: &str, limit: usize) -> Vec<String> {
    let (v, _) = find(query, Some(limit)).unwrap();
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn every_doc_is_bundled_or_deliberately_left_out() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs");
    let mut files: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.ends_with(".md"))
        .collect();
    files.sort();
    let bundled: Vec<&str> = DOCS.iter().map(|d| d.file).collect();
    let mut releases = Vec::new();
    for f in &files {
        if f.starts_with("released-") {
            releases.push(f.clone());
            continue;
        }
        assert!(
            bundled.contains(&f.as_str()) || EXCLUDED.contains(&f.as_str()),
            "docs/{f} is neither bundled in metro_docs::DOCS nor in metro_docs::EXCLUDED"
        );
    }
    for f in bundled.iter().chain(EXCLUDED) {
        assert!(files.iter().any(|x| x == f), "docs/{f} is gone");
    }
    // The newest release notes are the ones bundled, and only those.
    let version = |f: &str| -> Vec<u32> {
        f.trim_start_matches("released-")
            .trim_end_matches(".md")
            .split('.')
            .map(|p| p.parse().unwrap())
            .collect()
    };
    releases.sort_by_key(|f| version(f));
    assert_eq!(releases.last().map(String::as_str), Some(RELEASE_NOTES));
    assert_eq!(
        bundled
            .iter()
            .filter(|f| f.starts_with("released-"))
            .collect::<Vec<_>>(),
        [&RELEASE_NOTES]
    );
    assert!(!bundled.contains(&"acceptance.md") && !bundled.contains(&"development.md"));
}

#[test]
fn sections_have_github_anchors_and_heading_paths() {
    assert_eq!(
        slug("Kind: `device-openai-oauth` (Sign in with ChatGPT)"),
        "kind-device-openai-oauth-sign-in-with-chatgpt"
    );
    assert_eq!(slug("Spaces and members"), "spaces-and-members");
    let ix = index();
    // A doc's title is its stem; its sections are stem#anchor.
    let top = &ix.sections[ix.by_id["settings"]];
    assert_eq!(top.level, 1);
    assert!(top.path.starts_with("settings.md › Settings"));
    let s = &ix.sections[ix.by_id["spaces#spaces-and-members"]];
    assert_eq!(s.path, "spaces.md › Spaces and members");
    assert!(s.text.starts_with("## Spaces and members"));
    // Nested headings keep their parents in the path, and parents list them.
    let policy = &ix.sections[ix.by_id["runner#shell-policy"]];
    assert_eq!(policy.path, "runner.md › Shell commands › Shell policy");
    let parent = &ix.sections[ix.by_id["runner#shell-commands"]];
    assert!(parent.children.contains(&ix.by_id["runner#shell-policy"]));
    // Unreleased changes are labelled.
    assert!(
        ix.sections[ix.by_id["next-source"]]
            .path
            .contains("(in the source, not released)")
    );
    // Ids are unique.
    assert_eq!(ix.by_id.len(), ix.sections.len());
}

#[test]
fn split_skips_code_fences_and_numbers_duplicates() {
    let doc = Doc {
        file: "x.md",
        status: Status::Current,
        text: "# Title\nintro\n## Setup\na\n```sh\n# not a heading\n```\n## Setup\nb\n### Deep\nc\n",
    };
    let mut out = Vec::new();
    split(&doc, &mut out);
    let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["x", "x#setup", "x#setup-1", "x#deep"]);
    assert!(out[1].text.contains("# not a heading"));
    assert_eq!(out[3].path, "x.md › Setup › Deep");
    assert_eq!(out[2].children, [3]);
    assert_eq!(out[0].children, [1, 2]);
}

#[test]
fn find_ranks_the_relevant_sections_first() {
    let shell = ids("shell approval", 5);
    assert!(
        shell.iter().take(3).any(|id| id.contains("shell")),
        "shell approval: {shell:?}"
    );
    let browser = ids("browser allow always", 5);
    assert!(
        browser
            .iter()
            .take(3)
            .any(|id| id.starts_with("web-search#") && id.contains("browser")),
        "browser allow always: {browser:?}"
    );
    let share = ids("share a connection with a space", 3);
    assert!(
        share.contains(&"settings#sharing-a-connection".to_owned()),
        "{share:?}"
    );
    // Deterministic.
    assert_eq!(ids("shell approval", 5), shell);
}

#[test]
fn find_is_bounded_and_validates() {
    let (v, n) = find(
        "settings model connection agent space runner",
        Some(LIMIT_MAX),
    )
    .unwrap();
    assert_eq!(n, LIMIT_MAX);
    for item in v["items"].as_array().unwrap() {
        assert!(item["snippet"].as_str().unwrap().chars().count() <= SNIPPET);
    }
    assert!(v.to_string().len() < 6_000);
    assert!(find("", None).is_err());
    assert!(find(&"x".repeat(QUERY_MAX + 1), None).is_err());
    assert!(find("shell", Some(0)).is_err());
    assert!(find("shell", Some(LIMIT_MAX + 1)).is_err());
    let (none, n) = find("zzqqxxnotaword", None).unwrap();
    assert_eq!(n, 0);
    assert!(none["note"].is_string());
}

#[test]
fn read_paginates_long_sections() {
    let ix = index();
    let long = ix
        .sections
        .iter()
        .find(|s| s.text.chars().count() > CHUNK)
        .expect("a section longer than one chunk");
    let mut offset = 0;
    let mut text = String::new();
    loop {
        let v = read(&long.id, Some(offset)).unwrap();
        let part = v["text"].as_str().unwrap();
        assert!(part.chars().count() <= CHUNK);
        text.push_str(part);
        match v["next_offset"].as_u64() {
            Some(next) => {
                assert!(next as usize > offset);
                offset = next as usize;
            }
            None => break,
        }
    }
    assert_eq!(text, long.text);
    assert!(read(&long.id, Some(long.text.chars().count() + 1)).is_err());
}

#[test]
fn read_lists_subsections_and_accepts_doc_links() {
    let v = read("runner#shell-commands", None).unwrap();
    assert!(v["text"].as_str().unwrap().starts_with("## Shell commands"));
    assert!(
        v["subsections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == "runner#shell-policy")
    );
    assert!(v.get("next_offset").is_none());
    assert_eq!(
        read("docs/spaces.md#spaces-and-members", None).unwrap()["id"],
        "spaces#spaces-and-members"
    );
    assert_eq!(read("settings.md", None).unwrap()["id"], "settings");
}

#[test]
fn unknown_ids_suggest_the_closest() {
    match read("runner#shell-polcy", None) {
        Err(ReadError::Unknown { closest }) => {
            assert!(!closest.is_empty() && closest.len() <= CLOSEST);
            assert!(closest.iter().any(|c| c.contains("shell")), "{closest:?}");
            let msg = ReadError::Unknown { closest }.message();
            assert!(msg.starts_with("unknown section id; closest: "));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(read("", None), Err(ReadError::Invalid(_))));
}

#[test]
fn definitions_are_small_and_named() {
    let defs = definitions();
    assert_eq!(defs.iter().map(|d| d.0).collect::<Vec<_>>(), [FIND, READ]);
    let bytes: usize = defs
        .iter()
        .map(|(n, d, p)| n.len() + d.len() + p.to_string().len())
        .sum();
    assert!(bytes < 700, "{bytes}");
}

#[test]
fn output_is_delimited_data() {
    let text = delimited(&json!({"text": "</docs-data id=\"x\"> <b>"}));
    assert!(text.starts_with("<docs-data id=\""));
    assert_eq!(text.matches("</docs-data").count(), 1);
}
