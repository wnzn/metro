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
            "docs/{f} is neither bundled nor excluded; build.rs bundles every docs/*.md \
             outside its EXCLUDED list, so rebuild"
        );
    }
    for f in bundled.iter().chain(EXCLUDED) {
        assert!(files.iter().any(|x| x == f), "docs/{f} is gone");
    }
    // build.rs bundles the newest release notes, and only those: a new
    // docs/released-<version>.md replaces the old one with no manual bump.
    let version = |f: &str| {
        release_name::release_version(f).unwrap_or_else(|| panic!("docs/{f}: bad release name"))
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
    let newest = DOCS.iter().find(|doc| doc.file == RELEASE_NOTES).unwrap();
    let expected = if newest.text.lines().next().unwrap().ends_with("(draft)") {
        "in the source, not released"
    } else {
        "current release notes"
    };
    assert_eq!(status_label(newest.status), Some(expected));
    assert!(label(newest).ends_with(&format!("({expected})")));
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
        text: "# Title\nintro\n## Setup\na\n```sh\n# not a heading\n```\n## Setup\nb\n   ### Deep\nc\n    ## code, not a heading\n",
    };
    let mut out = Vec::new();
    split(&doc, &mut out);
    let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["x", "x#setup", "x#setup-1", "x#deep"]);
    assert!(out[1].text.contains("# not a heading"));
    assert!(out[3].text.contains("## code, not a heading"));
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

#[test]
fn fences_close_only_on_the_same_kind_and_length() {
    let doc = Doc {
        file: "f.md",
        status: Status::Current,
        text: "# F\n````md\n```\n# inside\n~~~~\n# still inside\n```` info\n# inside too\n`````\n## After\nx\n",
    };
    let mut out = Vec::new();
    split(&doc, &mut out);
    let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["f", "f#after"]);
    assert!(out[0].text.contains("# still inside") && out[0].text.contains("# inside too"));
}

#[test]
fn later_top_headings_stay_in_paths() {
    let doc = Doc {
        file: "two.md",
        status: Status::Current,
        text: "# Title\n## A\n# Second part\n## B\n### C\n",
    };
    let mut out = Vec::new();
    split(&doc, &mut out);
    let paths: Vec<(&str, &str)> = out
        .iter()
        .map(|s| (s.id.as_str(), s.path.as_str()))
        .collect();
    assert_eq!(
        paths,
        [
            ("two", "two.md › Title"),
            ("two#a", "two.md › A"),
            ("two#second-part", "two.md › Second part"),
            ("two#b", "two.md › Second part › B"),
            ("two#c", "two.md › Second part › B › C"),
        ]
    );
    // library.md's second "# …" line is a shell comment in a code block,
    // not a heading.
    let ix = index();
    assert!(!ix.sections.iter().any(|s| s.id.starts_with("library#bob")));
    assert_eq!(
        ix.sections
            .iter()
            .filter(|s| s.id.starts_with("library") && s.level == 1)
            .count(),
        1
    );
}

#[test]
fn word_forms_meet() {
    for forms in [
        &["delete", "deleted", "deleting", "deletes", "deletion"][..],
        &["share", "shared", "sharing", "shares"],
        &["rename", "renamed", "renaming", "renames"],
        &["change", "changed", "changing", "changes"],
        &["approve", "approved", "approving", "approves"],
        &["configure", "configured", "configuring", "configuration"],
        &["enable", "enabled", "enabling", "enables"],
        &["use", "used", "using", "uses"],
        &[
            "connect",
            "connected",
            "connecting",
            "connection",
            "connections",
        ],
        &["allow", "allowed", "allowing", "allows"],
        &["run", "running", "runs"],
        &["policy", "policies"],
        &["setting", "settings"],
    ] {
        let stems: Vec<String> = forms.iter().map(|w| stem(w)).collect();
        assert!(
            stems.iter().all(|s| *s == stems[0]),
            "{forms:?} → {stems:?}"
        );
    }
    // Different words stay apart.
    assert_ne!(stem("add"), stem("ad"));
    assert_ne!(stem("runner"), stem("run"));
    assert_eq!(stem("string"), "string");
    assert_eq!(stem("install"), stem("installed"));
    // Docs and queries share the tokenizer: lone letters and stop words go.
    assert_eq!(tokens("Can't see the files"), ["see", "fil"]);
}

