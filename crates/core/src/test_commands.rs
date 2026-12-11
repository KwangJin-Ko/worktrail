//! Test-command detection and summary-line extraction (design 7.2).
//!
//! A Bash tool result carries no exit code, so success is judged from the test runner's own
//! summary line; when a test command printed no recognisable summary the status is
//! `unknown`. The result is what the tool printed, not independent proof.
//!
//! Everything here is plain string scanning: no regex is compiled on the hook path.

use crate::model::TestResult;
use crate::text::truncate_chars;

const SUMMARY_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner {
    Cargo,
    Nextest,
    Pytest,
    Unittest,
    Jest,
    Vitest,
    Mocha,
    Playwright,
    Go,
    Dotnet,
    Maven,
    Gradle,
    Ctest,
    Rspec,
    Phpunit,
    Deno,
    Bun,
    NodeTest,
    /// A package script or build target named "test" (`npm test`, `make test`, ...): the
    /// real runner is whatever the script starts.
    Script,
}

// ---------------------------------------------------------------------------------------
// Command detection
// ---------------------------------------------------------------------------------------

/// Split a shell command into simple commands (on unquoted `&&`, `||`, `;`, `|`, `&`,
/// newlines and parentheses), each as a list of words with quotes removed.
fn segments(cmd: &str) -> Vec<Vec<String>> {
    #[derive(Default)]
    struct Split {
        out: Vec<Vec<String>>,
        words: Vec<String>,
        cur: String,
        in_word: bool,
    }
    impl Split {
        fn push(&mut self, c: char) {
            self.cur.push(c);
            self.in_word = true;
        }
        fn end_word(&mut self) {
            if self.in_word {
                self.words.push(std::mem::take(&mut self.cur));
                self.in_word = false;
            }
        }
        fn end_segment(&mut self) {
            self.end_word();
            if !self.words.is_empty() {
                self.out.push(std::mem::take(&mut self.words));
            }
        }
    }
    let mut s = Split::default();
    let mut quote: Option<char> = None;
    let mut chars = cmd.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() {
                        s.push(n);
                    }
                } else {
                    s.push(c);
                }
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    // An empty quoted string is still a word.
                    s.in_word = true;
                }
                '\\' => {
                    if let Some(n) = chars.next()
                        && n != '\n'
                    {
                        s.push(n);
                    }
                }
                ' ' | '\t' => s.end_word(),
                '\n' | ';' | '|' | '&' | '(' | ')' => s.end_segment(),
                _ => s.push(c),
            },
        }
    }
    s.end_segment();
    s.out
}

fn is_env_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

fn base(word: &str) -> &str {
    let w = word.rsplit(['/', '\\']).next().unwrap_or(word);
    w.strip_suffix(".exe").or_else(|| w.strip_suffix(".cmd")).unwrap_or(w)
}

/// Drop leading environment assignments and wrapper commands (`sudo`, `time`, `npx`,
/// `uv run`, ...), so the first word is the program that matters.
fn strip_wrappers(mut words: &[String]) -> &[String] {
    loop {
        let Some(first) = words.first() else {
            return words;
        };
        if is_env_assignment(first) {
            words = &words[1..];
            continue;
        }
        let second = words.get(1).map(String::as_str);
        let skip = match (base(first), second) {
            ("sudo" | "time" | "nice" | "env" | "command" | "exec" | "xvfb-run" | "npx" | "pnpx" | "bunx" | "cross-env" | "dotenvx", _) => {
                1
            }
            ("timeout", Some(_)) => 2,
            ("uv" | "poetry" | "pipenv" | "pdm" | "hatch" | "rye" | "dotenv", Some("run")) => 2,
            ("bundle" | "pnpm" | "yarn", Some("exec" | "dlx")) => 2,
            _ => 0,
        };
        if skip == 0 {
            return words;
        }
        words = &words[skip.min(words.len())..];
        // Options of the wrapper itself (`npx --yes vitest`, `env -u X cmd`).
        while let Some(w) = words.first() {
            if w.starts_with('-') && w != "--" {
                words = &words[1..];
            } else {
                break;
            }
        }
        if words.first().map(String::as_str) == Some("--") {
            words = &words[1..];
        }
    }
}

