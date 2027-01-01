//! The dependency audit fails a change only for the RustSec findings it adds
//! over a baseline commit, so what counts as added
//! (scripts/audit-new-advisories.sh) is the whole of the gate here;
//! xiphux/workflows finds the baseline, and tests that.
//!
//! The script is driven end to end against throwaway repositories, with a
//! fake cargo first on PATH. `cargo audit --json --file <lock>` prints the
//! lock itself -- each commit's Cargo.lock here *is* the report its audit
//! would produce, so the baseline's copy reports its own. Every child gets an
//! environment with no GITHUB_*, GIT_* or AUDIT_* variables and no global git
//! config, so the CI runner these tests run on cannot change what they find.
//! It is a bash script that only ever runs on Linux CI, so these cases are
//! Unix-only; the wiring checks at the bottom run everywhere.
//!
//! Separately, ci.yml and ci-gate.yml have to hand the audit the baseline,
//! and never let `gate` skip it. The last tests are `gate`'s own: what it
//! asks, and that no check skips without it.

use std::path::Path;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative: &str) -> String {
    let path = root().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

#[cfg(unix)]
mod scripts {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::{Command, Output};
    use tempfile::TempDir;

    struct Fixture {
        _scratch: TempDir,
        bin: PathBuf,
        scratch: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            let bin = scratch.path().join("bin");
            std::fs::create_dir(&bin).unwrap();
            let fake = |name: &str, body: &str| {
                let path = bin.join(name);
                std::fs::write(&path, format!("#!/usr/bin/env bash\n{body}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            };
            // cargo audit --json --file <lock> ...: the lock is the report.
            // Each call's arguments are logged, one line per call;
            // FAKE_CARGO_STDERR is printed to stderr, as cargo audit reports
            // what it could not check -- for every lock, or only for one
            // whose path ends in FAKE_CARGO_STDERR_FOR. FAKE_CANARY sets
            // what the canary reports yanked: libc 0.2.165 by default,
            // `none`, or another crate.
            fake(
                "cargo",
                r#"echo "$*" >> "$FAKE_CARGO_LOG"
[ -n "${FAKE_CARGO_GARBAGE:-}" ] && { echo "error: couldn't fetch advisory database"; exit 1; }
file=""; prev=""; for a; do [ "$prev" = --file ] && file=$a; prev=$a; done
if [ -n "${FAKE_CARGO_STDERR:-}" ]; then
  case $file in *"${FAKE_CARGO_STDERR_FOR:-}") echo "$FAKE_CARGO_STDERR" >&2 ;; esac
fi
while [ $# -gt 0 ]; do
  if [ "$1" = --file ]; then
    # The canary: a yank check that works reports libc 0.2.165.
    case $2 in */canary.lock)
      c=${FAKE_CANARY:-libc@0.2.165}
      case $c in
        none) yanked='' ;;
        *) yanked="{\"kind\":\"yanked\",\"advisory\":null,\"package\":{\"name\":\"${c%@*}\",\"version\":\"${c#*@}\"}}" ;;
      esac
      echo "{\"vulnerabilities\":{\"found\":false,\"count\":0,\"list\":[]},\"warnings\":{\"yanked\":[$yanked]}}"
      exit 1 ;;
    esac
    cat "$2"; exit 1
  fi
  shift
done
exit 2"#,
            );
            let scratch_path = scratch.path().to_path_buf();
            Fixture {
                _scratch: scratch,
                bin,
                scratch: scratch_path,
            }
        }

        /// A command with a scrubbed environment and the fakes on PATH.
        fn command(&self, program: &str) -> Command {
            let mut command = Command::new(program);
            for (key, _) in std::env::vars_os() {
                let key = key.to_string_lossy();
                if ["GITHUB_", "GIT_", "AUDIT_"]
                    .iter()
                    .any(|p| key.starts_with(p))
                {
                    command.env_remove(&*key);
                }
            }
            command
                .env(
                    "PATH",
                    format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap()),
                )
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1");
            command
        }

        fn repo(&self, name: &str) -> Repo<'_> {
            let dir = self.scratch.join(name);
            std::fs::create_dir(&dir).unwrap();
            let repo = Repo { dir, fixture: self };
            repo.git(&["init", "-q", "-b", "main"]);
            repo.git(&["config", "user.email", "test@example.com"]);
            repo.git(&["config", "user.name", "test"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo
        }

        /// Runs audit-new-advisories.sh; `AUDIT_BASE` is unset unless `env`
        /// sets it. Returns success, the output, and cargo's logged calls.
        fn audit(&self, repo: &Repo, env: &[(&str, &str)]) -> (bool, String, String) {
            self.audit_with(repo, env, &[])
        }

        /// Runs audit-new-advisories.sh with arguments.
        fn audit_with(
            &self,
            repo: &Repo,
            env: &[(&str, &str)],
            args: &[&str],
        ) -> (bool, String, String) {
            let log = self.scratch.join(format!(
                "cargo-{}.log",
                repo.dir.file_name().unwrap().to_string_lossy()
            ));
            let _ = std::fs::remove_file(&log);
            let output = self
                .command("bash")
                .arg(root().join("scripts/audit-new-advisories.sh"))
                .args(args)
                .current_dir(&repo.dir)
                .env("FAKE_CARGO_LOG", &log)
                .envs(env.iter().copied())
                .output()
                .unwrap();
            (
                output.status.success(),
                text(&output),
                std::fs::read_to_string(&log).unwrap_or_default(),
            )
        }
    }

    struct Repo<'a> {
        dir: PathBuf,
        fixture: &'a Fixture,
    }

    impl Repo<'_> {
        fn git(&self, args: &[&str]) -> String {
            let output = self
                .fixture
                .command("git")
                .args(args)
                .current_dir(&self.dir)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {}", text(&output));
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        }

        /// Commits `report` as Cargo.lock; returns the new commit.
        fn commit(&self, report: &str, message: &str) -> String {
            std::fs::write(self.dir.join("Cargo.lock"), report).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", message]);
            self.git(&["rev-parse", "HEAD"])
        }
    }

    fn text(output: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    /// A `cargo audit --json` report. Each vulnerability is an advisory id,
    /// optionally followed by the crate it is in -- `"RUSTSEC-1 pkg@1.0.0"`,
    /// pkg 1.0.0 when left out. Warnings are (kind, crate[@version], advisory
    /// id or none for a yank).
    fn report(vulnerabilities: &[&str], warnings: &[(&str, &str, Option<&str>)]) -> String {
        let list: Vec<String> = vulnerabilities
            .iter()
            .map(|v| {
                let (id, krate) = v.split_once(' ').unwrap_or((v, "pkg@1.0.0"));
                let (name, version) = krate.split_once('@').unwrap();
                format!(
                    r#"{{"advisory":{{"id":"{id}","title":"advisory {id}"}},"package":{{"name":"{name}","version":"{version}"}}}}"#
                )
            })
            .collect();
        let mut kinds: Vec<String> = Vec::new();
        for kind in ["unmaintained", "unsound", "yanked"] {
            let entries: Vec<String> = warnings
                .iter()
                .filter(|(k, _, _)| *k == kind)
                .map(|(k, name, advisory)| {
                    let advisory = advisory.map_or("null".to_string(), |id| {
                        format!(r#"{{"id":"{id}","title":"advisory {id}"}}"#)
                    });
                    let (name, version) = name.split_once('@').unwrap_or((name, "1.0.0"));
                    format!(
                        r#"{{"kind":"{k}","advisory":{advisory},"package":{{"name":"{name}","version":"{version}"}}}}"#
                    )
                })
                .collect();
            if !entries.is_empty() {
                kinds.push(format!(r#""{kind}":[{}]"#, entries.join(",")));
            }
        }
        format!(
            r#"{{"vulnerabilities":{{"found":{},"count":{},"list":[{}]}},"warnings":{{{}}}}}"#,
            !list.is_empty(),
            list.len(),
            list.join(","),
            kinds.join(",")
        )
    }

    fn clean() -> String {
        report(&[], &[])
    }

    #[track_caller]
    fn assert_has(out: &str, text: &str) {
        assert!(out.contains(text), "expected {text:?} in:\n{out}");
    }

    #[test]
    fn fails_on_a_vulnerability_the_change_adds() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&report(&["RUSTSEC-2026-0001"], &[]), "adds one");
        let (ok, out, _) = f.audit(&repo, &[]);
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=New advisory::vulnerability RUSTSEC-2026-0001",
        );
    }

    #[test]
    fn only_warns_on_what_the_baseline_already_had() {
        let f = Fixture::new();
        let repo = f.repo("r");
        let had = report(
            &["RUSTSEC-2026-0001"],
            &[("unmaintained", "old", Some("RUSTSEC-2026-0002"))],
        );
        repo.commit(&had, "base");
        repo.commit(&had, "unrelated");
        let (ok, out, _) = f.audit(&repo, &[]);
        assert!(ok, "{out}");
        assert_has(
            &out,
            "::warning title=Existing advisory::vulnerability RUSTSEC-2026-0001",
        );
        assert_has(
            &out,
            "::warning title=Existing advisory::unmaintained RUSTSEC-2026-0002",
        );
    }

    #[test]
    fn fails_on_a_warning_the_change_adds_as_deny_warnings_did() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(
            &report(&[], &[("unsound", "pkg", Some("RUSTSEC-2026-0003"))]),
            "adds one",
        );
        let (ok, out, _) = f.audit(&repo, &[]);
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=New advisory::unsound RUSTSEC-2026-0003",
        );
    }

    #[test]
    fn keys_a_yank_by_crate_and_version() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&report(&[], &[("yanked", "pkg@1.0.0", None)]), "base");
        // The same crate yanked at another version is a new finding.
        repo.commit(
            &report(&[], &[("yanked", "pkg@1.0.1", None)]),
            "moves to another yanked version",
        );
        let (ok, out, _) = f.audit(&repo, &[]);
        assert!(!ok, "{out}");
        assert_has(&out, "::error title=New advisory::yanked pkg 1.0.1");
    }

    #[test]
    fn fails_when_the_yank_check_is_lost_without_a_word() {
        // An index cargo audit cannot open is reported nowhere under --json:
        // only the canary going unreported shows it.
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(&repo, &[("FAKE_CANARY", "none")]);
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=Audit failed::cargo audit did not report libc 0.2.165 as yanked",
        );
    }

    #[test]
    fn only_warns_on_another_copy_of_an_advisory_the_baseline_had() {
        // Compared by id: another crate or version only warns, or routine
        // updates that move a copy would fail.
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&report(&["RUSTSEC-2021-0003 smallvec@1.6.0"], &[]), "base");
        repo.commit(
            &report(
                &[
                    "RUSTSEC-2021-0003 smallvec@1.6.0",
                    "RUSTSEC-2021-0003 smallvec@0.6.13",
                ],
                &[],
            ),
            "another copy",
        );
        let (ok, out, _) = f.audit(&repo, &[]);
        assert!(ok, "{out}");
        assert_has(
            &out,
            "::warning title=Existing advisory::vulnerability RUSTSEC-2021-0003",
        );
    }

    #[test]
    fn fails_unless_the_canary_reports_that_very_yank() {
        // Some other crate reported yanked proves nothing about this one.
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        for canary in ["other@1.0.0", "other@0.2.165", "libc@0.2.164"] {
            let (ok, out, _) = f.audit(&repo, &[("FAKE_CANARY", canary)]);
            assert!(!ok, "{canary}: {out}");
            assert_has(&out, "did not report libc 0.2.165 as yanked");
            assert_has(&out, "--no-yanked, or [yanked] enabled = false");
        }
    }

    #[test]
    fn passes_its_arguments_to_every_run() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, log) = f.audit_with(&repo, &[], &["--ignore", "RUSTSEC-0000-0000"]);
        assert!(ok, "{out}");
        assert_eq!(log.lines().count(), 3, "{log}");
        for call in log.lines() {
            assert!(call.ends_with("--ignore RUSTSEC-0000-0000"), "{log}");
        }
    }

    #[test]
    fn only_warns_when_the_baseline_has_a_crate_it_cannot_look_up() {
        // A crate crates.io has since deleted: failing on it would fail the
        // change that removes it, and every one after.
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(
            &repo,
            &[
                (
                    "FAKE_CARGO_STDERR",
                    "error: couldn't check if the package is yanked: not found: No such crate in crates.io index: gone",
                ),
                ("FAKE_CARGO_STDERR_FOR", "/base.lock"),
            ],
        );
        assert!(ok, "{out}");
        assert_has(
            &out,
            "::warning title=Audit baseline::cargo audit could not check every crate in the baseline's lock",
        );
    }

    #[test]
    fn fails_when_cargo_audit_could_not_check_for_yanks() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(
            &repo,
            &[(
                "FAKE_CARGO_STDERR",
                "error: couldn't check if the package is yanked: not found: No such crate in crates.io index: libc",
            )],
        );
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=Audit failed::cargo audit could not check Cargo.lock for yanked crates",
        );
    }

    #[test]
    fn audits_both_locks_and_the_canary_with_a_fresh_database() {
        // --no-fetch would confine the baseline's yank check to the index
        // entries HEAD's audit cached, so every crate the change removed
        // would fail to look up.
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, log) = f.audit(&repo, &[]);
        assert!(ok, "{out}");
        let calls: Vec<&str> = log.lines().collect();
        assert_eq!(calls.len(), 3, "{log}");
        assert!(
            calls[0].starts_with("audit --json --file Cargo.lock"),
            "{log}"
        );
        assert!(calls[1].ends_with("/canary.lock"), "{log}");
        assert!(calls[2].ends_with("/base.lock"), "{log}");
        assert!(!log.contains("--no-fetch"), "{log}");
    }

    #[test]
    fn compares_against_audit_base_not_the_parent_when_it_is_set() {
        let f = Fixture::new();
        let repo = f.repo("r");
        let green = repo.commit(&clean(), "green");
        repo.commit(&report(&["RUSTSEC-2026-0001"], &[]), "adds one");
        repo.commit(&report(&["RUSTSEC-2026-0001"], &[]), "unrelated tip");
        // Against the parent this would only warn: the multi-commit push.
        assert!(f.audit(&repo, &[]).0);
        let (ok, out, _) = f.audit(&repo, &[("AUDIT_BASE", &green)]);
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=New advisory::vulnerability RUSTSEC-2026-0001",
        );
    }

    #[test]
    fn counts_everything_as_new_with_an_empty_audit_base() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&report(&["RUSTSEC-2026-0001"], &[]), "base");
        repo.commit(&report(&["RUSTSEC-2026-0001"], &[]), "tip");
        let (ok, out, _) = f.audit(&repo, &[("AUDIT_BASE", "")]);
        assert!(!ok, "{out}");
        assert_has(&out, "every finding counts as new");
        assert_has(
            &out,
            "::error title=New advisory::vulnerability RUSTSEC-2026-0001",
        );
    }

    #[test]
    fn refuses_to_fall_back_to_the_parent_in_ci() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(&repo, &[("GITHUB_ACTIONS", "true")]);
        assert!(!ok, "{out}");
        assert_has(&out, "::error title=Audit failed::AUDIT_BASE is not set");
    }

    #[test]
    fn fails_closed_on_a_baseline_it_cannot_find() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(&repo, &[("AUDIT_BASE", "deadbeef")]);
        assert!(!ok, "{out}");
        assert_has(
            &out,
            "::error title=Audit failed::the baseline commit deadbeef is not in this clone",
        );
    }

    #[test]
    fn fails_closed_when_cargo_audit_produces_no_report() {
        let f = Fixture::new();
        let repo = f.repo("r");
        repo.commit(&clean(), "base");
        repo.commit(&clean(), "tip");
        let (ok, out, _) = f.audit(&repo, &[("FAKE_CARGO_GARBAGE", "1")]);
        assert!(!ok, "{out}");
        assert_has(&out, "produced no report");
    }
}

