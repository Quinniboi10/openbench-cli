//! Read the local Git graph. Never fetch, push, or run a user's remote helpers.
use crate::config;
use anyhow::{Result, ensure};
use regex::Regex;
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
    sync::LazyLock,
};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(args)
        .env_remove("OPENBENCH_PASSWORD")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then(|| {
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string()
    })
}

pub fn valid_revision(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(['?', '#', '\\', ':'])
        && !name.contains("..")
        && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn sha(rev: &str) -> Option<String> {
    git(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{rev}^{{commit}}"),
    ])
}

fn repo_name(s: &str) -> &str {
    s.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(".git")
}

// Parse repository URLs only. Never use Git's human-readable author name as
// an account ID, and never retain credentials embedded in an HTTPS remote.
pub fn github_owner(url: &str) -> Option<String> {
    let path = if let Some(path) = url.strip_prefix("git@github.com:") {
        path.to_owned()
    } else {
        let parsed = reqwest::Url::parse(url).ok()?;
        if parsed.host_str()? != "github.com" {
            return None;
        }
        parsed.path().trim_start_matches('/').to_owned()
    };
    let (owner, repo) = path.trim_end_matches('/').split_once('/')?;
    (!owner.is_empty() && !repo.is_empty() && !repo.contains('/')).then(|| owner.to_owned())
}

#[derive(Default)]
pub struct Repo {
    pub owner: Option<String>,
    pub remote_only: bool,
    names: Vec<String>,
    pub current: Option<String>,
    pub default_branch: Option<String>,
    pub dirty: bool,
    remote: String,
    branches: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

#[derive(Default, Clone)]
pub struct Revision {
    pub commit: Option<String>,
    pub bench: Option<u64>,
    pub subject: Option<String>,
    pub warning: Option<String>,
    pub unpublished: bool,
    pub send_hash: bool,
}

impl Repo {
    pub fn discover(git_cfg: &config::Git) -> Self {
        let remote = git_cfg.remote.clone();
        let prefix = format!("refs/remotes/{remote}/");
        let origin = git(&["remote", "get-url", &remote]);
        let owner = origin.as_deref().and_then(github_owner);
        let names = [origin, git(&["rev-parse", "--show-toplevel"])]
            .into_iter()
            .flatten()
            .map(|s| repo_name(&s).to_string())
            .collect();
        let current = git(&["symbolic-ref", "--quiet", "--short", "HEAD"]).or_else(|| sha("HEAD"));
        let dirty =
            git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
        let branches: BTreeMap<_, _> =
            git(&["for-each-ref", "--format=%(refname) %(objectname)", &prefix])
                .unwrap_or_default()
                .lines()
                .filter_map(|s| {
                    let (name, commit) = s.strip_prefix(&prefix)?.split_once(' ')?;
                    (name != "HEAD").then(|| (name.to_string(), commit.to_string()))
                })
                .collect();
        let mut warnings = vec![];
        let default_branch = git(&["symbolic-ref", "--quiet", &format!("{prefix}HEAD")])
            .and_then(|s| s.strip_prefix(&prefix).map(str::to_owned))
            .or_else(|| {
                let name = ["main", "master"].into_iter().find(|&s| {
                    branches.contains_key(s) || sha(&format!("refs/heads/{s}")).is_some()
                })?;
                warnings.push(format!(
                    "Cannot determine {remote}/HEAD. Assuming {name} as the default base"
                ));
                Some(name.to_owned())
            });
        Self {
            owner,
            remote_only: false,
            names,
            current,
            default_branch,
            dirty,
            remote,
            branches,
            warnings,
        }
    }

    #[cfg(test)]
    pub fn test_checkout(engine: &str, owner: &str) -> Self {
        Self {
            current: Some("patch".into()),
            names: vec![engine.into()],
            owner: Some(owner.into()),
            ..Self::default()
        }
    }

    pub fn for_server(default_branch: Option<String>) -> Self {
        Self {
            default_branch,
            remote_only: true,
            ..Self::default()
        }
    }

    pub fn matches(&self, engine: &str, source: &str) -> bool {
        self.current.is_some()
            && self.names.first().is_some_and(|name| {
                name.eq_ignore_ascii_case(engine) || name.eq_ignore_ascii_case(repo_name(source))
            })
    }

    pub fn engine(&self, names: &[String]) -> Option<String> {
        let mut candidates = names
            .iter()
            .filter(|e| self.names.iter().any(|n| n.eq_ignore_ascii_case(e)));
        let first = candidates.next()?;
        candidates.next().is_none().then(|| first.clone())
    }

