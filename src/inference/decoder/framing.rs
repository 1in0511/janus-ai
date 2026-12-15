use crate::inference::Result;
use serde_json::Value;

pub(super) enum Frame {
    Done,
    Value(Value),
}

/// Room for one event carrying a picture the model drew, base64 and all.
const MAX_EVENT_BYTES: usize = 48 << 20;

#[derive(Default)]
pub(super) struct Framer {
    pending: Vec<u8>,
    /// How much of `pending` is known to hold no line break, so a long line arriving in
    /// many pieces is searched once rather than from its start for every piece.
    searched: usize,
    data: Vec<String>,
    /// The last event could not be read because it stops partway, as one the connection
    /// cut off does.
    pub(super) cut: bool,
}

impl Framer {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() > MAX_EVENT_BYTES {
            return Err(t!(
                "单条流事件超过 48 MiB",
                "A single stream event is over 48 MiB"
            )
            .into());
        }
        Ok(())
    }

    fn line_end(&mut self) -> Option<usize> {
        match self.pending[self.searched..]
            .iter()
            .position(|b| *b == b'\n')
        {
            Some(offset) => {
                let end = self.searched + offset;
                self.searched = 0;
                Some(end)
            }
            None => {
                self.searched = self.pending.len();
                None
            }
        }
    }

    pub(super) fn next(&mut self, ndjson: bool) -> Result<Option<Frame>> {
        while let Some(end) = self.line_end() {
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
                    let value = serde_json::from_str(line).map_err(|error| {
                        self.cut = error.is_eof();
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
                // An empty event, as some gateways send to keep the connection open.
                if event.trim().is_empty() {
                    continue;
                }
                let value = serde_json::from_str(&event).map_err(|error| {
                    self.cut = error.is_eof();
                    let shown: String = event.trim().chars().take(200).collect();
                    tf!(
                        "无法解析模型流事件：{}",
                        "Could not parse the model stream event: {}",
                        shown
                    )
                })?;
                return Ok(Some(Frame::Value(value)));
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data
                    .push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            } else if let Some(error) = line.strip_prefix("error:") {
                // llama.cpp's server sends an error that comes up while it answers, such
                // as a request over its context, as an `error:` line of its own.
                let error = error.trim();
                let error = serde_json::from_str::<Value>(error)
                    .unwrap_or_else(|_| Value::String(error.to_owned()));
                self.data
                    .push(serde_json::json!({ "error": error }).to_string());
            }
        }
        Ok(None)
    }
}
