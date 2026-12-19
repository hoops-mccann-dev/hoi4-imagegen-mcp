//! Every text that sends a person to open a RunPod account uses the project's referral link (decision D-361), called
//! "a referral link" in the text. A plain sign-up link in the README, the docs or a message string of the tool fails this
//! test. Links to RunPod's key page, billing page and documentation keep their own addresses and are not sign-up links.

use std::path::{Path, PathBuf};

/// The sign-up addresses that are plain: `https://runpod.io`, `https://www.runpod.io` or `console.runpod.io/signup`
/// that are not followed by the referral query. Returns each offending piece of text.
fn plain_signup_links(text: &str) -> Vec<String> {
    let mut bad = Vec::new();
    for needle in ["https://runpod.io", "http://runpod.io", "https://www.runpod.io", "http://www.runpod.io", "console.runpod.io/signup"] {
        let mut from = 0;
        while let Some(i) = text[from..].find(needle) {
            let start = from + i;
            let rest = &text[start + needle.len()..];
            let good = if needle.ends_with("/signup") { rest.starts_with("?ref=") } else { rest.starts_with("/?ref=") };
            if !good {
                bad.push(text.get(start..(start + needle.len() + 12).min(text.len())).unwrap_or(needle).to_string());
            }
            from = start + needle.len();
        }
    }
    bad
}

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "target" || n == ".git" || n == ".work") {
                continue;
            }
            files(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

#[test]
fn the_check_flags_a_plain_link_and_accepts_the_referral_link() {
    // this fixture is planted: the check must fail on it
    let planted = "No account yet? Open one at https://runpod.io and come back.";
    assert_eq!(plain_signup_links(planted).len(), 1);
    assert_eq!(plain_signup_links("see https://www.runpod.io/pricing").len(), 1);
    assert_eq!(plain_signup_links("go to console.runpod.io/signup now").len(), 1);
    assert_eq!(plain_signup_links("two: https://runpod.io, and https://runpod.io/x").len(), 2);
    // the referral link, the key page, billing and the docs are fine
    assert!(plain_signup_links("Open one through a referral link: https://runpod.io/?ref=9t44ghaf").is_empty());
    assert!(plain_signup_links("keys: https://console.runpod.io/user/settings and https://docs.runpod.io/api-reference-v2/ and status.runpod.io")
        .is_empty());
}

#[test]
fn no_readme_doc_or_message_sends_a_person_to_a_plain_runpod_sign_up() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let mut paths = vec![root.join("README.md")];
    files(&root.join("docs"), "md", &mut paths);
    files(&root.join("skill"), "md", &mut paths);
    for krate in ["imagegen-cli", "imagegen-providers", "imagegen-mcp", "imagegen-core"] {
        files(&root.join("crates").join(krate).join("src"), "rs", &mut paths);
    }
    assert!(paths.len() > 10, "the scan found {} files, so it is looking in the wrong place", paths.len());
    let mut found = Vec::new();
    for p in paths {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        for bad in plain_signup_links(&text) {
            found.push(format!("{}: {bad}", p.display()));
        }
    }
    assert!(found.is_empty(), "plain RunPod sign-up links (use the referral link): {found:#?}");
}
