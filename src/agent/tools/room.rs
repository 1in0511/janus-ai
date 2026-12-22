//! How much of every request the descriptions of its tools may take. What others say of
//! theirs gives way first: an MCP server may describe each tool at length, and that must
//! not cost the model what it has to know of Janus's own.
use crate::{
    agent::{context::estimate_tokens, mcp},
    workspace::knowledge::opening,
};
use serde_json::{Value, json};

/// The characters each description is cut to, step after step, until all tools fit.
const STEPS: [usize; 7] = [1_500, 1_000, 600, 400, 250, 150, 80];
/// What is said of a field of a tool may be up to this part of that long. Less than
/// `FEWEST` characters say nothing that the field's name does not.
const FIELD: usize = 4;
const FEWEST: usize = 40;

/// Shortens what `definitions` say, no further than it takes, until together they are at
/// most `room` tokens: first the tools of MCP servers, then what each skill is for, and
/// Janus's own tools last. The names, the fields and their types all stay, so many tools
/// may still take more than that, however little they say.
pub(crate) fn fit(definitions: &mut [Value], room: usize) {
    let takes = |definitions: &[Value]| estimate_tokens(&json!(definitions).to_string());
    if takes(definitions) <= room {
        return;
    }
    let whole = definitions.to_vec();
    for whose in [Whose::Server, Whose::Skills, Whose::Janus] {
        for most in STEPS {
            for (tool, whole) in definitions.iter_mut().zip(&whole) {
                if Whose::of(whole) == whose {
                    *tool = shortened(whole, whose, most);
                }
            }
            if takes(definitions) <= room {
                return;
            }
        }
    }
}

/// Whose words a tool's description is.
#[derive(Clone, Copy, PartialEq)]
enum Whose {
    /// An MCP server's.
    Server,
    /// The makers' of the skills, which `load_skill` lists with what each is for.
    Skills,
    Janus,
}

impl Whose {
    fn of(tool: &Value) -> Self {
        match tool["name"].as_str().unwrap_or_default() {
            "load_skill" => Self::Skills,
            name if mcp::is_remote(name) => Self::Server,
            _ => Self::Janus,
        }
    }
}