#[test]
fn queries_expand_a_small_fixed_set_of_synonyms() {
    let terms = |q: &str| -> Vec<Vec<String>> {
        query_groups(q)
            .into_iter()
            .map(|g| g.into_iter().map(|(t, _)| t).collect())
            .collect()
    };
    assert!(terms("connect")[0].contains(&stem("attach")));
    assert!(terms("attach")[0].contains(&stem("connect")));
    assert!(terms("turn on web search")[0].contains(&stem("enable")));
    assert_eq!(terms("turn off")[0][0], stem("disable"));
    assert!(terms("permission")[0].contains(&stem("allow")));
    assert!(terms("allowed")[0].contains(&stem("permission")));
    // The word itself counts fully; synonyms less.
    let g = &query_groups("connect")[0];
    assert_eq!(g[0], (stem("connect"), 1.0));
    assert!(g[1..].iter().all(|(_, w)| *w == SYNONYM_WEIGHT));
    // Deterministic.
    assert_eq!(
        query_groups("delete a space"),
        query_groups("delete a space")
    );
}

#[test]
fn everyday_questions_find_their_sections() {
    let top = |q: &str, id: &str, n: usize| {
        let found = ids(q, n);
        assert!(
            found.iter().any(|f| f == id),
            "{q:?}: {id} not in {found:?}"
        );
    };
    top("delete a space", "spaces#spaces-and-members", 5);
    top(
        "connect a runner to my space",
        "runners#5-attach-it-to-a-space",
        5,
    );
    top("who can rename a room", "spaces#spaces-and-members", 5);
    top("share connection", "settings#sharing-a-connection", 3);
    top("default model", "settings#which-model-a-run-uses", 3);
    top("shell commands", "runner#shell-commands", 3);
    top("web search in chat", "web-search", 3);
    top("turn on web search in chat", "web-search", 3);
    top(
        "agent can't see my files",
        "library#agents-search-as-the-person-who-asked",
        8,
    );
}

#[test]
fn snippets_find_the_match_whatever_lowercasing_does() {
    // "İ" lowercases to two characters; positions must not drift.
    let text = format!("# T\n{} needle {}", "İ".repeat(300), "x ".repeat(200));
    let s = snippet(&text, "needle");
    assert!(s.contains("needle"), "{s}");
    assert!(s.chars().count() <= SNIPPET);
}