/// First argument that is not an option. `value_opts` lists options whose value is a
/// separate word (`npm --prefix web test`).
fn first_arg<'a>(args: &'a [String], value_opts: &[&str]) -> Option<(&'a str, &'a [String])> {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a.starts_with('-') {
            i += if value_opts.contains(&a) && !a.contains('=') { 2 } else { 1 };
            continue;
        }
        return Some((a, &args[i + 1..]));
    }
    None
}

fn is_test_script_name(name: &str) -> bool {
    name == "test" || name == "tests" || name.starts_with("test:") || name.starts_with("test-") || name.starts_with("test_")
}

fn detect_words(words: &[String]) -> Option<Runner> {
    let words = strip_wrappers(words);
    let (prog, args) = words.split_first()?;
    let prog = base(prog);
    let arg_is = |value: &str| args.iter().any(|a| a == value);
    match prog {
        "cargo" => {
            let args = if args.first().is_some_and(|a| a.starts_with('+')) {
                &args[1..]
            } else {
                args
            };
            let (sub, rest) = first_arg(args, &["--manifest-path", "--config", "-Z", "--color"])?;
            match sub {
                "test" | "t" => Some(Runner::Cargo),
                "nextest" => first_arg(rest, &[])
                    .filter(|(s, _)| *s == "run" || *s == "r")
                    .map(|_| Runner::Nextest),
                _ => None,
            }
        }
        "pytest" | "py.test" => Some(Runner::Pytest),
        "tox" | "nox" => Some(Runner::Pytest),
        p if p == "py" || p.starts_with("python") => {
            if let Some(i) = args.iter().position(|a| a == "-m") {
                match args.get(i + 1).map(String::as_str) {
                    Some("pytest") => Some(Runner::Pytest),
                    Some("unittest") => Some(Runner::Unittest),
                    _ => None,
                }
            } else if args.first().is_some_and(|a| base(a) == "manage.py") && args.get(1).is_some_and(|a| a == "test") {
                Some(Runner::Unittest)
            } else {
                None
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            let (sub, rest) = first_arg(args, &["--prefix", "-C", "--dir", "--filter", "-F", "-w", "--workspace", "--cwd"])?;
            match sub {
                "test" | "t" | "tst" => Some(if prog == "bun" { Runner::Bun } else { Runner::Script }),
                "run" | "run-script" => first_arg(rest, &[]).filter(|(s, _)| is_test_script_name(s)).map(|_| Runner::Script),
                "vitest" => Some(Runner::Vitest),
                "jest" => Some(Runner::Jest),
                "mocha" => Some(Runner::Mocha),
                "playwright" => first_arg(rest, &[]).filter(|(s, _)| *s == "test").map(|_| Runner::Playwright),
                s if prog != "npm" && is_test_script_name(s) => Some(Runner::Script),
                _ => None,
            }
        }
        "vitest" => Some(Runner::Vitest),
        "jest" => Some(Runner::Jest),
        "mocha" => Some(Runner::Mocha),
        "playwright" => arg_is("test").then_some(Runner::Playwright),
        "node" => arg_is("--test").then_some(Runner::NodeTest),
        "deno" => (args.first().map(String::as_str) == Some("test")).then_some(Runner::Deno),
        "go" => (first_arg(args, &["-C"])?.0 == "test").then_some(Runner::Go),
        "gotestsum" => Some(Runner::Go),
        "dotnet" => (args.first().map(String::as_str) == Some("test")).then_some(Runner::Dotnet),
        "mvn" | "mvnw" => args
            .iter()
            .any(|a| matches!(a.as_str(), "test" | "verify" | "integration-test"))
            .then_some(Runner::Maven),
        "gradle" | "gradlew" => args
            .iter()
            .any(|a| a == "test" || a == "check" || a.ends_with(":test") || a.ends_with(":check"))
            .then_some(Runner::Gradle),
        "ctest" => Some(Runner::Ctest),
        "rspec" => Some(Runner::Rspec),
        "phpunit" | "pest" => Some(Runner::Phpunit),
        "make" | "gmake" | "just" | "task" | "rake" | "rails" | "mix" | "swift" | "flutter" | "dart" | "zig" => args
            .iter()
            .filter(|a| !a.starts_with('-'))
            .any(|a| matches!(a.as_str(), "test" | "tests" | "check" | "unittest") || a.starts_with("test-") || a.starts_with("test:"))
            .then_some(Runner::Script),
        _ => None,
    }
}

/// The test runner a shell command starts, if any part of it is a test command.
pub fn detect(cmd: &str) -> Option<Runner> {
    segments(cmd).iter().find_map(|words| detect_words(words))
}

pub fn is_test_command(cmd: &str) -> bool {
    detect(cmd).is_some()
}

// ---------------------------------------------------------------------------------------
// Summary extraction
// ---------------------------------------------------------------------------------------

/// Remove ANSI escape sequences (colours) from terminal output.
pub fn strip_ansi(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\u{1b}') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for n in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: ends with BEL or ESC \.
                chars.next();
                while let Some(n) = chars.next() {
                    if n == '\u{7}' {
                        break;
                    }
                    if n == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    std::borrow::Cow::Owned(out)
}

/// The number written directly before `keyword` (`"12 passed"` -> 12 for `" passed"`).
fn num_before(line: &str, keyword: &str) -> Option<u64> {
    let mut search = 0;
    while let Some(pos) = line[search..].find(keyword) {
        let at = search + pos;
        let digits: String = line[..at].chars().rev().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            return digits.chars().rev().collect::<String>().parse().ok();
        }
        search = at + keyword.len();
    }
    None
}

/// The number written directly after `keyword` (`"Failures: 2"` -> 2 for `"Failures:"`).
fn num_after(line: &str, keyword: &str) -> Option<u64> {
    let at = line.find(keyword)? + keyword.len();
    let digits: String = line[at..].trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn starts_with_count(line: &str, word: &str) -> Option<u64> {
    let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = line[digits.len()..].strip_prefix(' ')?;
    let after = rest.strip_prefix(word)?;
    (after.is_empty() || after.starts_with([' ', '(', ',', '.']))
        .then(|| digits.parse().ok())
        .flatten()
}

fn result(failed: bool, summary: impl AsRef<str>) -> TestResult {
    TestResult {
        status: if failed { "failed" } else { "passed" }.to_string(),
        summary: Some(truncate_chars(summary.as_ref().trim(), SUMMARY_MAX).into_owned()),
    }
}

fn unknown() -> TestResult {
    TestResult {
        status: "unknown".to_string(),
        summary: None,
    }
}

/// `cargo test` prints one `test result:` line per test binary; add them up.
fn cargo_summary(lines: &[&str]) -> Option<TestResult> {
    let (mut suites, mut passed, mut failed, mut ignored, mut any_failed) = (0u64, 0u64, 0u64, 0u64, false);
    for l in lines {
        let Some(rest) = l.strip_prefix("test result: ") else {
            continue;
        };
        suites += 1;
        any_failed |= rest.starts_with("FAILED");
        passed += num_before(rest, " passed").unwrap_or(0);
        failed += num_before(rest, " failed").unwrap_or(0);
        ignored += num_before(rest, " ignored").unwrap_or(0);
    }
    if suites == 0 {
        return None;
    }
    let is_failed = any_failed || failed > 0;
    let mut text = format!(
        "test result: {}. {passed} passed; {failed} failed",
        if is_failed { "FAILED" } else { "ok" }
    );
    if ignored > 0 {
        text.push_str(&format!("; {ignored} ignored"));
    }
    if suites > 1 {
        text.push_str(&format!(" ({suites} suites)"));
    }
    Some(result(is_failed, text))
}

fn go_summary(lines: &[&str]) -> Option<TestResult> {
    let (mut ok, mut fail) = (0u64, 0u64);
    for l in lines {
        if l.starts_with("ok  \t") || l.starts_with("ok \t") || l.starts_with("ok\t") {
            ok += 1;
        } else if l.starts_with("FAIL\t") || l.starts_with("FAIL ") && l.len() > 5 {
            fail += 1;
        }
    }
    let bare_fail = lines.iter().any(|l| *l == "FAIL" || l.starts_with("--- FAIL"));
    let bare_pass = lines.contains(&"PASS");
    if ok == 0 && fail == 0 {
        return match (bare_fail, bare_pass) {
            (true, _) => Some(result(true, "FAIL")),
            (false, true) => Some(result(false, "PASS")),
            _ => None,
        };
    }
    let failed = fail > 0 || bare_fail;
    Some(result(failed, format!("go test: ok {ok}, FAIL {fail} (packages)")))
}

/// Recognise one summary line of the common runners.
fn line_summary(l: &str, lines: &[&str]) -> Option<TestResult> {
    let t = l.trim();
    if t.is_empty() {
        return None;
    }
    // cargo-nextest: "Summary [   0.5s] 12 tests run: 12 passed, 0 skipped"
    if t.starts_with("Summary [") && (t.contains("tests run:") || t.contains("test run:")) {
        let failed = num_before(t, " failed").unwrap_or(0) > 0 || num_before(t, " timed out").unwrap_or(0) > 0;
        return Some(result(failed, t));
    }
    // pytest: "===== 5 passed, 1 warning in 0.12s =====" or "5 passed in 0.12s" (-q)
    {
        let inner = t.trim_matches('=').trim();
        let framed = inner.len() != t.len();
        let has_counts = [" passed", " failed", " error", " errors", " skipped", " xfailed", " deselected"]
            .iter()
            .any(|k| num_before(inner, k).is_some());
        if has_counts && inner.contains(" in ") && (framed || inner.starts_with(|c: char| c.is_ascii_digit())) {
            let failed = num_before(inner, " failed").unwrap_or(0) > 0 || num_before(inner, " error").unwrap_or(0) > 0;
            return Some(result(failed, inner));
        }
        if framed && inner.starts_with("no tests ran") {
            return Some(TestResult {
                status: "unknown".into(),
                summary: Some(inner.to_string()),
            });
        }
    }
    // jest: "Tests:       1 failed, 5 passed, 6 total"
    if t.starts_with("Tests:") && t.contains(" total") {
        let failed = num_before(t, " failed").unwrap_or(0) > 0;
        return Some(result(failed, squeeze(t)));
    }
    // vitest: " Tests  1 failed | 4 passed (5)"
    if let Some(rest) = t.strip_prefix("Tests ")
        && (rest.contains("passed") || rest.contains("failed"))
        && !t.starts_with("Tests:")
    {
        let failed = num_before(t, " failed").unwrap_or(0) > 0;
        return Some(result(failed, squeeze(t)));
    }
    // mocha: "5 passing (12ms)" + optional "1 failing"
    if starts_with_count(t, "passing").is_some() || starts_with_count(t, "failing").is_some() {
        let count = |word: &str| lines.iter().find_map(|x| starts_with_count(x.trim(), word)).unwrap_or(0);
        let (passing, failing) = (count("passing"), count("failing"));
        return Some(result(failing > 0, format!("{passing} passing, {failing} failing")));
    }
    // dotnet: "Passed!  - Failed: 0, Passed: 5, Skipped: 0, Total: 5" / "Test summary: total: 5, failed: 0, ..."
    if t.contains("Failed:") && t.contains("Passed:") && t.contains("Total:") {
        return Some(result(num_after(t, "Failed:").unwrap_or(0) > 0, squeeze(t)));
    }
    if t.starts_with("Test summary:") && t.contains("failed:") {
        return Some(result(num_after(t, "failed:").unwrap_or(0) > 0, t));
    }
    // maven surefire: "Tests run: 5, Failures: 0, Errors: 0, Skipped: 0"
    if let Some(at) = t.find("Tests run:")
        && t.contains("Failures:")
    {
        let s = &t[at..];
        let failed = num_after(s, "Failures:").unwrap_or(0) > 0 || num_after(s, "Errors:").unwrap_or(0) > 0;
        return Some(result(failed, s));
    }
    // gradle: "5 tests completed, 1 failed"
    if t.contains(" tests completed") {
        return Some(result(num_before(t, " failed").unwrap_or(0) > 0, t));
    }
    // unittest: "Ran 5 tests in 0.001s" followed by "OK" or "FAILED (failures=1)"
    if t.starts_with("Ran ") && t.contains(" test") && t.contains(" in ") {
        let verdict = lines
            .iter()
            .map(|x| x.trim())
            .find(|x| *x == "OK" || x.starts_with("OK (") || x.starts_with("FAILED"));
        return Some(match verdict {
            Some(v) => result(v.starts_with("FAILED"), format!("{t} - {v}")),
            None => TestResult {
                status: "unknown".into(),
                summary: Some(t.to_string()),
            },
        });
    }
    // playwright: "5 passed (3.2s)", with "1 failed" on its own line
    if starts_with_count(t, "passed").is_some() && t.contains('(') {
        let failed = lines.iter().find_map(|x| starts_with_count(x.trim(), "failed")).unwrap_or(0);
        let text = if failed > 0 {
            format!("{failed} failed, {t}")
        } else {
            t.to_string()
        };
        return Some(result(failed > 0, text));
    }
    // rspec: "5 examples, 0 failures"
    if t.contains(" example") && t.contains(" failure") && t.starts_with(|c: char| c.is_ascii_digit()) {
        return Some(result(num_before(t, " failure").unwrap_or(0) > 0, t));
    }
    // phpunit: "OK (5 tests, 10 assertions)" / "Tests: 5, Assertions: 10, Failures: 1."
    if t.starts_with("OK (") && t.contains(" test") {
        return Some(result(false, t));
    }
    if t.starts_with("Tests: ") && t.contains("Assertions:") {
        let failed = num_after(t, "Failures:").unwrap_or(0) > 0 || num_after(t, "Errors:").unwrap_or(0) > 0;
        return Some(result(failed, t));
    }
    // ctest: "100% tests passed, 0 tests failed out of 5"
    if t.contains("% tests passed") {
        return Some(result(num_before(t, " tests failed").unwrap_or(0) > 0, t));
    }
    // deno: "ok | 5 passed | 0 failed (12ms)" / "FAILED | 4 passed | 1 failed"
    if (t.starts_with("ok | ") || t.starts_with("FAILED | ")) && t.contains(" passed") {
        return Some(result(t.starts_with("FAILED") || num_before(t, " failed").unwrap_or(0) > 0, t));
    }
    // bun: " 5 pass" / " 1 fail"
    if let Some(pass) = starts_with_count(t, "pass") {
        let fail = lines.iter().find_map(|x| starts_with_count(x.trim(), "fail")).unwrap_or(0);
        return Some(result(fail > 0, format!("{pass} pass, {fail} fail")));
    }
    // node --test: "# pass 5" / "# fail 1" (TAP) or "ℹ pass 5"
    for prefix in ["# pass ", "ℹ pass "] {
        if let Some(n) = t.strip_prefix(prefix).and_then(|x| x.trim().parse::<u64>().ok()) {
            let fail = lines
                .iter()
                .find_map(|x| {
                    let x = x.trim();
                    x.strip_prefix("# fail ")
                        .or_else(|| x.strip_prefix("ℹ fail "))
                        .and_then(|v| v.trim().parse::<u64>().ok())
                })
                .unwrap_or(0);
            return Some(result(fail > 0, format!("pass {n}, fail {fail}")));
        }
    }
    // gradle verdict, the weakest signal.
    if t.starts_with("BUILD SUCCESSFUL") {
        return Some(result(false, t));
    }
    if t.starts_with("BUILD FAILED") {
        return Some(result(true, t));
    }
    None
}

/// Collapse runs of spaces (jest and vitest pad their summary lines).
fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Find the test summary in the output of a test command.
pub fn summarize(runner: Option<Runner>, output: &str) -> TestResult {
    let clean = strip_ansi(output);
    let lines: Vec<&str> = clean.lines().map(|l| l.trim_end()).collect();
    if let Some(r) = cargo_summary(&lines) {
        return r;
    }
    // Scan from the end: the final summary comes last.
    if let Some(r) = lines.iter().rev().find_map(|l| line_summary(l, &lines)) {
        return r;
    }
    // Go prints no single summary line; only trust its markers for commands that can be Go.
    if matches!(runner, Some(Runner::Go) | Some(Runner::Script) | None)
        && let Some(r) = go_summary(&lines)
    {
        return r;
    }
    unknown()
}

/// Detect and summarise in one step: `None` when `cmd` is not a test command.
pub fn test_result(cmd: &str, output: &str) -> Option<TestResult> {
    detect(cmd).map(|runner| summarize(Some(runner), output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_test_commands() {
        let yes = [
            ("cargo test", Runner::Cargo),
            ("cargo test -p workspace-core --lib fold", Runner::Cargo),
            ("cargo +nightly test --workspace", Runner::Cargo),
            ("cd crates/server && cargo t", Runner::Cargo),
            ("RUST_BACKTRACE=1 cargo test 2>&1 | tail -20", Runner::Cargo),
            ("cargo nextest run", Runner::Nextest),
            ("pytest -q tests/", Runner::Pytest),
            ("python -m pytest -x", Runner::Pytest),
            ("uv run pytest", Runner::Pytest),
            (".venv/bin/python3 -m unittest discover", Runner::Unittest),
            ("python manage.py test accounts", Runner::Unittest),
            ("npm test", Runner::Script),
            ("npm run test:unit -- --watch=false", Runner::Script),
            ("npm --prefix web test", Runner::Script),
            ("pnpm -C web test", Runner::Script),
            ("yarn test", Runner::Script),
            ("bun test", Runner::Bun),
            ("npx vitest run", Runner::Vitest),
            ("pnpm vitest run src/", Runner::Vitest),
            ("./node_modules/.bin/jest --ci", Runner::Jest),
            ("npx playwright test", Runner::Playwright),
            ("node --test", Runner::NodeTest),
            ("go test ./...", Runner::Go),
            ("go test -v -run TestLogin ./auth", Runner::Go),
            ("dotnet test", Runner::Dotnet),
            ("./mvnw -q test", Runner::Maven),
            ("./gradlew :app:test", Runner::Gradle),
            ("ctest --output-on-failure", Runner::Ctest),
            ("bundle exec rspec", Runner::Rspec),
            ("vendor/bin/phpunit", Runner::Phpunit),
            ("make test", Runner::Script),
            ("deno test", Runner::Deno),
            ("timeout 120 cargo test", Runner::Cargo),
            ("(cd web && npm test)", Runner::Script),
        ];
        for (cmd, runner) in yes {
            assert_eq!(detect(cmd), Some(runner), "{cmd}");
        }
    }

    #[test]
    fn does_not_flag_other_commands() {
        let no = [
            "cargo build",
            "cargo clippy --all-targets",
            "cargo nextest list",
            "npm install",
            "npm run build",
            "npm run dev",
            "go build ./...",
            "git commit -m \"fix; cargo test passes\"",
            "echo 'npm test'",
            "grep -rn \"pytest\" docs/",
            "cat tests/test_auth.py",
            "ls test",
            "python script.py",
            "make build",
            "node server.js",
            "dotnet build",
            "",
        ];
        for cmd in no {
            assert_eq!(detect(cmd), None, "{cmd}");
        }
    }

    #[test]
    fn cargo_results_are_added_up() {
        let out = "running 3 tests\n...\ntest result: ok. 51 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.21s\n\n\
                   running 13 tests\ntest result: ok. 13 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.02s\n";
        let r = test_result("cargo test --workspace", out).unwrap();
        assert_eq!(r.status, "passed");
        assert_eq!(
            r.summary.as_deref(),
            Some("test result: ok. 64 passed; 0 failed; 1 ignored (2 suites)")
        );

        let out = "test auth::locks ... FAILED\n\nfailures:\n    auth::locks\n\ntest result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n";
        let r = test_result("cargo test | tail -5", out).unwrap();
        assert_eq!(r.status, "failed");
        assert_eq!(r.summary.as_deref(), Some("test result: FAILED. 4 passed; 1 failed"));
    }

    #[test]
    fn summary_lines_of_other_runners() {
        let cases: [(&str, &str, &str, &str); 17] = [
            (
                "pytest",
                "collected 5 items\n\n===================== 5 passed, 1 warning in 0.12s =====================\n",
                "passed",
                "5 passed, 1 warning in 0.12s",
            ),
            (
                "pytest",
                "FAILED tests/test_a.py::test_x - assert 1 == 2\n========== 1 failed, 4 passed in 0.30s ==========\n",
                "failed",
                "1 failed, 4 passed in 0.30s",
            ),
            ("pytest -q", "..... \n5 passed in 0.05s\n", "passed", "5 passed in 0.05s"),
            (
                "npx jest",
                "Test Suites: 2 passed, 2 total\nTests:       1 failed, 5 passed, 6 total\nSnapshots:   0 total\nTime:        1.2 s\n",
                "failed",
                "Tests: 1 failed, 5 passed, 6 total",
            ),
            (
                "npx vitest run",
                " \u{1b}[32m✓\u{1b}[39m src/a.test.ts (3)\n\n Test Files  1 passed (1)\n      Tests  3 passed (3)\n   Start at  10:00:00\n",
                "passed",
                "Tests 3 passed (3)",
            ),
            (
                "npm test",
                " Test Files  1 failed | 1 passed (2)\n      Tests  1 failed | 4 passed (5)\n",
                "failed",
                "Tests 1 failed | 4 passed (5)",
            ),
            ("npx mocha", "  5 passing (12ms)\n  1 failing\n", "failed", "5 passing, 1 failing"),
            (
                "go test ./...",
                "ok  \texample.com/a\t0.012s\nok  \texample.com/b\t0.003s\n",
                "passed",
                "go test: ok 2, FAIL 0 (packages)",
            ),
            (
                "go test ./...",
                "--- FAIL: TestLogin (0.00s)\nFAIL\nFAIL\texample.com/a\t0.012s\nok  \texample.com/b\t0.003s\nFAIL\n",
                "failed",
                "go test: ok 1, FAIL 1 (packages)",
            ),
            (
                "dotnet test",
                "Passed!  - Failed:     0, Passed:     5, Skipped:     0, Total:     5, Duration: 12 ms\n",
                "passed",
                "Passed! - Failed: 0, Passed: 5, Skipped: 0, Total: 5, Duration: 12 ms",
            ),
            (
                "./mvnw test",
                "[INFO] Tests run: 5, Failures: 1, Errors: 0, Skipped: 0\n[INFO] BUILD FAILURE\n",
                "failed",
                "Tests run: 5, Failures: 1, Errors: 0, Skipped: 0",
            ),
            (
                "python -m unittest",
                "......\n----------------------------------------------------------------------\nRan 6 tests in 0.001s\n\nOK\n",
                "passed",
                "Ran 6 tests in 0.001s - OK",
            ),
            (
                "npx playwright test",
                "  1 failed\n    [chromium] › login.spec.ts:3:1 › logs in\n  4 passed (3.2s)\n",
                "failed",
                "1 failed, 4 passed (3.2s)",
            ),
            (
                "bundle exec rspec",
                "Finished in 0.1 seconds\n5 examples, 0 failures\n",
                "passed",
                "5 examples, 0 failures",
            ),
            (
                "ctest",
                "100% tests passed, 0 tests failed out of 5\n",
                "passed",
                "100% tests passed, 0 tests failed out of 5",
            ),
            (
                "bun test",
                " 5 pass\n 0 fail\n 12 expect() calls\nRan 5 tests across 1 files. [20.00ms]\n",
                "passed",
                "5 pass, 0 fail",
            ),
            (
                "cargo nextest run",
                "     Summary [   0.512s] 12 tests run: 11 passed, 1 failed, 0 skipped\n",
                "failed",
                "Summary [   0.512s] 12 tests run: 11 passed, 1 failed, 0 skipped",
            ),
        ];
        for (cmd, out, status, summary) in cases {
            let r = test_result(cmd, out).unwrap_or_else(|| panic!("{cmd} is a test command"));
            assert_eq!(r.status, status, "{cmd}: {out}");
            assert_eq!(r.summary.as_deref(), Some(summary), "{cmd}");
        }
    }

    #[test]
    fn no_summary_means_unknown_and_non_tests_mean_none() {
        let r = test_result("cargo test", "   Compiling workspace-server v0.1.0\n").unwrap();
        assert_eq!(r.status, "unknown");
        assert_eq!(r.summary, None);
        assert!(test_result("cargo build", "test result: ok. 1 passed; 0 failed").is_none());
        // A long summary is cut.
        let long = format!("===== {} 5 passed in 1s =====", "x".repeat(400));
        assert!(test_result("pytest", &long).unwrap().summary.unwrap().chars().count() <= SUMMARY_MAX + 1);
    }

    #[test]
    fn ansi_is_stripped() {
        assert_eq!(strip_ansi("\u{1b}[1m\u{1b}[32mok\u{1b}[0m done"), "ok done");
        assert_eq!(strip_ansi("plain"), "plain");
    }
}