// ---- workflow wiring ----

/// A job's block of a workflow: from its key to the next job's.
fn job(workflow: &str, name: &str) -> String {
    let text = read(&format!(".github/workflows/{workflow}"));
    let key = format!("  {name}:");
    let mut lines = text.lines().skip_while(|line| *line != key);
    let mut job = vec![
        lines
            .next()
            .unwrap_or_else(|| panic!("{workflow} has no `{name}` job")),
    ];
    job.extend(lines.take_while(|line| {
        let indent = line.len() - line.trim_start().len();
        line.trim().is_empty() || line.trim_start().starts_with('#') || indent > 2
    }));
    job.join("\n")
}

/// The job's own keys, before its steps: `    key: value` lines.
fn job_keys(job: &str) -> Vec<String> {
    job.lines()
        .skip(1)
        .take_while(|line| *line != "    steps:")
        .filter(|line| {
            line.starts_with("    ")
                && !line.starts_with("     ")
                && !line.trim_start().starts_with('#')
        })
        .map(|line| line.trim().to_string())
        .collect()
}

/// The steps of a job block, each as its text from its `- ` to the next.
fn steps(job: &str) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    for line in job.lines() {
        if line.starts_with("      - ") {
            steps.push(String::new());
        }
        if let Some(step) = steps.last_mut()
            && !line.trim_start().starts_with('#')
        {
            // Without the `- `, so a step's first key reads like its others.
            step.push_str(line.trim().trim_start_matches("- "));
            step.push('\n');
        }
    }
    steps
}

