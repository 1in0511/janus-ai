#[derive(Clone, Debug, Default)]
pub struct ToolCall {
    pub index: u64,
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// A model may report multiple attempts (e.g. context-overflow recovery).
/// Events are synchronous and borrowed; sinks copy only what they retain.
pub enum ModelEvent<'a, T, P> {
    AttemptStarted,
    Progress(P),
    Text(String),
    AttemptFinished(Result<&'a T, &'a str>),
}
