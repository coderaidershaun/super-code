//! Provides the skill files an agent's tool calls name, to support a live view of
//! a run's skills so that a person sees which given skills the agent opened.

use serde_json::Value;

/// The skills a run was handed, in the folder its preface named, and the
/// files of them its tool calls have named so far.
pub(super) struct SkillReads {
    /// The folder that holds one folder for each skill, ending in `/`.
    dir: String,
    skills: Vec<String>,
    read: Vec<String>,
}

/// The characters that end a path inside a command line or a JSON value.
fn ends_path(character: char) -> bool {
    character.is_whitespace() || matches!(character, '"' | '\'' | '`' | ')' | ';' | '|' | '&')
}

impl SkillReads {
    pub(super) fn new(dir: &str, skills: &[String]) -> SkillReads {
        SkillReads {
            dir: format!("{}/", dir.trim_end_matches('/')),
            skills: skills.to_vec(),
            read: Vec::new(),
        }
    }

    pub(super) fn read(&self) -> &[String] {
        &self.read
    }

    /// Notes each file of a given skill that the tool call's input names, as
    /// `<skill>/<file>`; true when one was not noted before. A call names a
    /// file by its path, whatever the tool: a read, a `cat`, a search.
    pub(super) fn note(&mut self, input: &Value) -> bool {
        let text = match input {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let mut is_new = false;
        for (at, _) in text.match_indices(&self.dir) {
            let rest = &text[at + self.dir.len()..];
            let path: String = rest.chars().take_while(|c| !ends_path(*c)).collect();
            let Some((skill, file)) = path.split_once('/') else {
                continue;
            };
            if file.is_empty() || !self.skills.iter().any(|given| given == skill) {
                continue;
            }
            let name = format!("{skill}/{}", file.trim_end_matches(['.', ',']));
            if !self.read.contains(&name) {
                self.read.push(name);
                is_new = true;
            }
        }
        is_new
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::SkillReads;

    #[test]
    fn a_file_of_a_given_skill_is_noted_once_whatever_tool_names_it() {
        let skills = ["code-tdd".to_owned(), "code-essentials".to_owned()];
        let mut reads = SkillReads::new("/store/v1", &skills);

        assert!(reads.note(&json!({"file_path": "/store/v1/code-tdd/SKILL.md"})));
        assert!(!reads.note(&json!({"command": "cat /store/v1/code-tdd/SKILL.md"})));
        assert!(reads.note(&json!({"command": "cat '/store/v1/code-tdd/refs/a.md' | head"})));
        assert!(!reads.note(&json!({"file_path": "/store/v1/other-skill/SKILL.md"})));
        assert!(!reads.note(&json!({"file_path": "/elsewhere/code-tdd/SKILL.md"})));

        assert_eq!(reads.read(), ["code-tdd/SKILL.md", "code-tdd/refs/a.md"]);
    }
}
