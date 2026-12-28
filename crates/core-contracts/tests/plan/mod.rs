//! Reads PLAN.md by the rules of its "Verification Conventions", apart from `scripts/plan.py`, so that the two check each other.

use std::collections::{BTreeMap, BTreeSet};

/// The module that holds the tests of `T-002`, which names its own command.
pub const LICENCE_MODULE: &str = "test_check_licences";

/// One test with what its text asserts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanTest {
    pub name: String,
    pub claims: Vec<String>,
    /// The words between the names and the colon, which limit where the test applies.
    pub place: String,
    pub clauses: Vec<String>,
    pub faults: Vec<String>,
}

/// One row of a suite table, for one suite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSuite {
    pub name: String,
    pub command: String,
    pub environments: String,
}

/// One task section.
#[derive(Debug, Clone, Default)]
pub struct PlanTask {
    pub implements: BTreeSet<String>,
    pub suites: Vec<PlanSuite>,
    pub tests: Vec<PlanTest>,
}

/// Splits `text` after each `end` that a space or the end of the text follows, outside brackets and backticks.
pub fn pieces(text: &str, end: char) -> Vec<&str> {
    let mut found = Vec::new();
    let (mut start, mut depth, mut code) = (0, 0, false);
    for (index, character) in text.char_indices() {
        let next = index + character.len_utf8();
        match character {
            '`' => code = !code,
            _ if code => {}
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ if character == end
                && depth == 0
                && (text[next..].is_empty() || text[next..].starts_with(' ')) =>
            {
                found.push(text[start..next].trim());
                start = next;
            }
            _ => {}
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        found.push(rest);
    }
    found
}

/// Every text between two backticks.
pub fn quoted(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// The claim at the start of `text` and what follows it.
fn claim(text: &str) -> Option<(&str, &str)> {
    let digits = text.strip_prefix("A-")?;
    let length = digits.bytes().take_while(u8::is_ascii_digit).count();
    (length == 3).then(|| text.split_at(5))
}

/// The quoted test name at the start of `text` and what follows it.
fn test_name(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.strip_prefix('`')?.split_once('`')?;
    let word = |part: &str| {
        let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        !part.is_empty() && part.bytes().all(allowed)
    };
    let known = match name.split_once("::") {
        Some((suite, test)) => word(suite) && word(test),
        None => name.starts_with("test_") && word(name),
    };
    known.then_some((name, rest))
}

/// What follows a separator between two names or claims.
fn separated(text: &str) -> Option<&str> {
    [", and ", ", ", " and "]
        .iter()
        .find_map(|separator| text.strip_prefix(separator))
}

/// Test names, each with the claims that it establishes.
type Named = Vec<(String, Vec<String>)>;

/// The tests that open `sentence`, each with its claims, and the text after them.
fn definition<'a>(
    sentence: &'a str,
    inherited: &[String],
) -> Option<(Named, Vec<String>, &'a str)> {
    let mut rest = sentence;
    for heading in ["Further tests: ", "A further test, "] {
        rest = rest.strip_prefix(heading).unwrap_or(rest);
    }
    let mut leading = Vec::new();
    while let Some((found, after)) = claim(rest) {
        leading.push(found.to_owned());
        rest = separated(after).unwrap_or(after).trim_start();
    }
    if leading.is_empty() {
        leading = inherited.to_vec();
    }
    let (first, mut rest) = test_name(rest)?;
    let mut own = leading.clone();
    let mut names = vec![(first.to_owned(), own.clone())];
    while let Some(after) = separated(rest) {
        let mut after = after;
        if let Some((found, later)) = claim(after) {
            own = vec![found.to_owned()];
            after = later.trim_start();
        }
        let Some((name, later)) = test_name(after) else {
            break;
        };
        names.push((name.to_owned(), own.clone()));
        rest = later;
    }
    Some((names, leading, rest))
}

/// The clauses and the written faults of a test's sentences.
fn clauses_and_faults(sentences: &[&str]) -> (Vec<String>, Vec<String>) {
    let (mut clauses, mut faults) = (Vec::new(), Vec::new());
    for sentence in sentences {
        let (text, into) = match sentence.strip_prefix("Fault:") {
            Some(fault) => (fault, &mut faults),
            None => (*sentence, &mut clauses),
        };
        let parts = pieces(text, ';').into_iter();
        into.extend(parts.map(|part| part.trim_end_matches(['.', ';']).trim().to_owned()));
    }
    (clauses, faults)
}

/// The tests that one list item or paragraph defines.
fn item_tests(text: &str) -> Vec<PlanTest> {
    let mut tests = Vec::new();
    let mut claims = Vec::new();
    let mut open: Option<(Named, &str, Vec<&str>)> = None;
    let mut close = |open: Option<(Named, &str, Vec<&str>)>| {
        let Some((names, place, sentences)) = open else {
            return;
        };
        let (clauses, faults) = clauses_and_faults(&sentences);
        for (name, claims) in names {
            let stated = match name.split("::").next() {
                Some("purity") => "proves that those crates pass every purity rule",
                Some("targets") => "proves that they compile for every target",
                _ => "",
            };
            let own = if clauses.is_empty() {
                vec![stated.to_owned()]
            } else {
                clauses.clone()
            };
            let name = if name.contains("::") {
                name
            } else {
                format!("{LICENCE_MODULE}::{name}")
            };
            tests.push(PlanTest {
                name,
                claims,
                place: place.to_owned(),
                clauses: own,
                faults: faults.clone(),
            });
        }
    };
    for sentence in pieces(text, '.') {
        match definition(sentence, &claims) {
            Some((names, leading, rest)) => {
                close(open.take());
                claims = leading;
                let (place, text) = match rest.split_once(':') {
                    Some((place, text)) if place.is_empty() || place.starts_with(", ") => {
                        (place, text)
                    }
                    _ => ("", rest),
                };
                let text = text.trim();
                let body = if text.trim_matches('.').is_empty() {
                    Vec::new()
                } else {
                    vec![text]
                };
                open = Some((names, place, body));
            }
            None => {
                if let Some((_, _, sentences)) = &mut open {
                    sentences.push(sentence);
                }
            }
        }
    }
    close(open);
    tests
}

/// Every task section of PLAN.md by its identifier.
pub fn parse(plan: &str) -> BTreeMap<String, PlanTask> {
    let mut tasks = BTreeMap::new();
    let mut current: Option<(String, PlanTask)> = None;
    for line in plan.lines() {
        if let Some(heading) = line.strip_prefix("### ") {
            tasks.extend(current.take());
            let id = heading.split(' ').next().unwrap_or_default();
            current = Some((id.to_owned(), PlanTask::default()));
            continue;
        }
        let Some((_, task)) = &mut current else {
            continue;
        };
        if let Some(claims) = line.strip_prefix("implements: ") {
            task.implements = claims.split(' ').map(str::to_owned).collect();
        } else if line.starts_with("| `") {
            let cells: Vec<_> = line.trim_matches(['|', ' ']).split(" | ").collect();
            for name in quoted(cells[0]) {
                task.suites.push(PlanSuite {
                    name: name.to_owned(),
                    command: cells[1].to_owned(),
                    environments: cells[2].to_owned(),
                });
            }
        } else if !line.starts_with(['|', '#']) && !line.starts_with("verify: ") {
            let item = line.strip_prefix("- ").unwrap_or(line);
            task.tests.extend(item_tests(item));
        }
    }
    tasks.extend(current);
    tasks
}
