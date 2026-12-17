//! The start script that fills a RunPod network volume with models and custom nodes.
//!
//! The endpoint runs the stock worker-comfyui image. Its entrypoint is replaced by `sh -c <this script>`, which reads
//! two environment variables of the endpoint, downloads and clones what is missing onto the volume, and then runs the
//! image's own `/start.sh`. Nothing else about the image changes.
//!
//! * `HOI4_IMAGEGEN_MODELS`: one model per line, `folder file url sha256`, separated by single spaces.
//! * `HOI4_IMAGEGEN_NODES`: one node per line, `name repo commit`, where the commit is a full 40-hex hash.
//!
//! A failure never stops the worker: the script prints one fixed line per failure to the worker log, appends the same
//! text to `/runpod-volume/hoi4-imagegen/failures.txt` (a file the handler never reads), and goes on. The line format
//! is `HOI4IMG_FAIL|<kind>|<name>|<code>|<reason>` with kind `model` or `node`. [`parse_failures`] reads it from any
//! text that carries it.

use crate::comfy_route::{NodeSpec, VolumeModel};

/// Name of the variable that lists the models.
pub const MODELS_ENV: &str = "HOI4_IMAGEGEN_MODELS";
/// Name of the variable that lists the nodes.
pub const NODES_ENV: &str = "HOI4_IMAGEGEN_NODES";
/// Prefix of a failure line.
pub const FAIL_PREFIX: &str = "HOI4IMG_FAIL|";

