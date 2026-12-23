//! What a service says when it finds a request too long. Most name the most they take and
//! what they were sent, and either is better than an estimate: a server on this computer
//! may have loaded the model with a shorter context than the model has.
use regex::Regex;
use std::sync::OnceLock;

/// The numbers of a refusal, in tokens, as far as it gives them.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub(super) struct Refusal {
    /// The model's window, or the longest input it takes.
    pub window: Option<usize>,
    /// The input the service counted.
    pub input: Option<usize>,
    /// What it added for the reply.
    pub output: Option<usize>,
}

/// What services say, `#` standing for a number. A name in front tells what it is of.
const SAID: &[&str] = &[
    // OpenAI, vLLM, DeepSeek, OpenRouter and many others.
    r"maximum context length (?:is|of) window#",
    r"requested (?:about |a total of )?total# tokens",
    r"output# (?:tokens )?(?:in|for) the (?:completion|output)",
    r"resulted in input# tokens",
    r"your request has input# input tokens",
    r"is too large: output#\. This model's maximum context length",
    r"\(length input#\) is longer than the maximum model length of window#",
    // Anthropic.
    r"prompt is too long: input# tokens > window# maximum",
    r"exceed context limit: input# \+ output# > window#",
    // Google.
    r"input token count(?: \(input#\))? exceeds the maximum number of tokens allowed \(window#\)",
    // llama.cpp, before and now, and LM Studio.
    r"request \(input# tokens\) exceeds the available context size(?: \(window# tokens\))?",
    r"n_ctx\W{0,4}window#",
    r"n_prompt_tokens\W{0,4}input#",
    r"context length of only window# tokens",
    // Mistral, Moonshot, xAI, DashScope and SGLang.
    r"prompt contains input# tokens.{0,60}too large for model with window# maximum context length",
    r"exceeded model token limit: window#(?: \(requested: total#\))?",
    r"maximum prompt length is window# but the request contains input# tokens",
    r"range of input length should be \[\d+, ?window#\]",
    r"input \(input# tokens\) is longer than the model's context length \(window# tokens\)",
];