/// Every job that runs the audit, as (workflow, job): ci.yml's `checks`, on
/// pushes and pull requests, which also carries the secret scan and the
/// workflow lint, and ci-gate.yml's `audit`, on releases.
const AUDIT_JOBS: [(&str, &str); 2] = [("ci.yml", "checks"), ("ci-gate.yml", "audit")];

#[test]
fn the_audit_job_never_skips_and_never_fails_quietly() {
    for (workflow, name) in AUDIT_JOBS {
        let job = job(workflow, name);
        for key in job_keys(&job) {
            for forbidden in ["if:", "needs:", "continue-on-error:"] {
                assert!(
                    !key.starts_with(forbidden),
                    "{workflow}'s {name} job has `{key}`"
                );
            }
        }
        for step in steps(&job)
            .iter()
            .filter(|s| s.contains("\nid: audit-baseline\n") || s.contains("\nrun: scripts/audit-"))
        {
            assert!(
                !step.contains("\nif:") && !step.contains("\ncontinue-on-error:"),
                "{workflow}: {step}"
            );
        }
    }
}

/// ci.yml's audit shares its job with the secret scan and the workflow
/// linters, to bill one minute instead of three. Sharing must not let a red
/// audit hide their findings: every step after the audit runs under
/// `!cancelled()`, and each of them is still there.
#[test]
fn the_checks_after_the_audit_run_even_when_it_fails() {
    let steps = steps(&job("ci.yml", "checks"));
    let audit = steps
        .iter()
        .position(|s| s.contains("\nrun: scripts/audit-new-advisories.sh\n"))
        .expect("ci.yml's checks job has no audit step");
    let after = &steps[audit + 1..];
    for step in after {
        assert!(
            step.contains("\nif: ${{ !cancelled() }}\n"),
            "a step after the audit in ci.yml's checks job can be hidden by it:\n{step}"
        );
    }
    for tool in [
        "\nrun: cargo machete\n",
        "uses: xiphux/workflows/gitleaks@",
        "uses: xiphux/workflows/actionlint@",
        "uses: xiphux/workflows/zizmor@",
    ] {
        assert!(
            after.iter().any(|s| s.contains(tool)),
            "ci.yml's checks job no longer runs `{tool}` after the audit"
        );
    }
}

