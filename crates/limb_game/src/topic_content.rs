use limb_project::Project;
use limb_topics::{Catalog, Severity, check, files};

use crate::dialogue_content::{ProjectProblem, issue};

/// Look through every file of topics. A problem has `topic` or `topic/answer`
/// as its node.
pub fn validate_topics_project(project: &Project) -> Vec<ProjectProblem> {
    let addresses = files::list(project);
    if addresses.is_empty() {
        return Vec::new();
    }
    let catalog = Catalog::read(project);
    let mut problems = Vec::new();
    for address in addresses {
        let file = project.assets_root().join(address.to_string());
        let topics = match files::open(project, &address) {
            Ok(topics) => topics,
            Err(error) => {
                problems.push(issue(&file, error.to_string()));
                continue;
            }
        };
        // Saving in the editor declares them. The journal of the game refuses
        // entries of a quest that it does not know.
        for id in topics.quests().keys() {
            if !catalog.facts.journal.contains_key(id) {
                let message = format!("the journal group {id:?} is not in facts.ron");
                problems.push(issue(&file, message));
            }
        }
        for found in check(&topics, &catalog.clone().without(&address)) {
            let node = match found.answer {
                Some(answer) => format!("{}/{answer}", found.topic),
                None => found.topic,
            };
            if found.severity == Severity::Warning {
                tracing::warn!("{} [{node}]: {}", file.display(), found.message);
                continue;
            }
            let mut problem = issue(&file, found.message);
            problem.node = Some(node);
            problems.push(problem);
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use anyhow::Result;

    use super::*;

    #[test]
    fn topics_are_checked_with_the_rest_of_the_project() -> Result<()> {
        let sample = concat!(env!("CARGO_MANIFEST_DIR"), "/../limb_topics/tests/sample");
        let sample = Project::open(Path::new(sample))?;
        for (name, check) in crate::PROJECT_CHECKS {
            assert_eq!(check(&sample), [], "{name}");
        }

        let temp = tempfile::tempdir()?;
        let project = Project::create(temp.path(), "Port", None)?;
        let folder = project.assets_root().join("topics");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("broken.topics.ron"), "(version: 1")?;
        let source = r#"(version: 1, quests: {"bell": ["topics-port-journal-1"]}, topics: {
            "greeting": (kind: Greeting, answers: [
                (id: "hello", effects: ["fact(\"nothing\") = 1"], then: Dialogue("dialogues/gone.dialogue.ron")),
            ]),
        })"#;
        fs::write(folder.join("port.topics.ron"), source)?;
        for (language, text) in [("en", "topics-port-greeting-hello = Hi\n"), ("ru", "")] {
            let path = format!("locales/{language}/topics-port.ftl");
            fs::write(project.root().join(path), text)?;
        }
        let problems = validate_topics_project(&project);
        let found: Vec<_> = problems
            .iter()
            .map(|it| {
                let name = it.file.file_name().and_then(|name| name.to_str());
                let start = it.message.split([':', ',']).next();
                (name, it.node.as_deref(), start)
            })
            .collect();
        let (broken, port) = (Some("broken.topics.ron"), Some("port.topics.ron"));
        let hello = Some("greeting/hello");
        assert_eq!(found[0].0, broken);
        assert_eq!(
            found[1..],
            [
                (
                    port,
                    None,
                    Some("the journal group \"bell\" is not in facts.ron")
                ),
                (port, hello, Some("it has no text in the language ru")),
                (port, hello, Some("fact(\"nothing\") = 1")),
                (
                    port,
                    hello,
                    Some("there is no dialogue \"dialogues/gone.dialogue.ron\"")
                ),
            ]
        );
        Ok(())
    }
}