impl Refusal {
    /// The numbers in `error`. None of them when they do not say that the request was too
    /// long, as numbers of something else would not.
    pub(super) fn read(error: &str) -> Self {
        static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
        let patterns = PATTERNS.get_or_init(|| {
            let number = Regex::new(r"(window|input|output|total)#").expect("a fixed pattern");
            (SAID.iter())
                .map(|said| number.replace_all(said, r"(?<$1>\d{1,3}(?:,\d{3})+|\d+)"))
                .map(|said| Regex::new(&format!("(?i){said}")).expect("a fixed pattern"))
                .collect()
        });
        let find = |name: &str| {
            patterns.iter().find_map(|pattern| {
                let found = pattern.captures(error)?.name(name)?;
                let tokens: usize = found.as_str().replace(',', "").parse().ok()?;
                (1..100_000_000).contains(&tokens).then_some(tokens)
            })
        };
        let (window, output) = (find("window"), find("output"));
        let input = find("input").or_else(|| find("total")?.checked_sub(output.unwrap_or(0)));
        if let (Some(window), Some(input)) = (window, input)
            && input + output.unwrap_or(0) <= window
        {
            return Self::default();
        }
        Self {
            window,
            input,
            output,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_a_refusal_are_read_as_each_service_words_them() {
        let cases = [
            (
                "This model's maximum context length is 128000 tokens. However, your messages resulted in 130500 tokens. Please reduce the length of the messages.",
                (128_000, 130_500, 0),
            ),
            (
                "This model's maximum context length is 32768 tokens. However, you requested 40000 tokens (28000 in the messages, 12000 in the completion). Please reduce the length of the messages or completion.",
                (32_768, 28_000, 12_000),
            ),
            (
                "This model's maximum context length is 16385 tokens. However, you requested 17000 tokens (14000 in the messages, 1000 in the functions, and 2000 in the completion).",
                (16_385, 15_000, 2_000),
            ),
            (
                "This endpoint's maximum context length is 131072 tokens. However, you requested about 140000 tokens (100000 of text input, 8000 of tool input, 32000 in the output).",
                (131_072, 108_000, 32_000),
            ),
            (
                "This model's maximum context length is 32768 tokens. However, your request has 33001 input tokens. Please reduce the length of the input messages.",
                (32_768, 33_001, 0),
            ),
            (
                "'max_tokens' or 'max_completion_tokens' is too large: 8192. This model's maximum context length is 32768 tokens and your request has 30000 input tokens (8192 > 32768 - 30000).",
                (32_768, 30_000, 8_192),
            ),
            (
                "The decoder prompt (length 40000) is longer than the maximum model length of 32768.",
                (32_768, 40_000, 0),
            ),
            (
                "Requested token count exceeds the model's maximum context length of 32768 tokens. You requested a total of 40000 tokens: 36000 tokens from the input messages and 4000 tokens for the completion.",
                (32_768, 36_000, 4_000),
            ),
            (
                "prompt is too long: 215043 tokens > 200000 maximum",
                (200_000, 215_043, 0),
            ),
            (
                "input length and `max_tokens` exceed context limit: 190000 + 20000 > 200000, decrease input length or `max_tokens` and try again",
                (200_000, 190_000, 20_000),
            ),
            (
                "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).",
                (1_048_576, 1_200_000, 0),
            ),
            (
                "The input token count exceeds the maximum number of tokens allowed (1,048,576).",
                (1_048_576, 0, 0),
            ),
            (
                "request (9120 tokens) exceeds the available context size (8192 tokens), try increasing it",
                (8_192, 9_120, 0),
            ),
            (
                r#"{"error":{"code":400,"type":"exceed_context_size_error","n_prompt_tokens":9120,"n_ctx":8192}}"#,
                (8_192, 9_120, 0),
            ),
            (
                "Trying to keep the first 4500 tokens when context the overflows. However, the model is loaded with context length of only 4096 tokens, which is not enough.",
                (4_096, 0, 0),
            ),
            (
                "The number of tokens to keep from the initial prompt is greater than the context length (n_keep: 5000>= n_ctx: 4096).",
                (4_096, 0, 0),
            ),
            (
                "Prompt contains 40000 tokens and 0 draft tokens, too large for model with 32768 maximum context length",
                (32_768, 40_000, 0),
            ),
            (
                "Invalid request: Your request exceeded model token limit: 131072 (requested: 140000)",
                (131_072, 140_000, 0),
            ),
            (
                "This model's maximum prompt length is 131072 but the request contains 140000 tokens.",
                (131_072, 140_000, 0),
            ),
            (
                "<400> InternalError.Algo.InvalidParameter: Range of input length should be [1, 30720]",
                (30_720, 0, 0),
            ),
            (
                "The input (33000 tokens) is longer than the model's context length (32768 tokens).",
                (32_768, 33_000, 0),
            ),
        ];
        let told = |tokens: usize| (tokens > 0).then_some(tokens);
        for (error, (window, input, output)) in cases {
            // As it reaches the loop: with words of our own around it.
            let error = format!("请求失败（HTTP 400）：{error} [context_length_exceeded]");
            let said = Refusal {
                window: told(window),
                input: told(input),
                output: told(output),
            };
            assert_eq!(Refusal::read(&error), said, "{error}");
        }
    }

    #[test]
    fn numbers_that_say_nothing_of_the_length_are_left_alone() {
        for error in [
            "Please reduce the length of the messages or completion.",
            "Prompt exceeds max length (request 20261222-1234)",
            // It would have fitted, so the numbers are of something else.
            "This model's maximum context length is 128000 tokens. However, you requested 1000 tokens",
            "maximum context length is 99999999999999999999999 tokens",
            "",
        ] {
            assert_eq!(Refusal::read(error), Refusal::default(), "{error}");
        }
    }
}
