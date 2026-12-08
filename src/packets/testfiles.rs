//! Provides the reading of test code by its shape — which files are test files, which
//! tests a file holds by name, and which lane each is in by its folder — to support a
//! tests lens judged by counts a program takes so that the number of tests before and
//! after a clean-up is never an agent's word.

use std::path::Path;

/// The folders that hold only tests.
const TEST_FOLDERS: [&str; 5] = ["tests", "test", "__tests__", "spec", "specs"];

/// True for a file that holds only tests, by its folder or its name.
#[must_use]
pub fn is_test_path(path: &str) -> bool {
    let path = Path::new(path);
    let in_folder = path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .any(|part| TEST_FOLDERS.contains(&part.as_os_str().to_str().unwrap_or_default()));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    in_folder
        || name.ends_with("_test.go")
        || (name.starts_with("test_") && name.ends_with(".py"))
        || name.ends_with("_test.py")
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// The lane of a test in `path`, by the folders of the test skills: a test in
/// a file that is not a test file is inline, so a unit test.
#[must_use]
pub fn kind(path: &str) -> &'static str {
    if !is_test_path(path) {
        return "unit";
    }
    let has = |folder: &str| path.split('/').any(|part| part == folder);
    if has("fitness") {
        "fitness"
    } else if has("contract") {
        "contract"
    } else if has("integration") || has("e2e") {
        "integration"
    } else {
        "other"
    }
}

/// The first word of `text` made of letters, digits and `_`.
fn word(text: &str) -> Option<String> {
    let word: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

/// The first quoted string of `text`.
fn quoted(text: &str) -> Option<String> {
    let start = text.find(['"', '\'', '`'])?;
    let quote = text[start..].chars().next()?;
    let rest = &text[start + 1..];
    Some(rest[..rest.find(quote)?].to_owned())
}

/// The name a test line of a script language gives its test.
fn script_test(line: &str) -> Option<String> {
    const CALLS: [&str; 6] = [
        "test(",
        "it(",
        "test.only(",
        "it.only(",
        "Deno.test(",
        "@test ",
    ];
    let call = CALLS.iter().find(|call| line.starts_with(*call))?;
    quoted(&line[call.len() - 1..])
}

/// The name of each test in the file `path` with the text `text`, by the
/// marks of its language; none for a language it does not know.
#[must_use]
pub fn tests_in(path: &str, text: &str) -> Vec<String> {
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    let mut names = Vec::new();
    let mut marked = false;
    for line in text.lines().map(str::trim_start) {
        let name = match extension {
            "rs" => {
                let is_mark =
                    line == "#[test]" || (line.starts_with("#[") && line.contains("::test"));
                if is_mark {
                    marked = true;
                    continue;
                }
                let name = line
                    .split_once("fn ")
                    .filter(|_| marked)
                    .and_then(|(_, rest)| word(rest));
                if name.is_some() {
                    marked = false;
                }
                name
            }
            "py" => line
                .strip_prefix("async ")
                .unwrap_or(line)
                .strip_prefix("def test")
                .and_then(|rest| word(rest).or(Some(String::new())))
                .map(|rest| format!("test{rest}")),
            "go" => line
                .strip_prefix("func ")
                .filter(|rest| rest.starts_with("Test") || rest.starts_with("Fuzz"))
                .and_then(word),
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "bats" => {
                script_test(line)
            }
            _ => None,
        };
        names.extend(name);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept as a unit test: one table of every language the tests lens counts,
    /// where a slip in one mark would miscount every report, and a job per
    /// language from the command line would cost an agent run each.
    #[test]
    fn each_language_gives_its_tests_by_name_and_lane() {
        let cases: [(&str, &str, &[&str]); 6] = [
            (
                "src/book.rs",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn matches() {}\n    #[tokio::test]\n    async fn waits() {}\n    fn helper() {}\n}\n",
                &["matches", "waits"],
            ),
            (
                "tests/test_sum.py",
                "def test_adds():\n    pass\nasync def test_waits():\n    pass\ndef helper():\n    pass\n",
                &["test_adds", "test_waits"],
            ),
            (
                "sum_test.go",
                "func TestAdds(t *testing.T) {}\nfunc FuzzAdds(f *testing.F) {}\nfunc helper() {}\n",
                &["TestAdds", "FuzzAdds"],
            ),
            (
                "test/sum.test.js",
                "test('adds two', () => {});\n  it(\"rounds\", () => {});\nconst tested = test;\n",
                &["adds two", "rounds"],
            ),
            (
                "tests/fitness/sum.bats",
                "@test \"sums are exact\" {\n}\n",
                &["sums are exact"],
            ),
            ("README.md", "test('not code', () => {});\n", &[]),
        ];
        for (path, text, names) in cases {
            assert_eq!(tests_in(path, text), names.to_vec(), "{path}");
        }
        let lanes: Vec<&str> = [
            "src/book.rs",
            "tests/test_sum.py",
            "tests/fitness/sum.bats",
            "tests/contract/a_to_b.rs",
            "tests/integration/db.rs",
            "web/sum.test.js",
        ]
        .into_iter()
        .map(kind)
        .collect();
        assert_eq!(
            lanes,
            [
                "unit",
                "other",
                "fitness",
                "contract",
                "integration",
                "other"
            ]
        );
    }
}
