use serde::{Deserialize, Serialize};

/// A captured command template; expansion is kept separate from user input.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "StoredCommand")]
pub(crate) struct CommandInvocation {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

impl CommandInvocation {
    pub(crate) fn expand(&self, input: &str) -> String {
        if self.prompt.contains("{{input}}") {
            self.prompt.replace("{{input}}", input)
        } else if input.trim().is_empty() {
            self.prompt.clone()
        } else {
            format!("{}\n\n{input}", self.prompt)
        }
    }
}

#[derive(Deserialize)]
struct StoredCommand {
    id: String,
    name: String,
    prompt: String,
}

impl From<StoredCommand> for CommandInvocation {
    fn from(command: StoredCommand) -> Self {
        let prompt = if command.id.split(':').next() == Some("team") {
            "{{input}}".to_owned()
        } else {
            command.prompt
        };
        Self {
            id: command.id,
            name: command.name,
            prompt,
        }
    }
}