/// The tool with `most` characters for each thing said of it.
fn shortened(tool: &Value, whose: Whose, most: usize) -> Value {
    let mut tool = tool.clone();
    let text = tool["description"].as_str().unwrap_or_default();
    let text = match whose {
        // Which server it is of comes last, after what that says of it.
        Whose::Server => match text.rsplit_once("\n\n") {
            Some((said, server)) => format!("{}\n\n{server}", opening(said, most)),
            None => text.to_owned(),
        },
        // A line for each skill: its name and what it is for, and in the end the name alone.
        Whose::Skills => {
            let line = |(at, line): (usize, &str)| match line.split_once(": ").filter(|_| at > 0) {
                Some((name, purpose)) if most >= 100 => {
                    format!("{name}: {}", opening(purpose, most))
                }
                Some((name, _)) => name.to_owned(),
                None => line.to_owned(),
            };
            let lines: Vec<String> = text.lines().enumerate().map(line).collect();
            lines.join("\n")
        }
        Whose::Janus => opening(text, most),
    };
    tool["description"] = text.into();
    if whose == Whose::Server {
        mcp::each_schema(&mut tool["parameters"], &mut |schema| {
            if let Some(Value::String(text)) = schema.get_mut("description") {
                match most / FIELD {
                    most @ FEWEST.. => *text = opening(text, most),
                    _ => drop(schema.remove("description")),
                }
            }
        });
    }
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::tools::catalog,
        workspace::{Workspace, fixture, knowledge::Knowledge},
    };
    use std::fs;

    /// A tool of an MCP server that has much to say of itself and of its fields.
    fn remote(number: usize) -> Value {
        let said = "It says a lot of itself. ".repeat(60);
        let title = "What the issue is called. ".repeat(12);
        let label = "A label that the project has. ".repeat(12);
        json!({
            "name": format!("mcp__tracker__file_{number}"),
            "description": format!("Files issue {number}. {said}\n\n(Tool of the MCP server `tracker`.)"),
            "parameters": {"type": "object", "required": ["title"], "properties": {
                "title": {"type": "string", "description": title},
                "description": {"type": "string", "enum": ["short", "long"]},
                "labels": {"type": "array", "items": {"type": "string", "description": label}},
            }},
        })
    }

    fn takes(definitions: &[Value]) -> usize {
        estimate_tokens(&json!(definitions).to_string())
    }

    #[test]
    fn what_others_say_of_their_tools_gives_way_before_what_janus_says_of_its_own() {
        let root = fixture();
        for number in 0..30 {
            let folder = root.join(format!(".janus/skills/skill-{number}"));
            fs::create_dir_all(&folder).unwrap();
            let what = "Writes reports of all kinds. ".repeat(8);
            let text = format!("---\nname: skill-{number}\ndescription: {what}\n---\nHow\n");
            fs::write(folder.join("SKILL.md"), text).unwrap();
        }
        let known = Knowledge::discover(&Workspace::open(&root).unwrap()).definitions();
        fs::remove_dir_all(root).unwrap();
        let mut own = catalog::definitions();
        own.extend(known);
        let skills = own.pop().unwrap();
        assert_eq!(skills["name"], "load_skill");
        let mut all = own.clone();
        all.push(skills.clone());
        all.extend((0..20).map(remote));

        // With room for all of it nothing changes.
        let mut tools = all.clone();
        fit(&mut tools, takes(&all));
        assert_eq!(tools, all);

        // First the servers' tools say less, and nothing else does.
        let mut last = takes(&all);
        for room in [9_300, 6_300, 3_700, 1_900] {
            let room = takes(&all[..=own.len()]) + room;
            let mut tools = all.clone();
            fit(&mut tools, room);
            let now = takes(&tools);
            assert!(now <= room && now < last, "{now} of {room} after {last}");
            last = now;
            assert_eq!(tools[..=own.len()], all[..=own.len()], "{room}");
            for (tool, whole) in tools.iter().zip(&all).skip(own.len() + 1) {
                let text = tool["description"].as_str().unwrap();
                let first = whole["description"].as_str().unwrap();
                let first = &first[..first.find('.').unwrap()];
                assert!(text.starts_with(first), "{text}");
                assert!(
                    text.ends_with(".\n\n(Tool of the MCP server `tracker`.)"),
                    "{text}"
                );
                // Its fields are all there, one that is called `description` too.
                let fields = &tool["parameters"]["properties"];
                let whole = &whole["parameters"]["properties"];
                assert_eq!(fields["description"], whole["description"]);
                assert_eq!(fields["title"]["type"], "string");
                assert_eq!(fields["labels"]["items"]["type"], "string");
            }
        }

        // Then what the skills are for, down to their names, and Janus's own not yet.
        for (room, line) in [(3_300, "\nskill-29: Writes reports"), (2_100, "\nskill-29")] {
            let room = takes(&own) + room;
            let mut tools = all.clone();
            fit(&mut tools, room);
            assert!(takes(&tools) <= room, "{} of {room}", takes(&tools));
            assert_eq!(tools[..own.len()], own, "{room}");
            let text = tools[own.len()]["description"].as_str().unwrap();
            assert!(text.contains(line), "{text}");
            assert_eq!(tools[own.len()]["parameters"], skills["parameters"]);
        }

        // On a small window Janus's own say less as well.
        let mut tools = own.clone();
        let room = takes(&own) * 2 / 3;
        fit(&mut tools, room);
        assert!(takes(&tools) <= room, "{} of {room}", takes(&tools));
        for (tool, whole) in tools.iter().zip(&own) {
            assert_eq!(tool["parameters"], whole["parameters"]);
            let (text, whole) = (&tool["description"], &whole["description"]);
            let start = text.as_str().unwrap().trim_end_matches('…');
            assert!(
                whole.as_str().unwrap().starts_with(start) && start.len() > 30,
                "{text}"
            );
        }
    }
}