/// The script. POSIX `sh`. The three folders can be moved with `HOI4_VOL`, `HOI4_START` and `HOI4_COMFY` (the tests do),
/// and `file://` addresses are read only when `HOI4_ALLOW_FILE=1` (the tests do), never on a real endpoint.
pub const SCRIPT: &str = r#"VOL="${HOI4_VOL:-/runpod-volume}"
START="${HOI4_START:-/start.sh}"
COMFY="${HOI4_COMFY:-/comfyui}"
BASE="$VOL/hoi4-imagegen"
mkdir -p "$BASE/pip-cache" "$BASE/nodes" "$VOL/models" 2>/dev/null
: > "$BASE/failures.txt" 2>/dev/null
say() { echo "HOI4IMG $*"; }
fail() { echo "HOI4IMG_FAIL|$1|$2|$3|$4"; echo "$1|$2|$3|$4" >> "$BASE/failures.txt" 2>/dev/null; }
safe() { case "$1" in ""|.|..|*[!A-Za-z0-9._-]*) return 1;; esac; return 0; }
hex() { case "$1" in ""|*[!0-9a-f]*) return 1;; esac; [ "${#1}" -eq "$2" ]; }
sha() { sha256sum "$1" 2>/dev/null | cut -d' ' -f1; }
fetch() {
  if command -v curl >/dev/null 2>&1; then curl -fsSL --retry 5 --retry-delay 3 -C - -o "$2" "$1"
  else wget -q -c -O "$2" "$1"; fi
}
get_model() {
  folder=$1; file=$2; url=$3; want=$4
  if ! safe "$folder" || ! safe "$file" || ! hex "$want" 64; then fail model "$file" bad_entry "unsafe name or sha256"; return; fi
  case "$url" in
    https://*) ;;
    file://*) [ "${HOI4_ALLOW_FILE:-}" = 1 ] || { fail model "$file" bad_entry "address must be https"; return; } ;;
    *) fail model "$file" bad_entry "address must be https"; return ;;
  esac
  dir="$VOL/models/$folder"; final="$dir/$file"; part="$final.part"
  mkdir -p "$dir"
  if [ -f "$final" ] && [ -f "$final.ok" ] && [ "$(cat "$final.ok")" = "$want" ]; then say "model $file present"; return; fi
  if [ -f "$final" ] && [ "$(sha "$final")" = "$want" ]; then echo "$want" > "$final.ok"; say "model $file present"; return; fi
  rm -f "$final" "$final.ok"
  if [ -f "$part" ] && [ "$(sha "$part")" = "$want" ]; then mv "$part" "$final"; echo "$want" > "$final.ok"; say "model $file installed"; return; fi
  fetch "$url" "$part" || { fail model "$file" download_failed "stopped before the end, resumes at the next start"; return; }
  if [ "$(sha "$part")" = "$want" ]; then mv "$part" "$final"; echo "$want" > "$final.ok"; say "model $file installed"; return; fi
  rm -f "$part"
  fetch "$url" "$part" || { fail model "$file" download_failed "stopped before the end, resumes at the next start"; return; }
  if [ "$(sha "$part")" = "$want" ]; then mv "$part" "$final"; echo "$want" > "$final.ok"; say "model $file installed"
  else rm -f "$part"; fail model "$file" hash_mismatch "the downloaded file does not match its sha256"; fi
}
get_node() {
  name=$1; repo=$2; commit=$3
  if ! safe "$name" || ! hex "$commit" 40; then fail node "$name" bad_entry "unsafe name or commit is not a full 40-hex hash"; return; fi
  case "$repo" in
    https://*) ;;
    file://*) [ "${HOI4_ALLOW_FILE:-}" = 1 ] || { fail node "$name" bad_entry "address must be https"; return; } ;;
    *) fail node "$name" bad_entry "address must be https"; return ;;
  esac
  dir="$BASE/nodes/$name"
  if [ -d "$dir/.git" ] && [ "$(git -C "$dir" rev-parse HEAD 2>/dev/null)" = "$commit" ]; then :
  else
    rm -rf "$dir"
    mkdir -p "$dir" && git -C "$dir" init -q && git -C "$dir" remote add origin "$repo" \
      && { git -C "$dir" fetch -q --depth 1 origin "$commit" || git -C "$dir" fetch -q origin; } \
      && git -C "$dir" checkout -q "$commit" || { rm -rf "$dir"; fail node "$name" clone_failed "cannot fetch that commit"; return; }
    if [ "$(git -C "$dir" rev-parse HEAD 2>/dev/null)" != "$commit" ]; then rm -rf "$dir"; fail node "$name" commit_mismatch "the checkout is not that commit"; return; fi
  fi
  if [ -f "$dir/requirements.txt" ]; then
    PIP_CACHE_DIR="$BASE/pip-cache" PIP_DISABLE_PIP_VERSION_CHECK=1 ${HOI4_PIP:-pip} install -q -r "$dir/requirements.txt" \
      || { fail node "$name" pip_failed "pip install of requirements.txt failed"; return; }
  fi
  mkdir -p "$COMFY/custom_nodes" && ln -sfn "$dir" "$COMFY/custom_nodes/$name" || fail node "$name" link_failed "cannot link the node into custom_nodes"
  say "node $name ready"
}
printf '%s\n' "${HOI4_IMAGEGEN_MODELS:-}" | while read -r a b c d; do [ -n "$a" ] && get_model "$a" "$b" "$c" "$d"; done
printf '%s\n' "${HOI4_IMAGEGEN_NODES:-}" | while read -r a b c; do [ -n "$a" ] && get_node "$a" "$b" "$c"; done
say "start script done"
exec "$START"
"#;

/// One failure the script reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// `model` or `node`.
    pub kind: String,
    /// The model file or the node name.
    pub name: String,
    /// A stable code such as `hash_mismatch` or `clone_failed`.
    pub code: String,
    /// A short reason.
    pub reason: String,
}

/// Every failure line in a text (the worker log, a job's output or error).
pub fn parse_failures(text: &str) -> Vec<Failure> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(i) = line.find(FAIL_PREFIX) else { continue };
        let parts: Vec<&str> = line[i + FAIL_PREFIX.len()..].splitn(4, '|').collect();
        if let [kind, name, code, reason] = parts[..] {
            if kind == "model" || kind == "node" {
                out.push(Failure { kind: kind.into(), name: name.into(), code: code.into(), reason: reason.trim().into() });
            }
        }
    }
    out
}