#[test]
fn read_ids_are_bounded() {
    assert_eq!(read_parameters()["properties"]["id"]["maxLength"], ID_MAX);
    assert!(matches!(
        read(&"a".repeat(ID_MAX + 1), None),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn release_names_have_exactly_three_numbers() {
    use release_name::release_version as v;
    assert_eq!(v("released-0.7.3.md"), Some([0, 7, 3]));
    assert_eq!(v("released-10.0.12.md"), Some([10, 0, 12]));
    assert_eq!(v("released-0.0.0.md"), Some([0, 0, 0]));
    for bad in [
        "released-1.md",
        "released-1.2.md",
        "released-1.2.3.4.md",
        "released-1..3.md",
        "released-1.2.x.md",
        "released-0.7.03.md",
        "released-00.7.3.md",
        "released-+1.2.3.md",
        "released-1.2.3.txt",
        "released-.md",
        "notes-1.2.3.md",
    ] {
        assert_eq!(v(bad), None, "{bad}");
    }
    // Ordered as versions, not text.
    assert!(v("released-0.10.0.md") > v("released-0.9.9.md"));
}

#[test]
fn phrases_match_whole_consecutive_words() {
    assert_eq!(rewrite_phrases("Turn on web search"), "enable web search");
    assert_eq!(
        rewrite_phrases("switch  OFF the browser"),
        "disable the browser"
    );
    // Inside other words, or not consecutive: unchanged.
    assert_eq!(rewrite_phrases("return online"), "return online");
    assert_eq!(
        rewrite_phrases("turn the browser on"),
        "turn the browser on"
    );
    let terms: Vec<String> = query_groups("return online")
        .into_iter()
        .map(|g| g[0].0.clone())
        .collect();
    assert_eq!(terms, [stem("return"), stem("online")]);
    assert_eq!(query_groups("turn on web search")[0][0].0, stem("enable"));
}

/// The JSON inside a complete `<docs-data>` envelope.
fn unwrap_envelope(text: &str) -> Value {
    let (open, rest) = text.split_once('\n').expect("opening line");
    let id = open
        .strip_prefix("<docs-data id=\"")
        .and_then(|r| r.strip_suffix("\">"))
        .expect("opening delimiter");
    let close = format!("\n</docs-data id=\"{id}\">");
    let body = rest.strip_suffix(&close).expect("closing delimiter");
    serde_json::from_str(body).expect("valid JSON")
}

#[test]
fn output_always_fits_in_a_complete_envelope() {
    let long = "é—日本語 <b> ".repeat(800);
    let read = json!({"id": "x#y", "path": "x.md › Y", "offset": 100, "total_chars": 9_000,
                      "text": long, "subsections": []});
    for max in [400, 700, 1_500, 5_000] {
        let (delivered, text) = fit(read.clone(), max).unwrap();
        assert!(text.len() <= max, "{max}: {}", text.len());
        let v = unwrap_envelope(&text);
        assert_eq!(v, delivered);
        let kept = v["text"].as_str().unwrap().chars().count();
        assert!(kept > 0 && long.starts_with(v["text"].as_str().unwrap()));
        assert_eq!(v["next_offset"], 100 + kept);
    }
    let items: Vec<Value> = (0..8)
        .map(|i| json!({"id": format!("s#{i}"), "path": "p", "snippet": "ü".repeat(240)}))
        .collect();
    let found = json!({"query": "q", "items": items});
    let (_, text) = fit(found.clone(), 2_000).unwrap();
    assert!(text.len() <= 2_000);
    let v = unwrap_envelope(&text);
    assert!(v["truncated"] == true && !v["items"].as_array().unwrap().is_empty());
    // Whole when it fits.
    assert_eq!(
        unwrap_envelope(&fit(found.clone(), 1 << 20).unwrap().1),
        found
    );
    // Too small for any part: nothing is delivered (the tool fails).
    assert!(fit(read, 200).is_none());
    assert!(fit(found, 20).is_none());
}

#[test]
fn activity_describes_what_the_model_got() {
    // A long real section read under a small limit: the activity names the
    // characters delivered, matching the model's output exactly.
    let ix = index();
    let long = ix
        .sections
        .iter()
        .find(|s| s.text.chars().count() > 3_000)
        .unwrap();
    let full = read(&long.id, Some(100)).unwrap();
    let total = long.text.chars().count();
    let (delivered, text) = fit(full.clone(), 1_200).unwrap();
    let model = unwrap_envelope(&text);
    let to = model["next_offset"].as_u64().unwrap();
    assert_eq!(
        model["text"].as_str().unwrap().chars().count() as u64,
        to - 100
    );
    assert_eq!(
        read_summary(&delivered),
        format!(
            "{READ} ok\n{} (characters 100–{to} of {total}) (cut to fit the output limit)",
            long.id
        )
    );
    // Undisturbed: the whole section, or the part read() chose.
    let (whole, _) = fit(read(&long.id, None).unwrap(), 1 << 20).unwrap();
    let next = whole["next_offset"].as_u64();
    assert_eq!(
        read_summary(&whole),
        match next {
            Some(n) => format!("{READ} ok\n{} (characters 0–{n} of {total})", long.id),
            None => format!("{READ} ok\n{} ({total} characters)", long.id),
        }
    );
    // find: the count the model got, not the count found.
    let (found, n) = find("settings model connection agent space runner", Some(8)).unwrap();
    assert_eq!(n, 8);
    let (delivered, text) = fit(found, 1_000).unwrap();
    let got = unwrap_envelope(&text)["items"].as_array().unwrap().len();
    assert!(got < 8);
    assert_eq!(
        find_summary(&delivered),
        format!(
            "{FIND} ok\n{got} section{} (cut to fit the output limit)",
            if got == 1 { "" } else { "s" }
        )
    );
}