    // Only suggest strict ancestors on the development side of the fork.
    // Git does not store the branch from which a new branch was made.
    pub fn intermediates(&self, dev: &str, base: &str) -> Vec<String> {
        let Some(tip) = sha(dev) else { return vec![] };
        let Some(root) = self.branches.get(base).cloned().or_else(|| sha(base)) else {
            return vec![];
        };
        let mut found = Vec::new();
        let prefix = format!("refs/remotes/{}/", self.remote);
        let refs = git(&[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "--merged",
            &tip,
            "--no-merged",
            &root,
            "refs/heads/",
            &prefix,
        ])
        .unwrap_or_default();
        for line in refs.lines() {
            let Some((commit, reference)) = line.split_once(' ') else {
                continue;
            };
            let Some(name) = reference
                .strip_prefix(&prefix)
                .or_else(|| reference.strip_prefix("refs/heads/"))
            else {
                continue;
            };
            if commit != tip
                && ![dev, base, "HEAD"].contains(&name)
                && !found.iter().any(|s| s == name)
            {
                found.push(name.to_owned());
            }
        }
        found
    }

    pub fn revision(&self, name: &str, is_dev: bool) -> Result<Revision> {
        ensure!(valid_revision(name), "Invalid Git branch or revision");
        if self.remote_only {
            return Ok(Revision::default());
        }
        let tracked = self.branches.get(name);
        let local = sha(name);
        let mut result = Revision::default();
        // OpenBench resolves branch names on GitHub. A stale local base must
        // never supply its node count for a different remote commit.
        let commit = match (&local, tracked) {
            (Some(here), Some(there)) if here != there => {
                result.warning = Some(format!(
                    "{name} is {} locally but {}/{} is {} at last fetch",
                    &here[..10],
                    self.remote,
                    name,
                    &there[..10]
                ));
                result.unpublished = is_dev;
                result.send_hash = is_dev;
                if is_dev { here } else { there }
            }
            (_, Some(there)) => there,
            (Some(here), None) => {
                // HEAD, a local tag, an abbreviated SHA, and expressions like
                // main~1 are not necessarily meaningful to the GitHub API.
                result.send_hash = true;
                let reachable = git(&[
                    "for-each-ref",
                    "--count=1",
                    "--format=%(refname)",
                    "--contains",
                    here,
                    &format!("refs/remotes/{}/", self.remote),
                ])
                .is_some_and(|s| !s.is_empty());
                if !reachable {
                    result.unpublished = true;
                    result.warning = Some(format!(
                        "Cannot verify {} on {} from local Git refs. The commit may be unpushed",
                        &here[..10],
                        self.remote
                    ));
                } else if sha(&format!("refs/heads/{name}")).is_some() {
                    result.warning = Some(format!(
                        "No {}/{name} at last fetch. Using reachable commit {}",
                        self.remote,
                        &here[..10]
                    ));
                }
                here
            }
            (None, None) => {
                result.warning = Some(format!(
                    "No local commit for '{name}'. Server revision and bench cannot be verified"
                ));
                return Ok(result);
            }
        };
        result.commit = Some(commit.clone());
        if let Some(message) = git(&["log", "-1", "--format=%B", commit, "--"]) {
            (result.subject, result.bench) = parse_message(&message);
        }
        Ok(result)
    }
}

fn parse_message(message: &str) -> (Option<String>, Option<u64>) {
    static BENCH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:bench|nodes)[ :=\t]+([0-9][0-9,]*)\b").unwrap());
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[ \t]+)\[?(?:bench|nodes)[ :=\t]+[0-9][0-9,]*\]?[ \t]*$").unwrap()
    });
    let count = BENCH
        .captures_iter(message)
        .last()
        .and_then(|cap| cap[1].replace(',', "").parse::<u64>().ok())
        .filter(|&n| n > 0);
    // git log %s folds adjacent body lines into the subject. Use %B instead.
    let subject = SUFFIX
        .replace(message.lines().next().unwrap_or_default(), "")
        .trim()
        .to_owned();
    ((!subject.is_empty()).then_some(subject), count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_uses_only_the_remote_host_and_namespace() {
        for url in [
            "git@github.com:Dev/Engine.git",
            "https://github.com/Dev/Engine",
            "ssh://git@github.com/Dev/Engine.git",
        ] {
            assert_eq!(github_owner(url).as_deref(), Some("Dev"));
        }
        assert!(github_owner("https://github.com.example.org/Dev/Engine").is_none());
        assert!(github_owner("/tmp/Engine").is_none());
        let remote = Repo::for_server(Some("trunk".into()));
        assert!(remote.revision("HEAD", true).unwrap().commit.is_none());
        assert!(remote.revision("-bad", true).is_err());
    }

    #[test]
    fn preserves_subject_and_last_bench() {
        for (message, expected, bench) in [
            (
                "Fix softnodes\nBench: 3216531",
                "Fix softnodes",
                Some(3216531),
            ),
            (
                "Hard limit of 20N\n\nBench: 3216531",
                "Hard limit of 20N",
                Some(3216531),
            ),
            (
                "History limit 16384 [bench 5,514,481]",
                "History limit 16384",
                Some(5514481),
            ),
            ("Change LMR Bench: 5514481", "Change LMR", Some(5514481)),
            ("Test\n\nNodes=33\nnew bench: 99", "Test", Some(99)),
            ("Fix TUI", "Fix TUI", None),
            ("Benchmark 123", "Benchmark 123", None),
        ] {
            assert_eq!(parse_message(message), (Some(expected.to_string()), bench));
        }
    }
}
