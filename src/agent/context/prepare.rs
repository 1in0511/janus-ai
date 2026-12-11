use crate::{
    agent::SessionTools,
    domain::{Message, Role, Settings},
    workspace::Workspace,
};

pub(in crate::agent) fn messages(
    settings: &Settings,
    source: &[Message],
    workspace: Option<&Workspace>,
    tools: Option<&SessionTools>,
) -> Result<Vec<Message>, String> {
    let mut messages: Vec<_> = if workspace.is_some() {
        source
            .iter()
            .rfind(|m| m.role == Role::User)
            .cloned()
            .into_iter()
            .collect()
    } else {
        source.to_vec()
    };
    if let Some(workspace) = workspace {
        let current = Workspace::open(&workspace.root)?;
        if current.root != workspace.root
            || tools.is_some_and(|tools| tools.workspace().root != workspace.root)
        {
            return Err(t!(
                "工作区位置已发生变化，请重新选择",
                "The workspace location has changed. Choose it again"
            )
            .into());
        }
        // Headings are only worth their tokens when something sits under them; an
        // empty "User preferences:" is pure framing noise in every model call.
        let mut instructions = workspace.instructions();
        let preferences = settings.instructions.trim();
        if !preferences.is_empty() {
            instructions.push_str("\n\nUser preferences:\n");
            instructions.push_str(preferences);
        }
        let project = workspace.project_instructions(".")?;
        let scoped = workspace.read_instructions()?;
        if !project.trim().is_empty() || !scoped.trim().is_empty() {
            instructions.push_str("\n\nProject instructions:\n");
            instructions.push_str(&project);
            instructions.push_str(&scoped);
        }
        if let Some(system) = messages
            .iter_mut()
            .find(|message| message.role == Role::System)
        {
            system.content = instructions;
        } else {
            messages.insert(
                0,
                Message {
                    replay: None,
                    attachments: Vec::new(),
                    role: Role::System,
                    content: instructions,
                    reasoning_content: None,
                },
            );
        }
    } else if !settings.instructions.trim().is_empty() {
        if let Some(system) = messages
            .iter_mut()
            .find(|message| message.role == Role::System)
        {
            system.content.push_str("\n\nUser preferences:\n");
            system.content.push_str(&settings.instructions);
        } else {
            messages.insert(
                0,
                Message {
                    replay: None,
                    attachments: Vec::new(),
                    role: Role::System,
                    content: settings.instructions.clone(),
                    reasoning_content: None,
                },
            );
        }
    }
    crate::inference::prepare_attachments(settings, &mut messages)?;
    Ok(messages)
}