#[test]
fn the_audit_job_reports_under_the_name_branch_protection_requires() {
    // Required by its job id: a `name:` would rename the check, and a
    // required check that never reports blocks every merge.
    for (workflow, name) in AUDIT_JOBS {
        let job = job(workflow, name);
        assert!(
            !job_keys(&job).iter().any(|key| key.starts_with("name:")),
            "{workflow}'s {name} job has a name: {job}"
        );
    }
}

#[test]
fn the_audit_compares_against_the_baseline_ci_found() {
    for (workflow, name) in AUDIT_JOBS {
        let steps = steps(&job(workflow, name));
        let baseline = steps
            .iter()
            .position(|s| s.contains("\nid: audit-baseline\n"))
            .unwrap_or_else(|| panic!("{workflow}: no audit-baseline step"));
        let audit = steps
            .iter()
            .position(|s| s.contains("\nrun: scripts/audit-new-advisories.sh\n"))
            .unwrap_or_else(|| panic!("{workflow}: no audit step"));
        assert!(
            baseline < audit,
            "{workflow}: the baseline must be found before the audit runs"
        );

        assert!(
            steps[audit].contains("\nAUDIT_BASE: ${{ steps.audit-baseline.outputs.sha }}\n"),
            "{workflow}: the audit must be handed the baseline: {}",
            steps[audit]
        );
    }
}