fn safe_part(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The `HOI4_IMAGEGEN_MODELS` value for the models the volume must hold. Refuses what the script would refuse.
pub fn models_env(models: &[VolumeModel]) -> Result<String, String> {
    let mut lines = Vec::new();
    for m in models {
        if !safe_part(&m.folder) || !safe_part(&m.file) {
            return Err(format!(
                "the model '{}/{}' has a folder or file name with characters other than letters, digits, '.', '_' and '-'",
                m.folder, m.file
            ));
        }
        if m.sha256.len() != 64 || !m.sha256.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
            return Err(format!("the model '{}' has no lowercase SHA-256 of 64 hex characters", m.file));
        }
        if !m.url.starts_with("https://") || m.url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("the model '{}' needs an https address without spaces", m.file));
        }
        lines.push(format!("{} {} {} {}", m.folder, m.file, m.url, m.sha256));
    }
    Ok(lines.join("\n"))
}

/// The `HOI4_IMAGEGEN_NODES` value for the custom nodes.
pub fn nodes_env(nodes: &[NodeSpec]) -> Result<String, String> {
    let mut lines = Vec::new();
    for n in nodes {
        let again = parse_node(&format!("{}@{}", n.repo, n.commit))?;
        if again.name != n.name {
            return Err(format!("node '{}' does not match its repository", n.name));
        }
        lines.push(format!("{} {} {}", n.name, n.repo, n.commit));
    }
    Ok(lines.join("\n"))
}

