use super::*;

fn command() -> CommandInvocation {
    CommandInvocation {
        id: "writing/polish".into(),
        name: "润色".into(),
        prompt: "保留原意，润色以下文本：\n{{input}}".into(),
    }
}

#[test]
fn command_instructions_are_only_expanded_in_model_context() {
    let mut chat = Chat::new(1);
    chat.begin_command("小猫在睡觉".into(), Some(command()));
    let context = chat.context();
    assert_eq!(chat.title, "小猫在睡觉");
    assert_eq!(chat.messages[0].content, "小猫在睡觉");
    assert_eq!(context[1].content, "保留原意，润色以下文本：\n小猫在睡觉");

    chat.append_answer("小猫正安静地睡着。");
    let next = chat.begin("继续".into());
    assert_eq!(next[1].content, context[1].content);
    assert_eq!(next[3].content, "继续");
}

#[test]
fn editing_keeps_the_command_template_and_removes_discarded_command_turns() {
    let mut chat = Chat::new(1);
    chat.begin_command("小猫在睡觉".into(), Some(command()));
    chat.append_answer("第一答");
    chat.begin_command("不再保留的输入".into(), Some(command()));
    chat.restart_from(0, "小狗在玩耍").unwrap();
    let context = chat.context();
    assert_eq!(chat.messages[0].content, "小狗在玩耍");
    assert_eq!(context[1].content, "保留原意，润色以下文本：\n小狗在玩耍");
    assert_eq!(chat.commands.len(), 1);
    assert!(!context.iter().any(|message| message.content.contains("小猫") || message.content.contains("不再保留")));
    chat.restart_from(0, "小狗在玩耍").unwrap();
    let retry = chat.context();
    assert_eq!(retry[1].content, context[1].content);
}

#[test]
fn commands_without_arguments_still_reach_the_model() {
    let mut chat = Chat::new(1);
    chat.begin_command(String::new(), Some(command()));
    let context = chat.context();
    assert_eq!(chat.title, "润色");
    assert_eq!(context[1].content, "保留原意，润色以下文本：\n");
    assert!(chat.restart_from(0, "").is_some());
}

#[test]
fn a_saved_prompt_sent_without_text_stays_with_its_reply_in_a_workspace_chat() {
    let mut chat = Chat::new(1);
    chat.set_workspace(Some(crate::workspace::fixture()));
    chat.begin("你好".into());
    chat.append_answer("你好！");
    chat.finish(None);
    chat.begin_command(String::new(), Some(command()));
    chat.append_answer("润色好了。");
    chat.finish(None);
    let context = chat.begin("继续".into());
    let texts: Vec<&str> = context.iter().map(|m| m.content.as_str()).collect();
    assert!(texts.contains(&"保留原意，润色以下文本：\n"), "{texts:?}");
    assert!(texts.contains(&"润色好了。"), "{texts:?}");
    std::fs::remove_dir_all(chat.workspace.take().unwrap()).unwrap();
}