// ---- the gate ----

/// The checks skip only on `gate`'s word, so a job with a condition of its
/// own could leave them out of a merge, or of a release, with nothing red.
#[test]
fn every_other_job_skips_only_when_the_checks_already_passed() {
    const UNLESS_PASSED: &str = "if: ${{ !cancelled() && needs.gate.outputs.passed != 'true' }}";

    for (workflow, expected) in [
        ("ci.yml", vec!["test", "test-result", "coverage"]),
        ("ci-gate.yml", vec!["ci-gate"]),
    ] {
        let text = read(&format!(".github/workflows/{workflow}"));
        let names: Vec<&str> = text
            .lines()
            .skip_while(|line| *line != "jobs:")
            .skip(1)
            .filter(|line| line.starts_with("  ") && !line[2..].starts_with([' ', '#']))
            .map(|line| line.trim().trim_end_matches(':'))
            .filter(|name| *name != "gate" && !AUDIT_JOBS.contains(&(workflow, *name)))
            .collect();
        assert_eq!(names, expected, "the jobs of {workflow}");

        for name in names {
            let keys = job_keys(&job(workflow, name));
            assert!(
                keys.iter().any(|key| key == UNLESS_PASSED),
                "{workflow}'s {name} job skips for another reason: {keys:?}"
            );
            assert!(
                !keys.iter().any(|key| key.starts_with("continue-on-error:")),
                "{workflow}'s {name} job can fail without failing the run"
            );
        }
    }
}

