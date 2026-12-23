use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub generation_idle: Duration,
    /// How long the model may go without writing anything, where the idle limit cannot
    /// tell: one that thinks with nothing streamed, or a reply sent whole. A reply that
    /// is coming along is never cut off by it.
    pub total: Duration,
    /// The caller discards a failed attempt's partial output on `TurnProgress::Restarting`,
    /// so a connection lost mid-response can be tried again.
    pub restart: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            generation_idle: Duration::from_secs(180),
            total: Duration::from_secs(900),
            restart: false,
        }
    }
}

/// How many times `Limits::total` a model may only show signs of thinking: the longest
/// thoughts take longer than the total, while a gateway may go on sending such signs for
/// a service behind it that hangs.
const SIGNS_ALONE: u32 = 4;

pub(super) struct StreamWatch {
    limits: Limits,
    started: Instant,
    last_output: Instant,
    /// The last output, or sign that the model is thinking.
    last_progress: Instant,
    generated: usize,
    /// Events seen that show nothing but say the model is still thinking.
    alive: u64,
    /// The model may think with nothing streamed, so before its first output only the
    /// overall limit applies.
    quiet_start: bool,
}
impl StreamWatch {
    pub(super) fn new(limits: Limits) -> Self {
        let now = Instant::now();
        Self {
            limits,
            started: now,
            last_output: now,
            last_progress: now,
            generated: 0,
            alive: 0,
            quiet_start: false,
        }
    }
    pub(super) fn quiet_start(mut self, quiet: bool) -> Self {
        self.quiet_start = quiet;
        self
    }
    /// Takes what the stream has brought so far: the bytes the model wrote and the
    /// events that say it is still thinking.
    pub(super) fn observe(&mut self, generated: usize, alive: u64) {
        self.observe_at(Instant::now(), generated, alive);
    }
    fn observe_at(&mut self, now: Instant, generated: usize, alive: u64) {
        if generated > self.generated {
            self.last_output = now;
        }
        if generated > self.generated || alive > self.alive {
            self.last_progress = now;
            self.generated = generated;
            self.alive = alive;
        }
    }
    /// When the stream is stalled: nothing came for the idle limit, or, from a model that
    /// may think with nothing streamed, for the overall one.
    fn stalled(&self) -> Instant {
        let idle = self.last_progress + self.limits.generation_idle;
        match self.waits_quietly() {
            true => idle.max(self.started + self.limits.total),
            false => idle,
        }
    }
    fn waits_quietly(&self) -> bool {
        self.quiet_start && self.generated == 0
    }
    pub(super) fn deadline(&self) -> Instant {
        self.stalled()
            .min(self.last_output + self.limits.total * SIGNS_ALONE)
    }
    /// A stalled stream may resume on a new connection; the overall limit is final.
    pub(super) fn error(&self) -> super::recovery::Failure {
        if Instant::now() >= self.last_output + self.limits.total
            && (self.waits_quietly() || Instant::now() < self.stalled())
        {
            return tf!(
                "模型已有 {} 秒没有写出任何内容，已停止等待。可以重试、降低思考强度，或在“设置 → 模型服务 → 高级连接”中调大“单轮生成最长等待”。",
                "The model wrote nothing for {} seconds, so waiting was stopped. Retry, lower the thinking effort, or raise Max wait per generation under Settings → Model services → Advanced connection.",
                self.last_output.elapsed().as_secs()
            )
            .into();
        }
        super::recovery::Failure::transient(if self.generated == 0 {
            tf!(
                "模型服务已连接，但连续 {} 秒未返回正文、思考或工具参数，可能只在发送心跳；请检查模型服务状态。",
                "The model service is connected but returned no text, thinking or tool arguments for {} seconds, and may only be sending heartbeats; check the model service.",
                self.limits.generation_idle.as_secs()
            )
        } else {
            tf!(
                "模型生成中断：连续 {} 秒没有新的正文、思考或工具参数，请检查模型服务状态后重试。",
                "Model generation stalled: no new text, thinking or tool arguments for {} seconds; check the model service and retry.",
                self.limits.generation_idle.as_secs()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progressing_generation_can_exceed_old_deadline_while_heartbeats_cannot_extend_it() {
        let mut watch = StreamWatch::new(Limits::default());
        let start = watch.started;
        watch.observe_at(start + Duration::from_secs(170), 100, 0);
        watch.observe_at(start + Duration::from_secs(220), 200, 0);
        assert!(watch.deadline() > start + Duration::from_secs(180));
        let deadline = watch.deadline();
        watch.observe_at(start + Duration::from_secs(300), 200, 0);
        assert_eq!(watch.deadline(), deadline);
        // A reply that is coming along goes on past the overall limit.
        watch.observe_at(start + Duration::from_secs(390), 300, 0);
        watch.observe_at(start + Duration::from_secs(560), 400, 0);
        watch.observe_at(start + Duration::from_secs(730), 500, 0);
        watch.observe_at(start + Duration::from_secs(890), 600, 0);
        assert_eq!(watch.deadline(), start + Duration::from_secs(1070));
    }

    #[test]
    fn a_sign_that_the_model_is_thinking_counts_as_progress() {
        let mut watch = StreamWatch::new(Limits::default());
        let start = watch.started;
        watch.observe_at(start + Duration::from_secs(170), 0, 1);
        assert_eq!(watch.deadline(), start + Duration::from_secs(350));
        watch.observe_at(start + Duration::from_secs(340), 0, 2);
        assert_eq!(watch.deadline(), start + Duration::from_secs(520));
        // A heartbeat brings neither output nor such a sign.
        watch.observe_at(start + Duration::from_secs(400), 0, 2);
        assert_eq!(watch.deadline(), start + Duration::from_secs(520));
        // Signs alone do not keep a stream open for ever; output starts them anew.
        watch.observe_at(start + Duration::from_secs(3590), 0, 3);
        assert_eq!(watch.deadline(), start + Duration::from_secs(3600));
        watch.observe_at(start + Duration::from_secs(3595), 1, 4);
        assert_eq!(watch.deadline(), start + Duration::from_secs(3775));
    }

    #[test]
    fn a_model_that_thinks_quietly_has_until_the_overall_limit_to_begin() {
        let mut watch = StreamWatch::new(Limits::default()).quiet_start(true);
        let start = watch.started;
        assert_eq!(watch.deadline(), start + Duration::from_secs(900));
        // Signs that it thinks take it past that limit, never short of it.
        watch.observe_at(start + Duration::from_secs(300), 0, 1);
        assert_eq!(watch.deadline(), start + Duration::from_secs(900));
        watch.observe_at(start + Duration::from_secs(890), 0, 2);
        assert_eq!(watch.deadline(), start + Duration::from_secs(1070));
        // Once it answers, a pause is a stall again.
        watch.observe_at(start + Duration::from_secs(1000), 10, 2);
        assert_eq!(watch.deadline(), start + Duration::from_secs(1180));
    }

    #[test]
    fn a_stalled_stream_may_be_retried_but_the_overall_limit_is_final() {
        assert!(StreamWatch::new(Limits::default()).error().retryable);
        let spent = StreamWatch::new(Limits {
            total: Duration::ZERO,
            ..Limits::default()
        });
        assert!(!spent.error().retryable);
    }
}
