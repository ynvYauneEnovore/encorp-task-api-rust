//! Qué dice un commit: a qué tareas se refiere, si las cierra y si merece una tarea propia.

use chrono::{DateTime, Utc};
use serde::Deserialize;

/// Commit tal como llega en el webhook `push`.
#[derive(Deserialize)]
pub struct PushedCommit {
    pub id: String,
    #[serde(default)]
    pub message: String,
    /// Falso si el commit ya se había enviado en otra rama.
    #[serde(default = "yes")]
    pub distinct: bool,
    pub timestamp: Option<DateTime<Utc>>,
    pub url: Option<String>,
    #[serde(default)]
    pub author: Person,
    #[serde(default)]
    pub committer: Person,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub modified: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
}

fn yes() -> bool {
    true
}

#[derive(Default, Deserialize)]
pub struct Person {
    pub name: Option<String>,
    pub username: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Reference {
    pub number: i32,
    pub closes: bool,
}

const CLOSING_WORDS: [&str; 14] = [
    "fix", "fixes", "fixed", "close", "closes", "closed", "resolve", "resolves", "resolved",
    "cierra", "cerrar", "resuelve", "resuelto", "completa",
];

/// Tareas del proyecto `key` citadas en el mensaje, como `WEB-12` o `cierra WEB-12`.
pub fn references(message: &str, key: &str) -> Vec<Reference> {
    let mut found: Vec<Reference> = Vec::new();
    for (start, matched) in message.match_indices(&format!("{key}-")) {
        let before = &message[..start];
        let after = &message[start + matched.len()..];
        let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let glued = before.ends_with(|c: char| c.is_alphanumeric() || c == '-')
            || after[digits..].starts_with(char::is_alphanumeric);
        let Ok(number) = after[..digits].parse() else {
            continue;
        };
        if glued {
            continue;
        }
        let word = before.trim_end().trim_end_matches(':').trim_end();
        let word = word
            .rsplit(|c: char| c.is_whitespace() || "(,;".contains(c))
            .next()
            .unwrap_or_default();
        let closes = CLOSING_WORDS.contains(&word.to_lowercase().as_str());
        match found.iter_mut().find(|r| r.number == number) {
            Some(reference) => reference.closes |= closes,
            None => found.push(Reference { number, closes }),
        }
    }
    found
}

pub fn first_line(message: &str) -> &str {
    message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

fn is_merge(message: &str) -> bool {
    let line = first_line(message).to_lowercase();
    [
        "merge pull request",
        "merge branch",
        "merge remote-tracking branch",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}

/// Tipo según Conventional Commits: `fix` en `fix(login)!: …`.
fn kind(message: &str) -> Option<String> {
    const KINDS: [&str; 11] = [
        "feat", "fix", "chore", "docs", "style", "refactor", "perf", "test", "build", "ci",
        "revert",
    ];
    let (head, _) = first_line(message).split_once(':')?;
    let head = head.trim_end_matches('!');
    let kind = match head.split_once('(') {
        Some((kind, scope)) if scope.ends_with(')') => kind,
        Some(_) => return None,
        None => head,
    };
    let kind = kind.to_lowercase();
    KINDS.contains(&kind.as_str()).then_some(kind)
}

impl PushedCommit {
    pub fn author_name(&self) -> &str {
        [&self.author.name, &self.author.username]
            .into_iter()
            .flatten()
            .map(|name| name.trim())
            .find(|name| !name.is_empty())
            .unwrap_or("GitHub")
    }

    pub fn short_id(&self) -> &str {
        self.id.get(..7).unwrap_or(&self.id)
    }

    /// Trabajo de una persona que todavía no está en ninguna tarea del proyecto.
    pub fn deserves_task(&self, key: &str) -> bool {
        const BOTS: [&str; 4] = ["[bot]", "github-actions", "dependabot", "renovate"];
        const SKIP: [&str; 5] = [
            "[skip ci]",
            "[ci skip]",
            "[no ci]",
            "[skip actions]",
            "[actions skip]",
        ];
        let message = self.message.to_lowercase();
        let from_bot = [
            &self.author.name,
            &self.author.username,
            &self.author.email,
            &self.committer.username,
        ]
        .into_iter()
        .flatten()
        .any(|who| BOTS.iter().any(|bot| who.to_lowercase().contains(bot)));
        !message.trim().is_empty()
            && !from_bot
            && !is_merge(&self.message)
            && !SKIP.iter().any(|tag| message.contains(tag))
            && references(&self.message, key).is_empty()
    }

    pub fn task_title(&self) -> String {
        first_line(&self.message).chars().take(200).collect()
    }

    pub fn task_labels(&self, repository: &str) -> Vec<String> {
        let name = repository.rsplit('/').next().unwrap_or(repository);
        let mut labels = vec!["commit".to_owned()];
        labels.extend(kind(&self.message));
        labels.push(name.chars().take(30).collect());
        labels
    }

    pub fn task_description(&self, repository: &str, branch: Option<&str>) -> String {
        let message: String = self.message.trim().chars().take(4000).collect();
        let mut lines = vec![
            "## Mensaje original".to_owned(),
            format!("\n~~~\n{message}\n~~~\n"),
            "## Datos del commit\n".to_owned(),
            format!("- **Repositorio:** {repository}"),
        ];
        lines.extend(branch.map(|branch| format!("- **Rama:** {branch}")));
        lines.push(format!("- **Autor:** {}", self.author_name()));
        lines.extend(
            self.timestamp
                .map(|at| format!("- **Fecha:** {}", at.to_rfc3339())),
        );
        let short = self.short_id();
        lines.push(match &self.url {
            Some(url) => format!("- **Commit:** [{short}]({url})"),
            None => format!("- **Commit:** {short}"),
        });
        for (label, files) in [
            ("Nuevos", &self.added),
            ("Modificados", &self.modified),
            ("Eliminados", &self.removed),
        ] {
            if files.is_empty() {
                continue;
            }
            lines.push(format!("\n**{label} ({})**\n", files.len()));
            lines.extend(files.iter().take(30).map(|file| format!("- `{file}`")));
            if files.len() > 30 {
                lines.push(format!("- … y {} más", files.len() - 30));
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn commit(message: &str) -> PushedCommit {
        serde_json::from_value(json!({ "id": "abcdef123456", "message": message })).unwrap()
    }

    #[test]
    fn finds_references_and_whether_they_close() {
        let found = |message| {
            references(message, "WEB")
                .into_iter()
                .map(|r| (r.number, r.closes))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("WEB-1 avance; cierra WEB-2, Fixes: WEB-3"),
            [(1, false), (2, true), (3, true)]
        );
        assert_eq!(found("ver WEB-4 (closes WEB-4)"), [(4, true)]);
        for none in [
            "API-WEB-1",
            "MIWEB-1",
            "WEB-1a",
            "WEB-",
            "web-1",
            "WEB-99999999999",
        ] {
            assert!(found(none).is_empty(), "{none}");
        }
    }

    #[test]
    fn only_human_work_without_a_task_deserves_one() {
        assert!(commit("feat: algo").deserves_task("WEB"));
        for message in ["", "Merge branch 'x'", "x [skip ci]", "WEB-1 algo"] {
            assert!(!commit(message).deserves_task("WEB"), "{message}");
        }
        let mut bot = commit("feat: algo");
        bot.author.name = Some("dependabot[bot]".into());
        assert!(!bot.deserves_task("WEB"));
    }

    #[test]
    fn labels_carry_type_and_repository() {
        assert_eq!(
            commit("fix(login)!: x").task_labels("yo/Panel"),
            ["commit", "fix", "Panel"]
        );
        assert_eq!(
            commit("nota: x").task_labels("yo/Panel"),
            ["commit", "Panel"]
        );
    }
}