/// Read `--node <https repository>@<40-hex commit>`. A branch, a tag, a short commit or an address with a user name,
/// a query or spaces is refused, because the node runs foreign code and must be exactly what the user named.
pub fn parse_node(arg: &str) -> Result<NodeSpec, String> {
    let bad = |why: &str| format!("'{arg}' is not a custom node: {why}. Write it as https://github.com/owner/repository@<40-hex commit>");
    let (repo, commit) = arg.rsplit_once('@').ok_or_else(|| bad("it has no @commit"))?;
    if commit.len() != 40 || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("the commit must be the full 40-hex hash, never a branch, a tag or a short hash"));
    }
    let rest = repo.strip_prefix("https://").ok_or_else(|| bad("the repository must be an https address"))?;
    if rest.contains(['@', '?', '#', ' ', '\\']) || rest.chars().any(|c| c.is_control()) {
        return Err(bad("the address holds a user name, a query, a fragment or a space"));
    }
    let (host, path) = rest.split_once('/').ok_or_else(|| bad("the address names no repository"))?;
    if host.is_empty() || host.contains(':') || path.trim_matches('/').is_empty() {
        return Err(bad("the address names no host or no repository"));
    }
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let name = last.strip_suffix(".git").unwrap_or(last);
    if !safe_part(name) {
        return Err(bad("the repository name has characters other than letters, digits, '.', '_' and '-'"));
    }
    Ok(NodeSpec { name: name.to_string(), repo: repo.trim_end_matches('/').to_string(), commit: commit.to_ascii_lowercase(), present: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_are_named_by_a_full_commit_only() {
        let c = "0123456789abcdef0123456789abcdef01234567";
        let n = parse_node(&format!("https://github.com/owner/iron-nodes.git@{c}")).unwrap();
        assert_eq!((n.name.as_str(), n.commit.as_str()), ("iron-nodes", c));
        for bad in [
            "https://github.com/owner/repo@main",
            "https://github.com/owner/repo@0123456",
            "https://github.com/owner/repo",
            "http://github.com/owner/repo@0123456789abcdef0123456789abcdef01234567",
            "https://user:pw@github.com/owner/repo@0123456789abcdef0123456789abcdef01234567",
            "https://github.com/owner/repo?x=1@0123456789abcdef0123456789abcdef01234567",
            "https://github.com/owner/re po@0123456789abcdef0123456789abcdef01234567",
            "https://github.com/owner/..@0123456789abcdef0123456789abcdef01234567",
            "git@github.com:owner/repo@0123456789abcdef0123456789abcdef01234567",
        ] {
            assert!(parse_node(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_environment_lines_refuse_what_the_script_would_refuse() {
        let m = VolumeModel {
            folder: "checkpoints".into(),
            file: "iron_pact.safetensors".into(),
            bytes: Some(10),
            sha256: "a".repeat(64),
            url: "https://example.com/iron_pact.safetensors".into(),
            present: false,
        };
        assert_eq!(
            models_env(&[m.clone()]).unwrap(),
            format!("checkpoints iron_pact.safetensors https://example.com/iron_pact.safetensors {}", "a".repeat(64))
        );
        for bad in [
            VolumeModel { folder: "../x".into(), ..m.clone() },
            VolumeModel { file: "a b".into(), ..m.clone() },
            VolumeModel { sha256: "ABC".into(), ..m.clone() },
            VolumeModel { url: "http://example.com/x".into(), ..m.clone() },
            VolumeModel { url: "https://example.com/a b".into(), ..m.clone() },
        ] {
            assert!(models_env(&[bad]).is_err());
        }
        let n = parse_node("https://github.com/owner/iron-nodes@0123456789abcdef0123456789abcdef01234567").unwrap();
        assert_eq!(nodes_env(&[n.clone()]).unwrap(), format!("iron-nodes {} {}", n.repo, n.commit));
        assert!(nodes_env(&[NodeSpec { name: "other".into(), ..n }]).is_err());
    }

    #[test]
    fn failure_lines_are_read_from_any_text() {
        let text = "start\nHOI4IMG_FAIL|node|iron-nodes|clone_failed|cannot fetch that commit\nnoise\n2026 HOI4IMG_FAIL|model|iron_pact.safetensors|hash_mismatch|the downloaded file does not match\nHOI4IMG_FAIL|other|x|y|z";
        let f = parse_failures(text);
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].kind.as_str(), f[0].name.as_str(), f[0].code.as_str()), ("node", "iron-nodes", "clone_failed"));
        assert_eq!(f[1].code, "hash_mismatch");
    }

    #[test]
    fn the_script_ends_in_the_stock_start_and_has_valid_syntax() {
        assert!(SCRIPT.trim_end().ends_with("exec \"$START\""));
        assert!(SCRIPT.contains("-C -"), "a partial download resumes with a Range request");
        assert!(SCRIPT.contains("sha256sum"));
        assert!(SCRIPT.contains("PIP_CACHE_DIR=\"$BASE/pip-cache\""), "the pip cache lives on the volume");
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("s.sh");
            std::fs::write(&p, SCRIPT).unwrap();
            let out = std::process::Command::new("sh").arg("-n").arg(&p).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

#[cfg(all(test, unix))]
mod run_tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn sha_of(path: &Path) -> String {
        let out = Command::new("sha256sum").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
    }

    struct Rig {
        dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Rig {
            let dir = tempfile::tempdir().unwrap();
            for d in ["vol", "comfy"] {
                std::fs::create_dir_all(dir.path().join(d)).unwrap();
            }
            let start = dir.path().join("start.sh");
            std::fs::write(&start, "#!/bin/sh\necho STOCK-START-RAN\n").unwrap();
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&start, std::fs::Permissions::from_mode(0o755)).unwrap();
            Rig { dir }
        }

        fn run(&self, models: &str, nodes: &str) -> (String, i32) {
            let p = self.dir.path();
            let script = p.join("script.sh");
            std::fs::write(&script, SCRIPT).unwrap();
            let out = Command::new("sh")
                .arg(&script)
                .env("HOI4_VOL", p.join("vol"))
                .env("HOI4_START", p.join("start.sh"))
                .env("HOI4_COMFY", p.join("comfy"))
                .env("HOI4_ALLOW_FILE", "1")
                .env("HOI4_PIP", "false")
                .env(MODELS_ENV, models)
                .env(NODES_ENV, nodes)
                .output()
                .unwrap();
            (String::from_utf8_lossy(&out.stdout).to_string(), out.status.code().unwrap_or(-1))
        }
    }

    #[test]
    fn a_good_model_is_placed_a_bad_one_is_deleted_and_the_stock_start_still_runs() {
        let rig = Rig::new();
        let src = rig.dir.path().join("good.bin");
        std::fs::write(&src, b"iron pact weights").unwrap();
        let good = sha_of(&src);
        let url = format!("file://{}", src.display());
        let models = format!("checkpoints good.safetensors {url} {good}\ncheckpoints bad.safetensors {url} {}", "0".repeat(64));
        let (out, code) = rig.run(&models, "");
        assert_eq!(code, 0, "{out}");
        let ck = rig.dir.path().join("vol/models/checkpoints");
        assert_eq!(std::fs::read(ck.join("good.safetensors")).unwrap(), b"iron pact weights");
        assert!(!ck.join("bad.safetensors").exists() && !ck.join("bad.safetensors.part").exists(), "a file with a wrong hash is never left");
        let f = parse_failures(&out);
        assert_eq!(f.len(), 1, "{out}");
        assert_eq!((f[0].kind.as_str(), f[0].name.as_str(), f[0].code.as_str()), ("model", "bad.safetensors", "hash_mismatch"));
        assert!(out.contains("STOCK-START-RAN"), "the stock start runs after a failure: {out}");
        let file = std::fs::read_to_string(rig.dir.path().join("vol/hoi4-imagegen/failures.txt")).unwrap();
        assert!(file.contains("bad.safetensors|hash_mismatch"));
        // a second start finds the good file and downloads nothing
        let (out2, _) = rig.run(&models.lines().next().unwrap().to_string(), "");
        assert!(out2.contains("model good.safetensors present"), "{out2}");
    }

    #[test]
    fn a_complete_part_file_is_renamed_after_its_hash_matches() {
        let rig = Rig::new();
        let src = rig.dir.path().join("w.bin");
        std::fs::write(&src, b"complete").unwrap();
        let ck = rig.dir.path().join("vol/models/vae");
        std::fs::create_dir_all(&ck).unwrap();
        std::fs::write(ck.join("ae.safetensors.part"), b"complete").unwrap();
        let (out, _) = rig.run(&format!("vae ae.safetensors file://{}/nowhere {}", rig.dir.path().display(), sha_of(&src)), "");
        assert!(ck.join("ae.safetensors").exists() && !ck.join("ae.safetensors.part").exists(), "{out}");
    }

    #[test]
    fn unsafe_entries_are_refused_and_nothing_leaves_the_volume() {
        let rig = Rig::new();
        let (out, _) = rig.run(
            &format!("../escape x.bin https://example.com/x {}", "a".repeat(64)),
            "bad/name https://example.com/r 0123456789abcdef0123456789abcdef01234567\nok https://example.com/r abc",
        );
        let f = parse_failures(&out);
        assert_eq!(f.len(), 3, "{out}");
        assert!(f.iter().all(|x| x.code == "bad_entry"));
        assert!(!rig.dir.path().join("escape").exists());
    }

    #[test]
    fn a_node_is_cloned_at_the_full_commit_and_a_wrong_commit_is_reported_by_name() {
        let rig = Rig::new();
        let repo = rig.dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let o = Command::new("git").args(["-c", "user.email=a@b.c", "-c", "user.name=t", "-C"]).arg(&repo).args(args).output();
            o.map(|o| (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string())).unwrap_or((false, String::new()))
        };
        if !git(&["init", "-q"]).0 {
            return; // no git on this machine: the Linux CI runner has it
        }
        std::fs::write(repo.join("nodes.py"), "x = 1\n").unwrap();
        git(&["add", "."]);
        assert!(git(&["commit", "-q", "-m", "one"]).0);
        let commit = git(&["rev-parse", "HEAD"]).1;
        let url = format!("file://{}", repo.display());
        let (out, _) = rig.run("", &format!("iron-nodes {url} {commit}\nmissing-node {url} {}", "1".repeat(40)));
        assert!(rig.dir.path().join("vol/hoi4-imagegen/nodes/iron-nodes/nodes.py").exists(), "{out}");
        #[cfg(unix)]
        assert!(std::fs::symlink_metadata(rig.dir.path().join("comfy/custom_nodes/iron-nodes")).unwrap().file_type().is_symlink());
        let f = parse_failures(&out);
        assert_eq!(f.len(), 1, "{out}");
        assert_eq!((f[0].kind.as_str(), f[0].name.as_str()), ("node", "missing-node"));
        assert!(!rig.dir.path().join("comfy/custom_nodes/missing-node").exists(), "a failed node is not linked");
        assert!(out.contains("STOCK-START-RAN"));
    }
}