#[test]
fn the_gate_asks_about_ci_yml_and_lets_the_checks_run_when_it_breaks() {
    for workflow in ["ci.yml", "ci-gate.yml"] {
        let gate = job(workflow, "gate");
        for line in [
            "    continue-on-error: true",
            "      actions: read",
            "      passed: ${{ steps.earlier.outputs.passed }}",
            "          workflows: ci.yml",
        ] {
            assert!(
                gate.lines().any(|l| l == line),
                "{workflow}'s gate has no `{line}`"
            );
        }
        assert!(gate.contains("uses: xiphux/workflows/earlier-pass@"));
    }

    // Were it to skip along with `ci-gate`, the release would skip its builds.
    assert!(
        !job_keys(&job("ci-gate.yml", "gate"))
            .iter()
            .any(|key| key.starts_with("if:"))
    );
}

/// A pull request to another branch is tested together with that branch, and
/// nothing records which one a run was for.
#[test]
fn ci_runs_only_on_pull_requests_to_main() {
    let text = read(".github/workflows/ci.yml");
    // By line, since a checkout on Windows ends them with CRLF.
    let filter = text
        .lines()
        .skip_while(|line| *line != "  pull_request:")
        .nth(1);
    assert_eq!(filter, Some("    branches: [main]"));
}

// ---- the release ----

/// Nothing else stops a tag on a commit that was never on main, and
/// release.yml is dist's to generate, so the check lives in the audit job.
#[test]
fn a_release_has_to_be_on_main() {
    let steps = steps(&job("ci-gate.yml", "audit"));
    let step = steps
        .iter()
        .find(|s| {
            s.contains("\nif ! git merge-base --is-ancestor \"$GITHUB_SHA\" origin/main; then\n")
        })
        .expect("ci-gate.yml's audit job does not check that the tag is on main");
    assert!(
        step.contains("\nif: startsWith(github.ref, 'refs/tags/')\n"),
        "the check must run on every tag: {step}"
    );
    assert!(
        step.contains("\nexit 1\n") && !step.contains("\ncontinue-on-error:"),
        "the check must fail the job: {step}"
    );
}
