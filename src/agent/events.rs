use std::{sync::Arc, time::Duration};

pub(crate) type Emit = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Debug)]
pub(crate) enum Event {
    AttachmentsAdded {
        chat: u64,
        /// Which of the chat's loads this is.
        load: u64,
        result: Result<Vec<crate::domain::attachment::Attachment>, String>,
        /// Text pasted to go as a file: put back in the message field if it cannot.
        pasted: Vec<String>,
        /// Each file that could not be added with the others, and why.
        skipped: Vec<String>,
    },
    /// The pages a message links to, read before it is sent.
    LinksRead {
        chat: u64,
        links: Vec<String>,
        added: Vec<crate::domain::attachment::Attachment>,
        failed: Vec<String>,
    },
    Question {
        chat: u64,
        request: u64,
        session: u64,
        prompt: crate::domain::question::QuestionPrompt,
        reply: tokio::sync::oneshot::Sender<crate::domain::question::QuestionReply>,
    },
    /// Wake the UI; terminal data is read from live snapshots.
    TerminalChanged,
    DataExported {
        /// How many attachments were left out.
        result: Result<usize, String>,
    },
    DataImported {
        result: Result<crate::storage::archive::ImportedChats, String>,
    },
    Step {
        chat: u64,
        request: u64,
        step: crate::domain::execution::StepUpdate,
    },
    Delta {
        chat: u64,
        request: u64,
        text: String,
    },
    /// Takes back the last `bytes` of the reply: an abandoned attempt at a round that is
    /// being asked again, or a reply refused after it was shown.
    Retract {
        chat: u64,
        request: u64,
        bytes: usize,
    },
    ContextUsage {
        chat: u64,
        request: u64,
        usage: crate::domain::context::ContextUsage,
    },
    Finished {
        chat: u64,
        request: u64,
        error: Option<String>,
    },
    /// A title the model suggested for a chat whose title was `expected` and whose first
    /// message was `question` when it was asked.
    Titled {
        chat: u64,
        expected: String,
        question: String,
        title: String,
    },
    /// A preset provider's usual environment variable holds an API key.
    EnvironmentKey {
        provider: crate::domain::settings::Provider,
        variable: &'static str,
    },
    /// A model server answered on its usual local address with this many models.
    LocalServer {
        server: crate::domain::settings::LocalServer,
        models: usize,
    },
    Models {
        service: u64,
        generation: u64,
        result: Result<Vec<String>, String>,
    },
    ModelReasoning {
        service: u64,
        generation: u64,
        profiles: std::collections::BTreeMap<String, crate::domain::settings::ReasoningProfile>,
    },
    ModelContexts {
        service: u64,
        generation: u64,
        contexts: crate::domain::model::ModelContexts,
        updated_at: u64,
    },
    ConnectionTest {
        generation: u64,
        result: Result<Duration, String>,
    },
    /// The service answered at its provider's address in the other region, `to`, and not
    /// at `from`: its key, `key`, belongs to that region.
    ServiceMoved {
        service: u64,
        from: String,
        to: String,
        key: String,
    },
}
