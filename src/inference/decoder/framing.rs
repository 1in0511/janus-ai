use crate::inference::Result;
use serde_json::Value;

pub(super) enum Frame {
    Done,
    Value(Value),
}

#[derive(Default)]
pub(super) struct Framer {
    pending: Vec<u8>,
    data: Vec<String>,
}

impl Framer {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() > 1_048_576 {
            return Err(t!(
                "单条流事件超过 1 MiB",
                "A single stream event is over 1 MiB"
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn next(&mut self, ndjson: bool) -> Result<Option<Frame>> {
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<_> = self.pending.drain(..=end).collect();
            let line = std::str::from_utf8(&line)
                .map_err(|_| {
                    t!(
                        "流事件包含无效 UTF-8",
                        "The stream event contains invalid UTF-8"
                    )
                })?
                .trim_end_matches(['\r', '\n']);
            if ndjson {
                if !line.trim().is_empty() {
                    let value = serde_json::from_str(line).map_err(|_| {
                        t!(
                            "无法解析 Ollama 流事件",
                            "Could not parse the Ollama stream event"
                        )
                    })?;
                    return Ok(Some(Frame::Value(value)));
                }
            } else if line.is_empty() {
                if self.data.is_empty() {
                    continue;
                }
                let event = self.data.join("\n");
                self.data.clear();
                if event.trim() == "[DONE]" {
                    return Ok(Some(Frame::Done));
                }
                let value = serde_json::from_str(&event).map_err(|_| {
                    t!(
                        "无法解析模型流事件",
                        "Could not parse the model stream event"
                    )
                })?;
                return Ok(Some(Frame::Value(value)));
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data
                    .push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            }
        }
        Ok(None)
    }
}
