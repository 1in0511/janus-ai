use super::{
    code_block::code,
    markdown::{embedded, has_code, message},
    preview::PreviewRequest,
};
use eframe::egui;

pub(crate) fn parameters(
    ui: &mut egui::Ui,
    text: &str,
    path: Option<&str>,
    preview: &mut Option<PreviewRequest>,
) {
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    let Some(object) = value.as_object() else {
        if text.trim_start().starts_with(['{', '[']) {
            code(ui, text, "json", None, preview);
        } else {
            embedded(ui, text, path, preview);
        }
        return;
    };
    if let Some(questions) = object
        .get("questions")
        .and_then(serde_json::Value::as_array)
    {
        let answers = object.get("answers").and_then(serde_json::Value::as_array);
        for question in questions {
            if let Some(text) = question.get("question").and_then(serde_json::Value::as_str) {
                ui.add(egui::Label::new(egui::RichText::new(text).strong()).wrap());
            }
            if let Some(answer) =
                answers.and_then(|a| a.iter().find(|a| a.get("id") == question.get("id")))
            {
                if let Some(selected) = answer.get("selected").and_then(serde_json::Value::as_array)
                {
                    for option in selected.iter().filter_map(serde_json::Value::as_str) {
                        ui.add(egui::Label::new(option).wrap());
                    }
                }
                if let Some(text) = answer
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    ui.add(egui::Label::new(text).wrap());
                }
            }
            ui.add_space(4.);
        }
        if object.get("skipped").and_then(serde_json::Value::as_bool) == Some(true) {
            ui.weak(t!("用户已跳过问题", "The user skipped the question"));
        }
        return;
    }
    let path = object
        .get("path")
        .and_then(serde_json::Value::as_str)
        .or(path);
    let language = object
        .get("language")
        .or_else(|| object.get("lang"))
        .and_then(serde_json::Value::as_str);
    if let Some(command) = object.get("command").and_then(serde_json::Value::as_str) {
        if let Some(directory) = object
            .get("working_directory")
            .and_then(serde_json::Value::as_str)
        {
            ui.weak(tf!(
                "工作目录：{directory}",
                "Working directory: {directory}"
            ));
        }
        code(ui, command, "sh", None, preview);
        return;
    }
    if object.contains_key("stdout") || object.contains_key("stderr") {
        for key in ["stdout", "stderr"] {
            if let Some(text) = object
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
            {
                ui.label(egui::RichText::new(key).weak());
                ui.push_id(key, |ui| code(ui, text, "text", None, preview));
            }
        }
        if object.get("truncated").and_then(serde_json::Value::as_bool) == Some(true) {
            ui.weak(t!("输出过长，已截断显示", "Output too long; truncated."));
        }
        if let Some(error) = object.get("error").and_then(serde_json::Value::as_str) {
            ui.colored_label(crate::ui::theme::palette(ui.ctx()).error_text(), error);
        }
        return;
    }
    if let Some(arguments) = object.get("arguments") {
        let encoded = arguments
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| arguments.to_string());
        if let Ok(nested) = serde_json::from_str::<serde_json::Value>(&encoded)
            && nested
                .as_object()
                .is_some_and(|object| !object.contains_key("arguments"))
        {
            parameters(ui, &encoded, path, preview);
            return;
        }
    }
    let mut metadata = object.clone();
    let mut sources = Vec::new();
    for key in [
        "content",
        "code",
        "source",
        "html",
        "css",
        "javascript",
        "text",
    ] {
        // Beside a destination, as in moving or copying a file, a source is a path.
        if key == "source" && object.contains_key("destination") {
            continue;
        }
        if let Some(source) = object.get(key).and_then(serde_json::Value::as_str) {
            sources.push((key, source));
            metadata.remove(key);
        }
    }
    if sources.is_empty() {
        code(
            ui,
            &serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.into()),
            "json",
            None,
            preview,
        );
        return;
    }
    metadata.remove("path");
    if !metadata.is_empty() {
        code(
            ui,
            &serde_json::to_string_pretty(&metadata).unwrap_or_default(),
            "json",
            None,
            preview,
        );
    }
    for (index, (key, source)) in sources.into_iter().enumerate() {
        ui.push_id(("source-field", index), |ui| {
            if ["html", "css", "javascript"].contains(&key) {
                code(ui, source, key, path, preview);
            } else if object.contains_key("start_line") && object.contains_key("total_lines") {
                let source = source
                    .lines()
                    .map(|line| {
                        line.split_once(": ")
                            .filter(|(number, _)| {
                                !number.is_empty()
                                    && number.bytes().all(|byte| byte.is_ascii_digit())
                            })
                            .map(|(_, source)| source)
                            .unwrap_or(line)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                embedded(ui, &source, path, preview);
            } else if let Some(language) = language {
                if !has_code(source) {
                    code(ui, source, language, path, preview);
                } else {
                    message(ui, source, preview);
                }
            } else {
                embedded(ui, source, path, preview);
            }
        });
    }
}
